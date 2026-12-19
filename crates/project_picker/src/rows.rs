use client::Branches;
use protocol::{GitBranch, Timestamp};

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum BranchRow {
    Branch { branch: GitBranch, current: bool },
    Create(String),
}

// Every word somewhere in the name, in either case.
pub(crate) fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    (query.to_lowercase().split_whitespace()).all(|word| name.contains(word))
}

// The current branch, then the others as the host orders them, then one to create when nothing
// has the name searched for.
pub(crate) fn branch_rows(found: &Branches, query: &str) -> Vec<BranchRow> {
    let Some(head) = &found.head else {
        return Vec::new();
    };
    let is_current =
        |branch: &GitBranch| !branch.remote && Some(&branch.name) == head.branch.as_ref();
    let current = head.branch.as_ref().map(|name| {
        (found.branches.iter().find(|branch| is_current(branch)))
            .cloned()
            // Without a commit yet it isn't among them.
            .unwrap_or_else(|| GitBranch {
                name: name.clone(),
                remote: false,
                updated_at: Timestamp(0),
                elsewhere: false,
            })
    });
    let name = query.split_whitespace().collect::<Vec<_>>().join("-");
    let taken = |branch: &GitBranch| {
        let own = match branch.remote {
            true => branch.name.split_once('/').map_or("", |(_, own)| own),
            false => &branch.name,
        };
        // Branches are files, which may not differ by case alone.
        own.eq_ignore_ascii_case(&name) || branch.name.eq_ignore_ascii_case(&name)
    };
    let exists = current.iter().chain(&found.branches).any(taken);
    let create = (!name.is_empty() && !exists).then_some(BranchRow::Create(name));
    let others = (found.branches.iter().filter(|branch| !is_current(branch)))
        .cloned()
        .map(|branch| (branch, false));
    (current.into_iter().map(|branch| (branch, true)))
        .chain(others)
        .filter(|(branch, _)| matches(&branch.name, query))
        .map(|(branch, current)| BranchRow::Branch { branch, current })
        .chain(create)
        .collect()
}

#[cfg(test)]
mod tests {
    use protocol::GitHead;

    use super::*;

    fn branch(name: &str, remote: bool) -> GitBranch {
        GitBranch {
            name: name.into(),
            remote,
            updated_at: Timestamp(1),
            elsewhere: false,
        }
    }

    fn found(head: Option<&str>, branches: Vec<GitBranch>) -> Branches {
        Branches {
            head: Some(GitHead {
                branch: head.map(Into::into),
                commit: Some("abc1234".into()),
            }),
            branches,
        }
    }

    fn shown(found: &Branches, query: &str) -> Vec<String> {
        (branch_rows(found, query).into_iter())
            .map(|row| match row {
                BranchRow::Branch {
                    branch,
                    current: true,
                } => format!("*{}", branch.name),
                BranchRow::Branch { branch, .. } => branch.name,
                BranchRow::Create(name) => format!("+{name}"),
            })
            .collect()
    }

    #[test]
    fn the_current_branch_comes_first() {
        let branches = vec![
            branch("fix", false),
            branch("main", false),
            branch("origin/x", true),
        ];
        let found = found(Some("main"), branches);
        assert_eq!(shown(&found, ""), ["*main", "fix", "origin/x"]);
        assert_eq!(shown(&found, "FI"), ["fix", "+FI"]);
    }

    #[test]
    fn a_new_name_can_be_created_unless_its_taken() {
        let branches = vec![branch("main", false), branch("origin/topic", true)];
        let found = found(Some("main"), branches);
        assert_eq!(shown(&found, " my  new branch "), ["+my-new-branch"]);
        assert_eq!(shown(&found, "Main"), ["*main"]);
        assert_eq!(shown(&found, "topic"), ["origin/topic"]);
        assert_eq!(shown(&found, "origin/topic"), ["origin/topic"]);
    }

    #[test]
    fn an_unborn_branch_shows_and_a_detached_head_has_none() {
        assert_eq!(shown(&found(Some("main"), Vec::new()), ""), ["*main"]);
        let detached = found(None, vec![branch("main", false)]);
        assert_eq!(shown(&detached, ""), ["main"]);
        let outside = Branches {
            head: None,
            branches: Vec::new(),
        };
        assert!(branch_rows(&outside, "x").is_empty());
    }
}
