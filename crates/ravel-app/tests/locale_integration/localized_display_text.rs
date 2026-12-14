// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Locale coverage for the display strings the headless crates emit as keys.
//!
//! `ravel-ui` has no i18n dependency, so a Properties row that names a state
//! ("Null") or swallows a number ("300 frames"), and a Timeline channel row
//! named by a word ("Value"), travel as locale keys and are resolved by the
//! host. Two things have to hold and neither is visible from one crate alone:
//! the *stored* value must not depend on the active locale, and the
//! *displayed* value must be translated rather than showing a raw key.
//!
//! The lib unit tests run with an empty i18n store — initializing the global
//! store there would leak into every other test of that binary — so this
//! coverage lives in its own binary with the real catalogs loaded.

use crate::TEST_LOCK;
use ravel_app::panels::properties::{enum_option_label, enum_row_label, read_only_value};
use ravel_app::panels::timeline::channel_name_label;
use ravel_app::panels::viewer::resolution_label;
use ravel_core::color::DisplayChannel;
use ravel_core::composition::{Composition, Layer};
use ravel_core::eval::EvalContext;
use ravel_core::graph::{Graph, Node};
use ravel_core::id::{CompId, DataTypeId, LayerId, NodeId};
use ravel_core::network::{NET_OUT_TYPE_KEY, PORT_FRAME};
use ravel_core::types::FrameRate;
use ravel_ui::command::CommandId;
use ravel_ui::keyframes::{CHANNEL_VALUE, property_rows};
use ravel_ui::panels::viewer::{
    PlaybackStatusInputs, ViewerResolution, display_channel_from_command,
    display_channel_label_key, playback_status_text,
};
use ravel_ui::properties::layer::{
    DURATION_FRAMES, PARENT_NONE, SOURCE_AUDIO, SOURCE_NETWORK, SOURCE_NULL, sections_for_layer,
};
use ravel_ui::properties::{PropertyField, split_counted_value};

fn init_i18n() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/locales");
    ravel_i18n::init(&dir, "en").expect("the shipped locale catalogs load");
}

fn ctx() -> EvalContext {
    EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080))
}

fn comp() -> Composition {
    Composition::new(
        CompId::new(1),
        "Comp",
        (1920, 1080),
        FrameRate::new(30, 1),
        300,
    )
}

/// A layer with a frame output, visible from frame 0 to 300.
fn network_layer() -> Layer {
    let out = Node::new(NodeId::new(1), NET_OUT_TYPE_KEY)
        .with_input(PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
    let network = Graph::new().add_node(out).expect("out node");
    Layer::new(LayerId::new(1), "Test Layer", network).with_time(0, 0, 300)
}

fn read_only(layer: &Layer, section: &str, key: &str) -> String {
    let sections = sections_for_layer(layer, &comp(), &ctx(), None);
    let section = sections
        .iter()
        .find(|s| s.title == section)
        .unwrap_or_else(|| panic!("{section} missing"));
    match section.fields.iter().find(|f| f.key() == key) {
        Some(PropertyField::ReadOnly { value, .. }) => value.clone(),
        _ => panic!("{key} is not a read-only row"),
    }
}

/// What the section carries is the same string in every locale: the source
/// kind and the duration are stored as locale keys, so switching language
/// cannot change a comparison, a persisted value, or an edit.
#[test]
fn property_row_values_do_not_depend_on_the_locale() {
    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();
    let layer = network_layer();

    let mut seen = Vec::new();
    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        seen.push((
            read_only(&layer, "properties.section.layer", "source"),
            read_only(&layer, "properties.section.timing", "duration"),
        ));
    }
    assert_eq!(seen[0], seen[1], "the stored rows followed the locale");
    assert_eq!(
        split_counted_value(&seen[0].0),
        Some((SOURCE_NETWORK, "1")),
        "the source row is a locale key plus its node count"
    );
    assert_eq!(
        split_counted_value(&seen[0].1),
        Some((DURATION_FRAMES, "300")),
        "the duration row is a locale key plus its frame count"
    );
}

