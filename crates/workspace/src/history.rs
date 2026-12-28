use thread_view::DraftId;

use crate::{Location, TabId};

const LIMIT: usize = 100;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Visit {
    pub tab: TabId,
    pub location: Location,
}

// What was shown, in the order it was seen, whichever tab it was in. `at` is what's shown now.
#[derive(Default)]
pub(crate) struct History {
    visits: Vec<Visit>,
    at: usize,
}

impl History {
    pub fn record(&mut self, visit: Visit) {
        if let Some(here) = self.visits.get_mut(self.at)
            && here.location == visit.location
        {
            *here = visit;
            return;
        }
        self.visits.truncate(self.at + 1);
        self.visits.push(visit);
        let excess = self.visits.len().saturating_sub(LIMIT);
        self.visits.drain(..excess);
        self.at = self.visits.len() - 1;
    }

    // The nearest visit that way that isn't what's shown already and can still be shown.
    pub fn step(&self, back: bool, can_show: impl Fn(Visit) -> bool) -> Option<(usize, Visit)> {
        let here = self.visits.get(self.at)?.location;
        let visit = |ix: usize| {
            let visit = self.visits[ix];
            (visit.location != here && can_show(visit)).then_some((ix, visit))
        };
        match back {
            true => (0..self.at).rev().find_map(visit),
            false => (self.at + 1..self.visits.len()).find_map(visit),
        }
    }

    pub fn go_to(&mut self, at: usize) {
        self.at = at;
    }

    // The draft became a thread, or moved to another project.
    pub fn replace_draft(&mut self, draft: DraftId, location: Location) {
        for visit in &mut self.visits {
            if let Location::Draft(_, id) | Location::NoProject(_, id) = visit.location
                && id == draft
            {
                visit.location = location;
            }
        }
    }

    pub fn replace_tab(&mut self, old: TabId, new: TabId) {
        for visit in &mut self.visits {
            if visit.tab == old {
                visit.tab = new;
            }
        }
    }

    pub fn showed_more(&self, tab: TabId, than: Location) -> bool {
        (self.visits.iter()).any(|visit| visit.tab == tab && visit.location != than)
    }
}
