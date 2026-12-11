mod animation;
mod button;
mod checkbox;
mod color;
mod divider;
mod icon;
mod kbd;
mod menu;
mod modal;
mod placement;
mod popover;
mod resizable_panel;
mod scrollbar;
mod select;
mod shortcut_input;
mod spinner;
mod switch;
mod text;
mod text_input;
mod tooltip;

pub use button::{Button, ButtonSize, ButtonVariant, IconPosition};
pub use checkbox::{CheckState, Checkbox, CheckboxSize};
pub use color::Color;
pub use divider::Divider;
pub use icon::{Icon, IconName, IconSize};
pub use kbd::{Kbd, KbdSize, KbdVariant};
pub use menu::{ContextMenu, DropdownMenu, Menu, MenuItem};
pub use modal::{Modal, ModalWidth};
pub use placement::{Align, Anchor, Placement, Side};
pub use popover::Popover;
pub use resizable_panel::ResizablePanel;
pub use scrollbar::{Scrollbar, ScrollbarSize};
pub use select::{Select, SelectOption};
pub use shortcut_input::ShortcutInput;
pub use spinner::Spinner;
pub use switch::{LabelPosition, Switch, SwitchSize};
pub use text::{Text, TextSize};
pub use text_input::{InputSize, TextInput, TextInputEvent};
pub use tooltip::{Tooltip, TooltipExt};

/// Registers the components' key bindings. Call once at startup.
pub fn init(cx: &mut gpui::App) {
    text_input::bind_keys(cx);
    popover::bind_keys(cx);
    menu::bind_keys(cx);
    modal::bind_keys(cx);
}
