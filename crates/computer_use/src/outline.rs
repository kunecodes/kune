use std::{
    collections::HashMap,
    fmt::{self, Display, Write},
    hash::{DefaultHasher, Hash, Hasher},
};

use crate::{Error, names};

const MAX_LINES: usize = 1500;
const MAX_TEXT: usize = 300;
/// More changes than this, and a new outline is easier to follow.
const MAX_CHANGES: usize = 40;
const MAX_GONE: usize = 6;
const MAX_BACK: usize = 4;

/// What an element can be used for, as agents read it in its line.
pub(crate) const CLICK: &str = "click";
pub(crate) const SET_TEXT: &str = "set_text";
pub(crate) const TYPE: &str = "type";
pub(crate) const SCROLL: &str = "scroll";

#[derive(Debug, Default)]
pub(crate) struct Node {
    pub role: &'static str,
    pub name: String,
    pub value: Option<String>,
    pub states: Vec<&'static str>,
    pub focused: bool,
    pub clickable: bool,
    pub editable: bool,
    pub scrollable: bool,
    /// Takes typing, unlike `editable` not always all of its text at once.
    pub typable: bool,
    pub offscreen: bool,
    /// Which of the platform's elements this is.
    pub element: usize,
    pub children: Vec<Node>,
}

impl Node {
    fn usable(&self) -> bool {
        self.clickable || self.editable || self.scrollable || self.typable
    }

    fn shown(&self, parent: &str) -> bool {
        self.usable()
            || self.value.is_some()
            || !(self.name.is_empty() || self.role == "text" && self.name == parent)
    }
}

/// What an agent is told about a window.
#[derive(Debug, Default)]
pub(crate) struct Outline {
    pub lines: Vec<Line>,
    offscreen: usize,
    left_out: usize,
}

#[derive(Debug)]
pub(crate) struct Line {
    /// The element's own for as long as it's there, so readings can be compared.
    pub number: u32,
    pub element: usize,
    name: String,
    value: Option<String>,
    depth: usize,
    what: String,
    uses: String,
    focused: bool,
}

/// `number` gives an element's number, and is only asked for those that are shown.
pub(crate) fn outline(root: &Node, number: &mut dyn FnMut(usize) -> u32) -> Outline {
    let mut outline = Outline::default();
    outline.add(root, 0, "", number);
    outline
}

impl Outline {
    fn add(
        &mut self,
        node: &Node,
        depth: usize,
        parent: &str,
        number: &mut dyn FnMut(usize) -> u32,
    ) {
        if node.offscreen {
            // A container can say it's out of view when only its own box is empty.
            if node.children.is_empty() {
                self.offscreen += usize::from(node.shown(parent));
                return;
            }
            for child in &node.children {
                self.add(child, depth, parent, number);
            }
            return;
        }
        let shown = node.shown(parent);
        if shown {
            if self.lines.len() == MAX_LINES {
                self.left_out += 1;
            } else {
                self.lines.push(line(node, depth, number(node.element)));
            }
        }
        let (depth, parent) = if shown {
            (depth + 1, node.name.as_str())
        } else {
            (depth, parent)
        };
        for child in &node.children {
            self.add(child, depth, parent, number);
        }
    }
}

fn line(node: &Node, depth: usize, number: u32) -> Line {
    let mut what = String::from(node.role);
    if !node.name.is_empty() {
        let _ = write!(what, " {}", quoted(&node.name));
    }
    if let Some(value) = &node.value {
        let _ = write!(what, " = {}", quoted(value));
    }
    for state in &node.states {
        let _ = write!(what, " {state}");
    }
    let mut uses = String::new();
    if node.usable() {
        let _ = write!(uses, " [e{number}");
        for (can, word) in [
            (node.clickable, CLICK),
            (node.editable, SET_TEXT),
            (node.typable, TYPE),
            (node.scrollable, SCROLL),
        ] {
            if can {
                let _ = write!(uses, " {word}");
            }
        }
        uses.push(']');
    }
    Line {
        number,
        element: node.element,
        name: node.name.clone(),
        value: node.value.clone(),
        depth,
        what,
        uses,
        focused: node.focused,
    }
}

