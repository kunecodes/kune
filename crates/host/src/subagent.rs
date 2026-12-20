use protocol::{Item, ItemKind};

// A thread's snapshot holds every subagent's items and has to fit one frame, so their calls'
// outputs keep only their ends.
const MAX_OUTPUT: usize = 16 * 1024;

pub(crate) fn cut_output(item: &mut Item) {
    let ItemKind::ToolCall(call) = &mut item.kind else {
        return;
    };
    let Some(output) = call.output.as_mut().filter(|o| o.len() > MAX_OUTPUT) else {
        return;
    };
    let head = output.floor_char_boundary(MAX_OUTPUT / 2);
    let tail = output.ceil_char_boundary(output.len() - MAX_OUTPUT / 2);
    *output = format!("{}\n…\n{}", &output[..head], &output[tail..]);
}

#[cfg(test)]
mod tests {
    use protocol::{ItemStatus, SessionId, ToolCall, ToolKind};

    use super::*;

    fn cut(output: String) -> String {
        let call = ToolCall {
            name: "Bash".into(),
            title: "ls".into(),
            tool: ToolKind::Shell,
            input: serde_json::Value::Null,
            output: Some(output),
        };
        let kind = ItemKind::ToolCall(call);
        let mut item = Item::new(SessionId::generate(), None, ItemStatus::Completed, kind);
        cut_output(&mut item);
        match item.kind {
            ItemKind::ToolCall(call) => call.output.unwrap(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_long_output_keeps_its_ends() {
        let short = "é".repeat(MAX_OUTPUT / 2);
        assert_eq!(cut(short.clone()), short);

        let long = format!("start{}end", "é".repeat(MAX_OUTPUT));
        let cut = cut(long);
        assert!(cut.len() <= MAX_OUTPUT + "\n…\n".len());
        assert!(cut.starts_with("starté") && cut.ends_with("éend"));
        assert!(cut.contains("é\n…\né"));
    }
}
