const MAX_TITLE: usize = 80;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Head {
    pub title: Option<String>,
    // Best first.
    pub icons: Vec<String>,
}

pub(crate) fn parse(html: &str) -> Head {
    // As long as `html`, so positions in one are positions in the other.
    let lower = html.to_ascii_lowercase();
    let find = |text: &str, from: usize| lower[from..].find(text).map(|at| from + at);
    let mut title = None;
    let mut icons: Vec<((u8, u32), String)> = Vec::new();
    let mut at = 0;
    while let Some(open) = find("<", at) {
        at = open + 1;
        if lower[at..].starts_with("!--") {
            let Some(end) = find("-->", at + 3) else {
                break;
            };
            at = end + 3;
            continue;
        }
        let name_end = lower[at..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(lower.len(), |len| at + len);
        let name = &lower[at..name_end];
        at = name_end;
        match name {
            "body" => break,
            "title" | "script" | "style" | "svg" => {
                let Some(start) = find(">", at).map(|at| at + 1) else {
                    break;
                };
                let Some(end) = find(&format!("</{name}"), start) else {
                    break;
                };
                if name == "title" && title.is_none() {
                    title = clean_title(&decode_entities(&html[start..end]));
                }
                at = end;
            }
            "link" => {
                let (attributes, end) = attributes(html, at);
                at = end;
                icons.extend(icon(&attributes));
            }
            _ => {}
        }
    }
    icons.sort_by_key(|(rank, _)| *rank);
    Head {
        title,
        icons: icons.into_iter().map(|(_, href)| href).collect(),
    }
}

type Attributes = Vec<(String, String)>;

fn icon(attributes: &Attributes) -> Option<((u8, u32), String)> {
    let get = |name: &str| {
        (attributes.iter())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let rel = get("rel")?.to_ascii_lowercase();
    let touch = (rel.split_whitespace()).any(|rel| rel.starts_with("apple-touch-icon"));
    if !touch && !rel.split_whitespace().any(|rel| rel == "icon") {
        return None;
    }
    let href = get("href")?.trim();
    let path = href.split(['?', '#']).next()?.to_ascii_lowercase();
    let svg = path.ends_with(".svg") || get("type").is_some_and(|kind| kind.contains("svg"));
    if href.is_empty() || path.starts_with("data:") || svg {
        return None;
    }
    let size = get("sizes")
        .and_then(|sizes| {
            let sizes = sizes.to_ascii_lowercase();
            sizes.split('x').next()?.trim().parse().ok()
        })
        .or(touch.then_some(180));
    // The smallest that's sharp at 2x, then those that don't say, then the largest.
    let rank = match size {
        Some(size) if size >= 32 => (0, size),
        None => (1, 0),
        Some(size) => (2, 32 - size),
    };
    Some((rank, href.to_owned()))
}

// Of the tag whose name ends at `at`, and where the tag ends.
fn attributes(html: &str, mut at: usize) -> (Attributes, usize) {
    let skip = |from: usize, until: &dyn Fn(char) -> bool| {
        html[from..]
            .find(until)
            .map_or(html.len(), |len| from + len)
    };
    let mut found = Vec::new();
    loop {
        at = skip(at, &|c| !c.is_whitespace() && c != '/');
        let Some(first) = html[at..].chars().next() else {
            return (found, at);
        };
        if first == '>' {
            return (found, at + 1);
        }
        let name_end = skip(at + first.len_utf8(), &|c| {
            c.is_whitespace() || matches!(c, '=' | '>' | '/')
        });
        let name = html[at..name_end].to_ascii_lowercase();
        at = skip(name_end, &|c| !c.is_whitespace());
        let mut value = "";
        if html[at..].starts_with('=') {
            at = skip(at + 1, &|c| !c.is_whitespace());
            match html[at..].chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let end = skip(at + 1, &|c| c == quote);
                    value = &html[at + 1..end];
                    at = (end + 1).min(html.len());
                }
                _ => {
                    let end = skip(at, &|c| c.is_whitespace() || c == '>');
                    value = &html[at..end];
                    at = end;
                }
            }
        }
        found.push((name, decode_entities(value)));
    }
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let end = rest.find(';').filter(|end| *end <= 10);
        match end.and_then(|end| Some((end, entity(&rest[..end])?))) {
            Some((end, c)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "middot" => '·',
        "bull" => '•',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        _ => return None,
    })
}

// One line, without characters that could make it read as something it isn't.
fn clean_title(title: &str) -> Option<String> {
    // Not UTF-8.
    if title.contains(char::REPLACEMENT_CHARACTER) {
        return None;
    }
    let visible: String = (title.chars())
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    let title = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    if !title.contains(char::is_alphanumeric) {
        return None;
    }
    Some(match title.char_indices().nth(MAX_TITLE) {
        Some((end, _)) => format!("{}…", title[..end].trim_end()),
        None => title,
    })
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(html: &str) -> Option<String> {
        parse(html).title
    }

    #[test]
    fn titles_are_one_clean_line() {
        let html = "<head><TITLE lang=en>\n  Tom &amp; Jerry&#39;s\n &#x2013; Home </TITLE>";
        assert_eq!(title(html).unwrap(), "Tom & Jerry's – Home");
        assert_eq!(title("<title>a\u{202e}b\u{200b}</title>").unwrap(), "ab");
        assert_eq!(title("<title> - </title>"), None);
        assert_eq!(title("<title>caf\u{fffd}</title>"), None);
        assert_eq!(
            title("<title>AT&T &bogus; &</title>").unwrap(),
            "AT&T &bogus; &"
        );
        let long = title(&format!("<title>{}</title>", "é".repeat(200))).unwrap();
        assert_eq!(long.chars().count(), MAX_TITLE + 1);
    }

    #[test]
    fn only_the_pages_own_title_counts() {
        let html = "<!-- <title>comment</title> --><script>'<title>script</title>'</script>\
            <svg><title>icon</title></svg><title>Page</title><title>Second</title>";
        assert_eq!(title(html).unwrap(), "Page");
        assert_eq!(title("<head></head><body><title>body</title>"), None);
    }

    #[test]
    fn icons_come_best_first() {
        let html = r#"<link rel="shortcut icon" href="/plain.ico">
            <link rel=icon sizes=16x16 href=/16.png><link href='/180.png' rel='apple-touch-icon'>
            <link rel="icon" type="image/png" sizes="32x32" href="/32.png?a=1&amp;b=2"/>
            <link rel="icon" href="/logo.svg"><link rel="icon" href="data:image/png;base64,AA">
            <link rel="mask-icon" href="/mask.png"><link rel="stylesheet" href="/a.css">"#;
        assert_eq!(
            parse(html).icons,
            ["/32.png?a=1&b=2", "/180.png", "/plain.ico", "/16.png"]
        );
    }

    #[test]
    fn cut_off_pages_are_fine() {
        let html =
            "<!-- é --><title>é</title><link rel=\"icon\" href=\"/é.png\"><script>x</script>";
        for (end, _) in html.char_indices() {
            parse(&html[..end]);
        }
    }
}
