use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use client::{ProjectRef, ThreadRef};
use gpui::ease_out_quint;
use ui::FrameClock;

use crate::model::{Group, Place, Row, Target};

// Rows grow and shrink at one pace: one moving between groups leaves the rows past both still.
pub(crate) const MOTION: Duration = Duration::from_millis(240);

pub(crate) type Key = (Place, Row);

#[derive(Clone)]
pub(crate) struct Entry<V> {
    pub key: Key,
    pub view: V,
    pub height: f32,
    // Its place is kept empty while it follows the mouse.
    pub held: bool,
}

struct Ghost<V> {
    entry: Entry<V>,
    // The slot it shows after; `None` for the start.
    after: Option<Key>,
    since: Duration,
    // How much showed when it went, for a row gone while still growing in.
    from: f32,
}

pub(crate) struct Slot<V> {
    pub entry: Entry<V>,
    pub shown: f32,
    pub gone: bool,
}

// The rows as drawn: ones that came grow in, ones that went shrink away.
pub(crate) struct ListState<V> {
    entries: Vec<Entry<V>>,
    // What was drawn last frame, rows that went included.
    order: Vec<Key>,
    entering: HashMap<Key, Duration>,
    ghosts: Vec<Ghost<V>>,
    clock: FrameClock,
}

impl<V> Default for ListState<V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            order: Vec::new(),
            entering: HashMap::new(),
            ghosts: Vec::new(),
            clock: FrameClock::default(),
        }
    }
}

pub(crate) fn progress(now: Duration, since: Duration) -> f32 {
    let t = now.saturating_sub(since).as_secs_f32() / MOTION.as_secs_f32();
    ease_out_quint()(t.min(1.))
}

impl<V: Clone> ListState<V> {
    pub fn tick(&mut self) -> Duration {
        self.clock.tick()
    }

    pub fn now(&self) -> Duration {
        self.clock.now()
    }

    pub fn entries(&self) -> &[Entry<V>] {
        &self.entries
    }

    pub fn animating(&self) -> bool {
        !self.entering.is_empty() || !self.ghosts.is_empty()
    }

    // Takes in the rows and returns what to draw, and whether rows moved past each other since
    // last frame.
    pub fn sync(
        &mut self,
        entries: Vec<Entry<V>>,
        now: Duration,
        animate: bool,
    ) -> (Vec<Slot<V>>, bool) {
        let keys: HashSet<Key> = entries.iter().map(|entry| entry.key).collect();
        if !animate {
            self.entering.clear();
            self.ghosts.clear();
        } else if !self.entries.is_empty() {
            self.follow(&entries, &keys, now);
        }
        self.entering
            .retain(|key, since| keys.contains(key) && now.saturating_sub(*since) < MOTION);
        self.drop_ghosts(now, &keys);

        let mut slots: Vec<Slot<V>> = (entries.iter())
            .map(|entry| Slot {
                shown: (self.entering.get(&entry.key)).map_or(1., |since| progress(now, *since)),
                entry: entry.clone(),
                gone: false,
            })
            .collect();
        for ghost in &self.ghosts {
            let at = match ghost.after {
                None => 0,
                Some(after) => (slots.iter())
                    .position(|slot| slot.entry.key == after)
                    .map_or(slots.len(), |ix| ix + 1),
            };
            let slot = Slot {
                entry: ghost.entry.clone(),
                shown: ghost.from * (1. - progress(now, ghost.since)),
                gone: true,
            };
            slots.insert(at, slot);
        }

        let order: Vec<Key> = slots.iter().map(|slot| slot.entry.key).collect();
        let before: HashSet<Key> = self.order.iter().copied().collect();
        let after: HashSet<Key> = order.iter().copied().collect();
        let moved = animate
            && (self.order.iter().filter(|key| after.contains(key)))
                .ne(order.iter().filter(|key| before.contains(key)));
        self.order = order;
        self.entries = entries;
        (slots, moved)
    }

    fn follow(&mut self, entries: &[Entry<V>], keys: &HashSet<Key>, now: Duration) {
        let known: HashSet<Key> = self.entries.iter().map(|entry| entry.key).collect();
        for entry in entries {
            if !known.contains(&entry.key) {
                self.entering.insert(entry.key, now);
            }
        }
        let mut after = None;
        for key in &self.order {
            let ghost = self.ghosts.iter().any(|ghost| ghost.entry.key == *key);
            if !keys.contains(key)
                && !ghost
                && let Some(entry) = self.entries.iter().find(|entry| entry.key == *key)
            {
                let from = (self.entering.remove(key)).map_or(1., |since| progress(now, since));
                self.ghosts.push(Ghost {
                    entry: entry.clone(),
                    after,
                    since: now,
                    from,
                });
            }
            after = Some(*key);
        }
    }

