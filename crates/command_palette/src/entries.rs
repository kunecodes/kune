use std::cmp::Reverse;

use client::{Client, Hosts, ProjectRef, ThreadRef};
use gpui::{Action, AnyElement, App, IntoElement, SharedString, Window};
use keymap::Command;
use project_icon::ProjectIcon;
use protocol::{ThreadStatus, Timestamp};
use settings::Settings;
use thread_view::ThreadStatusIcon;
use ui::{Color, FileIcon, Icon, IconName, IconSize, relative_time};
use workspace::{Location, OpenFile, Workspace};

use crate::matching::{Field, score};

const RECENT: usize = 6;
const FOUND_CHATS: usize = 8;
const FOUND_PROJECTS: usize = 4;

pub(crate) const COMMANDS_ONLY: char = '>';

pub(crate) enum Target {
    Command(Box<dyn Action>),
    Thread(ThreadRef),
    File(OpenFile),
    NewThread(ProjectRef),
    // A new thread with this written in it.
    Ask(ProjectRef, SharedString),
}

pub(crate) enum Mark {
    Icon(IconName),
    Thread(ThreadStatusIcon),
    File(FileIcon),
    Project(ProjectRef),
}

impl Mark {
    pub fn render(self) -> AnyElement {
        match self {
            Mark::Icon(name) => Icon::new(name)
                .icon_size(IconSize::Small)
                .color(Color::Muted)
                .into_any_element(),
            Mark::Thread(icon) => icon.into_any_element(),
            Mark::File(icon) => icon.into_any_element(),
            Mark::Project(project) => ProjectIcon::new(project).into_any_element(),
        }
    }
}

pub(crate) struct Entry {
    pub target: Target,
    pub mark: Mark,
    pub label: SharedString,
    pub description: Option<SharedString>,
    pub note: Option<SharedString>,
    pub keys: Option<SharedString>,
}

pub(crate) struct Section {
    pub title: SharedString,
    pub entries: Vec<Entry>,
    // Shown instead of entries.
    pub empty: Option<&'static str>,
}

impl Section {
    fn new(title: &'static str, entries: Vec<Entry>) -> Self {
        Self {
            title: title.into(),
            entries,
            empty: None,
        }
    }
}

// Every thread, the latest first.
pub(crate) fn by_recency(cx: &App) -> Vec<ThreadRef> {
    let mut threads = Vec::new();
    for client in Hosts::global(cx).read(cx).clients() {
        let store = client.host_store();
        let all = store.read(cx).all_threads().iter();
        threads.extend(all.map(|thread| (thread.updated_at, client.thread_ref(thread.id))));
    }
    threads.sort_by_key(|(updated_at, _)| Reverse(*updated_at));
    threads.into_iter().map(|(_, thread)| thread).collect()
}

// The last one opened first.
pub(crate) fn recent_files(cx: &App) -> Vec<OpenFile> {
    (cx.device_settings().workbench.recent_files.iter())
        .filter_map(|saved| OpenFile::restore(saved, cx))
        .collect()
}

// `threads` and `files` as `by_recency` and `recent_files` had them when the palette opened.
pub(crate) fn sections(
    query: &str,
    threads: &[ThreadRef],
    files: &[OpenFile],
    project: Option<ProjectRef>,
    window: &Window,
    cx: &App,
) -> Vec<Section> {
    let written = query.trim();
    if let Some(query) = written.strip_prefix(COMMANDS_ONLY) {
        let (_, commands) = commands(&query.to_lowercase(), window, cx);
        return filled([Section::new("Commands", commands)]);
    }
    let query = written.to_lowercase();
    if query.is_empty() {
        let files = files.iter().filter_map(|file| file_entry(file, cx));
        let mut files = Section::new("Recent files", files.take(RECENT).collect());
        if files.entries.is_empty() {
            files.empty = Some("Files you open will show up here");
        }
        let (_, commands) = commands(&query, window, cx);
        return filled([
            Section::new("Recent chats", recent(threads, cx)),
            files,
            Section::new("Commands", commands),
        ]);
    }

    // The section with the best match goes first; commands on a tie, so typing one's name and
    // enter keeps running it whatever the chats are called.
    let (commands_score, commands) = commands(&query, window, cx);
    let (chats_score, chats) = chats(&query, threads, cx);
    let (projects_score, projects) = projects(&query, cx);
    let mut found = [
        (commands_score, Section::new("Commands", commands)),
        (chats_score, Section::new("Chats", chats)),
        (projects_score, Section::new("Projects", projects)),
    ];
    found.sort_by_key(|(score, _)| *score);
    let ask = project.map(|project| Entry {
        target: Target::Ask(project, written.to_owned().into()),
        mark: Mark::Icon(IconName::PenNewSquare),
        label: format!("Ask “{written}”").into(),
        description: None,
        note: project_name(project, cx).map(|name| format!("New chat in {name}").into()),
        keys: None,
    });
    let ask = Section::new("Or just ask an agent", ask.into_iter().collect());
    filled((found.into_iter()).map(|(_, section)| section).chain([ask]))
}

