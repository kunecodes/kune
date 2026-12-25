use super::*;
use crate::{
    Pill,
    text_input::{self, pills},
};
use gpui::{
    AnyElement, AvailableSpace, Element, GlobalElementId, InspectorElementId, LayoutId, Size,
    Style, size,
};

#[derive(Clone)]
pub(super) enum Layout {
    Text(TextLayout),
    Pills(Rc<Inline>),
}

pub(super) struct Inline {
    display: SharedString,
    pills: Vec<Pill>,
    bounds: Cell<Bounds<Pixels>>,
    shaped: RefCell<Option<text_input::TextLayout>>,
}

impl Layout {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Pills(inline) => inline.display.len(),
        }
    }

    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Text(text) => text.bounds(),
            Self::Pills(inline) => inline.bounds.get(),
        }
    }

    pub(super) fn line_height(&self) -> Pixels {
        match self {
            Self::Text(text) => text.line_height(),
            Self::Pills(inline) => inline.shaped.borrow().as_ref().unwrap().line_height,
        }
    }

    pub(super) fn lines(&self) -> Vec<Arc<WrappedLineLayout>> {
        match self {
            Self::Text(text) => text.line_layouts().into_vec(),
            Self::Pills(inline) => inline
                .shaped
                .borrow()
                .as_ref()
                .unwrap()
                .line_layouts()
                .collect(),
        }
    }

    pub(super) fn pill_at(&self, offset: usize) -> Option<Range<usize>> {
        let Self::Pills(inline) = self else {
            return None;
        };
        inline
            .pills
            .iter()
            .find(|p| p.range.contains(&offset))
            .map(|p| p.range.clone())
    }
}

impl TextSelection {
    pub fn text_with_pills(&self, text: impl Into<SharedString>, pills: Vec<Pill>) -> Div {
        let text = text.into();
        if pills.is_empty() {
            return self.text(text, [], "").into_element();
        }
        let inline = Rc::new(Inline {
            display: pills::display_text(&text, &pills).into(),
            pills,
            bounds: Cell::default(),
            shaped: RefCell::default(),
        });
        let mut state = self.0.borrow_mut();
        let (row, pass, start) = (state.row, state.pass, state.len);
        state.len += text.len();
        let shown = Rc::new(Shown::default());
        state.segments.push(Segment {
            row,
            pass,
            start,
            text,
            separator: "",
            copies: Vec::new(),
            layout: Layout::Pills(inline.clone()),
            shown: shown.clone(),
        });
        div().cursor(CursorStyle::IBeam).child(InlineText {
            inline,
            selection: self.clone(),
            shown,
            row,
            start,
        })
    }
}

struct InlineText {
    inline: Rc<Inline>,
    selection: TextSelection,
    shown: Rc<Shown>,
    row: usize,
    start: usize,
}

impl Inline {
    fn shape(
        &self,
        width: Option<Pixels>,
        style: &gpui::TextStyle,
        height: Pixels,
        window: &Window,
    ) -> text_input::TextLayout {
        text_input::TextLayout::with_pills(
            self.display.clone(),
            &self.pills,
            width,
            style,
            height,
            window,
        )
    }
}

impl Element for InlineText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let inline = self.inline.clone();
        let line_height = window.line_height();
        let style = window.text_style();
        let id = window.request_measured_layout(
            Style::default(),
            move |known: Size<Option<Pixels>>, available: Size<AvailableSpace>, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let shaped = inline.shape(width, &style, line_height, window);
                let width = shaped
                    .line_layouts()
                    .map(|line| line.width())
                    .max()
                    .unwrap_or_default();
                size(width.ceil(), shaped.height())
            },
        );
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let shaped = self.inline.shape(
            Some(bounds.size.width),
            &window.text_style(),
            window.line_height(),
            window,
        );
        let elements = pills::prepaint(
            &self.inline.pills,
            &shaped,
            bounds.origin,
            bounds,
            window,
            cx,
        );
        self.inline.bounds.set(bounds);
        self.inline.shaped.replace(Some(shaped));
        self.shown.clip.set(window.content_mask().bounds);
        self.shown.prepainted.set(true);
        elements
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        elements: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for element in elements {
            element.paint(window, cx);
        }
        self.selection.paint_highlight(
            self.row,
            self.start,
            &Layout::Pills(self.inline.clone()),
            &self.shown,
            window,
        );
        text_input::paint_lines(
            self.inline.shaped.borrow().as_ref().unwrap(),
            bounds.origin,
            bounds,
            window,
            cx,
        );
    }
}
