// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Property row element builders, inline curve/ramp/key/port widgets, and panel
//! rendering for [`super::PropertiesGpuiPanel`].

use gpui::*;
use gpui_component::Sizable;
use gpui_component::accordion::Accordion;
use gpui_component::select::SelectState;
use ravel_core::animation::channel::{AnimationChannel, ChannelSource};
use ravel_core::color::ColorSpace;
use ravel_core::graph::{Node, ParameterValue};
use ravel_core::id::NodeId;
use ravel_core::network::CustomPortType;
use ravel_core::registry::NodeRegistry;
use ravel_i18n::t;
use ravel_ui::keyframes::layer_local_frame;
use ravel_ui::properties::exposed::ExposedRow;
use ravel_ui::properties::layer::layer_field_keyframed;
use ravel_ui::properties::media_asset::SECTION_FILE;
use ravel_ui::properties::{PropertyField, PropertySection, PropertyValue};
use ravel_widgets::ActiveTokens as _;
use ravel_widgets::{
    Button, Checkbox, CheckboxState, ColorPicker, ColorPickerState, EditorState, ExpressionEditor,
    Icon, Input, InputState, ParamCurveEditor, ParamCurveEditorState, ParamRampEditor,
    ParamRampEditorState, ScrubInput, ScrubInputState, TooltipExt as _, UiIcon, curve_thumbnail,
    ramp_thumbnail,
};

use super::bindings::{ExposedWidgets, PortWidgets};
use super::expression::{expression_editor_body, expression_toggle_button};
use super::{PropertiesGpuiPanel, PropertiesTarget, enum_row_label, field_label, read_only_value};
use crate::assets::RavelIcon;

pub(super) fn field_label_cell(label: impl Into<SharedString>, muted: Hsla) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(muted)
        .child(label.into())
}

pub(super) fn kv_row(key: &str, value: &str, muted: Hsla, fg: Hsla) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(1.0))
        .child(field_label_cell(key.to_string(), muted))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(fg)
                .child(SharedString::from(value.to_string())),
        )
}

pub(super) fn scrub_row(
    key: &str,
    scrub: Option<&Entity<ScrubInputState>>,
    muted: Hsla,
    fg: Hsla,
) -> Div {
    let mut row = div()
        .flex()
        .justify_between()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(1.0))
        .child(field_label_cell(field_label(key), muted));
    if let Some(entity) = scrub {
        row = row.child(
            div()
                .flex_shrink_0()
                .min_w(px(64.0))
                .child(ScrubInput::new(entity)),
        );
    } else {
        row = row.text_color(fg);
    }
    row
}

/// Localized name of a custom port type, for the Ports rows and the type
/// menu. `None` is a port whose wire type no menu entry describes (only a
/// hand-built graph produces one); it still needs a word.
pub(super) fn port_type_label(port_type: Option<CustomPortType>) -> String {
    let name = match port_type {
        Some(CustomPortType::Float) => "float",
        Some(CustomPortType::Int) => "int",
        Some(CustomPortType::Bool) => "bool",
        Some(CustomPortType::Vec2) => "vec2",
        Some(CustomPortType::Vec3) => "vec3",
        Some(CustomPortType::Color) => "color",
        Some(CustomPortType::Geometry) => "geometry",
        Some(CustomPortType::Field) => "field",
        Some(CustomPortType::FrameBuffer) => "frame_buffer",
        Some(CustomPortType::Text) => "text",
        None => "unknown",
    };
    ravel_i18n::translate(&format!("properties.ports.type.{name}"))
}

/// Width of the reorder-handle column: two [`port_button`]s side by side.
pub(super) const PORT_HANDLE_GUTTER: f32 = 28.0;

/// A built-in port's row: the name and the type the shell gave it, both
/// muted and neither editable. The row exists so the list matches the node on
/// the canvas — hiding `base_geometry` would make Properties disagree with
/// what the user can see and wire.
pub(super) fn fixed_port_row(
    row: &ravel_ui::properties::PortRow,
    gutter: bool,
    muted: Hsla,
) -> Div {
    div().child(
        div()
            .id(SharedString::from(format!("port-fixed-{}", row.name)))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_1()
            .py(px(1.0))
            .ravel_tooltip(t!("properties.ports.builtin"))
            // Aligned with the editable rows' reorder handles so the list
            // reads as one column of names.
            .child(
                div()
                    .flex()
                    .items_center()
                    .children(gutter.then(|| div().w(px(PORT_HANDLE_GUTTER))))
                    .child(field_label_cell(row.name.clone(), muted)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(port_type_label(row.port_type))),
            ),
    )
}

/// One candidate row of an info node's Ports section: a checkbox carrying the
/// port name, and the type the candidate declares.
///
/// The checkbox is the whole control — [`ravel_widgets::Checkbox`] is a Tab
/// stop and activates on Enter and Space through the same handler a click
/// uses (UX invariant 10), and the label is part of it, so the name is
/// clickable too. There is no name Input and no type Select: the candidate
/// decides both, and a control that could only ever write back what it
/// already shows is a control that does nothing (UX invariant 6).
pub(super) fn port_candidate_row(
    candidate: &ravel_ui::properties::PortCandidate,
    panel: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    let panel = panel.clone();
    let name = candidate.name.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_1()
        .py(px(1.0))
        .child(
            div()
                // Test hook for `VisualTestContext::debug_bounds` (noop in
                // release builds): it hugs the checkbox alone, so a test
                // clicks the control rather than a point in the row that
                // happens to be over it today.
                .debug_selector({
                    let name = candidate.name.clone();
                    move || format!("port-option-{name}")
                })
                .child(
                    Checkbox::new(SharedString::from(format!(
                        "port-option-{}",
                        candidate.name
                    )))
                    .compact()
                    .checked(candidate.present)
                    .label(SharedString::from(candidate.name.clone()))
                    .on_change(move |state: &CheckboxState, _window, cx| {
                        let present = *state == CheckboxState::Checked;
                        let name = name.clone();
                        panel
                            .update(cx, move |this, cx| {
                                this.set_output_option(&name, present, cx);
                            })
                            .ok();
                    }),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(SharedString::from(port_type_label(candidate.port_type))),
        )
}

/// A small icon button of the Ports section (move, remove, add).
pub(super) fn port_button(
    id: String,
    icon: impl Into<Icon>,
    tooltip: String,
    color: Hsla,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex_shrink_0()
        .w(px(14.0))
        .cursor_pointer()
        .child(icon.into().size_3().text_color(color))
        .ravel_tooltip(tooltip)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_click(window, cx))
}

