use client::Branches;
use protocol::{GitBranch, Timestamp, WorktreeBase};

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

// The branch a new worktree starts from; `None` at a commit that's on no branch.
pub(crate) fn base_name<'a>(
    base: &'a WorktreeBase,
    head: Option<&'a str>,
    default: Option<&'a str>,
) -> Option<&'a str> {
    match base {
        WorktreeBase::Branch { name } => Some(name),
        WorktreeBase::Default => default,
        WorktreeBase::Current | WorktreeBase::Unknown => head,
    }
}

// For picking what a new worktree starts from, that one first. Any will do, as it gets a branch
// of its own.
pub(crate) fn base_rows(found: &Branches, base: Option<&str>, query: &str) -> Vec<BranchRow> {
    let (picked, others): (Vec<_>, Vec<_>) = (found.branches.iter())
        .filter(|branch| matches(&branch.name, query))
        .partition(|branch| Some(branch.name.as_str()) == base);
    (picked.into_iter().chain(others))
        .map(|branch| BranchRow::Branch {
            current: Some(branch.name.as_str()) == base,
            branch: GitBranch {
                elsewhere: false,
                ..branch.clone()
            },
        })
        .collect()
}
