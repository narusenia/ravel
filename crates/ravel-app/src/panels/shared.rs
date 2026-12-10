// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared panel utilities extracted from cross-panel duplications
//! (`LOW-APP-12`, `LOW-APP-34`).

use gpui::{App, Context, Hsla, Rgba};
use ravel_core::color::ColorSpace;
use ravel_core::types::Color;
use ravel_ui::properties::layer::CUSTOM_FIELD_PREFIX;
use std::cell::Cell;
use std::rc::Rc;

/// Localized display label for a property or composition field key.
///
/// Custom In-node parameters strip [`CUSTOM_FIELD_PREFIX`]; other unknown keys
/// fall back to the key itself rather than the lookup path.
pub(crate) fn field_label(key: &str) -> String {
    if let Some(name) = key.strip_prefix(CUSTOM_FIELD_PREFIX) {
        return name.to_string();
    }
    let lookup = format!("properties.field.{key}");
    let translated = ravel_i18n::translate(&lookup);
    if translated == lookup {
        key.to_string()
    } else {
        translated
    }
}

/// Working-space RGBA → display-referred GPUI `Hsla` for colour pickers.
///
/// [`linear_rgba_from_hsla`] is the inverse; the two must remain a pair.
pub(crate) fn hsla_from_linear_rgba(r: f32, g: f32, b: f32, a: f32) -> Hsla {
    let display = ColorSpace::DISPLAY.from_linear([r, g, b]);
    gpui::rgb_to_hsla(Rgba::new(display[0], display[1], display[2], a))
}

/// Display-referred GPUI `Hsla` → working-space linear `[r, g, b, a]`.
pub(crate) fn linear_rgba_from_hsla(hsla: Hsla) -> [f32; 4] {
    let rgba = gpui::hsla_to_rgba(hsla);
    let linear = ColorSpace::DISPLAY.to_linear([rgba.color.red, rgba.color.green, rgba.color.blue]);
    [linear[0], linear[1], linear[2], rgba.alpha]
}

/// Working-space [`Color`] → display-referred GPUI `Hsla`.
pub(crate) fn hsla_from_linear_color(color: Color) -> Hsla {
    hsla_from_linear_rgba(color.r, color.g, color.b, color.a)
}

/// Display-referred GPUI `Hsla` → working-space [`Color`].
pub(crate) fn linear_color_from_hsla(hsla: Hsla) -> Color {
    let [r, g, b, a] = linear_rgba_from_hsla(hsla);
    Color::new(r, g, b, a)
}

/// Defer an update against the active [`super::node_editor::NodeEditorPanel`].
///
/// Panels can live in separate windows, so deferring prevents cross-window
/// entity re-entrancy.
pub(crate) fn with_active_node_editor(
    cx: &mut App,
    f: impl FnOnce(
        &mut super::node_editor::NodeEditorPanel,
        &mut Context<super::node_editor::NodeEditorPanel>,
    ) + 'static,
) {
    let Some(editor) = super::active_node_editor(cx) else {
        return;
    };
    cx.defer(move |cx| {
        editor.update(cx, |editor, cx| f(editor, cx));
    });
}

/// Lightweight handle capturing prepaint geometry or transient pointer coords
/// for GPUI input handlers (`LOW-APP-34`).
pub(crate) struct CapturedCell<T: Copy>(Rc<Cell<T>>);

impl<T: Copy> Clone for CapturedCell<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Copy> CapturedCell<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Rc::new(Cell::new(value)))
    }

    pub(crate) fn get(&self) -> T {
        self.0.get()
    }

    pub(crate) fn set(&self, value: T) {
        self.0.set(value);
    }
}
