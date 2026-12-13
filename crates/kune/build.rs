use std::{env, fs, path::PathBuf};

use resvg::{tiny_skia, usvg};

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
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
    let ico_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("kune.ico");
    fs::write(&ico_path, ico(&tree)).expect("failed to write icon");

    // GPUI's Windows backend loads the window icon from resource ID 1, which `set_icon` uses.
    winresource::WindowsResource::new()
        .set_icon(ico_path.to_str().unwrap())
        .compile()
        .expect("failed to embed Windows resources");
}

fn ico(tree: &usvg::Tree) -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = SIZES
        .iter()
        .map(|&size| {
            let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
            let scale = size as f32 / tree.size().width();
            resvg::render(
                tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            (size, pixmap.encode_png().expect("failed to encode icon png"))
        })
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
