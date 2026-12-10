// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Structured widget binding tables, sync passes, and value-change routing for
//! [`super::PropertiesGpuiPanel`].

use gpui::*;
use gpui_component::select::{SelectEvent, SelectState};
use ravel_core::exposed::ExposedParameterError;
use ravel_core::id::NodeId;
use ravel_core::network::CustomPortType;
use ravel_i18n::t;
use ravel_ui::properties::exposed::ExposedRow;
use ravel_ui::properties::expression::{self, ExpressionScope};
use ravel_ui::properties::{PropertyField, PropertySection, PropertyValue};
use ravel_widgets::{
    ColorPickerEvent, ColorPickerState, EditorState, InputEvent, InputState, ParamCurveEditorState,
    ParamCurveEvent, ParamRampEditorState, ParamRampEvent, ScrubEvent, ScrubInputState,
    set_expression_error,
};

use super::expression::{ExpressionDraft, ExpressionRow};
use super::rows::{RowResize, port_type_label, vector_component_keys};
use super::{
    COLOR_COMMIT_QUIET, PropertiesGpuiPanel, PropertiesTarget, enum_option_label, hsla_from_rgba,
    rgba_from_hsla,
};

/// All parameter-row widget bindings retained across value refreshes.
#[derive(Default)]
pub(super) struct FieldBindings {
    pub(super) scrubs: Vec<(String, ScrubBinding)>,
    pub(super) strings: Vec<(String, StringBinding)>,
    pub(super) field_expressions: Vec<(String, FieldExpressionBinding)>,
    pub(super) selects: Vec<(String, SelectBinding)>,
    pub(super) colors: Vec<(String, ColorBinding)>,
    pub(super) curves: Vec<(String, CurveBinding)>,
    pub(super) ramps: Vec<(String, RampBinding)>,
}

impl FieldBindings {
    pub(super) fn clear(&mut self) {
        self.scrubs.clear();
        self.strings.clear();
        self.field_expressions.clear();
        self.selects.clear();
        self.colors.clear();
        self.curves.clear();
        self.ramps.clear();
    }
}

/// Gesture-scoped scrub and debounced colour-commit bookkeeping.
#[derive(Default)]
pub(super) struct ScrubGestureState {
    pub(super) edit_frame: Option<u64>,
    pub(super) frame_override: Option<u64>,
    pub(super) edit_vector: Option<(String, Vec<f32>)>,
    pub(super) pending_color_commit: Option<(String, PropertyValue, Vec<NodeId>)>,
    pub(super) color_commit_generation: u64,
}

/// Expression row metadata, retained inputs, and uncommitted drafts.
#[derive(Default)]
pub(super) struct ExpressionBindings {
    pub(super) rows: Vec<(String, ExpressionRow)>,
    pub(super) inputs: Vec<(String, usize, ExpressionBinding)>,
    pub(super) drafts: Vec<(String, usize, ExpressionDraft)>,
}

/// Custom interface port row widgets and error/rename state.
#[derive(Default)]
pub(super) struct PortBindings {
    pub(super) names: Vec<(String, StringBinding)>,
    pub(super) types: Vec<(String, SelectBinding)>,
    pub(super) groups: Vec<(String, StringBinding)>,
    pub(super) add: Option<PortAddBinding>,
    pub(super) type_options: Vec<CustomPortType>,
    pub(super) error: Option<SharedString>,
    pub(super) committed_rename: Option<(String, String)>,
}

impl PortBindings {
    pub(super) fn clear_widgets(&mut self) {
        self.names.clear();
        self.types.clear();
        self.groups.clear();
        self.add = None;
        self.type_options.clear();
    }
}

/// Exposed parameter declaration widgets and error/rename state.
#[derive(Default)]
pub(super) struct ExposedBindings {
    pub(super) names: Vec<(String, StringBinding)>,
    pub(super) descriptions: Vec<(String, StringBinding)>,
    pub(super) error: Option<SharedString>,
    pub(super) committed_rename: Option<(String, String)>,
}

impl ExposedBindings {
    pub(super) fn clear_widgets(&mut self) {
        self.names.clear();
        self.descriptions.clear();
    }
}

/// Panel-local view state for inline curve/ramp editor expansion and sizing.
#[derive(Default)]
pub(super) struct RowLayoutState {
    pub(super) expanded: std::collections::HashSet<String>,
    pub(super) heights: std::collections::HashMap<String, f32>,
    pub(super) resize: Option<RowResize>,
}

pub(super) fn fields_shape(
    sections: &[PropertySection],
) -> Vec<(String, std::mem::Discriminant<PropertyField>)> {
    sections
        .iter()
        .flat_map(|section| &section.fields)
        .map(|field| (field_shape_key(field), std::mem::discriminant(field)))
        .collect()
}

