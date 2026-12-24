use std::{
    borrow::Cow,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Duration,
};

use gpui::{
    Hsla, Image, ImageFormat, RenderImage, Rgba, SMOOTH_SVG_SCALE_FACTOR, SvgRenderer, SvgTextFont,
};
use merman::{
    MermaidConfig, OperationControl, RenderOutput, RenderRequest, Renderer, SvgEnvironment,
    SvgRequest,
    svg::{SvgOutputProfile, SvgPipeline},
    theme::{Appearance, Color, ThemeCompiler, ThemeError, ThemeSelection, parse_css_color},
};
use serde_json::json;
use theme::Theme;
use ui::SANS;

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_SOURCE: usize = 64 * 1024;
const DARK_TEXT: &str = "#1b1b1f";
const LIGHT_TEXT: &str = "#ededee";

#[derive(Clone, Debug)]
pub struct Diagram {
    // On the theme's `surface`, at twice its size.
    pub picture: Arc<RenderImage>,
    pub svg: Arc<Image>,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the diagram is too big")]
    TooBig,
    #[error("not a mermaid diagram")]
    NoDiagram,
    #[error("the diagram shows an image from elsewhere")]
    ExternalImage,
    #[error("the renderer panicked")]
    Panicked,
    #[error("invalid theme: {0}")]
    Theme(#[from] ThemeError),
    #[error("{0}")]
    Render(String),
}

// Blocking: a few milliseconds, more the first time, when the system's fonts are read.
pub fn render(source: &str, theme: &Theme, fonts: &SvgRenderer) -> Result<Diagram, Error> {
    if source.len() > MAX_SOURCE {
        return Err(Error::TooBig);
    }
    catch_unwind(AssertUnwindSafe(|| draw(source, theme, fonts))).unwrap_or(Err(Error::Panicked))
}

fn draw(source: &str, theme: &Theme, fonts: &SvgRenderer) -> Result<Diagram, Error> {
    let measurer = fonts.clone();
    let environment =
        SvgEnvironment::deterministic().with_line_width_measurer(move |text, style| {
            let font = SvgTextFont {
                family: style.font_family.as_deref().unwrap_or(SANS),
                size: style.font_size as f32,
                weight: style.font_weight.as_deref().unwrap_or("400"),
                style: style.font_style.as_deref().unwrap_or("normal"),
            };
            (measurer.measure_text_width(text, &font).ok()).map(f64::from)
        });
    let request = SvgRequest::default()
        .with_environment(environment)
        .with_native_theme(selection(theme)?);
    let source = &readable(source);
    // Reads the system's fonts the first time, which can take longer than `TIMEOUT` on its own.
    let font = SvgTextFont {
        family: SANS,
        size: 16.,
        weight: "400",
        style: "normal",
    };
    fonts.measure_text_width("a", &font).ok();
    let control = OperationControl::new().with_deadline(TIMEOUT);
    // Mermaid's newer look, the default of the other renderer below, puts shadows under boxes.
    let look = MermaidConfig::from_value(json!({ "look": "classic" }));
    let renderer = (Renderer::builder().with_site_config(look).build())
        .map_err(|error| Error::Render(error.to_string()))?;
    let ask = |request: SvgRequest| {
        let request = RenderRequest::svg(source, control.clone(), request);
        match renderer.render(request) {
            Ok(RenderOutput::Svg(Some(output))) => Ok(output),
            Ok(_) => Err(Error::NoDiagram),
            Err(error) => Err(Error::Render(error.to_string())),
        }
    };
    let mut output = ask(request.clone())?;
    // What merman's compact renderer can't draw comes from its other one, with HTML labels, which
    // GPUI wouldn't show.
    if output.output_profile() == SvgOutputProfile::MermaidV12Parity {
        let request = request
            .with_output_profile(SvgOutputProfile::MermaidV12Parity)
            .with_pipeline(SvgPipeline::resvg_safe());
        output = ask(request)?;
    }
    // The defaults, which merman sets on the root. usvg can't read them and warns for every text.
    let svg = &(output.svg()).replacen("letter-spacing:normal;word-spacing:normal;", "", 1);
    if svg.contains("<image") || svg.contains("<feImage") {
        return Err(Error::ExternalImage);
    }
    let picture = (fonts.render_single_frame(svg.as_bytes(), 1.))
        .map_err(|error| Error::Render(error.to_string()))?;
    let size = picture.size(0);
    Ok(Diagram {
        picture,
        svg: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.as_bytes().to_vec())),
        width: size.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
        height: size.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
    })
}