    // One that came back is a row again.
    fn drop_ghosts(&mut self, now: Duration, keys: &HashSet<Key>) {
        let mut ix = 0;
        while ix < self.ghosts.len() {
            let ghost = &self.ghosts[ix];
            let back = keys.contains(&ghost.entry.key);
            if !back && now.saturating_sub(ghost.since) < MOTION {
                ix += 1;
                continue;
            }
            let gone = self.ghosts.remove(ix);
            if back {
                continue;
            }
            for ghost in &mut self.ghosts {
                if ghost.after == Some(gone.entry.key) {
                    ghost.after = gone.after;
                }
            }
        }
    }

    // Where the row is once everything has settled.
    pub fn top_of(&self, row: Row) -> Option<f32> {
        let mut top = 0.;
        for entry in &self.entries {
            if entry.key.1 == row {
                return Some(top);
            }
            top += entry.height;
        }
        None
    }

    // The dragged thread, held from `top` to `bottom`, passes a row once it covers half of it.
    // The rows are measured with its empty place among them, so one that made room doesn't come
    // straight back. Above everything it's pinned, which is how the first pin is made.
    pub fn thread_target(&self, dragged: ThreadRef, top: f32, bottom: f32) -> Target {
        let row = Row::Thread(dragged);
        let place = self.entries.iter().position(|entry| entry.key.1 == row);
        let mut target = Target::Pinned(0);
        let mut y = 0.;
        for (ix, entry) in self.entries.iter().enumerate() {
            let edge = match place {
                Some(place) if ix < place => top,
                Some(_) => bottom,
                None => (top + bottom) / 2.,
            };
            if entry.key.1 != row && y + entry.height / 2. >= edge {
                break;
            }
            y += entry.height;
            target = match (entry.key.1, target) {
                (Row::Thread(id), _) if id == dragged => target,
                (Row::Draft(_), _) => target,
                (Row::Thread(_), Target::Pinned(ix)) => Target::Pinned(ix + 1),
                (Row::Thread(_), Target::Section(id, ix)) => Target::Section(id, ix + 1),
                (Row::Group(Group::Pinned), _) => Target::Pinned(0),
                (Row::Group(Group::Section(id)), _) => Target::Section(id, 0),
                _ => Target::Home,
            };
        }
        target
    }