/// The displayed text is translated and carries the count, in both shipped
/// locales — a missing key would surface `properties.value.*` in the panel.
#[test]
fn property_rows_display_translated_text_with_their_count() {
    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();
    let layer = network_layer();
    let source = read_only(&layer, "properties.section.layer", "source");
    let duration = read_only(&layer, "properties.section.timing", "duration");

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        for (value, count) in [(&source, "1"), (&duration, "300")] {
            let shown = read_only_value(value);
            assert!(
                shown.contains(count),
                "{locale}: the count is missing from {shown}"
            );
            assert!(
                !shown.contains("{count}") && !shown.starts_with("properties."),
                "{locale}: unresolved phrase {shown}"
            );
        }
    }

    ravel_i18n::set_locale("en").expect("en catalog is shipped");
    assert_eq!(read_only_value(&source), "Network (1 node)");
    assert_eq!(read_only_value(&duration), "300 frames");
    assert_eq!(read_only_value(SOURCE_NULL), "Null");
    assert_eq!(read_only_value(SOURCE_AUDIO), "Audio");
    ravel_i18n::set_locale("ja").expect("ja catalog is shipped");
    assert_ne!(
        read_only_value(&duration),
        "300 frames",
        "the Japanese catalog is not reaching the display boundary"
    );
}

