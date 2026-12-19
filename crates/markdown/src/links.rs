use std::ops::Range;

use gpui::SharedString;
use link_preview::{LinkIcon, LinkPreview};

use crate::parse::{Inline, Link, Span};

// `None` leaves the link as it's written.
pub type FindPreview<'a> = &'a dyn Fn(&str) -> Option<LinkPreview>;

// Room for an icon the text's size and the space after it. They don't break, so an icon stays on
// its title's line.
const GAP: &str = "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}";
const MAX_ADDRESS: usize = 60;

#[derive(Debug)]
pub(crate) struct Titled {
    pub inline: Inline,
    // What parts of the text copy as, for `TextSelection::text_copying`.
    pub copies: Vec<(Range<usize>, SharedString)>,
    // Where they go; `None` for a site's that isn't known.
    pub icons: Vec<(Range<usize>, Option<LinkIcon>)>,
}

struct Edit {
    from: Range<usize>,
    // Takes the place of `from`, else that stays after the gap.
    title: Option<SharedString>,
    icon: Option<LinkIcon>,
    // Where the gap and the title went.
    to: Range<usize>,
}

impl Edit {
    fn title_start(&self) -> usize {
        self.to.start + GAP.len()
    }
}

// Links with a preview get an icon, and a bare address its page's title.
pub(crate) fn titled(inline: &Inline, find: FindPreview) -> Option<Titled> {
    let mut edits: Vec<Edit> = Vec::new();
    let mut text = String::new();
    let mut from = 0;
    for link in inline.links.iter().filter(|link| !link.image) {
        if link.range.start < from {
            continue;
        }
        let Some(preview) = find(&link.url) else {
            continue;
        };
        let written = &inline.text[link.range.clone()];
        let title = is_address(written, &link.url)
            .then(|| (preview.title).unwrap_or_else(|| short_address(&link.url)));
        text.push_str(&inline.text[from..link.range.start]);
        let start = text.len();
        text.push_str(GAP);
        text.push_str(title.as_deref().unwrap_or(written));
        from = link.range.end;
        edits.push(Edit {
            from: link.range.clone(),
            title,
            icon: preview.icon,
            to: start..text.len(),
        });
    }
    if edits.is_empty() {
        return None;
    }
    text.push_str(&inline.text[from..]);

    let moved = |range: &Range<usize>| {
        let start = moved(&edits, range.start, true);
        start..moved(&edits, range.end, false).max(start)
    };
    let spans = (inline.spans.iter())
        .map(|span| Span {
            range: moved(&span.range),
            style: span.style,
        })
        .collect();
    let links = (inline.links.iter())
        .map(|link| Link {
            range: match edits.iter().find(|edit| edit.from == link.range) {
                Some(edit) => edit.to.clone(),
                None => moved(&link.range),
            },
            ..link.clone()
        })
        .collect();
    let mut copies = Vec::new();
    for edit in &edits {
        copies.push((edit.to.start..edit.title_start(), SharedString::default()));
        if edit.title.is_some() {
            let written = inline.text[edit.from.clone()].to_owned();
            copies.push((edit.title_start()..edit.to.end, written.into()));
        }
    }
    let icons = (edits.iter())
        .map(|edit| (edit.to.start..edit.title_start(), edit.icon.clone()))
        .collect();
    Some(Titled {
        inline: Inline {
            text: text.into(),
            spans,
            links,
        },
        copies,
        icons,
    })
}

// Where `at` went; as the start of a range it's after a gap there, as the end before it.
fn moved(edits: &[Edit], at: usize, start: bool) -> usize {
    let past = edits.partition_point(|edit| match start {
        true => edit.from.start <= at,
        false => edit.from.start < at,
    });
    let Some(edit) = past.checked_sub(1).map(|ix| &edits[ix]) else {
        return at;
    };
    if at >= edit.from.end {
        edit.to.end + (at - edit.from.end)
    } else if edit.title.is_none() {
        edit.title_start() + (at - edit.from.start)
    } else if start {
        edit.title_start()
    } else {
        edit.to.end
    }
}

