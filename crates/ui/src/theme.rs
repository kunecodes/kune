use gpui::{App, Global, Hsla, rgb};

#[derive(Clone, Debug)]
pub struct ThemeColors {
    pub bg: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub colors: ThemeColors,
}

impl Global for Theme {}

impl Theme {
    pub fn dark() -> Self {
        Self {
            colors: ThemeColors {
                bg: rgb(0x131315).into(),
                surface: rgb(0x18181a).into(),
                raised: rgb(0x1e1e21).into(),
                hover: rgb(0x252528).into(),
                border: rgb(0x2e2e32).into(),
                text: rgb(0xededee).into(),
                muted: rgb(0x8e8e94).into(),
                accent: rgb(0xe6eeee).into(),
                accent_fg: rgb(0x131315).into(),
                success: rgb(0x8fd68b).into(),
                danger: rgb(0xff6b6b).into(),
                warning: rgb(0xf5b85c).into(),
                info: rgb(0x6fb3f2).into(),
            },
        }
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Theme::dark());
}
