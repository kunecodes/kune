use protocol::{AttachmentKind, ContentBlock, Effort, file_mention};
use serde_json::{Value, json};

use crate::secrets;

// JSON-RPC's "method not found", for server requests Kune doesn't handle.
pub(super) const METHOD_NOT_FOUND: i64 = -32601;

// The app-server's JSON-RPC leaves out the `"jsonrpc": "2.0"` field.
pub(super) fn request(id: i64, method: &str, params: Value) -> String {
    json!({ "id": id, "method": method, "params": params }).to_string()
}

pub(super) fn notification(method: &str) -> String {
    json!({ "method": method }).to_string()
}

pub(super) fn response(id: &Value, result: Value) -> String {
    json!({ "id": id, "result": result }).to_string()
}

pub(super) fn error_response(id: &Value, code: i64, message: &str) -> String {
    json!({ "id": id, "error": { "code": code, "message": message } }).to_string()
}

pub(super) fn effort(effort: Effort) -> Option<&'static str> {
    Some(match effort {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::XHigh => "xhigh",
        Effort::Max => "max",
        Effort::Unknown => return None,
    })
}

// The message as `turn/start` input: one text item as typed (file refs as `@path`, skills as
// `$name`), then images. Every attachment is also listed by path after the text, so Codex
// can open or reuse it; attached images are sent as local images too.
pub(super) fn text_input(text: &str) -> Value {
    json!({ "type": "text", "text": text, "text_elements": [] })
}

pub(super) fn user_input(content: &[ContentBlock]) -> Vec<Value> {
    let mut text = String::new();
    let mut separate = false;
    let mut images = Vec::new();
    let mut listed = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text: part } => {
                if separate {
                    text.push('\n');
                }
                text.push_str(part);
                separate = true;
                continue;
            }
            ContentBlock::Image { media_type, data } => {
                let url = format!("data:{media_type};base64,{data}");
                images.push(json!({ "type": "image", "url": url }));
            }
            ContentBlock::FileRef { path, lines } => {
                text.push_str(&file_mention(path.as_str(), *lines));
            }
            ContentBlock::Skill { name } => text.push_str(&format!("${name}")),
            ContentBlock::Secret { name, .. } => text.push_str(&format!("@{name}")),
            ContentBlock::Attachment(attachment) => {
                if attachment.kind == AttachmentKind::Image {
                    let path = attachment.path.to_string();
                    images.push(json!({ "type": "localImage", "path": path }));
                    listed.push(format!("- {} (image, shown above)", attachment.path));
                } else {
                    listed.push(format!("- {}", attachment.path));
                }
            }
            ContentBlock::Unknown => {}
        }
        separate = false;
    }
    if !listed.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!("Attached files:\n{}", listed.join("\n")));
    }
    if let Some(note) = secrets::note(content) {
        text.push_str(&format!("\n\n{note}"));
    }
    let mut input = Vec::new();
    if !text.is_empty() {
        input.push(text_input(&text));
    }
    input.extend(images);
    input
}

#[cfg(test)]
mod tests {
    use protocol::{Attachment, HostPath, LineRange};

    use super::*;

    #[test]
    fn a_message_becomes_text_then_images() {
        let attachment = |kind, name: &str| {
            ContentBlock::Attachment(Attachment {
                kind,
                name: name.into(),
                path: HostPath::from(format!("/tmp/attachments/{name}")),
                media_type: "image/png".into(),
                size: 4,
            })
        };
        let content = [
            ContentBlock::Skill {
                name: "review".into(),
            },
            ContentBlock::Text {
                text: " this, see ".into(),
            },
            ContentBlock::FileRef {
                path: HostPath::from("src/main.rs".to_owned()),
                lines: Some(LineRange { start: 40, end: 52 }),
            },
            attachment(AttachmentKind::Image, "shot.png"),
            attachment(AttachmentKind::File, "notes.txt"),
        ];
        assert_eq!(
            user_input(&content),
            [
                json!({
                    "type": "text",
                    "text": "$review this, see @src/main.rs:40-52\n\nAttached files:\n- /tmp/attachments/shot.png (image, shown above)\n- /tmp/attachments/notes.txt",
                    "text_elements": [],
                }),
                json!({ "type": "localImage", "path": "/tmp/attachments/shot.png" }),
            ]
        );
    }

    #[test]
    fn a_secret_goes_as_its_name_and_where_its_value_is() {
        let content = [ContentBlock::Secret {
            name: "TOKEN".into(),
            path: Some("/data/secret-TOKEN".into()),
        }];
        let input = user_input(&content);
        let text = input[0]["text"].as_str().unwrap();
        assert!(text.starts_with("@TOKEN\n\nSecrets"), "{text}");
        assert!(text.contains("- @TOKEN: /data/secret-TOKEN\n"), "{text}");
    }

    #[test]
    fn texts_are_separate_lines() {
        let content = [
            ContentBlock::Text { text: "a".into() },
            ContentBlock::Text { text: "b".into() },
        ];
        assert_eq!(user_input(&content)[0]["text"], "a\nb");
    }
}