impl Line {
    /// Without the focus, which every action could move.
    pub fn text(&self) -> String {
        format!("{}{}", self.what, self.uses)
    }
}

impl Outline {
    /// What's called `name`: only what can be used for `what`, if any of it can. Not what's called
    /// something like it, as "Delete" must not press "Delete all".
    pub fn named(&self, name: &str, what: &str) -> Vec<&Line> {
        let name = plain(name);
        let mut named: Vec<&Line> = (self.lines.iter())
            .filter(|line| !name.is_empty() && plain(&line.name) == name)
            .collect();
        let fits = |line: &&Line| line.uses.contains(what);
        if named.iter().any(fits) {
            named.retain(fits);
        }
        named
    }

    pub fn nothing_called(&self, name: &str) -> Error {
        let names: Vec<&str> = self.lines.iter().map(|line| line.name.as_str()).collect();
        match names::similar(name, &names) {
            None => Error::NoElement(quoted(name)),
            Some(similar) => Error::SimilarElements {
                name: quoted(name),
                similar: quoted(&similar),
            },
        }
    }

    /// Whether a name or value in it has `text` in it.
    pub fn shows(&self, text: &str) -> bool {
        let text = plain(text);
        (self.lines.iter())
            .flat_map(|line| [Some(&line.name), line.value.as_ref()])
            .flatten()
            .any(|shown| flat(shown).contains(&text))
    }
}

pub(crate) fn several(name: &str, lines: &[&Line]) -> Error {
    let lines: Vec<String> = lines.iter().map(|line| line.text()).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    Error::SeveralElements {
        name: quoted(name),
        found: names::listed(&lines),
    }
}

/// Without what apps add to a name: a shortcut after a tab, and dots or a colon at its end.
fn plain(name: &str) -> String {
    let short = name.split('\t').next().unwrap_or_default();
    let short = short.trim().trim_end_matches(['…', '.', ':']);
    flat(if short.is_empty() { name } else { short })
}

fn flat(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

impl Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let focused = if self.focused { " focused" } else { "" };
        write!(f, "{}{focused}{}", self.what, self.uses)
    }
}

impl Display for Outline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.lines {
            writeln!(f, "{:indent$}{line}", "", indent = line.depth * 2)?;
        }
        if self.left_out > 0 {
            writeln!(f, "({} more elements left out)", self.left_out)?;
        }
        if self.offscreen > 0 {
            let count = self.offscreen;
            writeln!(f, "({count} parts are out of view: scroll to read them)")?;
        }
        Ok(())
    }
}

/// By what to know each of `count` elements when an app takes it away and puts it back: its name,
/// the window's, and the names of what's beside it. `None` where several look the same.
pub(crate) fn signs(root: &Node, count: usize) -> Vec<Option<u64>> {
    fn hash(value: impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    /// How many names there are in it, and what they add up to.
    fn names(node: &Node, sums: &mut Vec<(usize, u64)>) -> (usize, u64) {
        let mut sum = match node.name.is_empty() {
            true => (0, 0),
            false => (1, hash((node.role, &node.name))),
        };
        for child in &node.children {
            let (count, names) = names(child, sums);
            sum = (sum.0 + count, sum.1.wrapping_add(names));
        }
        if let Some(own) = sums.get_mut(node.element) {
            *own = sum;
        }
        sum
    }
    fn sign<'a>(
        node: &'a Node,
        above: &mut Vec<&'a Node>,
        window: &str,
        sums: &[(usize, u64)],
        signs: &mut Vec<Option<u64>>,
    ) {
        let own = sums.get(node.element).copied().unwrap_or_default();
        let beside = (above.iter().rev())
            .filter_map(|above| sums.get(above.element))
            .find(|sum| sum.0 > own.0)
            .map(|sum| sum.1.wrapping_sub(own.1));
        if let (Some(beside), Some(sign), false) =
            (beside, signs.get_mut(node.element), node.name.is_empty())
        {
            *sign = Some(hash((node.role, &node.name, window, beside)));
        }
        above.push(node);
        for child in &node.children {
            sign_all(child, above, window, sums, signs);
        }
        above.pop();
    }
    use sign as sign_all;

    let mut sums = vec![(0, 0); count];
    names(root, &mut sums);
    let mut signs = vec![None; count];
    sign(root, &mut Vec::new(), &root.name, &sums, &mut signs);
    let mut uses: HashMap<u64, usize> = HashMap::new();
    for sign in signs.iter().flatten() {
        *uses.entry(*sign).or_default() += 1;
    }
    for sign in &mut signs {
        *sign = sign.filter(|sign| uses[sign] == 1);
    }
    signs
}

