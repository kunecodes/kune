use std::rc::Rc;

use gpui::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, Window, div, prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::{Color, DropdownMenu, Icon, IconName, IconSize, InputSize, Menu, MenuItem};

#[derive(Clone)]
pub struct SelectOption<T> {
    value: T,
    label: SharedString,
    icon: Option<IconName>,
    description: Option<SharedString>,
    disabled: bool,
}

impl<T> SelectOption<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            icon: None,
            description: None,
            disabled: false,
        }
    }

    /// Shown in the menu and, when selected, in the trigger.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A muted second line in the menu only.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

type ChangeHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

/// Picks one of `options` from a menu. Controlled: it shows `value` and reports picks through
/// [`on_change`](Self::on_change).
#[derive(IntoElement)]
pub struct Select<T: Clone + PartialEq + 'static> {
    id: ElementId,
    options: Vec<SelectOption<T>>,
    value: Option<T>,
    placeholder: SharedString,
    size: InputSize,
    icon: Option<IconName>,
    full_width: bool,
    disabled: bool,
    invalid: bool,
    max_height: Option<Pixels>,
    on_change: Option<ChangeHandler<T>>,
}

impl<T: Clone + PartialEq + 'static> Select<T> {
    pub fn new(id: impl Into<ElementId>, options: Vec<SelectOption<T>>) -> Self {
        Self {
            id: id.into(),
            options,
            value: None,
            placeholder: "Select…".into(),
            size: InputSize::default(),
            icon: None,
            full_width: false,
            disabled: false,
            invalid: false,
            max_height: None,
            on_change: None,
        }
    }

    pub fn value(mut self, value: Option<T>) -> Self {
        self.value = value;
        self
    }

    /// Shown muted while nothing is selected. Default "Select…".
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Same heights as `TextInput`.
    pub fn size(mut self, size: InputSize) -> Self {
        self.size = size;
        self
    }

    /// Leading icon in the trigger; the selected option's own icon wins.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// The menu scrolls past this height.
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Called with the picked option's value, even if it's already selected.
    pub fn on_change(mut self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: Clone + PartialEq + 'static> RenderOnce for Select<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = self.size.metrics();
        let colors = cx.theme().colors.clone();
        let selected = self.value.as_ref().and_then(|value| {
            self.options
                .iter()
                .position(|option| &option.value == value)
        });
        let current = selected.map(|ix| &self.options[ix]);
        let icon = current.and_then(|option| option.icon).or(self.icon);
        let label = current.map(|option| option.label.clone());
        let (size, full_width, disabled, invalid) =
            (self.size, self.full_width, self.disabled, self.invalid);
        let options = Rc::new(self.options);
        let (on_change, max_height) = (self.on_change, self.max_height);
        let build = move || menu(&options, selected, max_height, on_change.clone());
        // Like a native select: wide enough for any option, so the menu (as wide as the
        // trigger) never truncates.
        let min_width = build().natural_width(true, window);

        let trigger = move |open: bool| {
            let border = match (invalid, open) {
                (true, _) => colors.danger,
                (false, true) => colors.muted,
                (false, false) => colors.border,
            };
            let hover_border = if invalid {
                colors.danger
            } else {
                colors.muted.opacity(0.6)
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(m.gap)
                .h(m.height)
                .px(m.padding_x)
                .rounded(m.radius)
                .text_size(m.text)
                .line_height(m.line_height)
                .bg(colors.raised)
                .border_1()
                .border_color(border)
                .whitespace_nowrap()
                .min_w(min_width)
                .when(full_width, |this| this.w_full())
                .when(disabled, |this| this.opacity(0.5))
                .when(!disabled, |this| {
                    this.cursor_pointer().when(!open, |this| {
                        this.hover(move |style| style.border_color(hover_border))
                    })
                })
                .children(icon.map(|icon| Icon::new(icon).icon_size(m.icon).color(Color::Muted)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if label.is_some() {
                            colors.text
                        } else {
                            colors.muted
                        })
                        .child(label.unwrap_or(self.placeholder)),
                )
                .child(
                    Icon::new(IconName::ChevronsUpDown)
                        .icon_size(match size {
                            InputSize::XSmall | InputSize::Small => IconSize::XSmall,
                            InputSize::Medium | InputSize::Large => IconSize::Small,
                        })
                        .color(Color::Muted),
                )
                .into_any_element()
        };

        if disabled {
            return div()
                .flex()
                .flex_none()
                .when(full_width, |this| this.w_full())
                .child(trigger(false))
                .into_any_element();
        }

        DropdownMenu::new(self.id)
            .full_width(full_width)
            .match_trigger_width(true)
            .trigger_with(trigger)
            .menu(move |_, _| build())
            .into_any_element()
    }
}

fn menu<T: Clone + PartialEq + 'static>(
    options: &[SelectOption<T>],
    selected: Option<usize>,
    max_height: Option<Pixels>,
    on_change: Option<ChangeHandler<T>>,
) -> Menu {
    let menu = Menu::new()
        .min_width(Pixels::ZERO)
        .initial(selected)
        .when_some(max_height, |menu, height| menu.max_height(height));
    options.iter().enumerate().fold(menu, |menu, (ix, option)| {
        let mut item = MenuItem::new(option.label.clone())
            .checked(selected == Some(ix))
            .disabled(option.disabled);
        if let Some(icon) = option.icon {
            item = item.icon(icon);
        }
        if let Some(description) = option.description.clone() {
            item = item.description(description);
        }
        if let Some(on_change) = on_change.clone() {
            let value = option.value.clone();
            item = item.on_click(move |window, cx| on_change(&value, window, cx));
        }
        menu.item(item)
    })
}