fn without_scheme(url: &str) -> &str {
    (url.strip_prefix("https://"))
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .trim_end_matches('/')
}

fn is_address(written: &str, url: &str) -> bool {
    without_scheme(written) == without_scheme(url)
}

fn short_address(url: &str) -> SharedString {
    let address = without_scheme(url);
    shorten(address.strip_prefix("www.").unwrap_or(address), MAX_ADDRESS)
}

pub(crate) fn shorten(text: &str, max: usize) -> SharedString {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text.to_owned().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{Block, parse};

    fn show(source: &str, find: FindPreview) -> Option<Titled> {
        match &parse(source)[0] {
            Block::Paragraph(inline) => titled(inline, find),
            other => panic!("expected a paragraph, got {other:?}"),
        }
    }

    fn page(title: &str) -> Option<LinkPreview> {
        Some(LinkPreview {
            title: Some(title.to_owned().into()),
            icon: None,
        })
    }

    #[test]
    fn bare_addresses_become_titles_and_names_stay() {
        let source = "**See** https://a.dev/x, [the *docs*](https://b.dev) and `code`";
        let titled = show(source, &|url| page(&format!("<{url}>"))).unwrap();
        let text = titled.inline.text.as_ref();
        assert_eq!(
            text,
            format!("See {GAP}<https://a.dev/x>, {GAP}the docs and code")
        );
        let spans: Vec<_> = (titled.inline.spans.iter())
            .map(|span| &text[span.range.clone()])
            .collect();
        assert_eq!(spans, ["See", "<https://a.dev/x>", "the ", "docs", "code"]);
        let links: Vec<_> = (titled.inline.links.iter())
            .map(|link| text[link.range.clone()].to_owned())
            .collect();
        assert_eq!(
            links,
            [format!("{GAP}<https://a.dev/x>"), format!("{GAP}the docs")]
        );
        let copies: Vec<_> = (titled.copies.iter())
            .map(|(range, copy)| (&text[range.clone()], copy.as_ref()))
            .collect();
        assert_eq!(
            copies,
            [
                (GAP, ""),
                ("<https://a.dev/x>", "https://a.dev/x"),
                (GAP, "")
            ]
        );
        assert_eq!(titled.icons.len(), 2);
    }

    #[test]
    fn links_right_after_styled_text_keep_the_gap_plain() {
        let titled = show("**a**[b](https://b.dev)**c**", &|_| page("B")).unwrap();
        let text = titled.inline.text.as_ref();
        let spans: Vec<_> = (titled.inline.spans.iter())
            .map(|span| &text[span.range.clone()])
            .collect();
        assert_eq!(spans, ["a", "b", "c"]);
    }

    #[test]
    fn without_a_title_the_address_shows_short() {
        let unknown: FindPreview = &|_| Some(LinkPreview::default());
        let text = |source| show(source, unknown).unwrap().inline.text;
        assert_eq!(
            text("http://localhost:3000/a/").as_ref(),
            format!("{GAP}localhost:3000/a")
        );
        assert_eq!(
            text("<https://www.a.dev/?q=1>").as_ref(),
            format!("{GAP}a.dev/?q=1")
        );
        let long = text(&format!("https://a.dev/{}", "é".repeat(100)));
        assert_eq!(long.chars().count(), GAP.chars().count() + MAX_ADDRESS + 1);
    }

    #[test]
    fn links_without_a_preview_stay_as_written() {
        assert!(show("https://a.dev [b](https://b.dev)", &|_| None).is_none());
        // An image on the web, which nothing about is ever loaded.
        assert!(show("a ![b](https://b.dev/b.png)", &|_| page("B")).is_none());
        let linked = show("[![a](https://b.dev/a.png)](https://b.dev)", &|_| page("B")).unwrap();
        assert_eq!(linked.inline.text.as_ref(), format!("{GAP}a"));
    }
}
