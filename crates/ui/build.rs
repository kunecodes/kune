use std::{env, fmt::Write, fs, path::Path};

const ICONS: &str = "../../assets/icons";

fn main() {
    println!("cargo:rerun-if-changed={ICONS}");

    let mut names: Vec<String> = fs::read_dir(ICONS)
        .expect("assets/icons is missing")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "svg").then(|| path.file_stem()?.to_str().map(String::from))?
        })
        .collect();
    names.sort();

    let variants: Vec<(String, &str)> = names
        .iter()
        .map(|name| (variant(name), name.as_str()))
        .collect();

    let mut out = String::new();
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]\npub enum IconName {\n");
    for (variant, _) in &variants {
        writeln!(out, "    {variant},").unwrap();
    }
    out.push_str("}\n\nimpl IconName {\n    pub const ALL: &[IconName] = &[\n");
    for (variant, _) in &variants {
        writeln!(out, "        IconName::{variant},").unwrap();
    }
    out.push_str("    ];\n\n    pub const fn path(self) -> &'static str {\n        match self {\n");
    for (variant, name) in &variants {
        writeln!(
            out,
            "            IconName::{variant} => \"icons/{name}.svg\","
        )
        .unwrap();
    }
    out.push_str("        }\n    }\n}\n");

    let dest = Path::new(&env::var("OUT_DIR").unwrap()).join("icon_name.rs");
    fs::write(dest, out).unwrap();
}

fn variant(file_stem: &str) -> String {
    let variant: String = file_stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word[..1].to_ascii_uppercase() + &word[1..])
        .collect();
    assert!(
        variant.starts_with(|c: char| c.is_ascii_alphabetic()),
        "icon file name `{file_stem}.svg` must start with a letter",
    );
    variant
}
