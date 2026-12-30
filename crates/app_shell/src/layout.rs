use gpui::{Pixels, px};

// Enough for the composer's footer on one row.
pub(crate) const CENTER_MIN: Pixels = px(440.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
    LeftSidebar,
    RightSidebar,
    FileTree,
}

#[derive(Clone, Copy)]
pub(crate) struct Wanted {
    pub panel: Panel,
    pub width: Pixels,
    pub min: Pixels,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Layout {
    panels: Vec<(Panel, Pixels)>,
    // What the center has beyond its minimum.
    spare: Pixels,
}

impl Layout {
    /// Keeps the center at `CENTER_MIN`: the open panels first give up width, each in proportion
    /// to what it has over its minimum, then the last in `wanted` hide.
    pub fn fit(available: Pixels, mut wanted: Vec<Wanted>) -> Self {
        let room = (available - CENTER_MIN).max(px(0.));
        let min = |wanted: &[Wanted]| wanted.iter().fold(px(0.), |sum, panel| sum + panel.min);
        while min(&wanted) > room {
            wanted.pop();
        }
        let min = min(&wanted);
        let slack = wanted.iter().fold(px(0.), |sum, p| sum + p.width - p.min);
        let keep = match slack > room - min {
            true => (room - min) / slack,
            false => 1.,
        };
        let panels: Vec<_> = (wanted.iter())
            .map(|p| match keep < 1. {
                true => (p.panel, (p.min + (p.width - p.min) * keep).floor()),
                false => (p.panel, p.width),
            })
            .collect();
        let used = panels.iter().fold(px(0.), |sum, (_, width)| sum + *width);
        Self {
            panels,
            spare: (room - used).max(px(0.)),
        }
    }

    pub fn panels(&self) -> &[(Panel, Pixels)] {
        &self.panels
    }

    pub fn width(&self, panel: Panel) -> Option<Pixels> {
        (self.panels.iter())
            .find(|(shown, _)| *shown == panel)
            .map(|(_, width)| *width)
    }

    /// How wide the panel can be dragged before the center gets too narrow.
    pub fn max_width(&self, panel: Panel) -> Option<Pixels> {
        self.width(panel).map(|width| width + self.spare)
    }
}
