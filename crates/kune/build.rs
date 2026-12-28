use std::{env, fs, path::PathBuf};

use resvg::{tiny_skia, usvg};

const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const ICNS_ENTRIES: [(&[u8; 4], u32); 10] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" && target_os != "macos" {
        return;
    }

    let logo = if env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        "../../assets/logo/logo.dev.svg"
    } else {
        "../../assets/logo/logo.svg"
    };
    println!("cargo:rerun-if-changed={logo}");

    let svg = fs::read(logo).expect("failed to read logo");
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("invalid logo svg");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    if target_os == "windows" {
        // `sherpa-onnx`'s libraries want the static C runtime, which debug builds don't use.
        println!("cargo:rustc-link-arg-bins=/IGNORE:4098");
        fs::write(out_dir.join("kune.png"), render(&tree, 256, 0.0)).expect("failed to write icon");
        let ico_path = out_dir.join("kune.ico");
        fs::write(&ico_path, ico(&tree)).expect("failed to write icon");
        // GPUI's Windows backend loads the window icon from resource ID 1, which `set_icon` uses.
        winresource::WindowsResource::new()
            .set_icon(ico_path.to_str().unwrap())
            .compile()
            .expect("failed to embed Windows resources");
    } else {
        // scripts/bundle.ts finds this through cargo's build-script-executed message.
        fs::write(out_dir.join("kune.icns"), icns(&tree)).expect("failed to write icon");
    }
}

fn render(tree: &usvg::Tree, size: u32, inset: f32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
    let body = size as f32 * (1.0 - 2.0 * inset);
    let scale = body / tree.size().width();
    let offset = size as f32 * inset;
    resvg::render(
        tree,
        tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, offset, offset),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().expect("failed to encode icon png")
}

fn ico(tree: &usvg::Tree) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = ICO_SIZES
        .iter()
        .map(|&size| (size, render(tree, size, 0.0)))
        .collect();

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &images {
        out.extend_from_slice(png);
    }
    out
}

fn icns(tree: &usvg::Tree) -> Vec<u8> {
    // Apple's icon grid: the shape is 824 of 1024 px, leaving a 100 px margin.
    let inset = 100.0 / 1024.0;
    let mut body = Vec::new();
    for (kind, size) in ICNS_ENTRIES {
        let png = render(tree, size, inset);
        body.extend_from_slice(kind);
        body.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&body);
    out
}
