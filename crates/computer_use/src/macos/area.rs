use objc2_core_foundation::{CGPoint, CGSize};

/// A part of the screen, in points from the top left of the main display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn new(at: CGPoint, size: CGSize) -> Self {
        Self {
            left: at.x.round() as i32,
            top: at.y.round() as i32,
            right: (at.x + size.width).round() as i32,
            bottom: (at.y + size.height).round() as i32,
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.right - self.left, self.bottom - self.top)
    }

    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    /// What they share, which may be empty.
    pub fn within(&self, other: &Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn around(&self, other: &Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// What's left of it around another.
    pub fn without(&self, other: &Self) -> Vec<Self> {
        let shared = self.within(other);
        if shared.is_empty() {
            return vec![*self];
        }
        let parts = [
            Self {
                bottom: shared.top,
                ..*self
            },
            Self {
                top: shared.bottom,
                ..*self
            },
            Self {
                left: self.left,
                right: shared.left,
                ..shared
            },
            Self {
                left: shared.right,
                right: self.right,
                ..shared
            },
        ];
        (parts.into_iter())
            .filter(|part| !part.is_empty())
            .collect()
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        !self.within(other).is_empty()
    }

    pub fn middle(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }

    /// Give or take a point, as the system's lists round differently.
    pub fn is_about(&self, other: &Self) -> bool {
        [
            (self.left, other.left),
            (self.top, other.top),
            (self.right, other.right),
            (self.bottom, other.bottom),
        ]
        .into_iter()
        .all(|(one, other)| one.abs_diff(other) <= 1)
    }
}