/// The part of a field's identity a rebuild has to watch.
///
/// For every value field that is the key: a new value reaches the widget
/// through `refresh_values`. A **port list** contributes its rows too — the
/// list is the node's shape, so adding, removing, renaming, retyping or
/// reordering a port changes which widgets exist and what they hold, and no
/// value-refresh path can rename a row's Input. Only a rebuild can.
///
/// An **enum** contributes its options for the same reason. Some option lists
/// are derived from the document rather than fixed by the parameter — the
/// Parent picker's sibling layers, the audio stream picker's streams — and
/// `refresh_values` cannot restock a `SelectState`. A Select left holding a
/// renamed or deleted layer would offer, and then write, a layer id the
/// composition no longer has.
pub(super) fn field_shape_key(field: &PropertyField) -> String {
    use std::fmt::Write as _;
    match field {
        PropertyField::PortList { key, rows, .. } => {
            let mut shape = key.clone();
            for row in rows {
                let _ = write!(
                    shape,
                    "\n{}\t{:?}\t{}\t{:?}",
                    row.name, row.port_type, row.fixed, row.group
                );
            }
            shape
        }
        // A declaration list changes shape the same way a port list does: the
        // rows *are* the widgets, so adding, removing, renaming or reordering
        // one has to rebuild them. The issue is fingerprinted too — it decides
        // whether the row renders its warning line.
        PropertyField::ExposedList { key, rows } => {
            let mut shape = key.clone();
            for row in rows {
                let _ = write!(
                    shape,
                    "\n{}\t{}\t{}\t{}\t{:?}",
                    row.name, row.value_type, row.default, row.description, row.issue
                );
            }
            shape
        }
        PropertyField::Enum { key, options, .. } => {
            let mut shape = key.clone();
            for option in options {
                let _ = write!(shape, "\n{}\t{}", option.value, option.label);
            }
            shape
        }
        _ => field.key().to_string(),
    }
}

pub(super) struct ScrubBinding {
    pub(super) state: Entity<ScrubInputState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

pub(super) struct SelectBinding {
    #[allow(dead_code)]
    pub(super) state: Entity<SelectState<Vec<SharedString>>>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

pub(super) struct StringBinding {
    pub(super) state: Entity<InputState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

/// An expression box and the subscription that feeds its edits back.
pub(super) struct ExpressionBinding {
    pub(super) state: Entity<EditorState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

/// The expression box of a string parameter that holds an expression
/// (`field.expression`), with the compile error of the text it holds.
pub(super) struct FieldExpressionBinding {
    pub(super) state: Entity<EditorState>,
    pub(super) scope: ExpressionScope,
    /// The message shown under the box; tracks the text as it is typed.
    pub(super) error: Option<String>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

pub(super) struct ColorBinding {
    pub(super) state: Entity<ColorPickerState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

pub(super) struct CurveBinding {
    pub(super) state: Entity<ParamCurveEditorState>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

/// A ramp row's widgets: the inline editor and the colour picker that edits
/// its selected stop. The picker is here rather than inside the editor because
/// `ColorPickerState` needs a `Window` — the constraint that puts every other
/// picker in this panel too.
pub(super) struct RampBinding {
    pub(super) state: Entity<ParamRampEditorState>,
    pub(super) picker: Entity<ColorPickerState>,
    #[allow(dead_code)]
    pub(super) subs: [Subscription; 2],
}

/// The trailing "add a port" row of the Ports section: a name to type and the
/// type the new port gets. It is not bound to any port, so it lives beside
/// the per-row bindings rather than in them.
pub(super) struct PortAddBinding {
    pub(super) name: Entity<InputState>,
    pub(super) port_type: Entity<SelectState<Vec<SharedString>>>,
    #[allow(dead_code)]
    pub(super) sub: Subscription,
}

/// The name Input and type Select of the Ports section's trailing add row.
type PortAddWidgets = (Entity<InputState>, Entity<SelectState<Vec<SharedString>>>);

/// Everything the Ports section renders with, collected from the panel before
/// `render` walks the sections (render itself only reads).
#[derive(Clone)]
pub(super) struct PortWidgets {
    pub(super) names: Vec<(String, Entity<InputState>)>,
    pub(super) types: Vec<(String, Entity<SelectState<Vec<SharedString>>>)>,
    pub(super) groups: Vec<(String, Entity<InputState>)>,
    pub(super) add: Option<PortAddWidgets>,
    pub(super) error: Option<SharedString>,
}

/// Everything the declarations section renders with, collected from the panel
/// before `render` walks the sections (render itself only reads).
#[derive(Clone)]
pub(super) struct ExposedWidgets {
    pub(super) names: Vec<(String, Entity<InputState>)>,
    pub(super) descriptions: Vec<(String, Entity<InputState>)>,
    pub(super) error: Option<SharedString>,
}

/// The message shown under the declarations list for a refused edit.
///
/// The vocabulary is the core's ([`ExposedParameterError`]) so that the panel
/// never invents a reason of its own; `UnknownName` has no key because the
/// panel only ever names rows it just rendered, so reaching it means the list
/// and the document disagreed — a bug, not something to explain to the user.
pub(super) fn exposed_error_message(err: &ExposedParameterError) -> SharedString {
    let key = match err {
        ExposedParameterError::EmptyName => "properties.exposed.error.empty_name",
        ExposedParameterError::DuplicateName(_) => "properties.exposed.error.duplicate",
        ExposedParameterError::DefaultTypeMismatch { .. }
        | ExposedParameterError::NonFiniteDefault(_)
        | ExposedParameterError::UnknownName(_) => "properties.exposed.error.failed",
    };
    SharedString::from(ravel_i18n::translate(key))
}

impl PropertiesGpuiPanel {
    pub(super) fn route_change(
        &mut self,
        key: &str,
        value: PropertyValue,
        commit: bool,
        node_ids: &[NodeId],
        cx: &mut Context<Self>,
    ) {
        if matches!(self.target, PropertiesTarget::Layer { .. }) {
            self.apply_layer_change(key, value, commit, cx);
            return;
        }
        if matches!(self.target, PropertiesTarget::Composition { .. }) {
            self.apply_composition_change(key, value, commit, cx);
            return;
        }
        if matches!(self.target, PropertiesTarget::MediaAsset { .. }) {
            self.apply_media_asset_change(key, value, cx);
            return;
        }
        // A multi-layer target has no editable field (REQ-UI-013 v1): a widget
        // left over from the previous single-layer target must not route an
        // edit at a selection this panel cannot apply it to.
        if matches!(self.target, PropertiesTarget::Layers { .. }) {
            return;
        }
        // Defensive: a stale widget binding (e.g. an in-flight scrub whose
        // parameter just became driven by a connected port) must not edit
        // the inert stored fallback.
        if let PropertiesTarget::Nodes { .. } = &self.target
            && let Some((_, driven, _)) = self.resolved_nodes(cx)
            && driven.iter().any(|d| d.key == key)
        {
            return;
        }
        if node_ids.is_empty() {
            return;
        }
        let PropertiesTarget::Nodes { network, .. } = &self.target else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let network = network.clone();
        let node_ids = node_ids.to_vec();
        let key = key.to_string();
        let frame = self.scrub_gesture.frame_override;
        cx.defer(move |cx| {
            crate::panels::node_ops::apply_property_change_at(
                &project, &network, &node_ids, &key, &value, commit, frame, cx,
            );
        });
    }