/// One editable port row: reorder handles, the name Input, the type Select,
/// and the remove button.
///
/// The handles are enabled from the neighbouring rows: a custom port never
/// steps over a built-in one, so a row whose neighbour on that side is fixed
/// (or missing) cannot move that way. `network::move_custom_port` is the
/// authority and refuses the same move; this only keeps the panel from
/// offering a button that would do nothing.
///
/// `gutter` is false when the list has nothing to reorder at all, in which
/// case the handle column is not reserved: an indent that never fills reads as
/// stray padding, and it pushed the whole Ports section out of line with every
/// other row in the panel.
pub(super) fn custom_port_row(
    row: &ravel_ui::properties::PortRow,
    neighbours: (bool, bool),
    gutter: bool,
    ports: &PortWidgets,
    panel: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    let (can_move_up, can_move_down) = neighbours;
    let name_input = ports.names.iter().find(|(n, _)| n == &row.name);
    let type_select = ports.types.iter().find(|(n, _)| n == &row.name);

    let mut handles = div().flex().flex_shrink_0().items_center();
    for (offset, enabled, icon, tooltip_key) in [
        (
            -1,
            can_move_up,
            UiIcon::ChevronUp,
            "properties.ports.move_up",
        ),
        (
            1,
            can_move_down,
            UiIcon::ChevronDown,
            "properties.ports.move_down",
        ),
    ] {
        if !enabled {
            handles = handles.child(div().w(px(14.0)));
            continue;
        }
        let panel = panel.clone();
        let name = row.name.clone();
        handles = handles.child(port_button(
            format!("port-move-{offset}-{}", row.name),
            icon,
            ravel_i18n::translate(tooltip_key),
            muted,
            move |_window, cx| {
                let name = name.clone();
                panel
                    .update(cx, move |this, cx| this.move_port(&name, offset, cx))
                    .ok();
            },
        ));
    }

    let remove = {
        let panel = panel.clone();
        let name = row.name.clone();
        port_button(
            format!("port-remove-{}", row.name),
            UiIcon::Delete,
            t!("properties.ports.remove"),
            muted,
            move |_window, cx| {
                let name = name.clone();
                panel
                    .update(cx, move |this, cx| this.remove_port(&name, cx))
                    .ok();
            },
        )
    };

    let mut fields = div().flex().flex_grow_1().min_w_0().items_center().gap_1();
    if let Some((_, input)) = name_input {
        fields = fields.child(
            div()
                .flex_grow_1()
                .min_w_0()
                .child(Input::new(input).compact()),
        );
    }
    if let Some((_, select)) = type_select {
        fields = fields.child(
            div()
                .flex_shrink_0()
                .w(px(104.0))
                .child(gpui_component::select::Select::new(select).xsmall()),
        );
    }
    // The Properties group this port's parameter sits under (PGRP-4). Absent
    // for a port with no parameter, which has nothing to group.
    if let Some((_, input)) = ports.groups.iter().find(|(n, _)| n == &row.name) {
        fields = fields.child(
            div()
                .flex_shrink_0()
                .w(px(88.0))
                .child(Input::new(input).compact().w_full()),
        );
    }

    div()
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .py(px(1.0))
        .children(gutter.then_some(handles))
        .child(fields)
        .child(remove)
}

/// The trailing row: a name to type, the type the port gets, and the button
/// that creates it.
/// The Relink button of a media asset's file section: pick another file for
/// this asset (media-import plan unit 6).
///
/// The click opens a file dialog and probes what it returns, both off the UI
/// thread ([`crate::media::import::prompt_relink`]) — nothing here reaches the
/// disk, and nothing here dispatches a command: replacing one asset's
/// reference is a widget action on the panel's own subject, not an application
/// command with a shortcut.
pub(super) fn relink_row(asset_id: ravel_core::id::AssetId) -> Div {
    div().flex().justify_end().px_1().py(px(2.0)).child(
        Button::new("media-relink")
            .compact()
            .solid()
            .label(SharedString::from(t!("properties.media.relink")))
            .on_click(move |_event, _window, cx| {
                crate::media::import::prompt_relink(asset_id, cx);
            }),
    )
}

pub(super) fn add_port_row(
    ports: &PortWidgets,
    gutter: bool,
    panel: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    let Some((name, port_type)) = ports.add.as_ref() else {
        return div();
    };
    let panel = panel.clone();
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .py(px(1.0))
        .children(gutter.then(|| div().w(px(PORT_HANDLE_GUTTER))))
        .child(
            div()
                .flex_grow_1()
                .min_w_0()
                .child(Input::new(name).compact().w_full()),
        )
        .child(
            div()
                .flex_shrink_0()
                .w(px(104.0))
                .child(gpui_component::select::Select::new(port_type).xsmall()),
        )
        .child(port_button(
            "port-add".into(),
            UiIcon::Plus,
            t!("properties.ports.add"),
            muted,
            move |_window, cx| {
                panel.update(cx, |this, cx| this.add_port(cx)).ok();
            },
        ))
}

/// One declaration row: the reorder handles, the name Input, the type and
/// default it declares, the remove button, a description Input underneath, and
/// the reason it does not resolve when it does not.
///
/// The type and the default are **read-only**. Both are fixed when the
/// parameter is exposed and both are derived from that parameter
/// (`ravel_core::exposed::apply::seed_value`); letting the panel retype a
/// declaration would let the user build a contract `apply` refuses, which the
/// row could then only report as broken.
pub(super) fn exposed_row(
    row: &ExposedRow,
    neighbours: (bool, bool),
    widgets: &ExposedWidgets,
    panel: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
    fg: Hsla,
    danger: Hsla,
) -> Div {
    let (can_move_up, can_move_down) = neighbours;
    let name_input = widgets.names.iter().find(|(n, _)| n == &row.name);
    let description_input = widgets.descriptions.iter().find(|(n, _)| n == &row.name);

    let mut handles = div().flex().flex_shrink_0().items_center();
    for (offset, enabled, icon, tooltip_key) in [
        (
            -1,
            can_move_up,
            UiIcon::ChevronUp,
            "properties.exposed.move_up",
        ),
        (
            1,
            can_move_down,
            UiIcon::ChevronDown,
            "properties.exposed.move_down",
        ),
    ] {
        if !enabled {
            handles = handles.child(div().w(px(14.0)));
            continue;
        }
        let panel = panel.clone();
        let name = row.name.clone();
        handles = handles.child(port_button(
            format!("exposed-move-{offset}-{}", row.name),
            icon,
            ravel_i18n::translate(tooltip_key),
            muted,
            move |_window, cx| {
                let name = name.clone();
                panel
                    .update(cx, move |this, cx| this.move_declaration(&name, offset, cx))
                    .ok();
            },
        ));
    }

    let remove = {
        let panel = panel.clone();
        let name = row.name.clone();
        port_button(
            format!("exposed-remove-{}", row.name),
            UiIcon::Delete,
            t!("properties.exposed.remove"),
            muted,
            move |_window, cx| {
                let name = name.clone();
                panel
                    .update(cx, move |this, cx| this.remove_declaration(&name, cx))
                    .ok();
            },
        )
    };

    let mut head = div().flex().items_center().gap_1().px_1().py(px(1.0));
    head = head.child(handles);
    if let Some((_, input)) = name_input {
        head = head.child(
            div()
                .flex_grow_1()
                .min_w_0()
                .child(Input::new(input).compact()),
        );
    }
    // The command-line spelling of the type, then the default a caller gets
    // when they supply nothing. Both are syntax, so neither is translated.
    head = head.child(
        div()
            .flex_shrink_0()
            .max_w(px(120.0))
            .overflow_hidden()
            .text_xs()
            .text_color(muted)
            .child(SharedString::from(format!(
                "{} = {}",
                row.value_type, row.default
            ))),
    );
    head = head.child(remove);

    let mut body = div().flex().flex_col().child(head);
    if let Some((_, input)) = description_input {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .pb(px(1.0))
                .child(div().w(px(28.0)))
                .child(
                    div()
                        .flex_grow_1()
                        .min_w_0()
                        .child(Input::new(input).compact().w_full()),
                ),
        );
    }
    if let Some(issue) = row.issue {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .pb(px(2.0))
                .child(div().w(px(28.0)))
                .child(Icon::new(UiIcon::TriangleAlert).size_3().text_color(danger))
                .child(
                    div()
                        .flex_grow_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(danger)
                        .child(SharedString::from(ravel_i18n::translate(issue))),
                ),
        );
    }
    let _ = fg;
    body
}

