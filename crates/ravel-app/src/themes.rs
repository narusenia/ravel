// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where theme files live, how they are read, and what happens when one
//! changes.
//!
//! Two directories, read in order: the **bundled** one that ships with the
//! installation, and the **user's** one under the global config directory
//! (`<config>/ravel/themes`). The user's is read last, so a theme that claims a
//! name the bundled set already uses replaces it rather than being ignored —
//! putting a file called `ravel.json` in your own directory is how you edit the
//! shipped theme without writing inside the application bundle.
//!
//! # Why the watch is ours
//!
//! `gpui_component::ThemeRegistry::watch_dir` would be less code and is the
//! wrong shape for three reasons, all of them the same root: it re-reads the
//! directory itself, with gpui-component's parser.
//!
//! - **Ravel's schema drops out of the path.** After the first file change the
//!   registry holds the file as gpui-component reads it, not as
//!   [`crate::theme_tokens`] derives it, so every colour Ravel models but the
//!   file omits reverts from Ravel's built-in to gpui-component's stock palette.
//! - **`RavelThemes` never updates.** Its `on_load` callback fires once, at
//!   setup, and says nothing about the reloads that follow every later change,
//!   so Ravel's own widgets keep painting the values read at startup.
//! - **It takes one directory**, and there are two.
//!
//! So the watch lives here, and a reload runs exactly the load startup ran —
//! same directories, same order, same derivation — and **replaces** the theme
//! set rather than adding to it. Replacing is what makes a deleted theme file
//! stop being worn; adding would leave it installed until the next launch.

use std::path::{Path, PathBuf};

use gpui::{App, Global, Task};
use gpui_component::ThemeRegistry;

use crate::theme_tokens::RavelThemes;

/// The user's themes directory, under the global config directory.
pub const USER_THEMES_DIR: &str = "themes";

/// How long a change is left to settle before the directories are re-read.
///
/// An editor saving a file emits several events, and the first of them can
/// arrive while the file is still half-written — reading it then would parse a
/// truncated theme, fall back for a frame, and repaint twice. The delay is
/// below the threshold where a hand-edited colour stops feeling immediate.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(120);

/// The themes directory that ships with the installation.
///
/// `None` when none of the three layouts is present, which is a broken
/// installation rather than an error worth refusing to launch over: the
/// registry keeps gpui-component's built-in themes and the appearance settings
/// fall back to them by name.
pub fn bundled_theme_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().unwrap_or_default();
    let exe_dir = exe.parent().unwrap_or(exe.as_path()).to_path_buf();
    [
        // macOS .app bundle: Contents/MacOS/../Resources/themes
        exe_dir.join("../Resources/themes"),
        // Next to binary
        exe_dir.join("assets/themes"),
        // Workspace root (cargo run)
        PathBuf::from("assets/themes"),
    ]
    .into_iter()
    .find(|path| path.is_dir())
}

/// The directories to read, in load order: bundled first, the user's last.
///
/// Both are optional and neither is created here. A user who has never written
/// a theme has no `themes` directory, which is the normal case and not
/// something to report; a platform with no config base at all
/// ([`ravel_project::paths::global_config_dir`] returning `None`) leaves the
/// bundled directory on its own.
pub fn theme_dirs() -> Vec<PathBuf> {
    theme_dirs_from(
        bundled_theme_dir().as_deref(),
        ravel_project::paths::global_config_dir().as_deref(),
    )
}

/// [`theme_dirs`] against explicit locations, which is what the tests drive.
pub fn theme_dirs_from(bundled: Option<&Path>, config_dir: Option<&Path>) -> Vec<PathBuf> {
    [
        bundled.map(Path::to_path_buf),
        config_dir.map(|dir| dir.join(USER_THEMES_DIR)),
    ]
    .into_iter()
    .flatten()
    .filter(|dir| dir.is_dir())
    .collect()
}

/// The `*.json` files in `dirs`, in load order.
///
/// Sorted within each directory, because which of two files in one directory
/// claims a name must not depend on the order the filesystem hands them back.
/// Across directories the order is `dirs`' own, and the last file to claim a
/// name keeps it (`RavelThemes::insert_file`).
pub fn theme_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in dirs {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!("failed to read themes directory {}: {e}", dir.display());
                continue;
            }
        };
        let mut in_dir: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("json")
            })
            .collect();
        in_dir.sort();
        files.append(&mut in_dir);
    }
    files
}