/// What's different in `new`: `~` for changed, `+` for new, `-` for gone. Empty if nothing is.
/// Where the focus is doesn't count, since every action could move it. `known` tells what the agent
/// has seen before just like that, which is only counted.
pub(crate) fn changes(old: &Outline, new: &Outline, known: &dyn Fn(&Line) -> bool) -> String {
    let before: HashMap<_, _> = old.lines.iter().map(|line| (line.number, line)).collect();
    let now: HashMap<_, _> = new.lines.iter().map(|line| (line.number, line)).collect();
    let gone: Vec<_> = (old.lines.iter())
        .filter(|line| !now.contains_key(&line.number))
        .collect();

    let mut text = String::new();
    let mut count = 0;
    // New lines keep their indentation from the first of them on.
    let mut base = None;
    let mut back = Vec::new();
    for line in &new.lines {
        match before.get(&line.number) {
            None if known(line) => back.push(line),
            None => {
                let base = *base.get_or_insert(line.depth);
                let indent = line.depth.saturating_sub(base) * 2;
                let _ = writeln!(text, "+ {:indent$}{line}", "");
                count += 1;
            }
            Some(old) => {
                base = None;
                if (&old.what, &old.uses) != (&line.what, &line.uses) {
                    let _ = writeln!(text, "~ {line}");
                    count += 1;
                }
            }
        }
    }
    if count > MAX_CHANGES && count * 2 > new.lines.len() {
        return format!("Most of it changed. It now shows:\n{new}");
    }
    if !back.is_empty() {
        let few: Vec<_> = back.iter().take(MAX_BACK).map(|line| line.text()).collect();
        let _ = write!(
            text,
            "+ back as before, with the same refs: {}",
            few.join(", ")
        );
        if back.len() > MAX_BACK {
            let _ = write!(text, " and {} more", back.len() - MAX_BACK);
        }
        text.push('\n');
    }
    for line in gone.iter().take(MAX_GONE) {
        let _ = writeln!(text, "- {}", line.what);
    }
    if gone.len() > MAX_GONE {
        let _ = writeln!(text, "- and {} more", gone.len() - MAX_GONE);
    }
    text
}