/// Per-parameter declaration toggle: exposes the parameter as a project input,
/// or withdraws the declaration that already does.
///
/// Sibling of [`port_toggle_button`] and deliberately a different affordance:
/// a *port* makes a parameter drivable from inside the graph, a *declaration*
/// makes it settable from outside the project. They are independent, so a
/// parameter can carry both.
///
/// `declared` only picks the icon and the tooltip. The click reads the
/// document again ([`PropertiesGpuiPanel::toggle_exposed_parameter`]) so a
/// flag rendered one frame ago cannot decide which half runs.
pub(super) fn exposed_toggle_button(
    key: &str,
    declared: bool,
    node_id: NodeId,
    panel: &WeakEntity<PropertiesGpuiPanel>,
    active: Hsla,
    muted: Hsla,
) -> Stateful<Div> {
    let (icon, color) = if declared {
        (RavelIcon::SquareFilled, active)
    } else {
        (RavelIcon::Square, muted)
    };
    let key = key.to_string();
    // Unlike the port toggle, this edits the document from the Properties panel
    // itself: the declarations belong to the project, not to the network the
    // node editor owns, so there is nothing to route through it.
    let panel = panel.clone();
    div()
        .id(SharedString::from(format!("exposed-toggle-{key}")))
        .flex_shrink_0()
        .w(px(14.0))
        .cursor_pointer()
        .child(Icon::new(icon).size_3().text_color(color))
        .ravel_tooltip(if declared {
            t!("properties.toggle.exposed_remove")
        } else {
            t!("properties.toggle.exposed")
        })
        .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
            let key = key.clone();
            panel
                .update(cx, move |this, cx| {
                    this.toggle_exposed_parameter(node_id, &key, cx);
                    cx.notify();
                })
                .ok();
        })
}

/// Synthetic scrub keys for the components of a `Vector` field
/// (`center#x`, `center#y`, ...).
/// Width reserved for a Vector component's letter (`X` / `Y` / `Z` / `W`).
/// It is *added* to the scrub's own minimum rather than taken out of it:
/// rule 5 cuts labels, never values, and a letter drawn over the number
/// would cut the value (`MED-APP-20`).
pub(super) const VECTOR_LABEL_WIDTH: f32 = 12.0;
/// Space between a component's letter and its scrub, matching the `gap_1`
/// the cell lays them out with.
pub(super) const VECTOR_LABEL_GAP: f32 = 4.0;

pub(super) fn vector_component_keys(key: &str, count: usize) -> Vec<String> {
    const SUFFIXES: [&str; 4] = ["x", "y", "z", "w"];
    (0..count.min(SUFFIXES.len()))
        .map(|i| format!("{key}#{}", SUFFIXES[i]))
        .collect()
}

/// Default height of an expanded inline editor (curve or ramp), and the
/// bounds the resize drag keeps it between. The minimum leaves room for the
/// editor's own toolbar (the selected point or stop, the interpolation
/// buttons, the view range) plus a usable graph or band above it.
pub(super) const INLINE_EDITOR_HEIGHT: f32 = 200.0;
pub(super) const INLINE_EDITOR_MIN_HEIGHT: f32 = 120.0;
pub(super) const INLINE_EDITOR_MAX_HEIGHT: f32 = 560.0;
/// Height of the grab strip under an expanded inline editor.
pub(super) const INLINE_RESIZE_HANDLE_HEIGHT: f32 = 6.0;

/// Drag payload for an inline editor's height handle, identified by the row's
/// field key.
#[derive(Clone)]
pub(super) struct DragRowHeight(SharedString);

impl Render for DragRowHeight {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// An in-flight inline-editor height drag: the row being resized, the pointer
/// y it started at, and the height it had then.
pub(super) struct RowResize {
    pub(super) key: String,
    pub(super) start_y: f32,
    pub(super) start_height: f32,
}

/// The collapsed curve row: label plus a thumbnail of the curve. Clicking
/// anywhere on the row toggles the inline editor underneath it — panel view
/// state that never reaches the document.
pub(super) fn curve_row(
    key: &str,
    curve: &ravel_core::param_curve::CurveParam,
    expanded: bool,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
    fg: Hsla,
) -> Div {
    let editor = editor.clone();
    let field_key = key.to_string();
    let icon = if expanded {
        UiIcon::ChevronDown
    } else {
        UiIcon::ChevronRight
    };
    div().child(
        div()
            .id(SharedString::from(format!("curve-row-{key}")))
            .flex()
            .justify_between()
            .items_center()
            .gap_2()
            .px_1()
            .py(px(1.0))
            .cursor_pointer()
            .child(field_label_cell(field_label(key), muted))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(48.0))
                            .h(px(14.0))
                            .child(curve_thumbnail(curve.clone(), fg)),
                    )
                    .child(Icon::new(icon).size_3().text_color(muted)),
            )
            .ravel_tooltip(t!("properties.curve.expand"))
            .on_click(move |_event, _window, cx| {
                editor
                    .update(cx, |this, cx| {
                        this.toggle_row_expanded(&field_key, cx);
                    })
                    .ok();
            }),
    )
}

/// The collapsed ramp row: label plus a gradient band of the ramp. Clicking
/// anywhere on the row toggles the inline editor underneath it — the same
/// panel view state a curve row toggles, so a ramp and a curve can be open at
/// once and neither closes the other.
pub(super) fn ramp_row(
    key: &str,
    ramp: &ravel_core::param_ramp::RampParam,
    expanded: bool,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    let editor = editor.clone();
    let field_key = key.to_string();
    let icon = if expanded {
        UiIcon::ChevronDown
    } else {
        UiIcon::ChevronRight
    };
    div().child(
        div()
            .id(SharedString::from(format!("ramp-row-{key}")))
            .flex()
            .justify_between()
            .items_center()
            .gap_2()
            .px_1()
            .py(px(1.0))
            .cursor_pointer()
            .child(field_label_cell(field_label(key), muted))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(48.0))
                            .h(px(14.0))
                            .rounded(px(2.0))
                            .overflow_hidden()
                            .child(ramp_thumbnail(ramp.clone())),
                    )
                    .child(Icon::new(icon).size_3().text_color(muted)),
            )
            .ravel_tooltip(t!("properties.ramp.expand"))
            .on_click(move |_event, _window, cx| {
                editor
                    .update(cx, |this, cx| {
                        this.toggle_row_expanded(&field_key, cx);
                    })
                    .ok();
            }),
    )
}

/// The expanded curve editor plus the strip that drags its height.
pub(super) fn curve_editor_body(
    key: &str,
    state: &Entity<ParamCurveEditorState>,
    height: f32,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    div()
        .flex()
        .flex_col()
        .px_1()
        .pb(px(2.0))
        .child(
            div()
                .h(px(height))
                .w_full()
                .child(ParamCurveEditor::new(state)),
        )
        .child(row_resize_strip(key, editor, muted))
}

/// The expanded ramp editor: the band and its toolbar, the colour picker for
/// the selected stop, and the same height strip a curve row has.
///
/// The picker sits in the panel rather than in the widget because
/// `ColorPickerState` needs a `Window` to be created and refreshed — the same
/// reason every other picker in this panel lives here.
pub(super) fn ramp_editor_body(
    key: &str,
    state: &Entity<ParamRampEditorState>,
    picker: &Entity<ColorPickerState>,
    height: f32,
    has_selection: bool,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Div {
    let mut swatch_row = div()
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(1.0))
        .text_xs()
        .text_color(muted)
        .child(
            div()
                .flex_shrink_0()
                .child(SharedString::from(t!("properties.ramp.color"))),
        );
    swatch_row = if has_selection {
        swatch_row.child(ColorPicker::new(picker).compact())
    } else {
        // No stop selected: the picker would edit nothing, so the row says so
        // rather than offering a control whose changes are dropped.
        swatch_row.child(
            div()
                .min_w_0()
                .truncate()
                .child(SharedString::from(t!("properties.ramp.no_selection"))),
        )
    };
    div()
        .flex()
        .flex_col()
        .px_1()
        .pb(px(2.0))
        .child(
            div()
                .h(px(height))
                .w_full()
                .child(ParamRampEditor::new(state)),
        )
        .child(swatch_row)
        .child(row_resize_strip(key, editor, muted))
}

