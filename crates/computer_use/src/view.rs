use crate::Error;

/// How a picture an agent was given lies on the screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct View {
    /// The picture's, which may be scaled down.
    pub size: (u32, u32),
    /// Left, top, width and height of what it shows.
    pub area: (i32, i32, i32, i32),
}

impl View {
    /// Where on the screen a spot in the picture was.
    pub fn locate(&self, x: u32, y: u32) -> Result<(i32, i32), Error> {
        let (width, height) = self.size;
        if x >= width || y >= height {
            return Err(Error::Outside);
        }
        let (left, top, wide, high) = self.area;
        // From the middle of the pixel.
        let along = |at: u32, size: u32, real: i32| {
            ((at as f64 + 0.5) * real as f64 / size as f64).floor() as i32
        };
        Ok((left + along(x, width, wide), top + along(y, height, high)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_in_a_full_size_picture_are_exact() {
        let view = View {
            size: (800, 600),
            area: (-1500, 40, 800, 600),
        };
        assert_eq!(view.locate(0, 0).unwrap(), (-1500, 40));
        assert_eq!(view.locate(799, 599).unwrap(), (-701, 639));
        assert!(matches!(view.locate(800, 0), Err(Error::Outside)));
        assert!(matches!(view.locate(0, 600), Err(Error::Outside)));
    }

    #[test]
    fn spots_in_a_scaled_picture_stay_inside_the_window() {
        let view = View {
            size: (1568, 656),
            area: (0, 0, 3440, 1440),
        };
        assert_eq!(view.locate(0, 0).unwrap(), (1, 1));
        assert_eq!(view.locate(784, 328).unwrap(), (1721, 721));
        assert_eq!(view.locate(1567, 655).unwrap(), (3438, 1438));
    }
}
