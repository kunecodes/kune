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