/// Read `dirs` and install what they hold as the themes in force.
///
/// The startup path and the reload path, which is the point: a file change
/// redoes this and nothing else, so a reloaded theme cannot differ from the one
/// a launch would have read. One malformed file costs its own themes and not
/// the others, the way it always has.
///
/// **Which theme is worn is not decided here** — that is the resolved
/// appearance, re-applied at the end because the set it resolves against has
/// just been replaced. No theme name is hardcoded on this path.
pub fn load(dirs: &[PathBuf], cx: &mut App) {
    let mut themes = RavelThemes::default();
    for path in theme_files(dirs) {
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(e) => {
                tracing::warn!("failed to read theme file {}: {e}", path.display());
                continue;
            }
        };
        // A theme file is written in Ravel's schema, and both forms of every
        // theme come out of that one parse (`theme_tokens::RavelThemes`).
        if let Err(e) = themes.insert_file(&content) {
            tracing::error!("ignored invalid theme file {}: {e}", path.display());
        }
    }

    // Hand the derived `ThemeConfig`s straight to `ThemeRegistry` — replacing
    // any previous set wholesale without a JSON round-trip so edited and
    // deleted theme files stay in lockstep with `RavelThemes` (`MED-APP-48`,
    // `LOW-APP-21`).
    if cx.has_global::<ThemeRegistry>() {
        ThemeRegistry::global_mut(cx).replace_themes(themes.derived_configs());
    }

    themes.install(cx);
    crate::app_settings::apply_resolved_appearance(cx);
}

/// Read the themes directories and keep reading them as they change.
///
/// Called once, at startup. The directories are read **synchronously** first:
/// the first frame must already wear the user's theme rather than flash a
/// default one, and the theme the settings name has to exist by the time the
/// appearance is applied.
pub fn load_and_watch(cx: &mut App) {
    let dirs = theme_dirs();
    if dirs.is_empty() {
        tracing::warn!("no themes directory found");
    }
    load(&dirs, cx);
    place_schema_beside_user_themes(&dirs);
    match watch(dirs, cx) {
        Ok(watch) => cx.set_global(watch),
        Err(e) => tracing::error!("failed to watch the themes directories: {e}"),
    }
}

/// The schema file a user theme's `"$schema": "./ravel.schema.json"` resolves to.
const SCHEMA_FILE: &str = "ravel.schema.json";

/// Put a copy of the shipped schema beside the user's own theme files.
///
/// `docs/dev/write-a-theme.md` tells a theme author to write
/// `"$schema": "./ravel.schema.json"`, and that path resolves **next to the
/// theme file** — so a theme in the user's directory needs the schema there
/// rather than in the bundle. Without the copy the reference dangles, which is
/// worse than no `$schema` at all: an editor reports the missing schema as an
/// error instead of quietly offering no completion.
///
/// Only writes into a directory the user already has, never creates one, and
/// only when the content differs — so it is a no-op on every launch after the
/// first, and on the bundle (the first entry, which already holds the file).
/// A failure is logged and nothing else: a theme still loads without its
/// schema, and refusing to start over an editor convenience would be absurd.
fn place_schema_beside_user_themes(dirs: &[PathBuf]) {
    let Some(shipped) = dirs.first().map(|bundled| bundled.join(SCHEMA_FILE)) else {
        return;
    };
    let Ok(content) = std::fs::read(&shipped) else {
        // Not shipped beside the themes (a partial install, or a layout this
        // function does not know); nothing to copy.
        return;
    };
    for dir in dirs.iter().skip(1) {
        let target = dir.join(SCHEMA_FILE);
        if std::fs::read(&target).is_ok_and(|existing| existing == content) {
            continue;
        }
        if let Err(e) = std::fs::write(&target, &content) {
            tracing::warn!(
                "could not put {} beside {}: {e}",
                SCHEMA_FILE,
                dir.display()
            );
        }
    }
}

/// The live watch on the themes directories.
///
/// A `Global` because both halves die when they are dropped — a dropped
/// `RecommendedWatcher` stops delivering events and a dropped [`Task`] cancels
/// the loop that drains them, both silently — and the watch has to last as long
/// as the application does.
struct ThemeWatch {
    _watcher: notify::RecommendedWatcher,
    _drain: Task<()>,
}

impl Global for ThemeWatch {}

