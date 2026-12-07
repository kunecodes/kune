use std::{fmt::Write as _, fs, path::PathBuf};

use kune_proto::{HarnessInfo, Model, ModelChoice, PermissionMode, Thread, ThreadEvent};
use ts_rs::{Config, TS};

// Regenerates the TypeScript types in `packages/shared/src/proto` (`bun desktop proto`).
#[test]
fn export_bindings() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../packages/shared/src/proto");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    let cfg = Config::new().with_out_dir(&dir).with_large_int("number");

    HarnessInfo::export_all(&cfg).unwrap();
    Model::export_all(&cfg).unwrap();
    ModelChoice::export_all(&cfg).unwrap();
    PermissionMode::export_all(&cfg).unwrap();
    Thread::export_all(&cfg).unwrap();
    ThreadEvent::export_all(&cfg).unwrap();

    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| name.ends_with(".ts"))
        .collect();
    names.sort();

    let mut index = String::new();
    for name in names {
        writeln!(
            index,
            "export type * from \"./{}\";",
            name.trim_end_matches(".ts")
        )
        .unwrap();
    }
    fs::write(dir.join("index.ts"), index).unwrap();
}
