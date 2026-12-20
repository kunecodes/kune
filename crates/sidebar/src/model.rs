use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use client::{ProjectRef, ThreadRef};
use protocol::{DeviceId, ThreadStatus, Timestamp};
use settings::SidebarGroupBy;
use thread_view::DraftId;

const PROJECT_THREADS: usize = 5;
const RECENT_THREADS: usize = 20;

pub(crate) type SectionId = i64;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Group {
    Pinned,
    Section(SectionId),
    Drafts,
    Unread,
    Running,
    Recent,
    Projects,
    Hidden,
    // Archived ones.
    Done,
}

// What a row sits in. With the row it names a slot of the list, so a thread going from one
// group to another leaves one slot and enters another.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Place {
    Group(Group),
    Project(ProjectRef),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Row {
    Group(Group),
    // Only while there's more than one host.
    Host(DeviceId),
    Project(ProjectRef),
    Thread(ThreadRef),
    // A new thread's. One for a thread that's there is a mark on its row.
    Draft(DraftId),
    More(Place),
}

// From the least to the most pressing: a collapsed group shows the last of its threads'.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Signal {
    Running,
    Unread,
    Failed,
    Waiting,
}

#[derive(Clone, Debug)]
pub(crate) struct ThreadInfo {
    pub id: ThreadRef,
    pub project: ProjectRef,
    pub status: ThreadStatus,
    pub unread: bool,
    // Was unread when it was opened: it keeps its place until another thread is.
    pub lingers: bool,
    pub pinned_at: Option<Timestamp>,
    pub hidden: bool,
    pub done: bool,
    pub draft: bool,
    pub updated_at: Timestamp,
}

impl ThreadInfo {
    pub fn signal(&self) -> Option<Signal> {
        match self.status {
            // Nothing in it asks for attention anymore.
            _ if self.done => None,
            ThreadStatus::AwaitingApproval => Some(Signal::Waiting),
            ThreadStatus::Running => Some(Signal::Running),
            ThreadStatus::Errored => Some(Signal::Failed),
            ThreadStatus::Idle | ThreadStatus::Unknown => self.unread.then_some(Signal::Unread),
        }
    }