    /// Handles a scrub's events common to every field: records the frame when
    /// its text editor opens, and returns `(value, commit)` for the rest. A
    /// commit typed in the editor is keyed at that recorded frame (set into
    /// `frame_override` for the `route_change` that follows); a drag commit
    /// keeps the playhead.
    pub(super) fn scrub_event(
        &mut self,
        state: &Entity<ScrubInputState>,
        event: &ScrubEvent,
        cx: &App,
    ) -> Option<(f32, bool)> {
        self.scrub_gesture.frame_override = None;
        match event {
            ScrubEvent::Change(v) => Some((*v, false)),
            ScrubEvent::Commit(v) => {
                if state.read(cx).last_commit_was_edit() {
                    self.scrub_gesture.frame_override = self.scrub_gesture.edit_frame.take();
                }
                Some((*v, true))
            }
            ScrubEvent::EditStarted => {
                self.scrub_gesture.edit_frame = Some(Self::playback_frame(cx));
                None
            }
        }
    }

    /// Commit the current text once on Enter or blur. Updating the retained
    /// section value before routing also suppresses the blur that follows an
    /// Enter from creating a second undo step.
    pub(super) fn commit_string_change(
        &mut self,
        key: &str,
        value: String,
        node_ids: &[NodeId],
        cx: &mut Context<Self>,
    ) {
        let unchanged = self
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .any(|field| {
                matches!(
                    field,
                    PropertyField::String {
                        key: field_key,
                        value: current,
                    } if field_key == key && current == &value
                )
            });
        if unchanged {
            return;
        }
        let property_value = PropertyValue::String(value);
        self.update_field_value(key, &property_value);
        self.route_change(key, property_value, true, node_ids, cx);
        // A refused edit — a blank composition name, a blank asset path —
        // changes no document, so nothing else would ever put the retained
        // value back and the row would keep displaying text that is not in
        // the document. Reading the sections back from the document is what
        // makes "refused" visible: the Input still shows what the user typed
        // while it has focus (never yank text from under a typist), and
        // `sync_string_widgets` snaps it back the moment it loses focus.
        //
        // Only for the targets this panel applies itself, which it has already
        // committed by now. A node edit travels through the owning node editor
        // and is not in the document yet, so re-reading here would restore the
        // pre-edit value — and the blur that follows an Enter would then see a
        // *changed* value and commit a second undo step.
        if !matches!(self.target, PropertiesTarget::Nodes { .. }) {
            self.refresh_values(cx);
        }
    }