/// The grab strip under an expanded inline editor, shared by curve and ramp
/// rows so both resize identically.
pub(super) fn row_resize_strip(
    key: &str,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    muted: Hsla,
) -> Stateful<Div> {
    let handle_key = SharedString::from(key.to_string());
    let begin = editor.clone();
    let moving = editor.clone();
    let ending = editor.clone();
    let ending_out = editor.clone();
    let drag_key = handle_key.clone();
    div()
        .id(SharedString::from(format!("row-resize-{key}")))
        .h(px(INLINE_RESIZE_HANDLE_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::ResizeUpDown)
        .child(div().w(px(24.0)).h(px(2.0)).rounded(px(1.0)).bg(muted))
        .on_mouse_down(MouseButton::Left, {
            let key = handle_key.clone();
            move |event: &MouseDownEvent, _window, cx| {
                let key = key.to_string();
                let y: f32 = event.position.y.into();
                begin
                    .update(cx, |this, _cx| this.begin_row_resize(key, y))
                    .ok();
            }
        })
        .on_drag(DragRowHeight(drag_key.clone()), |drag, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| drag.clone())
        })
        .on_drag_move(move |event: &DragMoveEvent<DragRowHeight>, _window, cx| {
            let DragRowHeight(dragged) = event.drag(cx);
            if dragged != &drag_key {
                return;
            }
            if event.event.pressed_button != Some(MouseButton::Left) {
                moving
                    .update(cx, |this, _cx| this.end_row_resize_without_pointer())
                    .ok();
                return;
            }
            let y: f32 = event.event.position.y.into();
            moving.update(cx, |this, cx| this.row_resize_to(y, cx)).ok();
        })
        .on_mouse_up(
            MouseButton::Left,
            move |_event: &MouseUpEvent, _window, cx| {
                ending.update(cx, |this, _cx| this.end_row_resize()).ok();
            },
        )
        .on_mouse_up_out(
            MouseButton::Left,
            move |_event: &MouseUpEvent, _window, cx| {
                ending_out
                    .update(cx, |this, _cx| this.end_row_resize())
                    .ok();
            },
        )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_field_row(
    field: &PropertyField,
    scrubs: &[(String, Entity<ScrubInputState>)],
    strings: &[(String, Entity<InputState>)],
    field_expressions: &[(String, Entity<EditorState>, Option<String>)],
    selects: &[(String, Entity<SelectState<Vec<SharedString>>>)],
    colors: &[(String, Entity<ColorPickerState>)],
    expanded_rows: &std::collections::HashSet<String>,
    ports: &PortWidgets,
    declarations: &ExposedWidgets,
    editor: &WeakEntity<PropertiesGpuiPanel>,
    node_ids: &[NodeId],
    muted: Hsla,
    fg: Hsla,
    danger: Hsla,
) -> Div {
    match field {
        PropertyField::Curve { key, curve } => {
            curve_row(key, curve, expanded_rows.contains(key), editor, muted, fg)
        }

        PropertyField::Ramp { key, ramp } => {
            ramp_row(key, ramp, expanded_rows.contains(key), editor, muted)
        }

        PropertyField::ReadOnly { key, value } => {
            kv_row(&field_label(key), &read_only_value(value), muted, fg)
        }

        // The interface node's port list. Built-in and custom ports share one
        // list so it reads as the node's interface; only the custom rows are
        // editable.
        PropertyField::PortList { rows, .. } => {
            let mut list = div().flex().flex_col();
            // The gutter is reserved only when some handle in the list will
            // actually be enabled — that is, when two custom rows are
            // *adjacent*, which is the exact condition `movable` below tests.
            // Counting custom rows instead would reserve dead space whenever
            // they are separated by a fixed row (a renamed legacy port sitting
            // beside the restored built-in one), since neither can move.
            // Decided once for the whole list rather than per row, so the names
            // stay in one column.
            let gutter = rows.windows(2).any(|pair| !pair[0].fixed && !pair[1].fixed);
            for (index, row) in rows.iter().enumerate() {
                if row.fixed {
                    list = list.child(fixed_port_row(row, gutter, muted));
                    continue;
                }
                let movable = |neighbour: Option<&ravel_ui::properties::PortRow>| {
                    neighbour.is_some_and(|row| !row.fixed)
                };
                let neighbours = (
                    movable(index.checked_sub(1).and_then(|i| rows.get(i))),
                    movable(rows.get(index + 1)),
                );
                list = list.child(custom_port_row(
                    row, neighbours, gutter, ports, editor, muted,
                ));
            }
            list = list.child(add_port_row(ports, gutter, editor, muted));
            if let Some(message) = &ports.error {
                list = list.child(
                    div()
                        .px_1()
                        .py(px(1.0))
                        .text_xs()
                        .text_color(danger)
                        .child(message.clone()),
                );
            }
            list
        }

        // An info node's ports: the type's whole candidate set, each row a
        // checkbox. The refusal line is the port list's, because the edit
        // lands in the same place.
        PropertyField::PortPicker { candidates, .. } => {
            let mut list = div().flex().flex_col();
            for candidate in candidates {
                list = list.child(port_candidate_row(candidate, editor, muted));
            }
            if let Some(message) = &ports.error {
                list = list.child(
                    div()
                        .px_1()
                        .py(px(1.0))
                        .text_xs()
                        .text_color(danger)
                        .child(message.clone()),
                );
            }
            list
        }

        // The project's declarations. There is no trailing add row: a
        // declaration is created by exposing a parameter, which is where the
        // binding comes from (see `PropertyField::ExposedList`).
        PropertyField::ExposedList { rows, .. } => {
            let mut list = div().flex().flex_col();
            if rows.is_empty() {
                list = list.child(
                    div()
                        .px_1()
                        .py(px(2.0))
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(t!("properties.exposed.empty"))),
                );
            }
            for (index, row) in rows.iter().enumerate() {
                let neighbours = (index > 0, index + 1 < rows.len());
                list = list.child(exposed_row(
                    row,
                    neighbours,
                    declarations,
                    editor,
                    muted,
                    fg,
                    danger,
                ));
            }
            if let Some(message) = &declarations.error {
                list = list.child(
                    div()
                        .px_1()
                        .py(px(1.0))
                        .text_xs()
                        .text_color(danger)
                        .child(message.clone()),
                );
            }
            list
        }

        PropertyField::Float { key, .. } | PropertyField::Int { key, .. } => {
            let scrub = scrubs.iter().find(|(k, _)| k == key).map(|(_, e)| e);
            scrub_row(key, scrub, muted, fg)
        }

        PropertyField::Bool { key, value } => {
            let editor = editor.clone();
            let field_key = key.clone();
            let node_ids = node_ids.to_vec();
            div()
                .flex()
                .justify_between()
                .items_center()
                .gap_2()
                .px_1()
                .py(px(1.0))
                .child(field_label_cell(field_label(key), muted))
                .child(
                    Checkbox::new(SharedString::from(format!("bool-{key}")))
                        .checked(*value)
                        .on_change(move |state: &CheckboxState, _window, cx| {
                            let value = PropertyValue::Bool(*state == CheckboxState::Checked);
                            let key = field_key.clone();
                            let node_ids = node_ids.clone();
                            editor
                                .update(cx, move |this, cx| {
                                    this.route_change(&key, value, true, &node_ids, cx);
                                    cx.notify();
                                })
                                .ok();
                        }),
                )
        }

        PropertyField::String { key, .. } => {
            let input = strings.iter().find(|(k, _)| k == key).map(|(_, e)| e);
            let expression = field_expressions.iter().find(|(k, _, _)| k == key);
            let mut row = div()
                .flex()
                .flex_col()
                .px_1()
                .py(px(1.0))
                .child(field_label_cell(field_label(key), muted));
            if let Some(input) = input {
                row = row.child(Input::new(input).w_full());
            }
            if let Some((_, state, error)) = expression {
                row = row.child(ExpressionEditor::new(state).w_full());
                if let Some(error) = error {
                    // Quotes the author's own source, so it is not translated
                    // (the same message the parameter expression shows).
                    row = row.child(
                        div()
                            .px_1()
                            .py(px(1.0))
                            .text_xs()
                            .text_color(danger)
                            .child(SharedString::from(error.clone())),
                    );
                }
            }
            row
        }

        PropertyField::Enum {
            key,
            value,
            options,
        } => {
            let select = selects.iter().find(|(k, _)| k == key);
            let label = enum_row_label(options, value);
            let mut row = div().flex().flex_col().px_1().py(px(1.0)).child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(field_label_cell(field_label(key), muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(fg)
                            .child(SharedString::from(label)),
                    ),
            );
            if let Some((_, entity)) = select {
                row = row.child(gpui_component::select::Select::new(entity).small().w_full());
            }
            row
        }

        PropertyField::Color { key, r, g, b, .. } => {
            let picker = colors.iter().find(|(k, _)| k == key).map(|(_, e)| e);
            let mut row = div()
                .flex()
                .justify_between()
                .items_center()
                .gap_2()
                .px_1()
                .py(px(1.0))
                .child(field_label_cell(field_label(key), muted));
            if let Some(entity) = picker {
                row = row.child(ColorPicker::new(entity).compact());
            } else {
                // No picker widget for this field: the readout still shows
                // the display encoding rather than the working-space value
                // behind it (`CM-3`).
                let display = ColorSpace::DISPLAY.from_linear([*r, *g, *b]);
                row = row.child(div().flex_shrink_0().text_xs().text_color(fg).child(
                    SharedString::from(format!(
                        "({:.2}, {:.2}, {:.2})",
                        display[0], display[1], display[2]
                    )),
                ));
            }
            row
        }

        PropertyField::Vector {
            key, components, ..
        } => {
            let keys = vector_component_keys(key, components.len());
            let entities: Vec<&Entity<ScrubInputState>> = keys
                .iter()
                .filter_map(|ck| scrubs.iter().find(|(k, _)| k == ck).map(|(_, e)| e))
                .collect();
            // Rule 5 (operable at any width): the label elides, the value does
            // not. One `justify_between` line cannot honour both — the
            // components carry their own minimum width, so a narrow panel
            // pushed the last one out past the right edge with nothing to
            // scroll it back into view (`MED-UI-07`). The row therefore stacks
            // the label above the components, the shape `String` and `Enum`
            // already use, and lets the component line wrap: unconditional, so
            // there is no width threshold to tune and no layout flip at it.
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .px_1()
                .py(px(1.0))
                .child(field_label_cell(field_label(key), muted));
            if entities.len() == components.len() {
                let mut cell = div().flex().flex_wrap().w_full().gap_1();
                for (index, (component_key, entity)) in keys.iter().zip(entities).enumerate() {
                    let selector = component_key.clone();
                    let label_selector = component_key.clone();
                    // Rule 7 (a value's meaning is visible in its editor):
                    // without the letter the components are told apart by
                    // position alone (`MED-APP-20`). A Vector row is by
                    // construction not a colour — a declared colour is a
                    // `PropertyField::Color` — so the axis letters are the
                    // only naming this row can need.
                    let label = ravel_ui::keyframes::AXIS_LETTERS[index];
                    cell = cell.child(
                        div()
                            // Test hook for `VisualTestContext::debug_bounds`
                            // (noop in release builds).
                            .debug_selector(move || format!("vector-cell-{selector}"))
                            .flex_1()
                            // The scrub's own minimum plus the letter, so a
                            // line that cannot hold every component wraps
                            // instead of squeezing the numbers into nothing.
                            .min_w(px(ravel_widgets::scrub_input::MIN_WIDTH
                                + VECTOR_LABEL_WIDTH
                                + VECTOR_LABEL_GAP))
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    // The letter is *in* the selector, the
                                    // shape `crate::tooltip`'s own selector
                                    // uses: geometry is all `debug_bounds`
                                    // returns, so a label whose text the test
                                    // cannot read is a label the test cannot
                                    // hold to anything (rule 7 is about the
                                    // name being on screen, not about a box
                                    // being on screen).
                                    .debug_selector(move || {
                                        format!("vector-label-{label_selector}:{label}")
                                    })
                                    .flex_shrink_0()
                                    .w(px(VECTOR_LABEL_WIDTH))
                                    .text_xs()
                                    .text_color(muted)
                                    .child(SharedString::from(label)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(ravel_widgets::scrub_input::MIN_WIDTH))
                                    .child(ScrubInput::new(entity)),
                            ),
                    );
                }
                row = row.child(cell);
            } else {
                let parts: Vec<String> = components.iter().map(|v| format!("{v:.3}")).collect();
                row = row.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(fg)
                        .child(SharedString::from(format!("[{}]", parts.join(", ")))),
                );
            }
            row
        }
    }
}