/// Watch `dirs` and reload them on every change.
fn watch(dirs: Vec<PathBuf>, cx: &mut App) -> anyhow::Result<ThemeWatch> {
    use notify::Watcher as _;

    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(
            event.kind,
            notify::EventKind::Create(_)
                | notify::EventKind::Modify(_)
                | notify::EventKind::Remove(_)
        ) {
            // The receiver is gone once the watch is dropped, and then there is
            // nothing to report to.
            let _ = tx.unbounded_send(());
        }
    })?;
    for dir in &dirs {
        // Not recursive: theme files sit directly in the directory, and a
        // recursive watch would wake on anything a user parked in a subfolder.
        watcher.watch(dir, notify::RecursiveMode::NonRecursive)?;
    }

    let drain = cx.spawn(async move |cx| {
        use futures::StreamExt as _;

        while rx.next().await.is_some() {
            cx.background_executor().timer(SETTLE).await;
            // Everything that arrived while the change settled is the same
            // reload, so it is dropped rather than queued behind this one.
            while rx.try_recv().is_ok() {}
            cx.update(|cx| load(&dirs, cx));
        }
    });

    Ok(ThemeWatch {
        _watcher: watcher,
        _drain: drain,
    })
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use ravel_widgets::tokens::{self, Colors, hex_color_string};

    use super::*;

    /// The `$schema` the doc tells a theme author to write is relative to the
    /// theme file, so a user theme needs the schema in *its* directory.
    #[test]
    fn the_schema_lands_beside_a_user_theme() {
        let bundled = tempfile::tempdir().expect("a bundled directory");
        let user = tempfile::tempdir().expect("a user directory");
        std::fs::write(bundled.path().join(SCHEMA_FILE), b"{\"schema\": 1}").expect("shipped");

        let dirs = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];
        place_schema_beside_user_themes(&dirs);

        assert_eq!(
            std::fs::read(user.path().join(SCHEMA_FILE)).expect("the copy"),
            b"{\"schema\": 1}",
            "a user theme's ./ravel.schema.json would dangle"
        );
    }

    /// It writes into a directory that is already there and never makes one:
    /// `theme_dirs` only returns existing directories, and a schema is not a
    /// reason to start creating them.
    #[test]
    fn a_missing_user_directory_is_not_created_for_the_schema() {
        let bundled = tempfile::tempdir().expect("a bundled directory");
        std::fs::write(bundled.path().join(SCHEMA_FILE), b"{}").expect("shipped");
        let absent = bundled.path().join("not-there");

        place_schema_beside_user_themes(&[bundled.path().to_path_buf(), absent.clone()]);

        assert!(!absent.exists(), "the directory was created");
    }

    /// A theme file naming one theme and setting one colour.
    fn theme_file(name: &str, primary: &str) -> String {
        format!(
            r##"{{"name": "Set", "themes": [
                 {{"name": "{name}", "mode": "dark", "colors": {{"primary.background": "{primary}"}}}}
               ]}}"##
        )
    }

    /// The two directories a launch reads, both populated.
    fn dirs(bundled: &Path, config: &Path) -> Vec<PathBuf> {
        std::fs::create_dir_all(config.join(USER_THEMES_DIR)).unwrap();
        theme_dirs_from(Some(bundled), Some(config))
    }

    fn user_dir(config: &Path) -> PathBuf {
        config.join(USER_THEMES_DIR)
    }

    /// The Ravel form of a loaded theme's `primary`.
    fn primary(name: &str, cx: &mut TestAppContext) -> Option<gpui::Hsla> {
        cx.update(|cx| {
            crate::theme_tokens::apply_ravel_theme(name, tokens::ThemeMode::Dark, cx);
            Some(ravel_widgets::ActiveTokens::tokens(&*cx).colors.primary)
        })
    }

    #[test]
    fn a_platform_without_a_config_directory_reads_the_bundled_themes_only() {
        let bundled = tempfile::tempdir().unwrap();
        // `dirs::config_dir()` is documented to return `None` — a headless
        // environment with no `HOME` is the case Ravel still has to launch in.
        assert_eq!(
            theme_dirs_from(Some(bundled.path()), None),
            vec![bundled.path().to_path_buf()],
        );
        // And a config directory that exists but holds no `themes` yet is the
        // normal case, not an error: nothing is created for it.
        let config = tempfile::tempdir().unwrap();
        assert_eq!(
            theme_dirs_from(Some(bundled.path()), Some(config.path())),
            vec![bundled.path().to_path_buf()],
        );
        assert!(!user_dir(config.path()).exists(), "nothing was created");
    }

    #[gpui::test]
    fn a_user_theme_replaces_the_bundled_one_of_the_same_name(cx: &mut TestAppContext) {
        let bundled = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        std::fs::write(
            bundled.path().join("ravel.json"),
            theme_file("Ravel Dark", "#010203"),
        )
        .unwrap();
        let dirs = dirs(bundled.path(), config.path());
        std::fs::write(
            user_dir(config.path()).join("mine.json"),
            theme_file("Ravel Dark", "#040506"),
        )
        .unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
        });

        assert_eq!(
            primary("Ravel Dark", cx),
            Some(tokens::parse_hex_color("#040506").unwrap()),
            "the user's directory is read last and keeps the name",
        );
    }

    #[gpui::test]
    fn a_reload_derives_the_edited_file_through_ravels_schema(cx: &mut TestAppContext) {
        let bundled = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let dirs = dirs(bundled.path(), config.path());
        let path = user_dir(config.path()).join("mine.json");
        std::fs::write(&path, theme_file("Mine", "#010203")).unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
        });
        assert_eq!(
            primary("Mine", cx),
            Some(tokens::parse_hex_color("#010203").unwrap()),
        );

        // The edit a user makes with the settings dialog open.
        std::fs::write(&path, theme_file("Mine", "#0A0B0C")).unwrap();
        cx.update(|cx| load(&dirs, cx));

        assert_eq!(
            primary("Mine", cx),
            Some(tokens::parse_hex_color("#0A0B0C").unwrap()),
            "a reload updates the Ravel form, not only the registry's",
        );
        // And the derived form is still derived: the file sets `primary` and
        // nothing else, so every other colour has to be Ravel's built-in rather
        // than gpui-component's stock palette. Borrowing the registry's own
        // reload is exactly what would break this.
        cx.update(|cx| {
            let themes = cx.global::<RavelThemes>();
            let config = themes
                .config("Mine", tokens::ThemeMode::Dark)
                .expect("the theme is loaded");
            assert_eq!(
                config.colors.background.as_deref(),
                Some(hex_color_string(Colors::dark().background).as_str()),
                "an omitted colour is Ravel's built-in after a reload",
            );
        });
    }

    #[gpui::test]
    fn an_edited_theme_is_worn_without_a_relaunch(cx: &mut TestAppContext) {
        let config = tempfile::tempdir().unwrap();
        let dirs = dirs(config.path(), config.path());
        let path = user_dir(config.path()).join("mine.json");
        std::fs::write(&path, theme_file("Mine", "#010203")).unwrap();
        let settings = config.path().join("settings.toml");
        std::fs::write(
            &settings,
            "[appearance]\ntheme_mode = \"dark\"\ndark_theme = \"Mine\"\n",
        )
        .unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
            crate::app_settings::install(
                crate::app_settings::read_global_settings_at(Some(settings.clone())),
                cx,
            );
        });
        assert_eq!(
            cx.update(|cx| gpui_component::Theme::global(cx).colors.primary),
            tokens::parse_hex_color("#010203").unwrap(),
        );

        // The whole point of owning the watch: the reload re-applies the
        // appearance, so the colour the next frame is painted with is the one
        // in the file rather than the one read at startup.
        std::fs::write(&path, theme_file("Mine", "#0A0B0C")).unwrap();
        cx.update(|cx| load(&dirs, cx));

        assert_eq!(
            cx.update(|cx| gpui_component::Theme::global(cx).colors.primary),
            tokens::parse_hex_color("#0A0B0C").unwrap(),
            "the borrowed components repaint from the edited file too",
        );
        assert_eq!(
            primary("Mine", cx),
            Some(tokens::parse_hex_color("#0A0B0C").unwrap()),
        );
    }

    #[gpui::test]
    fn deleting_the_worn_theme_falls_back_on_both_halves(cx: &mut TestAppContext) {
        let config = tempfile::tempdir().unwrap();
        let dirs = dirs(config.path(), config.path());
        // A bundled theme under the name an unset setting resolves to, so the
        // fallback has somewhere to land.
        std::fs::write(
            config.path().join("ravel.json"),
            theme_file(ravel_project::settings::DEFAULT_DARK_THEME, "#111213"),
        )
        .unwrap();
        let mine = user_dir(config.path()).join("mine.json");
        std::fs::write(&mine, theme_file("Mine", "#010203")).unwrap();
        let settings = config.path().join("settings.toml");
        std::fs::write(
            &settings,
            "[appearance]\ntheme_mode = \"dark\"\ndark_theme = \"Mine\"\n",
        )
        .unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
            crate::app_settings::install(
                crate::app_settings::read_global_settings_at(Some(settings.clone())),
                cx,
            );
        });

        std::fs::remove_file(&mine).unwrap();
        cx.update(|cx| load(&dirs, cx));

        // `ThemeRegistry` still holds the copy it was handed at startup and has
        // no way to drop it, so without the Ravel set being the authority the
        // borrowed components would keep painting `#010203` while Ravel's own
        // widgets fell back — one window, two palettes.
        let bundled = tokens::parse_hex_color("#111213").unwrap();
        assert_eq!(
            cx.update(|cx| gpui_component::Theme::global(cx).colors.primary),
            bundled,
            "the borrowed half falls back to the bundled theme",
        );
        // Read as the appearance left it — `apply_resolved_appearance` takes the
        // name back off `Theme`, so both halves name the same theme.
        assert_eq!(
            cx.update(|cx| ravel_widgets::ActiveTokens::tokens(&*cx).colors.primary),
            bundled,
            "and so does Ravel's own half",
        );
    }

    #[gpui::test]
    fn a_deleted_theme_file_takes_its_themes_with_it(cx: &mut TestAppContext) {
        let bundled = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let dirs = dirs(bundled.path(), config.path());
        let kept = user_dir(config.path()).join("kept.json");
        let gone = user_dir(config.path()).join("gone.json");
        std::fs::write(&kept, theme_file("Kept", "#010203")).unwrap();
        std::fs::write(&gone, theme_file("Gone", "#040506")).unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
        });
        cx.update(|cx| {
            assert!(
                cx.global::<RavelThemes>()
                    .config("Gone", tokens::ThemeMode::Dark)
                    .is_some()
            )
        });

        std::fs::remove_file(&gone).unwrap();
        cx.update(|cx| load(&dirs, cx));

        cx.update(|cx| {
            let themes = cx.global::<RavelThemes>();
            assert!(
                themes.config("Gone", tokens::ThemeMode::Dark).is_none(),
                "a reload rebuilds the set rather than adding to it",
            );
            assert!(
                themes.config("Kept", tokens::ThemeMode::Dark).is_some(),
                "and keeps what is still on disk",
            );
            let registry = ThemeRegistry::global(cx);
            assert!(
                !registry.themes().contains_key("Gone"),
                "ThemeRegistry must drop themes removed from disk on reload",
            );
            assert!(
                registry.themes().contains_key("Kept"),
                "ThemeRegistry must retain themes still on disk",
            );
        });
    }

    /// `LOW-APP-21`: editing a theme file whose theme sets `"is_default": true`
    /// twice must update both `ThemeRegistry` and `ActiveTokens` both times.
    #[gpui::test]
    fn an_is_default_theme_updates_across_two_consecutive_edits(cx: &mut TestAppContext) {
        let config = tempfile::tempdir().unwrap();
        let dirs = dirs(config.path(), config.path());
        let path = user_dir(config.path()).join("ravel.json");
        let make = |primary: &str| {
            format!(
                r#"{{"name":"Ravel","themes":[{{"name":"Ravel Dark","mode":"dark","is_default":true,"colors":{{"primary.background":"{primary}"}}}}]}}"#
            )
        };
        std::fs::write(&path, make("#010203")).unwrap();
        let settings = config.path().join("settings.toml");
        std::fs::write(
            &settings,
            "[appearance]\ntheme_mode = \"dark\"\ndark_theme = \"Ravel Dark\"\n",
        )
        .unwrap();

        cx.update(|cx| {
            gpui_component::init(cx);
            load(&dirs, cx);
            crate::app_settings::install(
                crate::app_settings::read_global_settings_at(Some(settings.clone())),
                cx,
            );
        });

        for expected_hex in ["#0A0B0C", "#1A2B3C"] {
            std::fs::write(&path, make(expected_hex)).unwrap();
            cx.update(|cx| load(&dirs, cx));
            let expected = tokens::parse_hex_color(expected_hex).unwrap();
            assert_eq!(
                cx.update(|cx| gpui_component::Theme::global(cx).colors.primary),
                expected,
                "gpui-component Theme must update on every edit of an is_default theme"
            );
            assert_eq!(
                cx.update(|cx| ravel_widgets::ActiveTokens::tokens(&*cx).colors.primary),
                expected,
                "Ravel active tokens must update on every edit of an is_default theme"
            );
            assert_eq!(
                cx.update(|cx| ThemeRegistry::global(cx).themes()["Ravel Dark"]
                    .colors
                    .primary
                    .clone()),
                Some(expected_hex.into()),
                "ThemeRegistry itself must hold the latest derived config"
            );
        }
    }
}