/// A dropdown option carries its own label, and only a **fixed** one — a
/// label equal to its value — is a locale key. A declared label is the
/// document's own text and must reach the screen verbatim: a layer named
/// after a locale key would otherwise be renamed by the display boundary.
#[test]
fn enum_options_translate_state_words_and_never_a_declared_label() {
    use ravel_core::registry::ParamOption;

    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();
    ravel_i18n::set_locale("en").expect("en catalog is shipped");

    assert_eq!(
        enum_option_label(&ParamOption::fixed(PARENT_NONE)),
        "(none)",
        "the Parent picker's state word is a key and translates"
    );
    assert_eq!(
        enum_option_label(&ParamOption::fixed("Normal")),
        "Normal",
        "a fixed option that is not a key passes through"
    );
    assert_eq!(
        enum_option_label(&ParamOption::new("3", PARENT_NONE)),
        PARENT_NONE,
        "a declared label is user text, even when it spells a locale key"
    );
    assert_eq!(
        enum_option_label(&ParamOption::new("3", "1. Background")),
        "1. Background"
    );

    ravel_i18n::set_locale("ja").expect("ja catalog is shipped");
    assert_ne!(
        enum_option_label(&ParamOption::fixed(PARENT_NONE)),
        "(none)",
        "the Japanese catalog is not reaching the display boundary"
    );
    assert_eq!(
        enum_option_label(&ParamOption::new("3", PARENT_NONE)),
        PARENT_NONE,
        "and the declared label is still not translated"
    );
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// The reason a contextual row shows instead of an empty dropdown is a locale
/// key from `ravel-ui`, so it has to come out of the display boundary as a
/// sentence in both catalogs — never as `properties.value.*`.
///
/// One per `ContextualKind`, and every one of them has to be in both
/// catalogs: `no_candidates_reason` is an exhaustive match, so a kind added
/// without its two lines of locale data would put a raw key on screen.
#[test]
fn every_contextual_row_reason_is_translated_not_shown_as_a_key() {
    use ravel_ui::properties::node::{NO_LAYER_OUTPUT_PORTS, NO_SIBLING_LAYERS};

    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("the catalog is shipped");
        for reason in [NO_SIBLING_LAYERS, NO_LAYER_OUTPUT_PORTS] {
            let shown = read_only_value(reason);
            assert_ne!(shown, reason, "{locale} shows the raw key");
            assert!(
                !shown.starts_with("properties."),
                "{locale} shows a key: {shown}"
            );
        }
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// The row's current value reads as the label of the option carrying it, and
/// a value no option carries reads as itself — never as nothing. A document
/// that travelled (a layer reference copied into another project, a file that
/// lost the stream it named) holds exactly such a value, and a blank row
/// would claim the parameter has none.
#[test]
fn an_enum_row_names_a_value_its_options_do_not_carry() {
    use ravel_core::registry::ParamOption;

    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();
    ravel_i18n::set_locale("en").expect("en catalog is shipped");

    let options = [
        ParamOption::fixed(PARENT_NONE),
        ParamOption::new("3", "1. Background"),
    ];
    assert_eq!(
        enum_row_label(&options, "3"),
        "1. Background",
        "the stored value reads as its option's label"
    );
    assert_eq!(
        enum_row_label(&options, PARENT_NONE),
        "(none)",
        "and a state word still translates"
    );
    assert_eq!(
        enum_row_label(&options, "404"),
        "404",
        "a value no option carries is shown verbatim, not blank"
    );
    assert_eq!(
        enum_row_label(&[], "3"),
        "3",
        "an empty option list names the value too"
    );
}

fn registry() -> ravel_core::registry::NodeRegistry {
    let mut reg = ravel_core::registry::NodeRegistry::new();
    ravel_nodes::builtin::register_builtins(&mut reg);
    reg
}

/// Channel rows: a word is a key and translates, an axis letter is notation
/// and passes through unchanged in every locale
/// (`docs/specifications/ui/timeline.md`).
#[test]
fn channel_names_translate_words_and_keep_axis_letters() {
    let _lock = TEST_LOCK.lock().unwrap();
    init_i18n();
    let rows = property_rows(&network_layer(), &registry());
    let position = rows
        .iter()
        .find(|row| row.channel_names.len() == 2)
        .expect("the Position group has two components");

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        assert_eq!(
            position.channel_names,
            ["X", "Y"],
            "{locale}: axis letters are not stored per locale"
        );
        assert_eq!(channel_name_label("X"), "X", "{locale}: X was translated");
        assert_eq!(channel_name_label("Y"), "Y", "{locale}: Y was translated");
        for channel in ["R", "G", "B", "A"] {
            assert_eq!(
                channel_name_label(channel),
                channel,
                "{locale}: {channel} was translated"
            );
        }
        let value = channel_name_label(CHANNEL_VALUE);
        assert_ne!(value, CHANNEL_VALUE, "{locale}: the raw key would be shown");
        assert!(!value.is_empty());
    }

    ravel_i18n::set_locale("en").expect("en catalog is shipped");
    assert_eq!(channel_name_label(CHANNEL_VALUE), "Value");
    assert_eq!(channel_name_label("timeline.property.rotation"), "Rotation");
    ravel_i18n::set_locale("ja").expect("ja catalog is shipped");
    assert_eq!(channel_name_label(CHANNEL_VALUE), "値");
    assert_eq!(channel_name_label("timeline.property.rotation"), "回転");
}

/// Every reason a declaration can fail to reach its parameter has its own
/// translated sentence in **both** catalogs (REQ-PROJ-006, EXPO-5).
///
/// Nothing else enforces this: `ravel-ui` emits a locale key per
/// `BindingIssueReason` and the panel resolves it at the display boundary, so
/// a missing key shows the user `properties.exposed.issue.node_missing`
/// instead of a sentence. The ja side in particular is not mechanically
/// checked anywhere (`docs/dev/add-locale.md`).
#[test]
fn every_binding_issue_reason_reads_as_a_sentence_in_every_locale() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    let reasons = [
        ravel_core::exposed::apply::BindingIssueReason::NodeMissing,
        ravel_core::exposed::apply::BindingIssueReason::ParameterMissing,
        ravel_core::exposed::apply::BindingIssueReason::KindMismatch {
            declared: ravel_core::exposed::ExposedType::Float,
            parameter_kind: "string",
        },
        ravel_core::exposed::apply::BindingIssueReason::AnimatedComponents {
            components: vec![0],
        },
        ravel_core::exposed::apply::BindingIssueReason::NotAMediaNode {
            type_key: "transform".into(),
        },
        ravel_core::exposed::apply::BindingIssueReason::NotAnAssetReference {
            expected: "asset_id",
        },
    ];

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        for reason in &reasons {
            let key = ravel_ui::properties::exposed::issue_key(reason);
            let text = ravel_i18n::translate(key);
            assert_ne!(
                text, key,
                "{locale}: {key} has no translation, so the user would see the key"
            );
            assert!(!text.is_empty(), "{locale}: {key} translates to nothing");
        }
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// The strings the declarations section itself shows: its title, the empty
/// state, the row buttons, the toggle tooltip, and every refusal.
#[test]
fn the_declarations_section_reads_as_sentences_in_every_locale() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    let keys = [
        ravel_ui::properties::exposed::SECTION_EXPOSED,
        "properties.toggle.exposed",
        "properties.toggle.exposed_remove",
        "properties.exposed.empty",
        "properties.exposed.description",
        "properties.exposed.remove",
        "properties.exposed.move_up",
        "properties.exposed.move_down",
        "properties.exposed.error.empty_name",
        "properties.exposed.error.duplicate",
        "properties.exposed.error.not_exposable",
        "properties.exposed.error.already_exposed",
        "properties.exposed.error.failed",
        ravel_ui::command::CommandId::ProjectExposedParameters.label_key(),
    ];

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        for key in keys {
            let text = ravel_i18n::translate(key);
            assert_ne!(text, key, "{locale}: {key} has no translation");
            assert!(!text.is_empty(), "{locale}: {key} translates to nothing");
        }
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// Every canvas tool resolves to text through the real store, under both keys
/// it is shown by: the toolbar tooltip (`tool.*`) and the command label the
/// Preferences keybinding list shows for its chord (`menu.tool.*`).
///
/// This is the *runtime* half only. `translate` falls back to English, so a
/// key missing from one catalog still returns text here — per-locale coverage
/// is `ravel_ui`'s `i18n_coverage::all_tool_label_keys_in_catalog`, which reads
/// the catalog files. What this adds is that the key is reachable through the
/// loaded store at all, which a file check cannot say.
///
/// The tool list is derived from the command table rather than written out, so
/// a tool added without locale strings fails here instead of putting a raw
/// `tool.polygon` on the toolbar.
#[test]
fn every_canvas_tool_is_named_in_every_locale() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    let tools: Vec<(ravel_ui::ToolKind, CommandId)> = CommandId::all()
        .filter_map(|cmd| ravel_ui::ToolKind::from_command(cmd).map(|tool| (tool, cmd)))
        .collect();
    assert!(
        tools.len() >= 8,
        "the tool commands went missing from the table"
    );

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");
        for (tool, cmd) in &tools {
            for key in [tool.label_key(), cmd.label_key()] {
                assert_ne!(
                    ravel_i18n::translate(key),
                    key,
                    "{locale}: {key} has no translation, so the UI shows the key"
                );
            }
        }
    }

    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// `INSP-2`'s locale criterion: every channel mode is named in every locale.
