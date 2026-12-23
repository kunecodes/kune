use std::collections::HashMap;

use client::ClientError;
use gpui::{Context, SharedString, Task};
use protocol::{ErrorCode, FileRoot, ItemKind, ItemStatus, ToolKind};

use crate::{
    ThreadView,
    blocks::Block,
    file_links::{CodePath, FilePlace},
};

// The files that inline code in the agent's messages names. Only the host knows which are there,
// so code is a link once it has said so.
#[derive(Default)]
pub(crate) struct CodeFiles {
    // The folder all of this is about.
    root: Option<FileRoot>,
    known: HashMap<SharedString, Known>,
    wanted: Vec<(SharedString, CodePath)>,
    asking: Option<Task<()>>,
    // Goes up when files may have come or gone; what's known from before is asked again.
    round: u64,
    unsupported: bool,
}

struct Known {
    place: Option<FilePlace>,
    round: u64,
}

impl CodeFiles {
    // The file's path, for showing.
    pub fn find(&self, code: &str) -> Option<SharedString> {
        let place = self.known.get(code)?.place.as_ref()?;
        Some(match place.line {
            Some(line) => format!("{}:{line}", place.path).into(),
            None => place.path.clone().into(),
        })
    }

    fn want(&mut self, code: SharedString, root: &str) {
        let fresh = |known: &Known| known.round >= self.round;
        if self.known.get(&code).is_some_and(fresh) {
            return;
        }
        // Shows as before until the answer is there.
        let known = self.known.entry(code.clone());
        match CodePath::of(&code, root) {
            Some(path) => {
                known
                    .or_insert(Known {
                        place: None,
                        round: 0,
                    })
                    .round = self.round;
                self.wanted.push((code, path));
            }
            None => {
                let round = u64::MAX;
                known.insert_entry(Known { place: None, round });
            }
        }
    }
}

impl ThreadView {
    // After `load_thumbnails`, which parses the message.
    pub(crate) fn load_code_files(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.code_files.unsupported {
            return;
        }
        let Some(Block::Item(item_ix)) = self.blocks.get(ix) else {
            return;
        };
        let codes = match self.items(cx).get(*item_ix) {
            Some(item) if matches!(item.kind, ItemKind::AssistantMessage { .. }) => {
                match self.markdown.get(&item.id) {
                    Some(markdown) => markdown.inline_codes(),
                    None => return,
                }
            }
            _ => return,
        };
        let Some((root, folder)) = self.files(cx) else {
            return;
        };
        if self.code_files.root != Some(root) {
            self.code_files = CodeFiles {
                root: Some(root),
                ..CodeFiles::default()
            };
        }
        for code in codes {
            self.code_files.want(code, folder.as_str());
        }
        if self.code_files.asking.is_none() && !self.code_files.wanted.is_empty() {
            self.ask_for_code_files(root, cx);
        }
    }

    // The rows drawn meanwhile add theirs, so there's one request at a time.
    fn ask_for_code_files(&mut self, root: FileRoot, cx: &mut Context<Self>) {
        self.code_files.asking = Some(cx.spawn(async move |this, cx| {
            loop {
                let asked = this.update(cx, |this, cx| {
                    let wanted = std::mem::take(&mut this.code_files.wanted);
                    if wanted.is_empty() {
                        return None;
                    }
                    let paths = wanted.iter().map(|(_, code)| code.path.clone()).collect();
                    Some((wanted, this.client().find_files(root, paths, cx)))
                });
                let Ok(Some((wanted, found))) = asked else {
                    break;
                };
                let found = found.await;
                let update = this.update(cx, |this, cx| this.code_files_found(wanted, found, cx));
                if update.is_err() {
                    break;
                }
            }
            this.update(cx, |this, _| this.code_files.asking = None)
                .ok();
        }));
    }

    fn code_files_found(
        &mut self,
        wanted: Vec<(SharedString, CodePath)>,
        found: Result<Vec<Option<String>>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                // An older host. Any other failure is asked again in the next round.
                self.code_files.unsupported = matches!(
                    error,
                    ClientError::Command(error) if error.code == ErrorCode::Unsupported
                );
                return;
            }
        };
        let mut changed = false;
        for ((code, asked), path) in wanted.into_iter().zip(found) {
            let place = path
                .filter(|path| !asked.exact || path.eq_ignore_ascii_case(&asked.path))
                .map(|path| FilePlace {
                    path,
                    line: asked.line,
                });
            if let Some(known) = self.code_files.known.get_mut(&code)
                && known.place != place
            {
                known.place = place;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    // The agent may have made or removed files with this item.
    pub(crate) fn recheck_code_files(&mut self, index: usize, cx: &Context<Self>) {
        let Some(item) = self.items(cx).get(index) else {
            return;
        };
        let changes_files = match &item.kind {
            ItemKind::ToolCall(call) => !matches!(
                call.tool,
                ToolKind::Read | ToolKind::Search | ToolKind::Fetch | ToolKind::Question
            ),
            _ => false,
        };
        if changes_files && item.status != ItemStatus::InProgress {
            self.code_files.round += 1;
        }
    }

    pub(crate) fn recheck_all_code_files(&mut self) {
        self.code_files.round += 1;
    }

    pub(crate) fn open_code_file(&mut self, code: &str, cx: &mut Context<Self>) {
        let known = self.code_files.known.get(code);
        if let Some(place) = known.and_then(|known| known.place.clone()) {
            self.open_file(place, cx);
        }
    }
}
