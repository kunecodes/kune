use gpui::{Bounds, Global, Pixels, point, px, size};
use serde::{Deserialize, Serialize};

use crate::VERSION;

/// Settings for this machine only, stored in `paths::device_settings_file()`. Never synced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub version: u32,
    /// The main window as it was last left.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: None,
        }
    }
}

impl Global for DeviceSettings {}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub mode: WindowMode,
    /// Restore bounds, in the platform's coordinates for `display`.
    pub bounds: Rect,
    pub display: Option<DisplayState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayState {
    pub uuid: String,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<Bounds<Pixels>> for Rect {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
        }
    }
}

impl From<Rect> for Bounds<Pixels> {
    fn from(rect: Rect) -> Self {
        Bounds::new(
            point(px(rect.x), px(rect.y)),
            size(px(rect.width), px(rect.height)),
        )
    }
}