    fn group(&self) -> Group {
        match self.status {
            _ if self.done => Group::Done,
            ThreadStatus::AwaitingApproval => Group::Unread,
            ThreadStatus::Running => Group::Running,
            _ if self.unread || self.lingers => Group::Unread,
            _ => Group::Recent,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HostInfo {
    pub id: DeviceId,
    pub projects: Vec<ProjectRef>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Section {
    pub id: SectionId,
    pub name: String,
    // May name threads that aren't there now: archived, hidden, or on a host that's offline.
    pub threads: Vec<ThreadRef>,
}

// Where a dragged thread would go, counted among the rows that show, without it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    // Out of the user's own groups, back to where it belongs by itself.
    Home,
    Pinned(usize),
    Section(SectionId, usize),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    pub hosts: Vec<HostInfo>,
    pub threads: Vec<ThreadInfo>,
    pub pins: Vec<ThreadRef>,
    pub sections: Vec<Section>,
    pub drafts: Vec<DraftId>,
    pub project_order: Vec<ProjectRef>,
}

pub(crate) struct View<'a> {
    pub group_by: SidebarGroupBy,
    // What the user opened or closed; the rest is as `is_open` says.
    pub open: &'a HashMap<Row, bool>,
    pub offline: &'a HashSet<DeviceId>,
    pub expanded: &'a HashSet<Place>,
    pub active: Option<Row>,
    pub selected: Option<Row>,
}

impl View<'_> {
    pub fn is_open(&self, row: Row) -> bool {
        self.open.get(&row).copied().unwrap_or(match row {
            Row::Group(Group::Hidden | Group::Done) => false,
            Row::Host(host) => !self.offline.contains(&host),
            _ => true,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Item {
    pub place: Place,
    pub row: Row,
    // Threads in a group or project, or ones a "show more" stands for.
    pub count: usize,
    pub signal: Option<Signal>,
    // The header that holds the view menu.
    pub menu: bool,
}

#[derive(Default, Debug)]
pub(crate) struct Rows {
    pub items: Vec<Item>,
    // The first thread a selected "show more" would show.
    pub first_hidden: Option<ThreadRef>,
}

impl Rows {
    fn push(&mut self, place: Place, row: Row) {
        self.items.push(Item {
            place,
            row,
            count: 0,
            signal: None,
            menu: false,
        });
    }

    fn header(&mut self, place: Place, row: Row, threads: &[&ThreadInfo], view: &View) -> bool {
        let open = view.is_open(row);
        self.items.push(Item {
            place,
            row,
            count: threads.len(),
            signal: match open {
                true => None,
                false => threads.iter().filter_map(|thread| thread.signal()).max(),
            },
            menu: false,
        });
        open
    }

    fn group(&mut self, group: Group, threads: &[&ThreadInfo], limit: usize, view: &View) {
        let place = Place::Group(group);
        if self.header(place, Row::Group(group), threads, view) {
            self.threads(place, threads, limit, view);
        }
    }

    fn threads(&mut self, place: Place, threads: &[&ThreadInfo], limit: usize, view: &View) {
        let expanded = view.expanded.contains(&place);
        let more = Row::More(place);
        let mut left_out = 0;
        for (ix, thread) in threads.iter().enumerate() {
            let row = Row::Thread(thread.id);
            let keep = ix < limit
                || Some(row) == view.active
                || (!expanded && Some(row) == view.selected)
                || thread.draft
                || !matches!(thread.group(), Group::Recent | Group::Done);
            if !keep {
                if left_out == 0 && view.selected == Some(more) {
                    self.first_hidden = Some(thread.id);
                }
                left_out += 1;
            }
            if keep || expanded {
                self.push(place, row);
            }
        }
        if left_out > 0 {
            self.items.push(Item {
                place,
                row: more,
                count: left_out,
                signal: None,
                menu: false,
            });
        }
    }
}

impl Model {
    pub fn by_id(&self) -> HashMap<ThreadRef, &ThreadInfo> {
        (self.threads.iter())
            .map(|thread| (thread.id, thread))
            .collect()
    }

    fn pinned(&self) -> Vec<&ThreadInfo> {
        let order: HashMap<ThreadRef, usize> = (self.pins.iter().enumerate())
            .map(|(ix, id)| (*id, ix))
            .collect();
        let mut pinned: Vec<&ThreadInfo> = (self.threads.iter())
            .filter(|thread| thread.pinned_at.is_some() && !thread.hidden && !thread.done)
            .collect();
        pinned.sort_by_key(|thread| {
            let ix = order.get(&thread.id).copied().unwrap_or(usize::MAX);
            (ix, thread.pinned_at, thread.id)
        });
        pinned
    }

    fn in_section<'a>(
        section: &Section,
        threads: &HashMap<ThreadRef, &'a ThreadInfo>,
    ) -> Vec<&'a ThreadInfo> {
        (section.threads.iter())
            .filter_map(|id| threads.get(id).copied())
            .filter(|thread| thread.pinned_at.is_none() && !thread.hidden && !thread.done)
            .collect()
    }

    pub fn section_of(&self, thread: ThreadRef) -> Option<SectionId> {
        (self.sections.iter())
            .find(|section| section.threads.contains(&thread))
            .map(|section| section.id)
    }

    // Whether automatic cleanup leaves the thread alone, however old it is.
    pub fn is_kept(&self, thread: &ThreadInfo) -> bool {
        let busy = !matches!(thread.status, ThreadStatus::Idle | ThreadStatus::Errored);
        busy || thread.pinned_at.is_some()
            || thread.hidden
            || thread.unread
            || thread.lingers
            || thread.draft
            || self.section_of(thread.id).is_some()
    }

    pub fn rows(&self, view: &View) -> Rows {
        let mut rows = Rows::default();
        let by_id = self.by_id();
        let no_limit = usize::MAX;

        let pinned = self.pinned();
        if !pinned.is_empty() {
            rows.group(Group::Pinned, &pinned, no_limit, view);
        }
        let mut placed: HashSet<ThreadRef> = HashSet::new();
        for section in &self.sections {
            let threads = Self::in_section(section, &by_id);
            placed.extend(threads.iter().map(|thread| thread.id));
            rows.group(Group::Section(section.id), &threads, no_limit, view);
        }
        if !self.drafts.is_empty() {
            let (place, header) = (Place::Group(Group::Drafts), Row::Group(Group::Drafts));
            rows.items.push(Item {
                place,
                row: header,
                count: self.drafts.len(),
                signal: None,
                menu: false,
            });
            if view.is_open(header) {
                for id in &self.drafts {
                    rows.push(place, Row::Draft(*id));
                }
            }
        }

        let mut recent: Vec<&ThreadInfo> = self.threads.iter().collect();
        recent.sort_by_key(|thread| Reverse((thread.updated_at, thread.id)));
        let (done, rest): (Vec<&ThreadInfo>, Vec<&ThreadInfo>) =
            recent.into_iter().partition(|thread| thread.done);
        let (hidden, mut home): (Vec<&ThreadInfo>, Vec<&ThreadInfo>) =
            rest.into_iter().partition(|thread| thread.hidden);
        home.retain(|thread| thread.pinned_at.is_none() && !placed.contains(&thread.id));

        let main = rows.items.len();
        match view.group_by {
            SidebarGroupBy::None => rows.group(Group::Recent, &home, RECENT_THREADS, view),
            SidebarGroupBy::Status => {
                let in_group = |group: Group| -> Vec<&ThreadInfo> {
                    (home.iter().copied())
                        .filter(|thread| thread.group() == group)
                        .collect()
                };
                let mut unread = in_group(Group::Unread);
                unread.sort_by_key(|thread| Reverse(thread.signal() == Some(Signal::Waiting)));
                let running = in_group(Group::Running);
                let recent = in_group(Group::Recent);
                let nothing = unread.is_empty() && running.is_empty();
                for (group, threads) in [(Group::Unread, unread), (Group::Running, running)] {
                    if !threads.is_empty() {
                        rows.group(group, &threads, no_limit, view);
                    }
                }
                if !recent.is_empty() || nothing {
                    rows.group(Group::Recent, &recent, RECENT_THREADS, view);
                }
            }
            SidebarGroupBy::Project => self.projects(&home, &mut rows, view),
        }
        rows.items[main].menu = true;

        if !hidden.is_empty() {
            rows.group(Group::Hidden, &hidden, no_limit, view);
        }
        if !done.is_empty() {
            rows.group(Group::Done, &done, RECENT_THREADS, view);
        }
        rows
    }

    fn projects(&self, home: &[&ThreadInfo], rows: &mut Rows, view: &View) {
        let place = Place::Group(Group::Projects);
        if !rows.header(place, Row::Group(Group::Projects), home, view) {
            return;
        }
        let mut by_project: HashMap<ProjectRef, Vec<&ThreadInfo>> = HashMap::new();
        for thread in home {
            by_project.entry(thread.project).or_default().push(thread);
        }
        for host in &self.hosts {
            if self.hosts.len() > 1 {
                let threads: Vec<&ThreadInfo> = (home.iter().copied())
                    .filter(|thread| thread.id.host == host.id)
                    .collect();
                if !rows.header(place, Row::Host(host.id), &threads, view) {
                    continue;
                }
            }
            for project in self.ordered_projects(host) {
                let threads = by_project.remove(&project).unwrap_or_default();
                let place = Place::Project(project);
                if rows.header(place, Row::Project(project), &threads, view) {
                    rows.threads(place, &threads, PROJECT_THREADS, view);
                }
            }
        }
    }

    fn ordered_projects(&self, host: &HostInfo) -> Vec<ProjectRef> {
        let mut projects = host.projects.clone();
        projects.sort_by_key(|project| {
            let ix = self.project_order.iter().position(|id| id == project);
            ix.unwrap_or(usize::MAX)
        });
        projects
    }

    // A thread is in one place: moving it takes it out of every other.
    pub fn move_thread(&mut self, id: ThreadRef, target: Target) {
        self.pins.retain(|pin| *pin != id);
        for section in &mut self.sections {
            section.threads.retain(|thread| *thread != id);
        }
        let pinned = matches!(target, Target::Pinned(_));
        let Some(thread) = self.threads.iter_mut().find(|thread| thread.id == id) else {
            return;
        };
        thread.pinned_at = match pinned {
            true => thread.pinned_at.or_else(|| Some(Timestamp::now())),
            false => None,
        };
        match target {
            Target::Home => {}
            Target::Pinned(ix) => {
                let mut pins: Vec<ThreadRef> = (self.pinned().iter())
                    .map(|thread| thread.id)
                    .filter(|pin| *pin != id)
                    .collect();
                pins.insert(ix.min(pins.len()), id);
                let away = self.pins.iter().filter(|pin| !pins.contains(pin));
                let away: Vec<ThreadRef> = away.copied().collect();
                pins.extend(away);
                self.pins = pins;
            }
            Target::Section(section, ix) => {
                let by_id = self.by_id();
                let Some(at) = self.sections.iter().position(|s| s.id == section) else {
                    return;
                };
                let shown = Self::in_section(&self.sections[at], &by_id);
                let before = shown.get(ix).map(|thread| thread.id);
                let threads = &mut self.sections[at].threads;
                let ix = before
                    .and_then(|before| threads.iter().position(|thread| *thread == before))
                    .unwrap_or(threads.len());
                threads.insert(ix, id);
            }
        }
    }

    // To `ix` among its host's other projects.
    pub fn move_project(&mut self, project: ProjectRef, ix: usize) {
        let mut order = Vec::new();
        for host in &self.hosts {
            let mut projects = self.ordered_projects(host);
            if host.id == project.host {
                projects.retain(|id| *id != project);
                projects.insert(ix.min(projects.len()), project);
            }
            order.extend(projects);
        }
        let away = (self.project_order.iter()).filter(|project| !order.contains(project));
        let away: Vec<ProjectRef> = away.copied().collect();
        order.extend(away);
        self.project_order = order;
    }
}

#[cfg(test)]
mod tests {
    use protocol::{ProjectId, ThreadId};

    use super::*;

    struct Fixture {
        model: Model,
        open: HashMap<Row, bool>,
        expanded: HashSet<Place>,
        offline: HashSet<DeviceId>,
        group_by: SidebarGroupBy,
        active: Option<Row>,
        selected: Option<Row>,
    }

    impl Fixture {
        fn new(threads: usize) -> Self {
            let host = DeviceId::generate();
            let project = ProjectRef {
                host,
                project: ProjectId::generate(),
            };
            let threads = (0..threads)
                .map(|ix| ThreadInfo {
                    id: ThreadRef {
                        host,
                        thread: ThreadId::generate(),
                    },
                    project,
                    status: ThreadStatus::Idle,
                    unread: false,
                    lingers: false,
                    pinned_at: None,
                    hidden: false,
                    done: false,
                    draft: false,
                    // The first is the latest.
                    updated_at: Timestamp(1000 - ix as i64),
                })
                .collect();
            Self {
                model: Model {
                    hosts: vec![HostInfo {
                        id: host,
                        projects: vec![project],
                    }],
                    threads,
                    ..Model::default()
                },
                open: HashMap::new(),
                expanded: HashSet::new(),
                offline: HashSet::new(),
                group_by: SidebarGroupBy::Status,
                active: None,
                selected: None,
            }
        }

        fn id(&self, ix: usize) -> ThreadRef {
            self.model.threads[ix].id
        }

        fn rows(&self) -> Rows {
            self.model.rows(&View {
                group_by: self.group_by,
                open: &self.open,
                offline: &self.offline,
                expanded: &self.expanded,
                active: self.active,
                selected: self.selected,
            })
        }

        // Each group's threads, by their number.
        fn groups(&self) -> Vec<(Group, Vec<usize>)> {
            let mut groups: Vec<(Group, Vec<usize>)> = Vec::new();
            for item in self.rows().items {
                match item.row {
                    Row::Group(group) => groups.push((group, Vec::new())),
                    Row::Thread(id) => {
                        let ix = self.model.threads.iter().position(|t| t.id == id).unwrap();
                        groups.last_mut().unwrap().1.push(ix);
                    }
                    _ => {}
                }
            }
            groups
        }
    }

    #[test]
    fn groups_by_status_with_what_waits_first() {
        let mut f = Fixture::new(6);
        f.model.threads[0].status = ThreadStatus::Running;
        f.model.threads[1].unread = true;
        f.model.threads[2].status = ThreadStatus::AwaitingApproval;
        f.model.threads[3].status = ThreadStatus::Errored;
        f.model.threads[4].status = ThreadStatus::Errored;
        f.model.threads[4].unread = true;
        assert_eq!(
            f.groups(),
            [
                (Group::Unread, vec![2, 1, 4]),
                (Group::Running, vec![0]),
                (Group::Recent, vec![3, 5]),
            ]
        );
        let menus: Vec<Row> = (f.rows().items.iter())
            .filter(|item| item.menu)
            .map(|item| item.row)
            .collect();
        assert_eq!(menus, [Row::Group(Group::Unread)]);

        f.model.threads[1].unread = false;
        f.model.threads[1].lingers = true;
        assert_eq!(f.groups()[0], (Group::Unread, vec![2, 1, 4]));
        assert_eq!(f.model.threads[1].signal(), None);

        let empty = Fixture::new(0);
        assert_eq!(empty.groups(), [(Group::Recent, vec![])]);
    }

    #[test]
    fn a_thread_shows_in_one_place() {
        let mut f = Fixture::new(5);
        f.model.sections = vec![Section {
            id: 1,
            name: "Release".into(),
            threads: vec![f.id(3), f.id(1), f.id(2)],
        }];
        f.model.threads[1].pinned_at = Some(Timestamp(1));
        f.model.threads[2].hidden = true;
        f.model.threads[2].pinned_at = Some(Timestamp(1));
        f.open.insert(Row::Group(Group::Hidden), true);
        assert_eq!(
            f.groups(),
            [
                (Group::Pinned, vec![1]),
                (Group::Section(1), vec![3]),
                (Group::Recent, vec![0, 4]),
                (Group::Hidden, vec![2]),
            ]
        );
    }

    #[test]
    fn done_threads_come_last_and_stay_quiet() {
        let mut f = Fixture::new(RECENT_THREADS + 3);
        for thread in &mut f.model.threads[1..] {
            thread.done = true;
            thread.unread = true;
            thread.status = ThreadStatus::Errored;
        }
        f.model.threads[1].pinned_at = Some(Timestamp(1));
        f.model.threads[2].hidden = true;
        f.model.sections = vec![Section {
            id: 1,
            name: "Release".into(),
            threads: vec![f.id(3)],
        }];
        let groups = [
            (Group::Section(1), vec![]),
            (Group::Recent, vec![0]),
            (Group::Done, vec![]),
        ];
        assert_eq!(f.groups(), groups, "closed at first");
        let header = *f.rows().items.last().unwrap();
        assert_eq!((header.count, header.signal), (RECENT_THREADS + 2, None));

        f.open.insert(Row::Group(Group::Done), true);
        let shown: Vec<usize> = (1..=RECENT_THREADS).collect();
        assert_eq!(f.groups()[2], (Group::Done, shown));
        let more = *f.rows().items.last().unwrap();
        assert_eq!(more.row, Row::More(Place::Group(Group::Done)));
        assert_eq!(more.count, 2);
    }

    #[test]
    fn cleanup_keeps_whats_put_somewhere_or_unfinished() {
        let mut f = Fixture::new(9);
        let threads = &mut f.model.threads;
        threads[0].pinned_at = Some(Timestamp(1));
        threads[1].unread = true;
        threads[2].draft = true;
        threads[3].status = ThreadStatus::Running;
        threads[4].status = ThreadStatus::AwaitingApproval;
        threads[5].hidden = true;
        threads[6].status = ThreadStatus::Errored;
        f.model.sections = vec![Section {
            id: 1,
            name: "Release".into(),
            threads: vec![f.id(7)],
        }];
        let cleaned: Vec<usize> = (0..9)
            .filter(|ix| !f.model.is_kept(&f.model.threads[*ix]))
            .collect();
        assert_eq!(cleaned, [6, 8]);
    }

    #[test]
    fn drafts_come_after_the_users_groups() {
        let mut f = Fixture::new(RECENT_THREADS + 2);
        f.model.threads[0].pinned_at = Some(Timestamp(1));
        f.model.threads[RECENT_THREADS + 1].draft = true;
        let drafts = [DraftId::generate(), DraftId::generate()];
        f.model.drafts = drafts.to_vec();
        for group_by in [SidebarGroupBy::Status, SidebarGroupBy::Project] {
            f.group_by = group_by;
            let items = f.rows().items;
            let rows: Vec<Row> = items[2..5].iter().map(|item| item.row).collect();
            let header = Row::Group(Group::Drafts);
            assert_eq!(rows, [header, Row::Draft(drafts[0]), Row::Draft(drafts[1])]);
            assert!(items[5].menu, "the view menu stays on the threads");
            let kept = Row::Thread(f.id(RECENT_THREADS + 1));
            assert!(items.iter().any(|item| item.row == kept), "past the limit");
        }
        f.open.insert(Row::Group(Group::Drafts), false);
        let items = f.rows().items;
        assert_eq!(items[2].count, 2);
        assert!(matches!(items[3].row, Row::Group(_)));
    }

    #[test]
    fn a_closed_group_shows_its_most_pressing_signal() {
        let mut f = Fixture::new(3);
        f.model.threads[0].status = ThreadStatus::Running;
        f.model.threads[1].status = ThreadStatus::AwaitingApproval;
        for thread in &mut f.model.threads {
            thread.hidden = true;
        }
        let rows = f.rows().items;
        let hidden = rows.last().unwrap();
        assert_eq!(hidden.row, Row::Group(Group::Hidden));
        assert_eq!((hidden.count, hidden.signal), (3, Some(Signal::Waiting)));
    }

    #[test]
    fn long_lists_are_cut_but_keep_whats_open_or_busy() {
        let mut f = Fixture::new(PROJECT_THREADS + 4);
        f.group_by = SidebarGroupBy::Project;
        f.model.threads[PROJECT_THREADS + 1].status = ThreadStatus::Running;
        f.active = Some(Row::Thread(f.id(PROJECT_THREADS + 3)));
        let place = Place::Project(f.model.hosts[0].projects[0]);
        f.selected = Some(Row::More(place));

        let rows = f.rows();
        assert_eq!(rows.first_hidden, Some(f.id(PROJECT_THREADS)));
        let more = rows.items.last().unwrap();
        assert_eq!((more.row, more.count), (Row::More(place), 2));
        let shown = |f: &Fixture| f.groups()[0].1.clone();
        assert_eq!(shown(&f), [0, 1, 2, 3, 4, 6, 8]);

        f.expanded.insert(place);
        assert_eq!(shown(&f), (0..9).collect::<Vec<_>>());
        assert_eq!(f.rows().items.last().unwrap().row, Row::More(place));
    }

    #[test]
    fn threads_move_between_the_users_groups() {
        let mut f = Fixture::new(5);
        let away = ThreadRef {
            host: DeviceId::generate(),
            thread: ThreadId::generate(),
        };
        f.model.pins = vec![away];
        f.model.sections = vec![Section {
            id: 1,
            name: "Release".into(),
            threads: vec![away, f.id(4)],
        }];
        let (a, b, c) = (f.id(0), f.id(1), f.id(2));
        f.model.move_thread(a, Target::Pinned(usize::MAX));
        f.model.move_thread(b, Target::Pinned(usize::MAX));
        f.model.move_thread(c, Target::Pinned(1));
        assert_eq!(f.groups()[0], (Group::Pinned, vec![0, 2, 1]));
        assert!(f.model.pins.contains(&away), "its host is offline");

        f.model.move_thread(a, Target::Section(1, 0));
        assert_eq!(f.groups()[0], (Group::Pinned, vec![2, 1]));
        assert_eq!(f.groups()[1], (Group::Section(1), vec![0, 4]));
        assert_eq!(f.model.section_of(a), Some(1));
        assert!(f.model.sections[0].threads.contains(&away));

        f.model.move_thread(a, Target::Home);
        assert_eq!(f.model.section_of(a), None);
        assert_eq!(f.groups()[2], (Group::Recent, vec![0, 3]));
    }

    #[test]
    fn projects_keep_the_users_order() {
        let mut f = Fixture::new(0);
        let host = f.model.hosts[0].id;
        let projects: Vec<ProjectRef> = (0..3)
            .map(|_| ProjectRef {
                host,
                project: ProjectId::generate(),
            })
            .collect();
        f.model.hosts[0].projects = projects.clone();
        f.model.move_project(projects[2], 0);
        let order = f.model.ordered_projects(&f.model.hosts[0]);
        assert_eq!(order, [projects[2], projects[0], projects[1]]);

        let added = ProjectRef {
            host,
            project: ProjectId::generate(),
        };
        f.model.hosts[0].projects.insert(0, added);
        let order = f.model.ordered_projects(&f.model.hosts[0]);
        assert_eq!(order.last(), Some(&added), "new ones come last");
    }
}