fn filled(sections: impl IntoIterator<Item = Section>) -> Vec<Section> {
    (sections.into_iter())
        .filter(|section| !section.entries.is_empty() || section.empty.is_some())
        .collect()
}

// Best first, with the best one's score.
fn ranked<T>(mut found: Vec<(u32, T)>, limit: usize) -> (u32, Vec<T>) {
    found.sort_by_key(|(score, _)| *score);
    found.truncate(limit);
    let best = found.first().map_or(u32::MAX, |(score, _)| *score);
    (best, found.into_iter().map(|(_, entry)| entry).collect())
}

fn field(text: &str, cost: u32, fuzzy: bool) -> Field<'_> {
    Field { text, cost, fuzzy }
}

fn commands(query: &str, window: &Window, cx: &App) -> (u32, Vec<Entry>) {
    let entries = (keymap::commands(cx).iter())
        .filter(|command| command.shows_in_palette())
        .filter(|command| window.is_action_available(command.action(), cx))
        .filter_map(|command| {
            let fields = [
                field(command.label(), 0, true),
                field(command.keywords_text().map_or("", |t| t), 2, true),
                field(command.description_text().map_or("", |t| t), 5, false),
                field(command.group_label().map_or("", |t| t), 5, false),
            ];
            Some((score(query, &fields)?, command_entry(command, cx)))
        })
        .collect();
    ranked(entries, usize::MAX)
}

fn command_entry(command: &Command, cx: &App) -> Entry {
    let icon = match command.group_label().map_or("", |group| group) {
        "General" => IconName::Settings,
        "Projects" => IconName::Folder,
        "Threads" => IconName::ChatRound,
        "Tabs" => IconName::Tab,
        "Workbench" => IconName::SidebarLeft,
        _ => IconName::Bolt,
    };
    Entry {
        target: Target::Command(command.action().boxed_clone()),
        mark: Mark::Icon(icon),
        label: command.label().clone(),
        description: command.description_text().cloned(),
        note: None,
        keys: command.keys(cx),
    }
}

// Without the one on screen, so the first is the one to go back to.
fn recent(threads: &[ThreadRef], cx: &App) -> Vec<Entry> {
    let now = Timestamp::now();
    let shown = match Workspace::global(cx).read(cx).active_location(cx) {
        Some(Location::Thread(thread) | Location::Subagent(thread, _)) => Some(thread),
        _ => None,
    };
    let listed = |id: &ThreadRef| {
        Client::for_host(id.host, cx).is_some_and(|client| {
            let store = client.host_store();
            let thread = store.read(cx).thread(id.thread);
            thread.is_some_and(|thread| !thread.archived && !thread.is_hidden(now))
        })
    };
    (threads.iter())
        .filter(|id| Some(**id) != shown && listed(id))
        .filter_map(|id| thread_entry(*id, cx))
        .take(RECENT)
        .collect()
}

