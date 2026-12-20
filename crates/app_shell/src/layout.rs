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

#[cfg(test)]
mod tests {
    use super::*;
    use Panel::*;

    fn wanted(panel: Panel, width: f32, min: f32) -> Wanted {
        Wanted {
            panel,
            width: px(width),
            min: px(min),
        }
    }

    fn open() -> Vec<Wanted> {
        vec![
            wanted(LeftSidebar, 380., 180.),
            wanted(FileTree, 360., 160.),
            wanted(RightSidebar, 420., 320.),
        ]
    }

    fn shown(available: f32) -> Vec<Panel> {
        (Layout::fit(px(available), open()).panels.iter())
            .map(|(panel, _)| *panel)
            .collect()
    }

    #[test]
    fn panels_keep_their_widths_while_there_is_room() {
        let layout = Layout::fit(px(1700.), open());
        assert_eq!(layout.width(LeftSidebar), Some(px(380.)));
        assert_eq!(layout.width(FileTree), Some(px(360.)));
        assert_eq!(layout.width(RightSidebar), Some(px(420.)));
        assert_eq!(layout.max_width(LeftSidebar), Some(px(480.)));
    }

    #[test]
    fn panels_shrink_before_any_hides() {
        // Half of the 500 they have over their minimums.
        let layout = Layout::fit(px(440. + 660. + 250.), open());
        assert_eq!(layout.width(LeftSidebar), Some(px(280.)));
        assert_eq!(layout.width(FileTree), Some(px(260.)));
        assert_eq!(layout.width(RightSidebar), Some(px(370.)));
        assert_eq!(layout.max_width(FileTree), Some(px(260.)));
    }

    #[test]
    fn the_last_panels_hide_first() {
        assert_eq!(shown(1100.), [LeftSidebar, FileTree, RightSidebar]);
        assert_eq!(shown(1099.), [LeftSidebar, FileTree]);
        assert_eq!(shown(780.), [LeftSidebar, FileTree]);
        assert_eq!(shown(779.), [LeftSidebar]);
        assert_eq!(shown(619.), []);
        assert_eq!(shown(100.), []);
    }

    #[test]
    fn the_center_never_goes_under_its_minimum() {
        for available in 440..1800 {
            let layout = Layout::fit(px(available as f32), open());
            let used = (layout.panels.iter()).fold(px(0.), |sum, (_, width)| sum + *width);
            assert!(px(available as f32) - used >= CENTER_MIN, "at {available}");
        }
    }
}