    /// Apply a color picker change live and debounce the undo commit: the
    /// picker emits `Change` per slider tick without a gesture-end event,
    /// so the commit fires after [`COLOR_COMMIT_QUIET`] of silence (one
    /// undo step per picker gesture, REQ-LAYER-009 granularity).
    pub(super) fn apply_color_change(
        &mut self,
        key: &str,
        value: PropertyValue,
        node_ids: &[NodeId],
        cx: &mut Context<Self>,
    ) {
        // One slot carries the pending commit, so a gesture on a *different*
        // row would overwrite an edit that is already live in the document.
        // Reusing the slot for the same row is the debounce doing its job —
        // the later value supersedes the earlier one and both belong to the
        // same undo step — so only a different row flushes first.
        if self
            .scrub_gesture
            .pending_color_commit
            .as_ref()
            .is_some_and(|(pending, _, ids)| pending != key || ids != node_ids)
        {
            self.flush_pending_color_commit(cx);
        }
        self.route_change(key, value.clone(), false, node_ids, cx);
        self.scrub_gesture.color_commit_generation += 1;
        let generation = self.scrub_gesture.color_commit_generation;
        self.scrub_gesture.pending_color_commit = Some((key.to_string(), value, node_ids.to_vec()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COLOR_COMMIT_QUIET).await;
            this.update(cx, |this, cx| {
                if this.scrub_gesture.color_commit_generation != generation {
                    return;
                }
                this.flush_pending_color_commit(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Commit a pending color edit before the slot that carries it is cleared
    /// or reused.
    ///
    /// The live `Change` already reached the document through `apply_document`
    /// (no undo step); dropping the commit would leave that value folded into
    /// whatever undo step comes next. Bumping the generation cancels the timer
    /// that was going to do this.
    pub(super) fn flush_pending_color_commit(&mut self, cx: &mut Context<Self>) {
        let Some((key, value, ids)) = self.scrub_gesture.pending_color_commit.take() else {
            return;
        };
        self.scrub_gesture.color_commit_generation += 1;
        self.route_change(&key, value, true, &ids, cx);
    }

    /// Push the sections' current color values into idle picker widgets so
    /// undo, playback, and external edits refresh the swatch
    /// (`ColorPickerState::set_value` needs a `Window`, so this runs from
    /// `render` rather than the global observers). A pending uncommitted
    /// edit means the picker is the source of truth — skip the sync.
    pub(super) fn sync_color_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrub_gesture.pending_color_commit.is_some() {
            return;
        }
        let mut updates: Vec<(Entity<ColorPickerState>, Hsla)> = Vec::new();
        for section in &self.sections {
            for field in &section.fields {
                let PropertyField::Color { key, r, g, b, a } = field else {
                    continue;
                };
                let Some((_, binding)) = self.fields.colors.iter().find(|(k, _)| k == key) else {
                    continue;
                };
                // Compared in the working space, which is the space the
                // field is in — converting the picker back is the only way
                // the two are comparable at all.
                let differs = binding.state.read(cx).value().is_none_or(|current| {
                    let current = rgba_from_hsla(current);
                    (current[0] - r).abs() > 1e-3
                        || (current[1] - g).abs() > 1e-3
                        || (current[2] - b).abs() > 1e-3
                        || (current[3] - a).abs() > 1e-3
                });
                if differs {
                    updates.push((binding.state.clone(), hsla_from_rgba(*r, *g, *b, *a)));
                }
            }
        }
        // A ramp row's picker shows the *selected stop*, which lives in the
        // editor's view state rather than in the field, so it is synced from
        // there — but for the same reasons and on the same render-time terms.
        for (_, binding) in &self.fields.ramps {
            let Some(stop) = binding.state.read(cx).selected_stop() else {
                continue;
            };
            let differs = binding.picker.read(cx).value().is_none_or(|current| {
                let current = rgba_from_hsla(current);
                (current[0] - stop.color.r).abs() > 1e-3
                    || (current[1] - stop.color.g).abs() > 1e-3
                    || (current[2] - stop.color.b).abs() > 1e-3
                    || (current[3] - stop.color.a).abs() > 1e-3
            });
            if differs {
                updates.push((
                    binding.picker.clone(),
                    hsla_from_rgba(stop.color.r, stop.color.g, stop.color.b, stop.color.a),
                ));
            }
        }
        for (state, value) in updates {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    /// Push refreshed field values into idle text inputs. Both the focus query
    /// and `InputState::set_value` need a `Window`, so refresh observers update
    /// `sections` and the next render performs this synchronization.
    pub(super) fn sync_string_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut updates: Vec<(Entity<InputState>, String)> = Vec::new();
        for section in &self.sections {
            for field in &section.fields {
                let PropertyField::String { key, value } = field else {
                    continue;
                };
                let Some((_, binding)) = self.fields.strings.iter().find(|(k, _)| k == key) else {
                    continue;
                };
                let state = binding.state.read(cx);
                if !state.focus_handle(cx).is_focused(window) && state.value().as_ref() != value {
                    updates.push((binding.state.clone(), value.clone()));
                }
            }
        }
        for (state, value) in updates {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.sync_field_expression_widgets(window, cx);
    }

    /// The same sync for the expression boxes of string parameters.
    pub(super) fn sync_field_expression_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut updates: Vec<(String, Entity<EditorState>, ExpressionScope, String)> = Vec::new();
        for section in &self.sections {
            for field in &section.fields {
                let PropertyField::String { key, value } = field else {
                    continue;
                };
                let Some((_, binding)) =
                    self.fields.field_expressions.iter().find(|(k, _)| k == key)
                else {
                    continue;
                };
                let state = binding.state.read(cx);
                if !state.focus_handle(cx).is_focused(window) && state.value().as_ref() != value {
                    updates.push((
                        key.clone(),
                        binding.state.clone(),
                        binding.scope,
                        value.clone(),
                    ));
                }
            }
        }
        for (key, state, scope, value) in updates {
            // `set_value` clears the underline and emits no `Change`, so the
            // message and underline of the new text are set here.
            let diagnostic = expression::compile_diagnostic_in(&value, scope);
            state.update(cx, |state, cx| state.set_value(value, window, cx));
            set_expression_error(
                &state,
                diagnostic
                    .as_ref()
                    .map(|(message, span)| (*span, message.as_str())),
                cx,
            );
            if let Some((_, binding)) = self
                .fields
                .field_expressions
                .iter_mut()
                .find(|(k, _)| *k == key)
            {
                binding.error = diagnostic.map(|(message, _)| message);
            }
        }
    }

    /// Push refreshed enum values into retained select widgets (same
    /// Window-dependent render-time pattern as `sync_string_widgets`), so
    /// external changes — undo/redo, a same-target refresh — reach the
    /// dropdown selection.
    pub(super) fn sync_select_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        type SelectUpdate = (
            Entity<SelectState<Vec<SharedString>>>,
            Option<gpui_component::IndexPath>,
        );
        let mut updates: Vec<SelectUpdate> = Vec::new();
        for section in &self.sections {
            for field in &section.fields {
                let PropertyField::Enum {
                    key,
                    value,
                    options,
                } = field
                else {
                    continue;
                };
                let Some((_, binding)) = self.fields.selects.iter().find(|(k, _)| k == key) else {
                    continue;
                };
                // The Select holds the option's *label*, so compare like for
                // like — a value that is a locale key would otherwise never
                // match and the index would be re-set on every render.
                let index = options.iter().position(|o| &o.value == value);
                let selected = index.map(|i| enum_option_label(&options[i]));
                let current = binding.state.read(cx).selected_value().cloned();
                if current.as_deref() != selected.as_deref() {
                    let idx = index.map(|i| gpui_component::IndexPath::default().row(i));
                    updates.push((binding.state.clone(), idx));
                }
            }
        }
        for (state, idx) in updates {
            state.update(cx, |state, cx| state.set_selected_index(idx, window, cx));
        }
    }

    pub(super) fn update_field_value(&mut self, key: &str, value: &PropertyValue) {
        for section in &mut self.sections {
            for field in &mut section.fields {
                if field.key() != key {
                    continue;
                }
                match (field, value) {
                    (PropertyField::Float { value: v, .. }, PropertyValue::Float(new)) => {
                        *v = *new;
                    }
                    (PropertyField::Int { value: v, .. }, PropertyValue::Int(new)) => {
                        *v = *new;
                    }
                    (PropertyField::Bool { value: v, .. }, PropertyValue::Bool(new)) => {
                        *v = *new;
                    }
                    (PropertyField::String { value: v, .. }, PropertyValue::String(new)) => {
                        *v = new.clone();
                    }
                    (PropertyField::Enum { value: v, .. }, PropertyValue::String(new)) => {
                        *v = new.clone();
                    }
                    (
                        PropertyField::Color { r, g, b, a, .. },
                        PropertyValue::Color {
                            r: nr,
                            g: ng,
                            b: nb,
                            a: na,
                        },
                    ) => {
                        (*r, *g, *b, *a) = (*nr, *ng, *nb, *na);
                    }
                    (PropertyField::Vector { components, .. }, PropertyValue::Vector(new)) => {
                        components.clone_from(new);
                    }
                    (PropertyField::Curve { curve, .. }, PropertyValue::Curve(new)) => {
                        curve.clone_from(new);
                    }
                    (PropertyField::Ramp { ramp, .. }, PropertyValue::Ramp(new)) => {
                        ramp.clone_from(new);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn rebuild_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let span = tracing::debug_span!("rebuild_widgets");
        let _guard = span.enter();
        self.needs_rebuild = false;
        self.expressions.inputs.clear();
        self.fields.clear();
        self.ports.clear_widgets();
        self.exposed.clear_widgets();
        // The rename records belong to the Inputs being replaced here.
        self.ports.committed_rename = None;
        self.exposed.committed_rename = None;

        let sections = self.sections_for_target(cx);
        self.expressions.rows = self.expression_rows(cx);
        let node_ids = match &self.target {
            PropertiesTarget::Nodes { ids, .. } => ids.clone(),
            _ => Vec::new(),
        };
        // A draft belongs to a component that still has a box. Once the
        // component stops being driven — detached, or the target changed —
        // there is nothing to commit it into, and keeping it would let a stale
        // source reappear in an unrelated parameter that happens to share the
        // key.
        let driven = self.expressions.rows.clone();
        self.expressions.drafts.retain(|(key, component, _)| {
            driven
                .iter()
                .find(|(field_key, _)| field_key == key)
                .and_then(|(_, row)| row.components.get(*component))
                .is_some_and(Option::is_some)
        });
        self.build_expression_inputs(&node_ids, window, cx);
        let type_key = self
            .resolved_nodes(cx)
            .and_then(|(nodes, _, _)| nodes.first().map(|node| node.type_key.clone()));

        for section in &sections {
            for field in &section.fields {
                // (value, hard range, ui range, integer?) for numeric fields.
                let numeric = match field {
                    PropertyField::Float {
                        value,
                        range,
                        ui_range,
                        ..
                    } => Some((*value, range.clone(), ui_range.clone(), false)),
                    PropertyField::Int {
                        value,
                        range,
                        ui_range,
                        ..
                    } => Some((
                        *value as f32,
                        range
                            .clone()
                            .map(|r| (*r.start() as f32)..=(*r.end() as f32)),
                        ui_range
                            .clone()
                            .map(|r| (*r.start() as f32)..=(*r.end() as f32)),
                        true,
                    )),
                    _ => None,
                };

                if let Some((value, hard, ui, integer)) = numeric {
                    let key = field.key().to_string();
                    let state = ScrubInputState::new(value)
                        .hard_range(hard)
                        .ui_range(ui)
                        .integer(integer);
                    let entity = cx.new(|_| state);
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let sub = cx.subscribe(&entity, move |this, state, event: &ScrubEvent, cx| {
                        let Some((val, commit)) = this.scrub_event(&state, event, cx) else {
                            return;
                        };
                        let value = if integer {
                            PropertyValue::Int(val.round() as i32)
                        } else {
                            PropertyValue::Float(val)
                        };
                        this.route_change(&field_key, value, commit, &ids, cx);
                        this.scrub_gesture.frame_override = None;
                    });
                    self.fields
                        .scrubs
                        .push((key, ScrubBinding { state: entity, sub }));
                }

                if let PropertyField::String { key, value } = field
                    && let Some(scope) = type_key
                        .as_deref()
                        .and_then(|type_key| expression::string_parameter_scope(type_key, key))
                {
                    self.build_field_expression(key, value, scope, &node_ids, window, cx);
                } else if let PropertyField::String { key, value } = field {
                    let entity =
                        cx.new(|cx| InputState::new(window, cx).default_value(value.clone()));
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let sub = cx.subscribe_in(
                        &entity,
                        window,
                        move |this, state, event: &InputEvent, _window, cx| match event {
                            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                                let value = state.read(cx).value().to_string();
                                this.commit_string_change(&field_key, value, &ids, cx);
                            }
                            InputEvent::Change | InputEvent::Focus => {}
                        },
                    );
                    self.fields
                        .strings
                        .push((key.clone(), StringBinding { state: entity, sub }));
                }

                if let PropertyField::Vector {
                    key,
                    components,
                    range,
                    ui_range,
                    ..
                } = field
                {
                    let component_keys = vector_component_keys(key, components.len());
                    for (component, (component_key, value)) in
                        component_keys.into_iter().zip(components).enumerate()
                    {
                        let state = ScrubInputState::new(*value)
                            .hard_range(range.clone())
                            .ui_range(ui_range.clone());
                        let entity = cx.new(|_| state);
                        let field_key = key.clone();
                        let ids = node_ids.clone();
                        let sub =
                            cx.subscribe(&entity, move |this, state, event: &ScrubEvent, cx| {
                                let started = matches!(event, ScrubEvent::EditStarted);
                                let Some((val, commit)) = this.scrub_event(&state, event, cx)
                                else {
                                    if started {
                                        this.scrub_gesture.edit_vector = this
                                            .sections
                                            .iter()
                                            .flat_map(|s| &s.fields)
                                            .find_map(|f| match f {
                                                PropertyField::Vector {
                                                    key, components, ..
                                                } if *key == field_key => {
                                                    Some((key.clone(), components.clone()))
                                                }
                                                _ => None,
                                            });
                                    }
                                    return;
                                };
                                // The other components keep their current
                                // section values — or, for a typed commit,
                                // the ones showing when the edit started.
                                let typed = this.scrub_gesture.frame_override.is_some();
                                let snapshot = this
                                    .scrub_gesture
                                    .edit_vector
                                    .take()
                                    .filter(|(key, _)| typed && *key == field_key)
                                    .map(|(_, components)| components);
                                let Some(PropertyField::Vector { components, .. }) = this
                                    .sections
                                    .iter()
                                    .flat_map(|s| &s.fields)
                                    .find(|f| f.key() == field_key)
                                else {
                                    this.scrub_gesture.frame_override = None;
                                    return;
                                };
                                let mut components = snapshot.unwrap_or_else(|| components.clone());
                                if component >= components.len() {
                                    this.scrub_gesture.frame_override = None;
                                    return;
                                }
                                components[component] = val;
                                let value = PropertyValue::Vector(components);
                                this.route_change(&field_key, value, commit, &ids, cx);
                                this.scrub_gesture.frame_override = None;
                            });
                        self.fields
                            .scrubs
                            .push((component_key, ScrubBinding { state: entity, sub }));
                    }
                }

                if let PropertyField::Color { key, r, g, b, a } = field {
                    let entity = cx.new(|cx| {
                        ColorPickerState::new(window, cx)
                            .default_value(hsla_from_rgba(*r, *g, *b, *a))
                    });
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let sub = cx.subscribe(
                        &entity,
                        move |this, _state, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(Some(hsla)) = event else {
                                return;
                            };
                            // The picker speaks display-referred `Hsla`;
                            // parameter colours are working-space linear
                            // light (`CM-2`), so the edit is decoded on the
                            // way in.
                            let rgba = rgba_from_hsla(*hsla);
                            let value = PropertyValue::Color {
                                r: rgba[0],
                                g: rgba[1],
                                b: rgba[2],
                                a: rgba[3],
                            };
                            this.apply_color_change(&field_key, value, &ids, cx);
                        },
                    );
                    self.fields
                        .colors
                        .push((key.clone(), ColorBinding { state: entity, sub }));
                }

                if let PropertyField::Curve { key, curve } = field {
                    let entity = cx.new(|cx| ParamCurveEditorState::new(curve.clone(), cx));
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let sub =
                        cx.subscribe(&entity, move |this, _state, event: &ParamCurveEvent, cx| {
                            // Same gesture granularity as a scrub: live point
                            // moves apply without undo, the gesture's Commit
                            // records one Document undo step.
                            let (curve, commit) = match event {
                                ParamCurveEvent::Change(curve) => (curve.clone(), false),
                                ParamCurveEvent::Commit(curve) => (curve.clone(), true),
                            };
                            let value = PropertyValue::Curve(curve);
                            this.update_field_value(&field_key, &value);
                            this.route_change(&field_key, value, commit, &ids, cx);
                        });
                    self.fields
                        .curves
                        .push((key.clone(), CurveBinding { state: entity, sub }));
                }

                if let PropertyField::Ramp { key, ramp } = field {
                    let state = cx.new(|cx| ParamRampEditorState::new(ramp.clone(), cx));
                    // Nothing is selected yet, so the picker opens on the
                    // ramp's first stop rather than on an arbitrary colour;
                    // `sync_color_widgets` takes it over from the selection.
                    let seed = ramp.stops().first().map(|stop| {
                        hsla_from_rgba(stop.color.r, stop.color.g, stop.color.b, stop.color.a)
                    });
                    let picker = cx.new(|cx| {
                        let picker = ColorPickerState::new(window, cx);
                        match seed {
                            Some(value) => picker.default_value(value),
                            None => picker,
                        }
                    });
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let state_sub =
                        cx.subscribe(&state, move |this, _state, event: &ParamRampEvent, cx| {
                            // Same gesture granularity as a curve: live stop
                            // moves apply without undo, the gesture's Commit
                            // records one Document undo step.
                            let (ramp, commit) = match event {
                                ParamRampEvent::Change(ramp) => (ramp.clone(), false),
                                ParamRampEvent::Commit(ramp) => (ramp.clone(), true),
                            };
                            let value = PropertyValue::Ramp(ramp);
                            this.update_field_value(&field_key, &value);
                            this.route_change(&field_key, value, commit, &ids, cx);
                        });
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    let edited = state.clone();
                    let picker_sub = cx.subscribe(
                        &picker,
                        move |this, _picker, event: &ColorPickerEvent, cx| {
                            let ColorPickerEvent::Change(Some(hsla)) = event else {
                                return;
                            };
                            let rgba = rgba_from_hsla(*hsla);
                            let color =
                                ravel_core::types::Color::new(rgba[0], rgba[1], rgba[2], rgba[3]);
                            // No stop selected — or one that just went away —
                            // means there is nothing to recolour.
                            let Some(ramp) =
                                edited.update(cx, |state, cx| state.set_selected_color(color, cx))
                            else {
                                return;
                            };
                            let value = PropertyValue::Ramp(ramp);
                            this.update_field_value(&field_key, &value);
                            // The picker emits a change per slider tick with
                            // no gesture-end event, so the undo step is
                            // debounced exactly as a Color row's is.
                            this.apply_color_change(&field_key, value, &ids, cx);
                        },
                    );
                    self.fields.ramps.push((
                        key.clone(),
                        RampBinding {
                            state,
                            picker,
                            subs: [state_sub, picker_sub],
                        },
                    ));
                }

                if let PropertyField::Enum {
                    key,
                    value,
                    options,
                } = field
                {
                    let items: Vec<SharedString> = options
                        .iter()
                        .map(|option| SharedString::from(enum_option_label(option)))
                        .collect();
                    let selected_idx = options.iter().position(|o| &o.value == value);
                    let idx_path =
                        selected_idx.map(|i| gpui_component::IndexPath::default().row(i));
                    let entity = cx.new(|cx| SelectState::new(items.clone(), idx_path, window, cx));
                    let field_key = key.clone();
                    let ids = node_ids.clone();
                    // The Select answers with the *label*; the stored options
                    // travel beside it so the edit writes the value, not the
                    // wording (the Ports type menu does the same).
                    let stored = options.clone();
                    let sub = cx.subscribe_in(
                        &entity,
                        window,
                        move |this, _state, event: &SelectEvent<Vec<SharedString>>, _window, cx| {
                            if let SelectEvent::Confirm(Some(val)) = event {
                                let Some(option) = items
                                    .iter()
                                    .position(|label| label == val)
                                    .and_then(|index| stored.get(index))
                                else {
                                    return;
                                };
                                let value = PropertyValue::String(option.value.clone());
                                this.route_change(&field_key, value, true, &ids, cx);
                            }
                        },
                    );
                    self.fields
                        .selects
                        .push((key.clone(), SelectBinding { state: entity, sub }));
                }

                if let PropertyField::PortList { rows, options, .. } = field {
                    self.build_port_widgets(rows, options, window, cx);
                }

                if let PropertyField::ExposedList { rows, .. } = field {
                    self.build_exposed_widgets(rows, window, cx);
                }
            }
        }
        self.sections = sections;
    }

    /// Build the declarations section's widgets: a name Input and a
    /// description Input per row.
    ///
    /// There is no widget for the type or the default. Both are decided when
    /// the parameter is exposed and are read back from the declaration, so an
    /// editor for them would offer to build a contract the core would refuse.
    pub(super) fn build_exposed_widgets(
        &mut self,
        rows: &[ExposedRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for row in rows {
            let entity = cx.new(|cx| InputState::new(window, cx).default_value(row.name.clone()));
            let old_name = row.name.clone();
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, state, event: &InputEvent, _window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = state.read(cx).value().to_string();
                        this.rename_declaration(&old_name, value, cx);
                    }
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
            self.exposed
                .names
                .push((row.name.clone(), StringBinding { state: entity, sub }));

            let entity = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(row.description.clone())
                    .placeholder(SharedString::from(t!("properties.exposed.description")))
            });
            let name = row.name.clone();
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, state, event: &InputEvent, _window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = state.read(cx).value().to_string();
                        this.describe_declaration(&name, value, cx);
                    }
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
            self.exposed
                .descriptions
                .push((row.name.clone(), StringBinding { state: entity, sub }));
        }
    }

    /// Build one text Input per expression-driven component.
    ///
    /// Committing on Enter *and* on blur is what makes the editor
    /// non-obstructive: the author can click away mid-expression and the text
    /// is kept. `set_param_expression` stores whatever is in the box, compiling
    /// or not, so nothing here inspects the source before sending it.
    ///
    pub(super) fn build_port_widgets(
        &mut self,
        rows: &[ravel_ui::properties::PortRow],
        options: &[CustomPortType],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ports.type_options = options.to_vec();
        let labels: Vec<SharedString> = options
            .iter()
            .map(|port_type| SharedString::from(port_type_label(Some(*port_type))))
            .collect();

        for row in rows.iter().filter(|row| !row.fixed) {
            let entity = cx.new(|cx| InputState::new(window, cx).default_value(row.name.clone()));
            let old_name = row.name.clone();
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, state, event: &InputEvent, _window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = state.read(cx).value().to_string();
                        this.rename_port(&old_name, value, cx);
                    }
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
            self.ports
                .names
                .push((row.name.clone(), StringBinding { state: entity, sub }));

            // A row whose wire type no menu entry describes starts unselected
            // rather than silently claiming to be the first type in the list.
            let selected = options
                .iter()
                .position(|port_type| Some(*port_type) == row.port_type)
                .map(|index| gpui_component::IndexPath::default().row(index));
            let entity = cx.new(|cx| SelectState::new(labels.clone(), selected, window, cx));
            let name = row.name.clone();
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, _state, event: &SelectEvent<Vec<SharedString>>, _window, cx| {
                    if let SelectEvent::Confirm(Some(label)) = event {
                        this.retype_port(&name, label, cx);
                    }
                },
            );
            self.ports
                .types
                .push((row.name.clone(), SelectBinding { state: entity, sub }));

            // Only a port that has a parameter can carry a group; a wire-only
            // custom type has none, so it gets no Input at all rather than one
            // whose edit the core would refuse.
            let Some(group) = row.group.clone() else {
                continue;
            };
            let entity = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(SharedString::from(t!("properties.ports.group")))
                    .default_value(group)
            });
            let name = row.name.clone();
            let sub = cx.subscribe_in(
                &entity,
                window,
                move |this, state, event: &InputEvent, _window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let value = state.read(cx).value().to_string();
                        this.set_port_group(&name, value, cx);
                    }
                    InputEvent::Change | InputEvent::Focus => {}
                },
            );
            self.ports
                .groups
                .push((row.name.clone(), StringBinding { state: entity, sub }));
        }

        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(SharedString::from(t!("properties.ports.new_name")))
        });
        let sub = cx.subscribe_in(
            &name,
            window,
            move |this, _state, event: &InputEvent, _window, cx| {
                // Enter adds; a blur does not, so clicking away from a
                // half-typed name abandons it instead of creating a port.
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_port(cx);
                }
            },
        );
        let port_type = cx.new(|cx| {
            SelectState::new(
                labels,
                Some(gpui_component::IndexPath::default().row(0)),
                window,
                cx,
            )
        });
        self.ports.add = Some(PortAddBinding {
            name,
            port_type,
            sub,
        });
    }
}