fn chats(query: &str, threads: &[ThreadRef], cx: &App) -> (u32, Vec<Entry>) {
    let found = (threads.iter())
        .filter_map(|id| Some((thread_score(query, *id, cx)?, *id)))
        .collect();
    let (best, found) = ranked(found, FOUND_CHATS);
    let entries = found.into_iter().filter_map(|id| thread_entry(id, cx));
    (best, entries.collect())
}

fn thread_score(query: &str, id: ThreadRef, cx: &App) -> Option<u32> {
    let store = Client::for_host(id.host, cx)?.host_store();
    let store = store.read(cx);
    let thread = store.thread(id.thread)?;
    let project = store.project(thread.project_id);
    let fields = [
        field(&thread.title, 0, true),
        field(project.map_or("", |project| &project.name), 4, false),
        field(
            (thread.worktree.as_ref()).map_or("", |tree| &tree.branch),
            4,
            false,
        ),
    ];
    // Put away, so below the others that match as well.
    let archived = if thread.archived { 2 } else { 0 };
    Some(score(query, &fields)? + archived)
}

fn thread_entry(id: ThreadRef, cx: &App) -> Option<Entry> {
    let client = Client::for_host(id.host, cx)?;
    let store = client.host_store();
    let store = store.read(cx);
    let thread = store.thread(id.thread)?;
    let status = store.status(thread);
    let when = match status {
        _ if thread.archived => "Done".to_owned(),
        ThreadStatus::AwaitingApproval => "Waiting for you".to_owned(),
        ThreadStatus::Running => "Working".to_owned(),
        _ => relative_time(thread.updated_at.0, Timestamp::now().0),
    };
    let project = (store.project(thread.project_id)).map(|project| project.name.clone());
    let host = (!client.is_local()).then(|| client.host().name.clone());
    let note: Vec<String> = (project.into_iter()).chain(host).chain([when]).collect();
    Some(Entry {
        target: Target::Thread(id),
        mark: Mark::Thread(ThreadStatusIcon::new(status).harness(thread.harness.clone())),
        label: thread.title.clone().into(),
        description: None,
        note: Some(note.join(" · ").into()),
        keys: None,
    })
}

// `None` once its project or worktree is gone.
fn file_entry(file: &OpenFile, cx: &App) -> Option<Entry> {
    let store = file.client.host_store();
    let store = store.read(cx);
    store.folder(file.root)?;
    let project = store.project(file.root.project_id);
    let branch = (file.root.thread_id)
        .and_then(|id| Some(store.thread(id)?.worktree.as_ref()?.branch.clone()));
    let host = (!file.client.is_local()).then(|| file.client.host().name.clone());
    let note: Vec<String> = (project.map(|project| project.name.clone()).into_iter())
        .chain(branch)
        .chain(host)
        .collect();
    let (folder, name) = match file.path.rsplit_once('/') {
        Some((folder, name)) => (Some(folder), name),
        None => (None, file.path.as_str()),
    };
    Some(Entry {
        target: Target::File(file.clone()),
        mark: Mark::File(FileIcon::new(name)),
        label: name.to_owned().into(),
        description: folder.map(|folder| folder.to_owned().into()),
        note: Some(note.join(" · ").into()),
        keys: None,
    })
}

fn projects(query: &str, cx: &App) -> (u32, Vec<Entry>) {
    let mut entries = Vec::new();
    for client in Hosts::global(cx).read(cx).clients() {
        let store = client.host_store();
        for project in store.read(cx).projects() {
            let fields = [
                field(&project.name, 0, true),
                field("new chat thread project", 2, false),
            ];
            let Some(score) = score(query, &fields) else {
                continue;
            };
            let id = client.project_ref(project.id);
            let entry = Entry {
                target: Target::NewThread(id),
                mark: Mark::Project(id),
                label: format!("New chat in {}", project.name).into(),
                description: None,
                note: (!client.is_local()).then(|| client.host().name.clone().into()),
                keys: None,
            };
            entries.push((score, entry));
        }
    }
    ranked(entries, FOUND_PROJECTS)
}

fn project_name(project: ProjectRef, cx: &App) -> Option<String> {
    let store = Client::for_host(project.host, cx)?.host_store();
    Some(store.read(cx).project(project.project)?.name.clone())
}
