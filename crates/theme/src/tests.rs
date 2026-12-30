use std::{fs, path::Path, time::Duration};

use gpui::{SharedString, TestAppContext};
use settings::{DeviceSettings, Settings, SyncedSettings};

use super::*;

fn file(json: &str) -> ThemeFile {
    ThemeFile::parse(json).unwrap()
}

fn start(dir: &Path, cx: &mut TestAppContext) {
    cx.update(|cx| {
        settings::init_in_memory(SyncedSettings::default(), DeviceSettings::default(), cx);
        registry::init_in(dir.to_owned(), cx);
    });
}

fn wait(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
}

#[test]
fn builtin_themes_are_readable() {
    for (id, theme) in builtins() {
        for part in [Part::Ui, Part::Syntax] {
            for key in Theme::keys(part) {
                assert!(!theme.is_faint(key), "{id}: {} is too faint", key.name);
            }
        }
    }
}

#[test]
fn every_theme_file_is_listed() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/themes");
    let files = (fs::read_dir(dir).unwrap().flatten())
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "json"));
    assert_eq!(files.count(), THEMES.len());
}

#[test]
fn guide_names_everything() {
    let guide = include_str!("guide.md");
    let keys = [Part::Ui, Part::Syntax, Part::Terminal]
        .into_iter()
        .flat_map(Theme::keys)
        .map(|key| key.name);
    for name in keys.chain(builtins().map(|(id, _)| id)) {
        assert!(guide.contains(&format!("`{name}`")), "{name} is missing");
    }
}

#[test]
fn an_empty_file_is_its_base() {
    for (id, theme) in builtins() {
        let same = ThemeFile::based_on(id, theme.name.clone());
        assert_eq!(same.resolve().unwrap(), *theme);
    }
}

#[test]
fn a_whole_file_is_its_theme() {
    for (_, theme) in builtins() {
        let whole = ThemeFile::whole(theme);
        for part in [Part::Ui, Part::Syntax, Part::Terminal] {
            for key in Theme::keys(part) {
                assert!(whole.sets(key));
                assert_eq!(
                    hex(whole.resolve().unwrap().color(key)),
                    hex(theme.color(key))
                );
            }
        }
    }
}