/// Click target of a per-field key-toggle button: layer fields edit the
/// document through this panel; node fields route to the node editor,
/// which owns the network context.
#[derive(Clone)]
pub(super) enum KeyTarget {
    Layer(WeakEntity<PropertiesGpuiPanel>),
    Node(NodeId),
}

/// Whether the node parameter `key` has a keyframe at `local_frame` (all
/// components for multi-component parameters). Without a local frame a
/// keyframed source counts as keyed. `None` when the parameter is missing
/// or not animatable (`Bool` is constant-only in v1, REQ-LAYER-004; so are
/// `PathPoints`, `Curve` and `Ramp`).
///
/// `None` for an **identifier** parameter too, whatever its kind: a
/// `layer.ref` target or a `precomp` composition is a raw id, and animating
/// one has no meaning to give
/// (`ravel_core::composition::validate::is_identifier_parameter` is the single
/// place that decides which those are). This is what keeps the toggle off
/// those rows — hiding it here rather than refusing the click is the honest
/// answer, because a toggle that does nothing is worse than no toggle.
pub(super) fn node_param_keyed(node: &Node, key: &str, local_frame: Option<u64>) -> Option<bool> {
    pub(super) fn has_key(channel: &AnimationChannel, local_frame: Option<u64>) -> bool {
        match (&channel.source, local_frame) {
            (ChannelSource::Keyframes(curve), Some(frame)) => {
                curve.keyframes().iter().any(|k| k.frame == frame)
            }
            (ChannelSource::Keyframes(_), None) => true,
            _ => false,
        }
    }
    if ravel_core::composition::validate::is_identifier_parameter(&node.type_key, key) {
        return None;
    }
    let param = node.parameters.iter().find(|p| p.key == key)?;
    match &param.value {
        ParameterValue::Float(_) => Some(false),
        ParameterValue::Channel(channel) => Some(has_key(channel, local_frame)),
        ParameterValue::Int(_) => Some(false),
        ParameterValue::IntChannel(channel) => {
            use ravel_core::animation::int_channel::IntChannelSource;
            Some(match (&channel.source, local_frame) {
                (IntChannelSource::Keyframes(curve), Some(frame)) => {
                    curve.keyframes().iter().any(|k| k.frame == frame)
                }
                (IntChannelSource::Keyframes(_), None) => true,
                _ => false,
            })
        }
        // A step curve keeps its own keys, so it answers directly. Without a
        // local frame any key at all counts as keyed, matching the
        // keyframed-source reading above.
        ParameterValue::String(_) => Some(false),
        ParameterValue::StringSteps(steps) => Some(match local_frame {
            Some(frame) => steps.contains_key(frame),
            None => !steps.is_empty(),
        }),
        ParameterValue::Channel2(channels) => {
            Some(channels.iter().all(|ch| has_key(ch, local_frame)))
        }
        ParameterValue::Channel3(channels) => {
            Some(channels.iter().all(|ch| has_key(ch, local_frame)))
        }
        ParameterValue::Channel4(channels) => {
            Some(channels.iter().all(|ch| has_key(ch, local_frame)))
        }
        _ => None,
    }
}

