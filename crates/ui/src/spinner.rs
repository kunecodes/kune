use std::time::Duration;

use gpui::{App, IntoElement, RenderOnce, TimedTransformation, Transformation, Window};

use crate::{Color, Icon, IconName, IconSize};

const TURN: Duration = Duration::from_millis(800);

/// A loading arc turning once every 800ms. All spinners share one clock, so they turn in step.
#[derive(IntoElement, Default)]
pub struct Spinner {
    size: IconSize,
    color: Color,
}

impl Spinner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        spinning_icon(self.size).color(self.color)
    }
}

pub(crate) fn spinning_icon(size: IconSize) -> Icon {
    Icon::new(IconName::Spinner)
        .icon_size(size)
        .timed_transform(TimedTransformation::rotation(
            TURN,
            Transformation::default(),
        ))
}