    // Among its host's other projects; each counts with its threads.
    pub fn project_target(&self, dragged: ProjectRef, top: f32, bottom: f32) -> usize {
        let mut blocks: Vec<(ProjectRef, f32, f32)> = Vec::new();
        let mut y = 0.;
        for entry in &self.entries {
            let end = y + entry.height;
            if let (Place::Project(project), _) = entry.key
                && project.host == dragged.host
            {
                match blocks.last_mut().filter(|block| block.0 == project) {
                    Some(block) => block.2 = end,
                    None => blocks.push((project, y, end)),
                }
            }
            y = end;
        }
        let place = blocks.iter().position(|block| block.0 == dragged);
        (blocks.iter().enumerate())
            .filter(|(_, (project, ..))| *project != dragged)
            .filter(|(ix, (_, start, end))| {
                let edge = match place.is_some_and(|place| *ix < place) {
                    true => top,
                    false => bottom,
                };
                (start + end) / 2. < edge
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    use protocol::{DeviceId, ProjectId, ThreadId};

    use super::*;

    const ROW: f32 = 30.;

    fn thread(host: DeviceId) -> ThreadRef {
        ThreadRef {
            host,
            thread: ThreadId::generate(),
        }
    }

    fn entry(place: Place, row: Row) -> Entry<()> {
        Entry {
            key: (place, row),
            view: (),
            height: ROW,
            held: false,
        }
    }

    fn group(group: Group, threads: &[ThreadRef]) -> Vec<Entry<()>> {
        let place = Place::Group(group);
        let threads = threads.iter().map(|id| entry(place, Row::Thread(*id)));
        std::iter::once(entry(place, Row::Group(group)))
            .chain(threads)
            .collect()
    }

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn height(slots: &[Slot<()>]) -> f32 {
        slots.iter().map(|s| s.entry.height * s.shown).sum()
    }

    #[test]
    fn a_row_changing_groups_leaves_the_total_height_alone() {
        let host = DeviceId::generate();
        let (a, b) = (thread(host), thread(host));
        let mut list = ListState::default();
        let before = [group(Group::Pinned, &[b]), group(Group::Recent, &[a])].concat();
        let (slots, moved) = list.sync(before, at(0), true);
        assert!(slots.iter().all(|slot| slot.shown == 1.) && !moved);

        let after = [group(Group::Pinned, &[b, a]), group(Group::Recent, &[])].concat();
        for ms in [10, 60, 150] {
            let (slots, moved) = list.sync(after.clone(), at(ms), true);
            assert!(!moved);
            assert_eq!(slots.len(), 5);
            assert!(slots[4].gone);
            assert!((height(&slots) - 4. * ROW).abs() < 0.01);
        }
        let (slots, _) = list.sync(after, at(400), true);
        assert_eq!(slots.len(), 4);
        assert!(!list.animating());
    }

    #[test]
    fn rows_going_together_stay_in_order() {
        let host = DeviceId::generate();
        let ids: Vec<ThreadRef> = (0..4).map(|_| thread(host)).collect();
        let mut list = ListState::default();
        list.sync(group(Group::Recent, &ids), at(0), true);
        let (slots, moved) = list.sync(group(Group::Recent, &ids[3..]), at(1), true);
        let rows: Vec<Row> = slots[1..].iter().map(|slot| slot.entry.key.1).collect();
        assert_eq!(
            rows,
            ids.iter().map(|id| Row::Thread(*id)).collect::<Vec<_>>()
        );
        assert!(!moved);

        let (slots, _) = list.sync(group(Group::Recent, &ids), at(20), true);
        assert_eq!(slots.len(), 5, "back while still shrinking");
        assert!(slots.iter().all(|slot| !slot.gone));

        let swapped = [ids[1], ids[0], ids[2], ids[3]];
        assert!(list.sync(group(Group::Recent, &swapped), at(30), true).1);
    }

    #[test]
    fn nothing_moves_without_animation() {
        let host = DeviceId::generate();
        let ids = [thread(host), thread(host)];
        let mut list = ListState::default();
        list.sync(group(Group::Recent, &ids[..1]), at(0), false);
        let (slots, moved) = list.sync(group(Group::Recent, &ids), at(1), false);
        assert!(slots.iter().all(|slot| slot.shown == 1.) && !moved);
        let (slots, _) = list.sync(group(Group::Recent, &[]), at(2), false);
        assert_eq!(slots.len(), 1);
    }

    #[test]
    fn a_thread_drops_where_its_held() {
        let host = DeviceId::generate();
        let ids: Vec<ThreadRef> = (0..5).map(|_| thread(host)).collect();
        let mut list = ListState::default();
        let rows = [
            group(Group::Pinned, &ids[..2]),
            group(Group::Section(7), &ids[2..3]),
            group(Group::Recent, &ids[3..]),
        ]
        .concat();
        list.sync(rows, at(0), true);
        let target = |row: f32| {
            let top = row * ROW + ROW / 2. + 1.;
            list.thread_target(ids[4], top, top + ROW)
        };
        assert_eq!(target(-2.), Target::Pinned(0));
        assert_eq!(target(0.), Target::Pinned(0));
        assert_eq!(target(1.), Target::Pinned(1));
        assert_eq!(target(2.), Target::Pinned(2));
        assert_eq!(target(3.), Target::Section(7, 0));
        assert_eq!(target(4.), Target::Section(7, 1));
        assert_eq!(target(5.), Target::Home);
        assert_eq!(target(7.), Target::Home);
        // Down from its own place, it's the bottom that passes.
        let down = |by: f32| list.thread_target(ids[0], ROW + by, 2. * ROW + by);
        assert_eq!(down(0.), Target::Pinned(0));
        assert_eq!(down(ROW / 2. - 1.), Target::Pinned(0));
        assert_eq!(down(ROW / 2. + 1.), Target::Pinned(1));
        assert_eq!(down(ROW * 1.5 + 1.), Target::Section(7, 0));
    }

    #[test]
    fn a_project_passes_others_at_their_middle() {
        let host = DeviceId::generate();
        let projects: Vec<ProjectRef> = (0..3)
            .map(|_| ProjectRef {
                host,
                project: ProjectId::generate(),
            })
            .collect();
        let rows = projects.iter().flat_map(|project| {
            let place = Place::Project(*project);
            [
                entry(place, Row::Project(*project)),
                entry(place, Row::Thread(thread(host))),
            ]
        });
        let mut list = ListState::default();
        list.sync(rows.collect(), at(0), true);
        let target =
            |project: usize, top: f32| list.project_target(projects[project], top, top + 2. * ROW);
        assert_eq!(target(2, 4. * ROW), 2);
        assert_eq!(target(2, 3. * ROW - 1.), 1);
        assert_eq!(target(2, ROW - 1.), 0);
        assert_eq!(target(0, ROW - 1.), 0);
        assert_eq!(target(0, ROW + 1.), 1);
    }
}