///
/// The toolbar menu shows these names, so a missing key is a raw
/// `viewer.channel_blue` on screen — and the lib tests cannot see it, because
/// they run with an empty store where every `t!` returns its key. The
/// commands' own labels come along: those are what the Preferences keybinding
/// list shows for a chord.
#[test]
fn every_display_channel_is_named_in_every_locale() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    let command_keys: Vec<&str> = CommandId::all()
        .filter(|cmd| display_channel_from_command(*cmd).is_some())
        .map(CommandId::label_key)
        .collect();

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");

        let mut names = Vec::new();
        for channel in DisplayChannel::ALL {
            let key = display_channel_label_key(channel);
            let text = ravel_i18n::translate(key);
            assert_ne!(
                text, key,
                "{locale}: {key} has no translation, so the toolbar shows the key"
            );
            assert!(!text.is_empty(), "{locale}: {key} translates to nothing");
            names.push(text);
        }
        // Two modes translated to the same words are as unusable as an
        // untranslated one, and no key-based check can see it.
        let distinct: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(
            distinct.len(),
            names.len(),
            "{locale}: two channel modes share a name: {names:?}"
        );

        for key in std::iter::once("viewer.channel").chain(command_keys.iter().copied()) {
            let text = ravel_i18n::translate(key);
            assert_ne!(text, key, "{locale}: {key} has no translation");
            assert!(!text.is_empty(), "{locale}: {key} translates to nothing");
        }
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// The Viewer toolbar's preview resolution label (REQ-UI-004). Two things it
/// has to get right, and neither is visible from the lib tests (which run with
/// an empty i18n store, so every `t!` returns its key):
///
/// - the pair is a *translated* pattern with both factors substituted, not the
///   raw `viewer.resolution_effective` key and not one factor's name twice;
/// - it shows the pair only while the effective factor differs from the
///   selected one. `VRES-4`'s adaptive downgrade is what makes them differ in
///   the running app; the divergence is constructed directly here.
#[test]
fn the_preview_resolution_label_distinguishes_selected_from_effective() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");

        for factor in ViewerResolution::ALL {
            let name = ravel_i18n::translate(factor.label_key());
            assert_ne!(
                name,
                factor.label_key(),
                "{locale}: {factor:?} has no translation, so the toolbar shows the key"
            );
            // Agreeing factors read as one name: a permanent "1/2 → 1/2"
            // would train the user to ignore the one signal that matters.
            assert_eq!(resolution_label(factor, factor), name, "{locale}");
        }

        for selected in ViewerResolution::ALL {
            for effective in ViewerResolution::ALL {
                if selected == effective {
                    continue;
                }
                let label = resolution_label(selected, effective);
                assert!(
                    label.contains(&ravel_i18n::translate(selected.label_key())),
                    "{locale}: {label:?} dropped the selected factor {selected:?}"
                );
                assert!(
                    label.contains(&ravel_i18n::translate(effective.label_key())),
                    "{locale}: {label:?} dropped the effective factor {effective:?}"
                );
                assert!(
                    !label.contains('{'),
                    "{locale}: {label:?} left a placeholder unfilled"
                );
            }
        }
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// The Viewer's playback status line (`INSP-4`). Three things the lib tests
/// cannot see, because they run with an empty i18n store where every `t!`
/// returns its key:
///
/// - each element is a *translated* pattern, not the raw `viewer.status_*` key;
/// - every placeholder is filled, so no `{count}` reaches the screen;
/// - the number a translation carries is the number it was given — a `ja`
///   pattern that dropped `{percent}` would still read as a sentence.
#[test]
fn the_playback_status_line_translates_every_element_it_shows() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    for locale in ["en", "ja"] {
        ravel_i18n::set_locale(locale).expect("catalog is shipped");

        let line = playback_status_text(
            PlaybackStatusInputs {
                playing: true,
                dropped_frames: 12,
                selected_factor: Some(ViewerResolution::Full),
                effective_factor: Some(ViewerResolution::Half),
                cached_frames: &[0..40, 50..74],
                duration_frames: 100,
            },
            ravel_i18n::translate,
        )
        .expect("three readings are not clean, so the line exists");

        for key in [
            "viewer.status_dropped",
            "viewer.status_preview",
            "viewer.status_cached",
        ] {
            assert!(
                !line.contains(key),
                "{locale}: {line:?} shows the raw key {key}"
            );
        }
        assert!(
            !line.contains('{'),
            "{locale}: {line:?} left a placeholder unfilled"
        );
        assert!(
            line.contains("12"),
            "{locale}: {line:?} lost the drop count"
        );
        assert!(
            line.contains(&ravel_i18n::translate(ViewerResolution::Half.label_key())),
            "{locale}: {line:?} lost the preview factor"
        );
        assert!(
            line.contains("64"),
            "{locale}: {line:?} lost the cached share"
        );
    }
    ravel_i18n::set_locale("en").expect("en catalog is shipped");
}

