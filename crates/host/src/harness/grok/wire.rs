use base64::prelude::{BASE64_STANDARD, Engine as _};
use protocol::{Attachment, AttachmentKind, ContentBlock, Effort, file_mention};
use serde_json::{Value, json};

use crate::secrets;

// JSON-RPC's "method not found", for server requests Kune doesn't handle.
pub(super) const METHOD_NOT_FOUND: i64 = -32601;
const MAX_INLINE_IMAGE: u64 = 5 * 1024 * 1024 / 4 * 3;

pub(super) fn request(id: i64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

pub(super) fn notification(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string()
}

pub(super) fn response(id: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

pub(super) fn error_response(id: &Value, code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

pub(super) fn initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientInfo": {
            "name": "kune",
            "title": "Kune",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        },
        "_meta": { "clientType": "extension" },
    })
}

// The way to sign in that needs nobody: the CLI's own login, else an API key it was given.
// `None` when it's signed out.
pub(super) fn sign_in_method(initialized: &Value) -> Option<String> {
    let ids: Vec<&str> = (initialized["authMethods"].as_array().into_iter().flatten())
        .filter_map(|method| method["id"].as_str())
        .collect();
    (ids.iter().find(|id| **id == "cached_token"))
        .or_else(|| ids.iter().find(|id| id.contains("api_key")))
        .map(|id| (*id).to_owned())
}

pub(super) fn authenticate_params(method: &str) -> Value {
    json!({ "methodId": method, "_meta": { "headless": true } })
}

// Grok says what's wrong in `data`; the message is only JSON-RPC's name for the code.
pub(super) fn error_text(error: &Value) -> String {
    let data = &error["data"];
    [data, &data["message"], &data["detail"], &error["message"]]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|text| !text.is_empty())
        .unwrap_or("Grok refused the request.")
        .to_owned()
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

pub(super) fn text_block(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

// The message as text: as typed (file refs as `@path`, skills as `/name`), then every attachment
// by path, so Grok can open or reuse it.
pub(super) fn message_text(content: &[ContentBlock]) -> String {
    let mut text = String::new();
    let mut separate = false;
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
            ContentBlock::FileRef { path, lines } => {
                text.push_str(&file_mention(path.as_str(), *lines));
            }
            ContentBlock::Skill { name } => text.push_str(&format!("/{name}")),
            ContentBlock::Secret { name, .. } => text.push_str(&format!("@{name}")),
            ContentBlock::Attachment(attachment) => listed.push(format!("- {}", attachment.path)),
            ContentBlock::Image { .. } | ContentBlock::Unknown => {}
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
    text
}

// What `session/prompt` takes: the message's text, then its images.
pub(super) fn prompt(content: &[ContentBlock]) -> Vec<Value> {
    let text = message_text(content);
    let mut blocks = Vec::new();
    if !text.is_empty() {
        blocks.push(text_block(&text));
    }
    blocks.extend(content.iter().filter_map(|block| match block {
        ContentBlock::Image { media_type, data } => Some(image_block(media_type, data)),
        ContentBlock::Attachment(attachment) => inline_image(attachment),
        _ => None,
    }));
    blocks
}

fn image_block(media_type: &str, data: &str) -> Value {
    json!({ "type": "image", "mimeType": media_type, "data": data })
}

// One that's too big still has its path in the text.
fn inline_image(attachment: &Attachment) -> Option<Value> {
    if attachment.kind != AttachmentKind::Image || attachment.size > MAX_INLINE_IMAGE {
        return None;
    }
    match std::fs::read(attachment.path.as_path()) {
        Ok(bytes) if bytes.len() as u64 <= MAX_INLINE_IMAGE => Some(image_block(
            &attachment.media_type,
            &BASE64_STANDARD.encode(bytes),
        )),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(path = %attachment.path, %error, "couldn't read an attached image");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{HostPath, LineRange};

    use super::*;

    #[test]
    fn a_message_becomes_text_then_images() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("shot.png");
        std::fs::write(&shot, b"png").unwrap();
        let attachment = |kind, path: &str| {
            ContentBlock::Attachment(Attachment {
                kind,
                name: "x".into(),
                path: HostPath::from(path),
                media_type: "image/png".into(),
                size: 3,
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
                path: HostPath::from("src/main.rs"),
                lines: Some(LineRange { start: 40, end: 52 }),
            },
            attachment(AttachmentKind::Image, &shot.to_string_lossy()),
            attachment(AttachmentKind::File, "/tmp/notes.txt"),
        ];
        let text = format!(
            "/review this, see @src/main.rs:40-52\n\nAttached files:\n- {}\n- /tmp/notes.txt",
            shot.display()
        );
        assert_eq!(
            prompt(&content),
            [
                text_block(&text),
                image_block("image/png", &BASE64_STANDARD.encode(b"png")),
            ]
        );
    }

    #[test]
    fn a_secret_goes_as_its_name_and_where_its_value_is() {
        let text = message_text(&[ContentBlock::Secret {
            name: "TOKEN".into(),
            path: Some("/data/secret-TOKEN".into()),
        }]);
        assert!(text.starts_with("@TOKEN\n\nSecrets"), "{text}");
        assert!(text.contains("- @TOKEN: /data/secret-TOKEN\n"), "{text}");
    }

    #[test]
    fn an_error_says_what_went_wrong() {
        let unknown =
            json!({ "code": -32602, "message": "Invalid params", "data": "No such model" });
        assert_eq!(error_text(&unknown), "No such model");
        let gone = json!({ "message": "Path not found.", "data": { "detail": "os error 3" } });
        assert_eq!(error_text(&gone), "os error 3");
        assert_eq!(error_text(&json!({ "message": "Nope" })), "Nope");
    }

    #[test]
    fn signs_in_with_what_the_cli_has() {
        let methods = |ids: &[&str]| {
            let methods: Vec<Value> = ids.iter().map(|id| json!({ "id": id })).collect();
            sign_in_method(&json!({ "authMethods": methods }))
        };
        let both = methods(&["grok.com", "xai.api_key", "cached_token"]);
        assert_eq!(both.as_deref(), Some("cached_token"));
        let key = methods(&["xai.api_key", "grok.com"]);
        assert_eq!(key.as_deref(), Some("xai.api_key"));
        assert_eq!(methods(&["grok.com"]), None);
    }
}
