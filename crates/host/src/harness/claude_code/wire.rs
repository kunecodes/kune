use std::collections::HashMap;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use protocol::{Attachment, AttachmentKind, ContentBlock, ItemId, Question, QuestionOption};
use serde::Deserialize;
use serde_json::{Value, json};

use super::goal;
use crate::secrets;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Line {
    System(Box<System>),
    StreamEvent {
        event: StreamEvent,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
    },
    Assistant {
        message: AssistantMessage,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
        // Set when the message is an API error Claude Code turned into a reply.
        #[serde(default)]
        error: Option<Value>,
        // Set when Claude Code itself answers a command, without the model.
        #[serde(default)]
        local_command_source: Option<Value>,
    },
    User {
        message: UserMessage,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
        // A message Kune wrote, echoed when Claude takes it in (`--replay-user-messages`).
        #[serde(default, rename = "isReplay")]
        is_replay: bool,
        // Claude is told to go on, as the goal isn't met yet.
        #[serde(default)]
        goal_not_met: bool,
    },
    Result(ResultLine),
    ControlRequest {
        request_id: String,
        request: ControlRequest,
    },
    ControlCancelRequest {
        request_id: String,
    },
    // With `--prompt-suggestions`, some time after a turn's `result`.
    PromptSuggestion {
        suggestion: String,
    },
    // Never printed: from the session's log, see `goal`.
    Attachment {
        attachment: LogAttachment,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum LogAttachment {
    GoalStatus(goal::Status),
    #[serde(other)]
    Other,
}

impl LogAttachment {
    pub fn goal(self) -> Option<goal::Status> {
        match self {
            Self::GoalStatus(status) => Some(status),
            Self::Other => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct System {
    pub subtype: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    // `status` lines: "compacting" while it compacts, then null. `task_notification` lines:
    // how the task ended.
    #[serde(default)]
    pub status: Option<String>,
    // `compact_boundary` lines.
    #[serde(default)]
    pub compact_metadata: Option<CompactMetadata>,
    // `api_retry` lines.
    #[serde(default)]
    pub attempt: Option<u64>,
    #[serde(default)]
    pub error_status: Option<u64>,
    #[serde(default)]
    pub error: Option<Value>,
    // `task_*` lines: the call that started the task, a subagent or a background command.
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub is_backgrounded: bool,
    #[serde(default)]
    pub task_type: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    // How it ended, in words; a failed command's has its exit code.
    #[serde(default)]
    pub summary: Option<String>,
    // A command's; a subagent's is in its `usage`.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub usage: Value,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CompactMetadata {
    #[serde(default)]
    pub trigger: Option<String>,
    #[serde(default)]
    pub pre_tokens: Option<u64>,
    // Counts the messages only, not the system prompt and tools the next call also sends.
    #[serde(default)]
    pub post_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum StreamEvent {
    MessageStart {
        message: MessageStart,
    },
    ContentBlockStart {
        index: usize,
        content_block: Block,
    },
    ContentBlockDelta {
        index: usize,
        delta: BlockDelta,
    },
    MessageDelta {
        #[serde(default)]
        usage: TokenUsage,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub(super) struct MessageStart {
    pub id: String,
    #[serde(default)]
    pub usage: TokenUsage,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum BlockDelta {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        #[serde(default)]
        thinking: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Block {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Other,
}

// One `assistant` line carries one content block of the API message `id`; a message with
// several blocks arrives as several lines, in block order.
#[derive(Debug, Deserialize)]
pub(super) struct AssistantMessage {
    pub id: String,
    #[serde(default)]
    pub content: Vec<Block>,
}

#[derive(Debug, Deserialize)]
pub(super) struct UserMessage {
    // Kept as sent, so a replayed message can be matched to what Kune wrote.
    pub content: Value,
}

impl UserMessage {
    pub fn blocks(self) -> Vec<UserBlock> {
        serde_json::from_value(self.content).unwrap_or_default()
    }

    pub fn text(&self) -> Option<&str> {
        (self.content.as_str()).or_else(|| self.content[0]["text"].as_str())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum UserBlock {
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: ToolResultContent,
        #[serde(default)]
        is_error: bool,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum ToolResultContent {
    Text(String),
    Parts(Vec<ToolResultPart>),
}

impl Default for ToolResultContent {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

impl ToolResultContent {
    pub fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Parts(parts) => parts
                .into_iter()
                .filter_map(|part| match part {
                    ToolResultPart::Text { text } => Some(text),
                    ToolResultPart::Other => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ToolResultPart {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResultLine {
    #[serde(default)]
    pub subtype: String,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub usage: TokenUsage,
    // Cumulative over the whole Claude session, across `--resume` too.
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub model_usage_since_last_result: Option<HashMap<String, ModelUsage>>,
    #[serde(default)]
    pub startup_failure_reason: Option<String>,
    #[serde(default)]
    pub errors: Vec<Value>,
}

impl ResultLine {
    // `--resume` named a conversation Claude doesn't have (any more).
    pub fn conversation_missing(&self) -> bool {
        self.startup_failure_reason.as_deref() == Some("resume_target_not_found")
            || (self.errors.iter().filter_map(Value::as_str))
                .any(|error| error.starts_with("No conversation found with session ID"))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_creation: Option<CacheCreation>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct CacheCreation {
    ephemeral_1h_input_tokens: u64,
    ephemeral_5m_input_tokens: u64,
}

impl TokenUsage {
    // How long what this call cached lasts, in ms: an hour on subscriptions, 5 minutes on API
    // keys. `None` if it cached nothing new.
    pub fn cache_ttl(&self) -> Option<i64> {
        let created = self.cache_creation.as_ref()?;
        match (
            created.ephemeral_1h_input_tokens,
            created.ephemeral_5m_input_tokens,
        ) {
            (0, 0) => None,
            (0, _) => Some(5 * 60_000),
            _ => Some(60 * 60_000),
        }
    }

    // Everything the model was sent: the context before its answer.
    pub fn prompt(&self) -> u64 {
        self.input_tokens + self.cache_read_input_tokens + self.cache_creation_input_tokens
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct ModelUsage {
    #[serde(rename = "costUSD", default)]
    pub cost_usd: f64,
    #[serde(rename = "contextWindow", default)]
    pub context_window: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub(super) enum ControlRequest {
    CanUseTool {
        tool_name: String,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        input: Box<Value>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        permission_suggestions: Vec<Value>,
        #[serde(default)]
        decision_reason: Option<String>,
        #[serde(default)]
        tool_use_id: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct AskInput {
    #[serde(default)]
    questions: Vec<AskedQuestion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskedQuestion {
    question: String,
    #[serde(default)]
    header: Option<String>,
    #[serde(default)]
    options: Vec<AskedOption>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Debug, Deserialize)]
struct AskedOption {
    label: String,
    #[serde(default)]
    description: Option<String>,
}

// The questions of an `AskUserQuestion` call; empty if its input isn't readable.
pub(super) fn questions(input: &Value) -> Vec<Question> {
    let Ok(ask) = AskInput::deserialize(input) else {
        return Vec::new();
    };
    (ask.questions.into_iter())
        .map(|asked| Question {
            question: asked.question,
            header: asked.header.filter(|header| !header.trim().is_empty()),
            options: (asked.options.into_iter())
                .map(|option| QuestionOption {
                    label: option.label,
                    description: option.description.filter(|d| !d.trim().is_empty()),
                })
                .collect(),
            multi_select: asked.multi_select,
        })
        .collect()
}

// Attached images go first, as image blocks Claude sees; every attachment is also listed by
// path after the text, so Claude can open or reuse it.
// Claude keeps `id` as the message's own, so `rewind` can name it. `history` is a block of its
// own before the rest: a `/name` that starts the next one still runs.
pub(super) fn user_message(
    id: ItemId,
    content: &[ContentBlock],
    history: Option<String>,
) -> String {
    let mut blocks = user_content(content);
    if let (Some(history), Some(blocks)) = (history, blocks.as_array_mut()) {
        blocks.insert(0, json!({ "type": "text", "text": history }));
    }
    json!({
        "type": "user",
        "uuid": id,
        "message": { "role": "user", "content": blocks },
    })
    .to_string()
}

pub(super) fn user_line(content: Value) -> String {
    json!({ "type": "user", "message": { "role": "user", "content": content } }).to_string()
}

pub(super) fn user_content(content: &[ContentBlock]) -> Value {
    let mut images = Vec::new();
    let mut listed = Vec::new();
    let mut blocks: Vec<Value> = Vec::new();
    // One text block, as typed: Claude Code only runs a leading `/name` that starts the text.
    // Back-to-back texts are separate paragraphs, as the timeline shows them.
    let mut text = String::new();
    let mut separate = false;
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
                images.push(image_block(media_type, data));
            }
            // The only way it takes lines: with `:40-52` it doesn't find the file.
            ContentBlock::FileRef {
                path,
                lines: Some(lines),
            } => text.push_str(&format!("@{path}#L{lines}")),
            ContentBlock::FileRef { path, lines: None } => text.push_str(&format!("@{path}")),
            ContentBlock::Skill { name } => text.push_str(&format!("/{name}")),
            ContentBlock::Secret { name, .. } => text.push_str(&format!("@{name}")),
            ContentBlock::Attachment(attachment) => {
                let inlined = inline_image(attachment);
                listed.push(match inlined {
                    Some(_) => format!("- {} (image, shown above)", attachment.path),
                    None => format!("- {}", attachment.path),
                });
                images.extend(inlined);
            }
            ContentBlock::Unknown => {}
        }
        separate = false;
    }
    if !text.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    if !listed.is_empty() {
        let text = format!("Attached files:\n{}", listed.join("\n"));
        blocks.push(json!({ "type": "text", "text": text }));
    }
    if let Some(note) = secrets::note(content) {
        blocks.push(json!({ "type": "text", "text": note }));
    }
    images.extend(blocks);
    Value::Array(images)
}

// The API refuses images over 5 MB of base64.
const MAX_INLINE_IMAGE: u64 = 5 * 1024 * 1024 / 4 * 3;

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

fn image_block(media_type: &str, data: &str) -> Value {
    json!({
        "type": "image",
        "source": { "type": "base64", "media_type": media_type, "data": data },
    })
}

pub(super) fn interrupt(request_id: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": "interrupt" },
    })
    .to_string()
}

// It answers with success even for a task it doesn't know.
pub(super) fn stop_task(request_id: &str, task_id: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": "stop_task", "task_id": task_id },
    })
    .to_string()
}

// Takes the message and all after it out of the conversation. Undocumented; a Claude without it
// answers with an error and keeps the message.
pub(super) fn rewind(request_id: &str, message: ItemId) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": "rewind_conversation", "target_message_uuid": message },
    })
    .to_string()
}

pub(super) fn set_permission_mode(request_id: &str, mode: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": "set_permission_mode", "mode": mode },
    })
    .to_string()
}

pub(super) fn control_success(request_id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response },
    })
    .to_string()
}

pub(super) fn control_error(request_id: &str, error: &str) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": request_id, "error": error },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use protocol::{HostPath, LineRange};

    use super::*;

    #[test]
    fn attachments_go_as_images_and_a_list_of_paths() {
        let dir = tempfile::tempdir().unwrap();
        let png = b"\x89PNG\r\n\x1a\nimage";
        let image_path = dir.path().join("shot.png");
        std::fs::write(&image_path, png).unwrap();
        let attachment = |kind, name: &str, path: &std::path::Path, media_type: &str| {
            ContentBlock::Attachment(Attachment {
                kind,
                name: name.into(),
                path: HostPath::from(path),
                media_type: media_type.into(),
                size: 5,
            })
        };
        let notes_path = dir.path().join("notes.md");
        let content = [
            ContentBlock::Text {
                text: "what's this?".into(),
            },
            attachment(AttachmentKind::Image, "shot.png", &image_path, "image/png"),
            attachment(
                AttachmentKind::File,
                "notes.md",
                &notes_path,
                "text/markdown",
            ),
        ];
        let line: Value =
            serde_json::from_str(&user_message(ItemId::generate(), &content, None)).unwrap();
        let blocks = line["message"]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["source"]["media_type"], "image/png");
        assert_eq!(blocks[0]["source"]["data"], BASE64_STANDARD.encode(png));
        assert_eq!(blocks[1]["text"], "what's this?");
        assert_eq!(
            blocks[2]["text"],
            format!(
                "Attached files:\n- {} (image, shown above)\n- {}",
                image_path.display(),
                notes_path.display()
            )
        );
    }

    #[test]
    fn skills_and_files_go_inline_in_one_text_block() {
        let content = [
            ContentBlock::Skill {
                name: "review".into(),
            },
            ContentBlock::Text {
                text: " check ".into(),
            },
            ContentBlock::FileRef {
                path: HostPath::from("src/a.rs"),
                lines: None,
            },
            ContentBlock::Text {
                text: " and ".into(),
            },
            ContentBlock::FileRef {
                path: HostPath::from("b.rs"),
                lines: Some(LineRange { start: 40, end: 52 }),
            },
            ContentBlock::Text {
                text: " now".into(),
            },
            ContentBlock::Text {
                text: "thanks".into(),
            },
        ];
        let line: Value =
            serde_json::from_str(&user_message(ItemId::generate(), &content, None)).unwrap();
        let blocks = line["message"]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0]["text"],
            "/review check @src/a.rs and @b.rs#L40-52 now\nthanks"
        );
    }

    #[test]
    fn a_secret_goes_as_its_name_and_where_its_value_is() {
        let content = [
            ContentBlock::Text {
                text: "/deploy with ".into(),
            },
            ContentBlock::Secret {
                name: "TOKEN".into(),
                path: Some("/data/secret-TOKEN".into()),
            },
        ];
        let blocks = user_content(&content);
        assert_eq!(blocks[0]["text"], "/deploy with @TOKEN");
        let note = blocks[1]["text"].as_str().unwrap();
        assert!(note.contains("- @TOKEN: /data/secret-TOKEN\n"), "{note}");
    }

    #[test]
    fn an_unreadable_image_is_only_listed() {
        let content = [ContentBlock::Attachment(Attachment {
            kind: AttachmentKind::Image,
            name: "gone.png".into(),
            path: HostPath::from("/nowhere/gone.png"),
            media_type: "image/png".into(),
            size: 5,
        })];
        let line: Value =
            serde_json::from_str(&user_message(ItemId::generate(), &content, None)).unwrap();
        let blocks = line["message"]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["text"], "Attached files:\n- /nowhere/gone.png");
    }
}