// Agents often fill a node and leave its text to the theme, whose light text can't be read on a
// pastel, nor its dark text on a deep color.
fn readable(source: &str) -> String {
    let lines: Vec<_> = (source.lines())
        .map(|line| match text_color(line) {
            Some(color) => {
                let styles = line.trim_end().trim_end_matches(';').trim_end();
                format!("{styles},color:{color}").into()
            }
            None => Cow::Borrowed(line),
        })
        .collect();
    lines.join("\n")
}

fn text_color(line: &str) -> Option<&'static str> {
    let (statement, rest) = line.trim_start().split_once(char::is_whitespace)?;
    if !matches!(statement, "style" | "classDef") {
        return None;
    }
    let (_, styles) = rest.trim_start().split_once(char::is_whitespace)?;
    let styles = styles.trim_end().trim_end_matches(';');
    let value = |name: &str| {
        (styles.split(','))
            .filter_map(|style| style.split_once(':'))
            .find_map(|(key, value)| (key.trim() == name).then_some(value.trim()))
    };
    if value("color").is_some() {
        return None;
    }
    let fill = parse_css_color(value("fill")?)?;
    if fill.channels()[3] < u8::MAX {
        return None;
    }
    let contrast = |color: &str| Color::parse(color).map_or(0., |color| color.contrast(fill));
    match contrast(DARK_TEXT) > contrast(LIGHT_TEXT) {
        true => Some(DARK_TEXT),
        false => Some(LIGHT_TEXT),
    }
}

fn selection(theme: &Theme) -> Result<ThemeSelection, ThemeError> {
    let (colors, syntax) = (&theme.colors, &theme.syntax);
    let dark = colors.bg.l < 0.5;
    let series = [
        syntax.function,
        syntax.string,
        syntax.keyword,
        syntax.number,
        syntax.constant,
        syntax.property,
        syntax.r#type,
        syntax.tag,
    ];
    let fills = series.map(|color| hex(mix(colors.surface, color, 0.28)));
    let layer = json!({
        "seed": {
            "canvas": hex(colors.surface),
            "surface": hex(colors.hover),
            "ink": hex(colors.text),
            "accent": hex(colors.info),
            "callout": hex(mix(colors.surface, colors.warning, 0.16)),
            "info": hex(colors.info),
            "success": hex(colors.success),
            "warn": hex(colors.warning),
            "danger": hex(colors.danger),
        },
        "roles": {
            "surface.container": hex(colors.raised),
            "stroke.border": hex(mix(colors.border, colors.muted, 0.5)),
            "stroke.connector": hex(colors.muted),
            "text.title": hex(colors.text),
            "text.muted": hex(colors.muted),
            "text.callout": hex(colors.text),
        },
        "data": { "ink": series.map(hex), "fill": fills, "fill_ink": hex(colors.text) },
    });
    let appearance = if dark { "dark" } else { "light" };
    let document = json!({
        "schema_version": 2,
        "default_appearance": appearance,
        "typography": {
            "sans": [SANS, "sans-serif"],
            // GPUI has no Geist Mono for the text in SVGs.
            "mono": [SANS, "sans-serif"],
            "body_family": "sans",
            "title_family": "sans",
            "code_family": "mono",
            "base_size_px": 14,
            "title_weight": 600,
            "label_weight": 400,
        },
        "form": {
            "radius": 6,
            "container_radius": 8,
            "stroke_width": 1,
            "connector_width": 1.25,
            "edge_style": "curved",
            "marker_style": "filled",
            "chart": { "gridlines": true, "bar_radius": 3, "line_markers": true },
        },
        "appearances": { appearance: layer },
    });
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let compiled =
        ThemeCompiler::new().compile_json(document.to_string().as_bytes(), Some(appearance))?;
    Ok(ThemeSelection::compiled(compiled))
}

fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let mix = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: 1.,
    }
    .into()
}

fn hex(color: Hsla) -> String {
    let color = Rgba::from(color);
    let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(source: &str, theme: &str) -> Result<Diagram, Error> {
        let theme = Theme::builtin(theme).unwrap();
        render(source, &theme, &SvgRenderer::new(Arc::new(())))
    }

    #[test]
    fn common_diagrams_are_drawn_in_every_theme() {
        let sources = [
            "graph TD\nA[One] --> B{Two}\nB -->|yes| C((Three))",
            "sequenceDiagram\nA->>B: Hi\nB-->>A: Hello",
            "classDiagram\nclass A {\n+int id\n}\nA <|-- B",
            "stateDiagram-v2\n[*] --> A\nA --> [*]",
            "erDiagram\nA ||--o{ B : has",
            "gantt\ndateFormat YYYY-MM-DD\nsection S\nBuild :a, 2026-01-01, 3d",
            "pie\n\"A\" : 1\n\"B\" : 2",
            "mindmap\n  root\n    A",
            "gitGraph\ncommit\nbranch b\ncommit",
        ];
        for theme in theme::builtin_names() {
            for source in sources {
                let diagram = draw(source, theme).unwrap_or_else(|e| panic!("{source}: {e}"));
                assert!(diagram.width > 1. && diagram.height > 1.);
                let svg = String::from_utf8_lossy(diagram.svg.bytes()).into_owned();
                assert!(!svg.contains("-spacing:normal"), "usvg warns: {source}");
            }
        }
    }

    #[test]
    fn what_the_compact_renderer_rejects_is_drawn_by_the_other() {
        let sources = [
            "sequenceDiagram\nA-xB: lost\nB--xA: lost too",
            "sequenceDiagram\nA-)B: later",
            "sequenceDiagram\nactor A\nbox Group\nparticipant B\nend\nA->>B: Hi",
            "sequenceDiagram\nA->>B: Hi\ncreate participant C\nB->>C: Go\ndestroy C\nC-xB: Done",
        ];
        for source in sources {
            let diagram = draw(source, "dark").unwrap_or_else(|e| panic!("{source}: {e}"));
            let svg = String::from_utf8_lossy(diagram.svg.bytes()).into_owned();
            assert!(!svg.contains("foreignObject"), "{source}");
            assert!(!svg.contains("-spacing:normal"), "usvg warns: {source}");
        }
    }

    #[test]
    fn what_isnt_a_diagram_is_an_error() {
        assert!(matches!(
            draw("hello", "dark"),
            Err(Error::NoDiagram) | Err(Error::Render(_))
        ));
        assert!(draw("graph TD\nA[open --> B", "dark").is_err());
        let long = "a".repeat(MAX_SOURCE + 1);
        assert!(matches!(draw(&long, "dark"), Err(Error::TooBig)));
    }

    #[test]
    fn images_from_elsewhere_are_never_drawn() {
        let source = "flowchart TD\nA@{ img: \"//host/share/a.png\", label: \"a\" } --> B";
        assert!(draw(source, "dark").is_err());
    }

    #[test]
    fn filled_nodes_get_text_that_can_be_read() {
        let source = "graph TD\n  style A fill:#f9f,stroke:#333;\nclassDef b fill:#123\n\
            style C fill:#fff,color:red\nstyle D stroke:#333\nA[style it fill:#fff] --> B";
        let expected = "graph TD\n  style A fill:#f9f,stroke:#333,color:#1b1b1f\n\
            classDef b fill:#123,color:#ededee\n\
            style C fill:#fff,color:red\nstyle D stroke:#333\nA[style it fill:#fff] --> B";
        assert_eq!(readable(source), expected);
    }
}