/// On one line and clipped, so an app's text can't pass for lines of the outline.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for (count, char) in text.chars().enumerate() {
        if count == MAX_TEXT {
            out.push('…');
            break;
        }
        match char {
            '\n' | '\r' => out.push_str("\\n"),
            '"' => out.push_str("\\\""),
            char if char.is_control() => out.push(' '),
            char => out.push(char),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &'static str, name: &str, element: usize) -> Node {
        Node {
            role,
            name: name.into(),
            element,
            ..Node::default()
        }
    }

    fn button(name: &str, element: usize) -> Node {
        Node {
            clickable: true,
            ..node("button", name, element)
        }
    }

    fn window(children: Vec<Node>) -> Node {
        Node {
            children,
            ..node("window", "Notes", 0)
        }
    }

    /// Numbered like their elements.
    fn read(root: &Node) -> Outline {
        outline(root, &mut |element| element as u32)
    }

    #[test]
    fn leaves_out_containers_that_say_nothing() {
        let mut save = button("Save", 2);
        save.children.push(node("text", "Save", 3));
        let mut group = node("group", "", 1);
        group.children = vec![save, node("text", "3 files", 4)];

        let outline = read(&window(vec![group]));
        assert_eq!(
            outline.to_string(),
            "window \"Notes\"\n  button \"Save\" [e2 click]\n  text \"3 files\"\n"
        );
        let numbers: Vec<_> = outline.lines.iter().map(|line| line.number).collect();
        assert_eq!(numbers, [0, 2, 4]);
    }

    #[test]
    fn counts_what_is_out_of_view() {
        let hidden = Node {
            offscreen: true,
            ..button("b", 2)
        };
        let outline = read(&window(vec![button("a", 1), hidden])).to_string();
        assert!(!outline.contains("\"b\""));
        assert!(outline.ends_with("(1 parts are out of view: scroll to read them)\n"));
    }

    #[test]
    fn an_apps_text_stays_on_its_line() {
        assert_eq!(quoted("a\n  button \"b\""), r#""a\n  button \"b\"""#);
        assert!(quoted(&"x".repeat(1000)).chars().count() < 310);
    }

    #[test]
    fn stops_at_a_limit() {
        let many = (1..=MAX_LINES + 4).map(|n| button("x", n)).collect();
        let outline = read(&window(many));
        assert_eq!(outline.lines.len(), MAX_LINES);
        assert!(
            outline
                .to_string()
                .ends_with("(5 more elements left out)\n")
        );
    }

    #[test]
    fn tells_only_what_changed() {
        let old = window(vec![
            node("text", "12", 1),
            button("8", 2),
            button("Undo", 3),
        ]);
        let mut dialog = node("window", "Sure?", 4);
        dialog.children.push(button("Yes", 5));
        let mut eight = button("8", 2);
        eight.focused = true;
        let new = window(vec![dialog, node("text", "128", 1), eight]);
        assert_eq!(
            changes(&read(&old), &read(&new), &|_| false),
            "+ window \"Sure?\"\n+   button \"Yes\" [e5 click]\n~ text \"128\"\n- button \"Undo\"\n"
        );
        assert_eq!(changes(&read(&new), &read(&new), &|_| false), "");
        assert_eq!(
            changes(&read(&old), &read(&new), &|line| line.number > 3),
            "~ text \"128\"\n+ back as before, with the same refs: window \"Sure?\", \
             button \"Yes\" [e5 click]\n- button \"Undo\"\n"
        );
    }

    #[test]
    fn finds_elements_by_name() {
        let labelled = Node {
            editable: true,
            ..node("field", "Name", 6)
        };
        let outline = read(&window(vec![
            button("Save as…\tCtrl+Shift+S", 1),
            button("Delete all", 2),
            button("Copy", 3),
            button("copy", 4),
            node("text", "Name:", 5),
            labelled,
        ]));
        let named = |name: &str, what: &str| -> Vec<u32> {
            (outline.named(name, what).iter())
                .map(|line| line.number)
                .collect()
        };
        assert_eq!(named("save  as", CLICK), [1]);
        assert_eq!(named("Save as...", CLICK), [1]);
        assert_eq!(named("Delete", CLICK), [] as [u32; 0]);
        assert_eq!(named("Copy", CLICK), [3, 4]);
        assert_eq!(named("Name", SET_TEXT), [6]);
        assert_eq!(named("", CLICK), [] as [u32; 0]);
        assert_eq!(
            outline.nothing_called("Delete").to_string(),
            "the window shows nothing called \"Delete\"; similar: \"Delete all\""
        );
        assert!(outline.shows("delete") && !outline.shows("Done"));
    }

    #[test]
    fn knows_an_element_that_comes_back() {
        let row = |mail: &str, from: usize| {
            let mut wrapper = node("group", "", from + 2);
            wrapper.children.push(button("Delete", from + 3));
            let mut row = node("group", "", from);
            row.children = vec![node("text", mail, from + 1), wrapper];
            row
        };
        let sign = |rows: Vec<Node>, element: usize| signs(&window(rows), 20)[element];
        let first = sign(vec![row("Hi", 1)], 4);
        assert!(first.is_some());
        // Built anew, with others beside it.
        assert_eq!(sign(vec![row("Bye", 1), row("Hi", 5)], 8), first);
        // The same button for something else isn't the same.
        assert_ne!(sign(vec![row("Bye", 1)], 4), first);
        assert_eq!(sign(vec![row("Hi", 1), row("Hi", 5)], 4), None);
    }

    #[test]
    fn tells_all_of_a_new_page() {
        let page = |from: usize| window((from..from + 60).map(|n| button("x", n)).collect());
        let told = changes(&read(&page(1)), &read(&page(100)), &|_| false);
        assert!(told.starts_with("Most of it changed. It now shows:\nwindow \"Notes\"\n"));
        assert!(!told.contains("\n- "));
    }
}