/// Every English locale key carrying `{count}` (or `{frames}`) follows the
/// `*_one` singular convention (`LOW-APP-28` / `SWEEP-5-15`):
///
/// - No `(s)` parenthetical plural hacks remain in `en.toml`.
/// - Every pluralized count key has a matching `*_one` sibling.
/// - `translate_count` produces grammatical singular for `1` and plural for `2`
///   in English, while Japanese stays Japanese for both `1` and `2` without
///   needing duplicate `*_one` keys.
#[test]
fn every_count_key_follows_singular_plural_convention() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init_i18n();

    fn collect_keys(table: &toml::Table, prefix: &str, out: &mut Vec<(String, String)>) {
        for (k, v) in table {
            let full = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            match v {
                toml::Value::String(s) => out.push((full, s.clone())),
                toml::Value::Table(sub) => collect_keys(sub, &full, out),
                _ => {}
            }
        }
    }

    let en_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/locales/en.toml");
    let en_text = std::fs::read_to_string(&en_path).expect("read en.toml");
    let en_table: toml::Table = toml::from_str(&en_text).expect("parse en.toml");
    let mut entries = Vec::new();
    collect_keys(&en_table, "", &mut entries);
    let key_map: std::collections::HashMap<String, String> = entries.into_iter().collect();

    // Count-neutral phrases that do not inflect a noun by count.
    const COUNT_NEUTRAL: &[&str] = &["viewer.status_dropped"];

    for (key, value) in &key_map {
        assert!(
            !value.contains("(s)"),
            "en.toml key {key:?} still uses `(s)` instead of `*_one` singular form: {value:?}"
        );
        if key.ends_with("_one") || COUNT_NEUTRAL.contains(&key.as_str()) {
            continue;
        }
        if value.contains("{count}") || value.contains("{frames}") {
            let one_key = format!("{key}_one");
            assert!(
                key_map.contains_key(&one_key),
                "en.toml count key {key:?} ({value:?}) is missing singular sibling {one_key:?}"
            );
        }
    }

    ravel_i18n::set_locale("en").expect("en");
    assert_eq!(
        ravel_i18n::translate_count("properties.value.audio_streams", 1),
        "1 audio stream"
    );
    assert_eq!(
        ravel_i18n::translate_count("properties.value.audio_streams", 2),
        "2 audio streams"
    );
    assert_eq!(
        ravel_i18n::translate_count("properties.value.duration_frames", 1),
        "1 frame"
    );
    assert_eq!(
        ravel_i18n::translate_count("properties.value.source_network", 1),
        "Network (1 node)"
    );
    assert_eq!(
        ravel_i18n::translate_count("properties.media.kind_sequence", 1),
        "Image Sequence (1 frame)"
    );

    ravel_i18n::set_locale("ja").expect("ja");
    let ja_one = ravel_i18n::translate_count("properties.value.audio_streams", 1);
    assert!(
        !ja_one.contains("audio stream"),
        "ja must use its own base key rather than falling back to en *_one: {ja_one:?}"
    );
    assert!(
        ja_one.contains('1'),
        "ja must interpolate count: {ja_one:?}"
    );

    ravel_i18n::set_locale("en").expect("en");
}
