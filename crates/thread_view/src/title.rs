use protocol::{ContentBlock, Item, ItemKind};

const MAX_CHARS: usize = 60;
/// Cutting at a word boundary may give back at most this much of the limit.
const MIN_CHARS_AT_WORD: usize = 40;

pub(crate) fn title_from_message(message: &str) -> Option<String> {
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    if line.chars().count() <= MAX_CHARS {
        return Some(line.to_owned());
    }
    let cut: String = line.chars().take(MAX_CHARS).collect();
    let at_word = cut
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(ix, _)| &cut[..ix])
        .filter(|head| head.chars().count() >= MIN_CHARS_AT_WORD);
    let head = at_word.unwrap_or(&cut).trim_end();
    Some(format!("{head}…"))
}

// Enough of the message to tell what it's about, without paying for a pasted log.
const MAX_PROMPT_CHARS: usize = 4000;

pub(crate) fn title_prompt(message: &str) -> Option<String> {
    let message = message.trim();
    if message.is_empty() {
        return None;
    }
    let message: String = message.chars().take(MAX_PROMPT_CHARS).collect();
    Some(format!(
        "Write a title for a chat with a coding agent that starts with the message below. \
         Say what the user wants in 2 to 6 words, in sentence case, in the message's language, \
         with no quotes and no period at the end. Reply with the title only.\n\n\
         <message>\n{message}\n</message>"
    ))
}

const MAX_TURN_CHARS: usize = 600;

// Where a thread went matters as much as how it started: the first message, then as many of
// the latest as fit.
pub(crate) fn conversation_title_prompt(items: &[Item]) -> Option<String> {
    let lines: Vec<String> = (items.iter())
        .filter_map(|item| {
            let (who, text) = match &item.kind {
                ItemKind::UserMessage { content } => ("User", user_text(content)),
                ItemKind::AssistantMessage { text } => ("Agent", text.trim().to_owned()),
                _ => return None,
            };
            if text.is_empty() {
                return None;
            }
            let text: String = text.chars().take(MAX_TURN_CHARS).collect();
            Some(format!("{who}: {text}"))
        })
        .collect();
    let (first, rest) = lines.split_first()?;
    let mut budget = MAX_PROMPT_CHARS.saturating_sub(first.chars().count());
    let mut latest = Vec::new();
    for line in rest.iter().rev() {
        let len = line.chars().count();
        if len > budget {
            break;
        }
        budget -= len;
        latest.push(line.as_str());
    }
    let mut conversation = vec![first.as_str()];
    if latest.len() < rest.len() {
        conversation.push("…");
    }
    conversation.extend(latest.into_iter().rev());
    let conversation = conversation.join("\n\n");
    Some(format!(
        "Write a title for the chat with a coding agent below. Say what it's about in 2 to 6 \
         words, in sentence case, in the chat's language, with no quotes and no period at the \
         end. Reply with the title only.\n\n\
         <chat>\n{conversation}\n</chat>"
    ))
}

fn user_text(content: &[ContentBlock]) -> String {
    let parts: Vec<&str> = (content.iter())
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.trim()),
            ContentBlock::Skill { name } | ContentBlock::Secret { name, .. } => Some(name.as_str()),
            ContentBlock::Attachment(attachment) => Some(attachment.name.as_str()),
            _ => None,
        })
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" ")
}

// Models sometimes wrap the title in quotes or markdown, or label it, despite being asked not to.
pub(crate) fn clean_generated(text: &str) -> Option<String> {
    let strip = |line: &str| -> String {
        line.trim_start_matches('#')
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '*' | '“' | '”'))
            .trim()
            .to_owned()
    };
    let line = strip(text.lines().map(str::trim).find(|line| !line.is_empty())?);
    let line = match line.strip_prefix("Title:").or(line.strip_prefix("title:")) {
        Some(rest) => strip(rest),
        None => line,
    };
    title_from_message(line.trim_end_matches('.').trim_end())
}