#[test]
fn colors_left_out_are_mixed() {
    // The base's own background and text give its other colors back, nearly.
    let same = file(r##"{ "base": "dark", "colors": { "bg": "#131315", "text": "#ededee" } }"##)
        .resolve()
        .unwrap();
    let dark = Theme::dark();
    for name in ["surface", "raised", "hover", "border", "muted"] {
        let key = ColorKey::ui(name);
        assert!(contrast(same.color(key), dark.color(key)) < 1.03, "{name}");
    }

    let mine = file(
        r##"{ "colors": { "bg": "#fff8e0", "text": "#302000", "hover": "#ff0000", "accent": "#302000" } }"##,
    );
    assert_eq!(mine.base_id(), "light");
    let theme = mine.resolve().unwrap();
    assert!(theme.is_light());
    assert_eq!(hex(theme.colors.hover), "#ff0000");
    assert_eq!(hex(theme.colors.accent_fg), "#fff8e0");
    assert!(theme.colors.surface != Theme::builtin("light").unwrap().colors.surface);
}

#[test]
fn bad_files_say_why() {
    let error = |json| match ThemeFile::parse(json) {
        Ok(file) => file.resolve().unwrap_err().to_string(),
        Err(err) => err.to_string(),
    };
    assert!(error(r#"{ "colors": { "bg": "red" } }"#).contains("colors.bg"));
    assert!(error(r#"{ "base": "nope" }"#).contains("nope"));
    assert!(error("{").contains("JSON"));
}

#[gpui::test]
fn files_come_change_break_and_go(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mine.json");
    start(dir.path(), cx);

    fs::write(&path, r##"{ "colors": { "bg": "#100000" } }"##).unwrap();
    wait(cx);
    cx.update(|cx| {
        assert_eq!(Themes::take_arrived(cx), ["user:mine"]);
        assert_eq!(custom(cx)[0].name(), "mine");
        assert_eq!(*cx.theme(), Theme::dark());
        select("user:mine", cx);
    });
    cx.update(|cx| assert_eq!(hex(cx.theme().colors.bg), "#100000"));

    fs::write(&path, r##"{ "colors": { "bg": "#20000000" } }"##).unwrap();
    wait(cx);
    cx.update(|cx| assert_eq!(hex(cx.theme().colors.bg), "#200000"));

    fs::write(&path, r##"{ "colors": "##).unwrap();
    wait(cx);
    cx.update(|cx| {
        assert!(custom(cx)[0].error.is_some());
        assert_eq!(hex(cx.theme().colors.bg), "#200000");
    });

    fs::remove_file(&path).unwrap();
    wait(cx);
    cx.update(|cx| {
        assert!(custom(cx).is_empty());
        assert_eq!(*cx.theme(), Theme::dark());
        assert_eq!(cx.settings().theme, "user:mine");
        assert!(Themes::take_arrived(cx).is_empty());
    });
}

#[gpui::test]
fn edits_show_at_once_and_are_saved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path(), cx);
    let red = parse_hex("#300000").unwrap();
    let id: SharedString = cx.update(|cx| {
        let id = duplicate("dark", cx).unwrap();
        select(&id, cx);
        edit(&id, |file| file.set(ColorKey::ui("bg"), Some(red)), cx);
        id
    });
    let path = dir.path().join("my-kune-dark.json");
    cx.update(|cx| assert_eq!(hex(cx.theme().colors.bg), "#300000"));
    assert!(!fs::read_to_string(&path).unwrap().contains("#300000"));
    wait(cx);
    assert!(fs::read_to_string(&path).unwrap().contains("#300000"));
    cx.update(|cx| {
        assert_eq!(hex(cx.theme().colors.bg), "#300000");
        assert!(Themes::take_arrived(cx).is_empty());

        assert_eq!(duplicate(&id, cx).unwrap(), "user:my-kune-dark-copy");
        let json = export(&id, cx).unwrap();
        assert_eq!(import(&json, cx).unwrap(), "user:my-kune-dark-2");
        assert!(import("{}", cx).is_err());

        // Not saved yet when it's deleted.
        let green = parse_hex("#003000");
        edit(&id, |file| file.set(ColorKey::ui("bg"), green), cx);
        let deleted = delete(&id, cx).unwrap().unwrap();
        assert_eq!(cx.settings().theme, "dark");
        assert_eq!(*cx.theme(), Theme::dark());
        assert!(!path.exists());

        restore(deleted, cx).unwrap();
        assert_eq!(cx.settings().theme, *id);
        assert_eq!(hex(cx.theme().colors.bg), "#003000");
        assert!(Themes::take_arrived(cx).is_empty());

        // Choosing another one meanwhile stands.
        let deleted = delete(&id, cx).unwrap().unwrap();
        select("sand", cx);
        restore(deleted, cx).unwrap();
        assert_eq!(cx.settings().theme, "sand");
    });
    assert!(path.exists());
}

#[gpui::test]
fn edits_keep_the_base(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path(), cx);
    cx.update(|cx| {
        let id = import(r##"{ "colors": { "bg": "#101010" } }"##, cx).unwrap();
        let white = parse_hex("#ffffff");
        edit(&id, |file| file.set(ColorKey::ui("bg"), white), cx);
        assert_eq!(custom(cx)[0].file.base_id(), "dark");
    });
}

#[gpui::test]
fn following_the_system_has_a_theme_for_each(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    start(dir.path(), cx);
    cx.update(|cx| {
        select("sand", cx);
        // The test platform is light or dark for good.
        set_match_system(true, cx);
        assert_eq!(cx.settings().light_theme, "sand");
        assert_eq!(cx.settings().dark_theme, "dark");
        select("tokyo-night", cx);
        assert_eq!(cx.settings().light_theme, "sand");
        assert_eq!(cx.settings().dark_theme, "tokyo-night");
        assert_eq!(cx.settings().theme, "sand");
    });
    cx.update(|cx| {
        let shown = find(active_id(cx), cx).unwrap();
        assert_eq!(*cx.theme(), shown);
        set_match_system(false, cx);
    });
    cx.update(|cx| assert_eq!(*cx.theme(), find(&cx.settings().theme, cx).unwrap()));
}