/// The small ◆/◇ keyframe toggle shown left of an animatable field's
/// label: filled (theme primary) when a key sits at the current frame,
/// hollow (muted) otherwise.
pub(super) fn key_toggle_button(
    key: &str,
    keyed: bool,
    target: &KeyTarget,
    active: Hsla,
    muted: Hsla,
) -> Stateful<Div> {
    let (icon, color) = if keyed {
        (RavelIcon::DiamondFilled, active)
    } else {
        (RavelIcon::Diamond, muted)
    };
    let button = div()
        .id(SharedString::from(format!("key-toggle-{key}")))
        .flex_shrink_0()
        .w(px(14.0))
        .cursor_pointer()
        .child(Icon::new(icon).size_3().text_color(color))
        .ravel_tooltip(t!("properties.toggle.keyframe"));
    match target {
        KeyTarget::Layer(panel) => {
            let panel = panel.clone();
            let key = key.to_string();
            button.on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                panel
                    .update(cx, |this, cx| {
                        this.toggle_key(&key, cx);
                        cx.notify();
                    })
                    .ok();
            })
        }
        KeyTarget::Node(node_id) => {
            let node_id = *node_id;
            let key = key.to_string();
            button.on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                let Some(project) = cx
                    .try_global::<crate::project_state::ProjectStateHandle>()
                    .and_then(|handle| handle.0.upgrade())
                else {
                    return;
                };
                let PropertiesTarget::Nodes { network, .. } = crate::panels::properties_target(cx)
                else {
                    return;
                };
                crate::panels::node_ops::toggle_param_keyframe(
                    &project, &network, node_id, &key, cx,
                );
            })
        }
    }
}

pub(super) fn param_group_keys(
    node: &Node,
    registry: &NodeRegistry,
    sections: &[PropertySection],
) -> Vec<Option<(String, String)>> {
    let groups = ravel_ui::properties::node::param_group_titles(node, registry);
    sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            index
                .checked_sub(1)
                .and_then(|group| groups.get(group))
                .filter(|(_, title)| title == &section.title)
                .map(|(group, _)| (node.type_key.clone(), group.clone()))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PortToggleState {
    /// Exposable but not exposed.
    Unexposed,
    /// Exposed, no connection.
    Exposed,
    /// Exposed and driven by an edge (unexposing also removes it).
    Connected,
}

/// Per-parameter port toggle (○ / ◎ / ●): clicking exposes or unexposes the
/// parameter as an input port through the node editor (one structural
/// Document undo step; unexposing removes connected edges with it).
pub(super) fn port_toggle_button(
    key: &str,
    state: PortToggleState,
    node_id: NodeId,
    active: Hsla,
    muted: Hsla,
) -> Stateful<Div> {
    let (icon, color) = match state {
        PortToggleState::Unexposed => (RavelIcon::Circle, muted),
        PortToggleState::Exposed => (RavelIcon::CircleDot, active),
        PortToggleState::Connected => (RavelIcon::CircleFilled, active),
    };
    let key = key.to_string();
    div()
        .id(SharedString::from(format!("port-toggle-{key}")))
        .flex_shrink_0()
        .w(px(14.0))
        .cursor_pointer()
        .child(Icon::new(icon).size_3().text_color(color))
        .ravel_tooltip(t!("properties.toggle.port"))
        .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
            let Some(project) = cx
                .try_global::<crate::project_state::ProjectStateHandle>()
                .and_then(|handle| handle.0.upgrade())
            else {
                return;
            };
            let PropertiesTarget::Nodes { network, .. } = crate::panels::properties_target(cx)
            else {
                return;
            };
            crate::panels::node_ops::toggle_param_port(&project, &network, node_id, &key, cx);
        })
}

impl PropertiesGpuiPanel {
    pub(super) fn render_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // A same-row refresh requested during a gesture waits for its normal
        // release. If the row itself disappeared, release cannot arrive, so
        // end it while its old bindings still exist before rebuilding.
        if self.needs_rebuild {
            if self.end_gesture_before_rebuild {
                self.end_gesture_before_rebuild = false;
                self.end_gestures(cx);
            }
            if !self.gesture_in_flight(cx) {
                self.rebuild_widgets(window, cx);
            }
        }
        // Widget-state consumption, same as the rebuild above: propagate
        // refreshed section colors into retained picker widgets.
        self.sync_color_widgets(window, cx);
        self.sync_string_widgets(window, cx);
        self.sync_expression_widgets(window, cx);
        self.sync_select_widgets(window, cx);

        let mut content = div()
            .id("properties-panel")
            // Test hook for `VisualTestContext::debug_bounds` (noop in
            // release builds).
            .debug_selector(|| "properties-panel".into())
            .size_full()
            .flex()
            .flex_col()
            .text_xs()
            .overflow_y_scroll()
            .track_focus(&self.focus_handle);

        if self.sections.is_empty() {
            let message = t!("panel.properties.empty");
            content = content.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(cx.tokens().colors.muted_foreground)
                    .child(SharedString::from(message)),
            );
        } else {
            let sections = self.sections.clone();
            let scrub_entities: Vec<(String, Entity<ScrubInputState>)> = self
                .fields
                .scrubs
                .iter()
                .map(|(k, b)| (k.clone(), b.state.clone()))
                .collect();
            let string_entities: Vec<(String, Entity<InputState>)> = self
                .fields
                .strings
                .iter()
                .map(|(k, b)| (k.clone(), b.state.clone()))
                .collect();
            let field_expression_entities: Vec<(String, Entity<EditorState>, Option<String>)> =
                self.fields
                    .field_expressions
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone(), b.error.clone()))
                    .collect();
            let select_entities: Vec<(String, Entity<SelectState<Vec<SharedString>>>)> = self
                .fields
                .selects
                .iter()
                .map(|(k, b)| (k.clone(), b.state.clone()))
                .collect();
            let color_entities: Vec<(String, Entity<ColorPickerState>)> = self
                .fields
                .colors
                .iter()
                .map(|(k, b)| (k.clone(), b.state.clone()))
                .collect();
            // Curve rows: the editor entity, whether the row is open, and the
            // height it was dragged to — all panel view state.
            let curve_entities: Vec<(String, Entity<ParamCurveEditorState>, f32)> = self
                .fields
                .curves
                .iter()
                .map(|(k, b)| (k.clone(), b.state.clone(), self.row_height(k)))
                .collect();
            // Ramp rows: the editor entity, its picker, the height it was
            // dragged to, and whether a stop is selected (the picker is only
            // offered when there is something for it to edit).
            type RampRowWidgets = (
                String,
                Entity<ParamRampEditorState>,
                Entity<ColorPickerState>,
                f32,
                bool,
            );
            let ramp_entities: Vec<RampRowWidgets> = self
                .fields
                .ramps
                .iter()
                .map(|(k, b)| {
                    (
                        k.clone(),
                        b.state.clone(),
                        b.picker.clone(),
                        self.row_height(k),
                        b.state.read(cx).selected_stop().is_some(),
                    )
                })
                .collect();
            let expanded_rows = self.row_layout.expanded.clone();
            let expression_entities: Vec<(String, usize, Entity<EditorState>)> = self
                .expressions
                .inputs
                .iter()
                .map(|(k, component, b)| (k.clone(), *component, b.state.clone()))
                .collect();
            let expression_rows = self.expressions.rows.clone();
            let expression_drafts = self.expressions.drafts.clone();
            let port_widgets = PortWidgets {
                names: self
                    .ports
                    .names
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone()))
                    .collect(),
                types: self
                    .ports
                    .types
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone()))
                    .collect(),
                groups: self
                    .ports
                    .groups
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone()))
                    .collect(),
                add: self
                    .ports
                    .add
                    .as_ref()
                    .map(|add| (add.name.clone(), add.port_type.clone())),
                error: self.ports.error.clone(),
            };
            let exposed_widgets = ExposedWidgets {
                names: self
                    .exposed
                    .names
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone()))
                    .collect(),
                descriptions: self
                    .exposed
                    .descriptions
                    .iter()
                    .map(|(k, b)| (k.clone(), b.state.clone()))
                    .collect(),
                error: self.exposed.error.clone(),
            };
            let muted = cx.tokens().colors.muted_foreground;
            let fg = cx.tokens().colors.foreground;
            let danger = cx.tokens().colors.danger;
            let mono_family = cx.tokens().text.mono_font_family.clone();
            // Dimmer than `muted`: a control that is present but cannot act.
            let disabled = cx.tokens().colors.border;
            // Active-state color of the ◆/◎/● toggles: theme primary, so
            // keyed / exposed states stand out from the muted chrome.
            let active = cx.tokens().colors.primary;
            let editor = cx.entity().downgrade();
            let node_ids = match &self.target {
                PropertiesTarget::Nodes { ids, .. } => ids.clone(),
                _ => Vec::new(),
            };

            // Keyframe state (◆/◇) per animatable field key
            // (REQ-LAYER-004), read from the live document: layer fields
            // ask the resolved layer, node fields the resolved first node,
            // both at the playhead's layer-local frame.
            let key_target: Option<KeyTarget> = match &self.target {
                PropertiesTarget::Layer { .. } => Some(KeyTarget::Layer(cx.entity().downgrade())),
                PropertiesTarget::Nodes { ids, .. } => ids.first().copied().map(KeyTarget::Node),
                // Composition settings cannot be animated, and a multi-layer
                // selection is read-only, so neither offers a keyframe toggle.
                PropertiesTarget::Composition { .. }
                | PropertiesTarget::Layers { .. }
                | PropertiesTarget::MediaAsset { .. }
                | PropertiesTarget::Project
                | PropertiesTarget::Empty => None,
            };
            let resolved_layer = match &self.target {
                PropertiesTarget::Layer { .. } => self.resolved_layer(cx),
                _ => None,
            };
            let resolved_nodes = match &self.target {
                PropertiesTarget::Nodes { .. } => self.resolved_nodes(cx),
                _ => None,
            };
            let key_states: std::collections::HashMap<String, bool> = match &self.target {
                PropertiesTarget::Layer { .. } => match &resolved_layer {
                    Some((_, layer, frame)) => {
                        let local_frame = layer_local_frame(layer, *frame);
                        sections
                            .iter()
                            .flat_map(|section| &section.fields)
                            .filter_map(|field| {
                                layer_field_keyframed(layer, field.key(), local_frame)
                                    .map(|keyed| (field.key().to_string(), keyed))
                            })
                            .collect()
                    }
                    None => std::collections::HashMap::new(),
                },
                PropertiesTarget::Nodes { .. } => match &resolved_nodes {
                    // Driven parameters render read-only; their stored
                    // keyframes are inert, so the key toggle is hidden. A
                    // parameter the node resolves itself (`sizing = "auto"`)
                    // is inert for the same reason and hides it too — the row
                    // is read-only, and a diamond beside it would add keys to
                    // a value nothing reads (UX invariant 6). The mode that
                    // decides that is itself not keyable: an animated mode
                    // decides nothing (`registry::mode_param`), so offering to
                    // animate it would promise a switch that never happens.
                    Some((nodes, driven, frame)) => {
                        let node = nodes.first().expect("resolved nodes are non-empty");
                        sections
                            .iter()
                            .flat_map(|section| &section.fields)
                            .filter(|field| !driven.iter().any(|d| d.key == field.key()))
                            .filter(|field| {
                                ravel_core::registry::derived_param(
                                    &self.registry,
                                    node,
                                    field.key(),
                                )
                                .is_none()
                                    && !ravel_core::registry::is_mode_parameter(
                                        &self.registry,
                                        &node.type_key,
                                        field.key(),
                                    )
                            })
                            .filter_map(|field| {
                                node_param_keyed(node, field.key(), Some(*frame))
                                    .map(|keyed| (field.key().to_string(), keyed))
                            })
                            .collect()
                    }
                    None => std::collections::HashMap::new(),
                },
                PropertiesTarget::Composition { .. }
                | PropertiesTarget::Layers { .. }
                | PropertiesTarget::MediaAsset { .. }
                | PropertiesTarget::Project
                | PropertiesTarget::Empty => std::collections::HashMap::new(),
            };

            // Per-parameter port toggle states for the first selected node
            // (param-input-ports-plan Phase 4).
            let port_states: std::collections::HashMap<String, PortToggleState> =
                match &resolved_nodes {
                    Some((nodes, driven, _)) => {
                        let node = nodes.first().expect("resolved nodes are non-empty");
                        if node.supports_param_ports() {
                            node.parameters
                                .iter()
                                .filter(|p| p.value.port_data_type().is_some())
                                // An identifier parameter cannot be exposed as
                                // a port (a wire would make the reference a
                                // function of the frame), so it carries no
                                // toggle — unless a port already exists, where
                                // the toggle is the only way to remove it. Same
                                // split as `toggle_param_port`, which refuses
                                // the exposing half and nothing else.
                                .filter(|p| {
                                    !ravel_core::composition::validate::is_identifier_parameter(
                                        &node.type_key,
                                        &p.key,
                                    ) || node.param_port_index(&p.key).is_some()
                                })
                                .map(|p| {
                                    let state = if driven.iter().any(|d| d.key == p.key) {
                                        PortToggleState::Connected
                                    } else if node.param_port_index(&p.key).is_some() {
                                        PortToggleState::Exposed
                                    } else {
                                        PortToggleState::Unexposed
                                    };
                                    (p.key.clone(), state)
                                })
                                .collect()
                        } else {
                            std::collections::HashMap::new()
                        }
                    }
                    None => std::collections::HashMap::new(),
                };
            let port_node = match &self.target {
                PropertiesTarget::Nodes { ids, .. } => ids.first().copied(),
                _ => None,
            };

            // Which of the first selected node's parameters can be, or already
            // are, part of the project's external contract (REQ-PROJ-006).
            // Both answers come from the core: `seed_value` decides what can be
            // declared, `bound_to` what already is. The panel only draws them.
            let exposed_states = self.exposed_states(&sections, cx);

            // Which sections are node-parameter groups the user may fold away,
            // and under which `(type_key, group)` the fold is remembered
            // (PGRP-3). `None` for every other section — the info and ports
            // sections stay open, as they always were.
            let param_group_keys = match &resolved_nodes {
                Some((nodes, ..)) => param_group_keys(
                    nodes.first().expect("resolved nodes are non-empty"),
                    &self.registry,
                    &sections,
                ),
                None => vec![None; sections.len()],
            };

            // The asset the Relink button acts on, `None` for every other
            // target. The button sits under the file reference rather than on
            // a row of its own values, because it replaces all of them.
            let relink_asset = match &self.target {
                PropertiesTarget::MediaAsset { id } => Some(*id),
                _ => None,
            };

            let mut accordion = Accordion::new("properties-accordion")
                .multiple(true)
                .small();
            for (index, section) in sections.into_iter().enumerate() {
                let fields = section.fields.clone();
                let relink = relink_asset.filter(|_| section.title == SECTION_FILE);
                let title: SharedString = ravel_i18n::translate(&section.title).into();
                // A section with no fold identity is always open.
                let open = !param_group_keys
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_some_and(|(type_key, group)| {
                        crate::panels::is_param_group_collapsed(type_key, group, cx)
                    });
                let scrubs = scrub_entities.clone();
                let strings = string_entities.clone();
                let field_expressions = field_expression_entities.clone();
                let selects = select_entities.clone();
                let colors = color_entities.clone();
                let curves = curve_entities.clone();
                let ramps = ramp_entities.clone();
                let expanded_rows = expanded_rows.clone();
                let ports = port_widgets.clone();
                let declarations = exposed_widgets.clone();
                let editor = editor.clone();
                let node_ids = node_ids.clone();
                let key_target = key_target.clone();
                let key_states = key_states.clone();
                let port_states = port_states.clone();
                let exposed_states = exposed_states.clone();
                let expression_entities = expression_entities.clone();
                let expression_rows = expression_rows.clone();
                let expression_drafts = expression_drafts.clone();
                let mono_family = mono_family.clone();

                accordion = accordion.item(move |item| {
                    let mut container = div().flex().flex_col().w_full();
                    for field in &fields {
                        let row = build_field_row(
                            field,
                            &scrubs,
                            &strings,
                            &field_expressions,
                            &selects,
                            &colors,
                            &expanded_rows,
                            &ports,
                            &declarations,
                            &editor,
                            &node_ids,
                            muted,
                            fg,
                            danger,
                        );
                        // The inline curve editor sits directly under its own
                        // row, so several open editors stay readable and each
                        // one stays next to the parameter it edits.
                        let curve_body = match field {
                            PropertyField::Curve { key, .. } if expanded_rows.contains(key) => {
                                curves.iter().find(|(k, _, _)| k == key).map(
                                    |(key, state, height)| {
                                        curve_editor_body(key, state, *height, &editor, muted)
                                    },
                                )
                            }
                            // A ramp row expands the same way, into the same
                            // slot, from the same shared expansion state.
                            PropertyField::Ramp { key, .. } if expanded_rows.contains(key) => ramps
                                .iter()
                                .find(|(k, ..)| k == key)
                                .map(|(key, state, picker, height, selected)| {
                                    ramp_editor_body(
                                        key, state, picker, *height, *selected, &editor, muted,
                                    )
                                }),
                            _ => None,
                        };
                        let key_button = match (&key_target, key_states.get(field.key())) {
                            (Some(target), Some(keyed)) => Some(key_toggle_button(
                                field.key(),
                                *keyed,
                                target,
                                active,
                                muted,
                            )),
                            _ => None,
                        };
                        let expression_row = expression_rows
                            .iter()
                            .find(|(k, _)| k == field.key())
                            .map(|(_, row)| row);
                        // The editor sits directly under its own row, like the
                        // inline curve editor, so a vector's components stay
                        // next to the values they drive.
                        let expression_body = match (port_node, expression_row) {
                            (Some(_), Some(row)) if row.is_attached() => {
                                Some(expression_editor_body(
                                    field.key(),
                                    row,
                                    &expression_entities,
                                    &expression_drafts,
                                    mono_family.clone(),
                                    muted,
                                    danger,
                                ))
                            }
                            _ => None,
                        };
                        let expression_button = match (port_node, expression_row) {
                            (Some(node_id), Some(row)) => Some(expression_toggle_button(
                                field.key(),
                                row.is_attached(),
                                row.attachable,
                                node_id,
                                active,
                                muted,
                                disabled,
                            )),
                            _ => None,
                        };
                        let port_button = match (port_node, port_states.get(field.key())) {
                            (Some(node_id), Some(state)) => Some(port_toggle_button(
                                field.key(),
                                *state,
                                node_id,
                                active,
                                muted,
                            )),
                            _ => None,
                        };
                        let exposed_button = match (port_node, exposed_states.get(field.key())) {
                            (Some(node_id), Some(declared)) => Some(exposed_toggle_button(
                                field.key(),
                                *declared,
                                node_id,
                                &editor,
                                active,
                                muted,
                            )),
                            _ => None,
                        };
                        if key_button.is_none()
                            && port_button.is_none()
                            && exposed_button.is_none()
                            && expression_button.is_none()
                        {
                            container = container.child(row);
                        } else {
                            let mut wrapper = div().flex().items_center();
                            if let Some(button) = exposed_button {
                                wrapper = wrapper.child(button);
                            }
                            if let Some(button) = port_button {
                                wrapper = wrapper.child(button);
                            }
                            if let Some(button) = key_button {
                                wrapper = wrapper.child(button);
                            }
                            if let Some(button) = expression_button {
                                wrapper = wrapper.child(button);
                            }
                            container = container
                                .child(wrapper.child(div().flex_grow_1().min_w_0().child(row)));
                        }
                        if let Some(body) = curve_body {
                            container = container.child(body);
                        }
                        if let Some(body) = expression_body {
                            container = container.child(body);
                        }
                    }
                    if let Some(asset_id) = relink {
                        container = container.child(relink_row(asset_id));
                    }
                    item.title(title.clone()).open(open).child(container)
                });
            }
            // The Accordion reports the whole open set rather than the header
            // that moved, and it fires on any click that bubbles out of the
            // list — including the property rows. So this writes each fold
            // through `set_param_group_collapsed`, which returns whether it
            // changed anything, and only a real change repaints.
            accordion = accordion.on_toggle_click({
                let keys = param_group_keys.clone();
                let editor = editor.clone();
                move |open, _window, cx| {
                    editor
                        .update(cx, |this, cx| this.apply_param_group_folds(&keys, open, cx))
                        .ok();
                }
            });
            // The Accordion fills its parent (`size_full` with `flex_1`
            // items whose content is `overflow_hidden`), so as a direct
            // child of the scroll container it would squash the sections
            // into the panel height and clip them instead of overflowing.
            // A shrink-proof wrapper with an indefinite height lets the
            // accordion measure to its content, giving the root something
            // to scroll.
            content = content.child(
                div()
                    .id("properties-scroll-content")
                    // Test hook for `VisualTestContext::debug_bounds`.
                    .debug_selector(|| "properties-scroll-content".into())
                    .w_full()
                    .flex_shrink_0()
                    .child(accordion),
            );
        }

        content
    }
}
