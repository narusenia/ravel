// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Properties panel — GPUI view for inspecting and editing node parameters
//! and layer shell attributes.
//!
//! The panel never stores value snapshots: the `SelectedPropertiesTarget`
//! global only identifies the target (owning composition + layer id, or
//! owning network + node ids) and the panel resolves current values from
//! the [`ProjectState`] document whenever it builds or refreshes sections.
//! It observes the `ProjectState` entity (edits, undo/redo, live gesture
//! updates) and the shared `PlaybackPosition` (animated values track the
//! playhead), refreshing values in place so in-flight scrub gestures keep
//! their widget entities.
//!
//! Node edits call the node editor directly through the durable
//! `NodeEditorHandle` registry (the editor owns the network context). The
//! call is deferred so detached panels never update an entity in another
//! window from within their own update. Layer targets edit the document
//! directly through [`ProjectState`]: shell attributes
//! (timing / transform / opacity / blend / adjustment) and the In node's
//! custom parameters (REQ-LAYER-002) map back via
//! `ravel_ui::properties::layer::apply_layer_field`, with the usual
//! scrub-gesture undo granularity (live `Change`s apply, the ending
//! `Commit` records one Document undo step).
//!
//! Curve parameters (`PropertyField::Curve`) render as one row with a
//! thumbnail that expands an inline [`ParamCurveEditor`](ravel_widgets::ParamCurveEditor) directly underneath
//! itself. Which rows are expanded and how tall each editor is, is **panel
//! view state**: it never reaches the [`ProjectState`] document, so expanding
//! or collapsing a row records no undo step and undo never changes it. Any
//! number of rows can be expanded at once. Point edits follow the scrub
//! gesture contract (live `Change`s apply, the ending `Commit` records one
//! Document undo step).
//!
//! Animatable fields (shell transform/opacity channels, channel-backed
//! custom parameters, node `Float`/`Channel*` parameters) carry a small
//! ◆/◇ toggle left of their label that inserts or removes a keyframe at
//! the current layer-local frame (REQ-LAYER-004). Layer toggles edit the
//! document through [`ProjectState`]; node toggles route to the node
//! editor through the `NodeEditorHandle` global.

mod bindings;
mod expression;
mod rows;
#[cfg(test)]
mod tests;

use gpui::*;
use gpui_component::select::SelectState;
use ravel_core::composition::{AssetMetadata, Document, Layer, MediaAssetEntry};
use ravel_core::eval::EvalContext;
use ravel_core::exposed::{
    ExposedBinding, ExposedParameter, ExposedParameterError, ExposedParameters,
};
use ravel_core::graph::{Node, ParameterValue};
use ravel_core::id::{CompId, NodeId};
use ravel_core::network::{CustomPortType, NetworkError};
use ravel_core::registry::{NodeRegistry, ParamOption};
use ravel_core::runtime::InvalidationHint;
use ravel_core::types::FrameRate;
use ravel_i18n::t;
use ravel_nodes::builtin::register_builtins;
use ravel_ui::document::{CompositionSettings, resolve_network, update_composition, update_layer};
use ravel_ui::invalidation::layer_field_hint;
use ravel_ui::keyframes::{PropertyRowId, layer_local_frame};
use ravel_ui::panels::timeline::PropertyGroup;
use ravel_ui::properties::composition::{apply_composition_field, sections_for_composition};
use ravel_ui::properties::exposed::exposed_section;
use ravel_ui::properties::expression as ui_expression;
use ravel_ui::properties::layer::{
    apply_layer_field, sections_for_layer, sections_for_layers, toggle_layer_keyframe,
};
use ravel_ui::properties::media_asset::{apply_media_asset_field, sections_for_media_asset};
use ravel_ui::properties::node::{NodeContext, sections_for_node};
use ravel_ui::properties::{DrivenParam, PropertyField, PropertySection, PropertyValue};
use std::sync::Arc;

use crate::project_state::ProjectState;

use super::{PropertiesTarget, port_error_message};
use bindings::{
    ExposedBindings, ExpressionBindings, FieldBindings, PortBindings, RowLayoutState,
    ScrubGestureState, exposed_error_message, fields_shape,
};
use expression::{ExpressionComponent, ExpressionRow, expression_shape};
use rows::{
    INLINE_EDITOR_HEIGHT, INLINE_EDITOR_MAX_HEIGHT, INLINE_EDITOR_MIN_HEIGHT, RowResize,
    port_type_label, vector_component_keys,
};

pub(crate) use super::shared::field_label;

/// Display text of a read-only value. `ravel-ui` has no i18n dependency, so a
/// value that names a *state* rather than carrying data (a merged boolean of a
/// multi-layer selection, a layer's source kind) is emitted as a locale key and
/// translated here; data values (a layer name, an id, a colour) are not keys
/// and pass through.
///
/// A phrase that swallows a number ("Network (3 nodes)", "300 frames") arrives
/// as a key with the count appended, because the word order around the number
/// is the translator's to choose: the count fills the phrase's `{count}`
/// placeholder here, at the display boundary, and never by concatenation in
/// the headless crate.
///
/// `pub` for the `localized_display_text` integration test, which loads the
/// real locale catalogs (the lib unit tests run with an empty i18n store).
pub fn read_only_value(value: &str) -> String {
    if let Some((key, count)) = ravel_ui::properties::split_counted_value(value) {
        if let Ok(n) = count.parse::<u64>() {
            return ravel_i18n::translate_count(key, n);
        }
        let translated = ravel_i18n::translate(key);
        return translated.replace("{count}", count);
    }
    let translated = ravel_i18n::translate(value);
    if translated == value {
        value.to_string()
    } else {
        translated
    }
}

/// Display text of one option of an [`PropertyField::Enum`] row.
///
/// An option carries its own label ([`ParamOption`]), so the display text is
/// declared rather than derived. Only a **fixed** option — one whose label is
/// its value (`Normal`, `2: pcm_s16le 44100 Hz 1 ch`) — goes through
/// [`read_only_value`], which is what translates the one that names a *state*
/// instead of carrying data: the Parent picker's
/// [`ravel_ui::properties::layer::PARENT_NONE`], emitted as a locale key for
/// the same reason read-only state words are.
///
/// A declared label is **never** translated. It is the document's own text —
/// a layer name — and a layer named after a locale key would otherwise come
/// back as that key's translation.
///
/// The panel keeps the options beside the labels it builds from them, so
/// `SelectEvent::Confirm`'s answer maps back to the stored value and the
/// language in use never changes what an edit writes.
///
/// `pub` for the `localized_display_text` integration test, which loads the
/// real locale catalog (the lib unit tests run with an empty i18n store), and
/// is the only place the two branches can be told apart.
pub fn enum_option_label(option: &ParamOption) -> String {
    if option.label == option.value {
        read_only_value(&option.label)
    } else {
        option.label.clone()
    }
}

/// Display text of an [`PropertyField::Enum`] row's **current** value: the
/// label of the option carrying it, or the value itself when no option does.
///
/// A stored value the candidates do not offer is the normal state of a
/// document that travelled — a layer reference copied into another project, a
/// media file that lost the stream it named. The row shows it verbatim
/// because a blank row would read as "this parameter has no value" for one
/// that has a value the panel cannot name.
///
/// Pure, and separate from the row that paints it, for the reason the widget
/// layer keeps `button_layers` and `checkbox_layers` separate from their
/// elements: a decision inside `render` is a decision no test can reach.
pub fn enum_row_label(options: &[ParamOption], value: &str) -> String {
    options
        .iter()
        .find(|option| option.value == value)
        .map(enum_option_label)
        .unwrap_or_else(|| value.to_string())
}

/// Append the node type's description to the Node Info section when the
/// locale defines one. This is the keyboard-reachable counterpart of the
/// node editor's hover popover (DISC-2): the popover is pointer-only, so
/// the same description must be reachable from the focused Properties
/// panel. The resolved text is emitted as a literal value (user-visible
/// prose, not a key), and a type without a description gets no field.
///
/// `pub` for the `node_hover_popover` integration test, which loads the
/// real locale catalog (the lib unit tests run with an empty i18n store).
pub fn append_node_description(sections: &mut [PropertySection], type_key: &str) {
    let Some(description) = crate::node_locale::description(type_key) else {
        return;
    };
    if let Some(info) = sections.first_mut() {
        info.fields.push(PropertyField::ReadOnly {
            key: "description".into(),
            value: description,
        });
    }
}

/// Quiet period after the last `ColorPickerEvent::Change` before the edit
/// commits one Document undo step. The picker emits a change per slider
/// tick with no gesture-end event, so live changes apply uncommitted and
/// the commit is debounced (matching the scrub-gesture undo granularity).
pub(super) const COLOR_COMMIT_QUIET: std::time::Duration = std::time::Duration::from_millis(300);

use super::shared::{
    hsla_from_linear_rgba as hsla_from_rgba, linear_rgba_from_hsla as rgba_from_hsla,
};

/// What kind of target the current widgets were built for. Same-identity
/// target updates (undo refresh, live document sync) update values in place
/// so an in-flight scrub gesture keeps its widget entities.
/// Whether any of `layer_ids` shows a value sampled at the playhead. A layer
/// the document does not have answers "yes": the panel is about to resolve
/// something else, and guessing "no" there would freeze whatever replaces it.
pub(super) fn animated_layer(
    document: &Document,
    comp_id: ravel_core::id::CompId,
    layer_ids: &[ravel_core::id::LayerId],
) -> bool {
    let Some(comp) = document.get_composition(comp_id) else {
        return true;
    };
    layer_ids.iter().any(|layer_id| {
        let Some(layer) = comp.get_layer(*layer_id) else {
            return true;
        };
        // The shell half. `property_rows` emits every `SHELL_GROUPS` entry
        // unconditionally (plus audio gain when the layer has audio), which is
        // exactly what the shell sections display, so asking `row_channels` for
        // each group covers it.
        let shell = ravel_ui::keyframes::SHELL_GROUPS
            .iter()
            .copied()
            .chain(layer.audio.is_some().then_some(PropertyGroup::AudioGain))
            .any(|group| {
                ravel_ui::keyframes::row_channels(layer, &PropertyRowId::Shell(group))
                    .unwrap_or_default()
                    .iter()
                    .any(|channel| animated_channel(channel))
            });
        // The network half walks the parameters themselves, **not**
        // `property_rows`. That row enumeration exists for the Timeline's
        // keyframe tree, so `keyframed_channel_names` drops any parameter with
        // no `Keyframes` component — an `Expression`, a `NodeOutput`, an
        // `AudioReactive` source or a `Blend` of them gets no row at all. Those
        // are still values Properties samples at the playhead
        // (`custom_parameters_section` evaluates every `Channel*` at the
        // layer-local frame), so keying the gate on the tree's rows froze them
        // on screen. Same class of bug as inheriting a stale gate across a
        // target switch: the predicate was conservative, the enumeration was not.
        shell || animated_graph(&layer.network)
    })
}

/// Whether `graph` holds a parameter whose displayed value is sampled at the
/// frame, subnets included.
///
/// Wider than what a Layer target shows today — `custom_parameters_section`
/// displays the root In node's custom parameters only — and deliberately so:
/// evaluation recurses through the network boundary into subnets, this costs one
/// allocation-free walk, and the failure it guards against is a value frozen on
/// screen. Erring wide spends a rebuild; erring narrow shows a wrong number.
///
/// Incoming edges are *not* treated as animating, unlike the `Nodes` branch. A
/// `Nodes` target renders a driven parameter's value, so what feeds it matters
/// there; a Layer target reads `param.value` directly and never displays a
/// value pulled through an edge. Counting edges here would mark every connected
/// network animated and retire the gate altogether.
pub(super) fn animated_graph(graph: &ravel_core::graph::Graph) -> bool {
    graph.nodes().any(|node| {
        node.parameters
            .iter()
            .any(|parameter| animated_parameter(&parameter.value))
            || node.subnet.as_deref().is_some_and(animated_graph)
    })
}

/// Whether this channel's value can differ from one frame to the next.
///
/// Only a plain constant cannot. Keyframes, expressions, node outputs,
/// audio-reactive sources and blends of any of them all resolve against the
/// evaluation frame.
pub(super) fn animated_channel(channel: &ravel_core::animation::channel::AnimationChannel) -> bool {
    !matches!(
        channel.source,
        ravel_core::animation::channel::ChannelSource::Constant(_)
    )
}

/// The same question for a node parameter: its channel components, if it has
/// any.
pub(super) fn animated_parameter(value: &ParameterValue) -> bool {
    match value {
        ParameterValue::Channel(channel) => animated_channel(channel),
        ParameterValue::IntChannel(channel) => !matches!(
            channel.source,
            ravel_core::animation::int_channel::IntChannelSource::Constant(_)
        ),
        ParameterValue::Channel2(channels) => channels.iter().any(animated_channel),
        ParameterValue::Channel3(channels) => channels.iter().any(animated_channel),
        ParameterValue::Channel4(channels) => channels.iter().any(animated_channel),
        // A step curve needs two keys to show a different string from one
        // frame to the next; one key or none is the same value everywhere.
        ParameterValue::StringSteps(steps) => steps.len() > 1,
        ParameterValue::Float(_)
        | ParameterValue::Int(_)
        | ParameterValue::Bool(_)
        | ParameterValue::String(_)
        | ParameterValue::PathPoints(_)
        | ParameterValue::Curve(_)
        | ParameterValue::Ramp(_) => false,
    }
}

pub(super) fn same_target(current: &PropertiesTarget, next: &PropertiesTarget) -> bool {
    !matches!(current, PropertiesTarget::Empty) && current == next
}

/// A single-layer target resolved from the document: the owning composition,
/// the layer, and the playhead frame.
///
/// The composition comes along because the Parent picker lists the layer's
/// siblings, and because the eval context's frame rate and resolution are
/// the composition's.
type ResolvedLayer = (Arc<ravel_core::composition::Composition>, Layer, u64);

/// A multi-layer target resolved from the document: the owning composition,
/// the surviving layers, and the playhead frame.
type ResolvedLayers = (Arc<ravel_core::composition::Composition>, Vec<Layer>, u64);

/// Cached per-field toggle/fold metadata refreshed on sync and frame changes
/// rather than rebuilt from scratch on every `render()` (`HIGH-46`).
struct PropertiesRenderMeta {
    key_states: std::collections::HashMap<String, bool>,
    port_states: std::collections::HashMap<String, rows::PortToggleState>,
    exposed_states: std::collections::HashMap<String, bool>,
    param_group_keys: Arc<[Option<(String, String)>]>,
    structural_doc_rev: Option<u64>,
}

impl Default for PropertiesRenderMeta {
    fn default() -> Self {
        Self {
            key_states: std::collections::HashMap::new(),
            port_states: std::collections::HashMap::new(),
            exposed_states: std::collections::HashMap::new(),
            param_group_keys: Arc::from([]),
            structural_doc_rev: None,
        }
    }
}

pub struct PropertiesGpuiPanel {
    sections: Vec<PropertySection>,
    target: PropertiesTarget,
    project: Option<Entity<ProjectState>>,
    registry: Arc<NodeRegistry>,
    fields: FieldBindings,
    scrub_gesture: ScrubGestureState,
    expressions: ExpressionBindings,
    ports: PortBindings,
    exposed: ExposedBindings,
    row_layout: RowLayoutState,
    render_meta: PropertiesRenderMeta,
    needs_rebuild: bool,
    end_gesture_before_rebuild: bool,
    focus_handle: FocusHandle,
    #[allow(dead_code)]
    focus_subscriptions: [Subscription; 2],
    #[allow(dead_code)]
    selection_sub: Subscription,
    #[allow(dead_code)]
    project_sub: Option<Subscription>,
    doc_dirty_while_hidden: bool,
    playhead_dirty_while_hidden: bool,
    playhead_sensitive: bool,
    #[allow(dead_code)]
    playback_sub: Subscription,
    #[allow(dead_code)]
    visibility_sub: Subscription,
    #[allow(dead_code)]
    collapsed_groups_sub: Subscription,
}

impl PropertiesGpuiPanel {
    pub fn new(
        instance: ravel_ui::layout::PanelInstanceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx
            .try_global::<crate::project_state::ProjectStateHandle>()
            .and_then(|handle| handle.0.upgrade());

        let collapsed_groups_sub =
            cx.observe_global::<super::CollapsedParamGroupsState>(|_this, cx| cx.notify());
        let mut last_target_rev = super::selection_revisions(cx).target;
        let selection_sub =
            cx.observe_global::<super::SelectionState>(move |this: &mut Self, cx| {
                let rev = super::selection_revisions(cx).target;
                if rev == last_target_rev {
                    return;
                }
                last_target_rev = rev;
                let target = super::properties_target(cx);
                let same = same_target(&this.target, &target);
                if same {
                    this.target = target;
                    if super::is_instance_visible(instance, cx) {
                        if this.doc_dirty_while_hidden {
                            this.doc_dirty_while_hidden = false;
                            this.refresh_values_checked(cx);
                        }
                    } else {
                        this.doc_dirty_while_hidden = true;
                    }
                } else {
                    this.end_gestures(cx);
                    this.target = target;
                    // A refusal names a port on the target that is going away,
                    // and a rename record names a row that is going with it.
                    this.ports.error = None;
                    this.ports.committed_rename = None;
                    this.exposed.error = None;
                    this.exposed.committed_rename = None;
                    // Curve expansion is per-target view state (see the field
                    // docs): a new target starts with every curve row collapsed,
                    // so returning to a node shows it collapsed again.
                    this.row_layout.expanded.clear();
                    this.row_layout.heights.clear();
                    this.row_layout.resize = None;
                    this.needs_rebuild = true;
                    this.doc_dirty_while_hidden = !super::is_instance_visible(instance, cx);
                    this.playhead_sensitive = true;
                }
                cx.notify();
            });

        // Any document change (edit, undo/redo, live gesture update)
        // re-resolves the current target's values in place — the same
        // semantics as a same-target republish, so an in-flight scrub
        // gesture is never destroyed.
        let project_sub = project.as_ref().map(|project| {
            let doc_entity = project.read(cx).document_entity().clone();
            cx.observe(&doc_entity, move |this: &mut Self, _doc, cx| {
                if matches!(this.target, PropertiesTarget::Empty) {
                    return;
                }
                // Behind another tab nobody can read these values, so the
                // resolve waits for the panel to come back.
                if !super::is_instance_visible(instance, cx) {
                    this.doc_dirty_while_hidden = true;
                    return;
                }
                this.doc_dirty_while_hidden = false;
                this.refresh_values_checked(cx);
                cx.notify();
            })
        });

        // Sections sample animated channels at the playhead's layer-local
        // frame; follow it so displayed values and the ◆/◇ state track
        // playback — for node and layer targets alike.
        let playback_sub =
            cx.observe_global::<super::PlaybackPosition>(move |this: &mut Self, cx| {
                if matches!(this.target, PropertiesTarget::Empty) {
                    return;
                }
                if !this.playhead_sensitive {
                    return;
                }
                // Playback behind another tab paints nothing here.
                if !super::is_instance_visible(instance, cx) {
                    this.playhead_dirty_while_hidden = true;
                    return;
                }
                this.playhead_dirty_while_hidden = false;
                this.refresh_values(cx);
                cx.notify();
            });

        // Coming back into view pays off everything the three observers above
        // skipped while hidden, in one resolve.
        let visibility_sub = super::on_became_visible(instance, cx, |this, cx| {
            if matches!(this.target, PropertiesTarget::Empty) {
                return;
            }
            if this.doc_dirty_while_hidden || this.playhead_dirty_while_hidden {
                this.doc_dirty_while_hidden = false;
                this.playhead_dirty_while_hidden = false;
                this.refresh_values_checked(cx);
                cx.notify();
            }
        });

        let focus_handle = cx.focus_handle();
        let focus_subscriptions = super::track_panel_focus(instance, &focus_handle, window, cx);

        let registry = project
            .as_ref()
            .map(|project| project.read(cx).shared_registry(cx))
            .unwrap_or_else(|| {
                let mut registry = NodeRegistry::new();
                register_builtins(&mut registry);
                Arc::new(registry)
            });

        Self {
            sections: Vec::new(),
            // A panel opened *because* something was selected has to show it.
            // The selection lives in a durable global, and the observer above
            // only fires on later writes, so a panel created after the write —
            // which is exactly what `CommandId::ProjectExposedParameters` does
            // when Properties is closed — would open on the empty state and
            // stay there until the user selected something else.
            target: super::properties_target(cx),
            project,
            registry,
            fields: FieldBindings::default(),
            scrub_gesture: ScrubGestureState::default(),
            expressions: ExpressionBindings::default(),
            ports: PortBindings::default(),
            exposed: ExposedBindings::default(),
            row_layout: RowLayoutState::default(),
            render_meta: PropertiesRenderMeta::default(),
            // The target above may already name something, and nothing has
            // built its widgets yet.
            needs_rebuild: true,
            end_gesture_before_rebuild: false,
            focus_handle,
            focus_subscriptions,
            selection_sub,
            collapsed_groups_sub,
            project_sub,
            doc_dirty_while_hidden: false,
            playhead_dirty_while_hidden: false,
            playhead_sensitive: true,
            playback_sub,
            visibility_sub,
        }
    }

    /// Refresh values in place, rebuilding widget bindings only when the
    /// field shape changed (a parameter became driven or editable again) —
    /// the shape check that keeps a stale widget from editing through a
    /// read-only row.
    pub(super) fn refresh_values_checked(&mut self, cx: &mut Context<Self>) {
        let before = fields_shape(&self.sections);
        let before_expressions = expression_shape(&self.expressions.rows);
        self.refresh_values(cx);
        if fields_shape(&self.sections) != before
            || expression_shape(&self.expressions.rows) != before_expressions
        {
            self.needs_rebuild = true;
            if self.gesture_row_disappeared(cx) {
                self.end_gesture_before_rebuild = true;
            }
        }
    }

    /// Whether an edit gesture is mid-flight, i.e. a widget still owes this
    /// panel the commit that ends it.
    ///
    /// A scrub is two events (`Change` … `Commit`) delivered through a
    /// subscription the panel owns, and a color gesture is a live change plus
    /// a debounced commit; in both cases the document already holds an
    /// uncommitted value. Rebuilding the widgets drops the subscription that
    /// was going to deliver the commit, so the value stays in the document
    /// with no undo entry in front of it and Undo jumps past the gesture
    /// entirely. The rebuild waits instead — the gesture is short, and the
    /// stale-binding risk a rebuild guards against is already covered where it
    /// matters by the driven-parameter check in [`Self::route_change`].
    ///
    /// This only holds the rebuild off while the panel keeps pointing at the
    /// same target. A target switch ends the gesture instead, on the row it
    /// belongs to — see [`Self::end_gestures`].
    pub(super) fn gesture_in_flight(&self, cx: &App) -> bool {
        self.scrub_gesture.pending_color_commit.is_some()
            || self.row_layout.resize.is_some()
            || self
                .fields
                .scrubs
                .iter()
                .any(|(_, binding)| binding.state.read(cx).is_dragging())
            || self
                .fields
                .curves
                .iter()
                .any(|(_, binding)| binding.state.read(cx).gesture_in_flight(cx))
            || self
                .fields
                .ramps
                .iter()
                .any(|(_, binding)| binding.state.read(cx).gesture_in_flight(cx))
    }

    /// Whether a shape refresh removed the editable row that owns a gesture.
    /// A same-row refresh (including an expression collapsing to a plain
    /// numeric value) keeps the existing binding alive; a driven conversion
    /// or a removed node does not, so waiting for release would wait forever.
    pub(super) fn gesture_row_disappeared(&self, cx: &App) -> bool {
        let field_for = |key: &str| {
            self.sections
                .iter()
                .flat_map(|section| &section.fields)
                .find(|field| field.key() == key)
        };

        if self
            .scrub_gesture
            .pending_color_commit
            .as_ref()
            .is_some_and(|(key, _, _)| !matches!(field_for(key), Some(PropertyField::Color { .. })))
        {
            return true;
        }

        if self.fields.scrubs.iter().any(|(key, binding)| {
            binding.state.read(cx).is_dragging()
                && !Self::field_accepts_scrub(
                    field_for(key)
                        .or_else(|| key.split_once('#').and_then(|(key, _)| field_for(key))),
                    key,
                )
        }) {
            return true;
        }

        if self.fields.curves.iter().any(|(key, binding)| {
            binding.state.read(cx).gesture_in_flight(cx)
                && !matches!(field_for(key), Some(PropertyField::Curve { .. }))
        }) {
            return true;
        }

        if self.fields.ramps.iter().any(|(key, binding)| {
            binding.state.read(cx).gesture_in_flight(cx)
                && !matches!(field_for(key), Some(PropertyField::Ramp { .. }))
        }) {
            return true;
        }

        self.row_layout.resize.as_ref().is_some_and(|resize| {
            !matches!(field_for(&resize.key), Some(PropertyField::Curve { .. }))
                && !matches!(field_for(&resize.key), Some(PropertyField::Ramp { .. }))
        })
    }

    pub(super) fn field_accepts_scrub(field: Option<&PropertyField>, scrub_key: &str) -> bool {
        match field {
            Some(PropertyField::Float { key, .. }) | Some(PropertyField::Int { key, .. }) => {
                key == scrub_key
            }
            Some(PropertyField::Vector {
                key, components, ..
            }) => vector_component_keys(key, components.len())
                .iter()
                .any(|key| key == scrub_key),
            _ => false,
        }
    }

    /// End every in-flight edit gesture, taking the undo step it owes, before
    /// the panel stops pointing at the row the gesture belongs to — either
    /// because the target changes or because a shape refresh removes that
    /// row. The latter cannot deliver a mouse-up, so `render` calls this
    /// before rebuilding the bindings.
    ///
    /// A widget's `Commit` travels on a subscription, and GPUI delivers an
    /// emitted event *after* the callback that triggered it returns — by then
    /// `self.target` names the newly selected row, and `route_change` would
    /// write a scrub of layer A onto layer B. So the drags end here and their
    /// bindings are dropped, which leaves the queued event without a
    /// subscriber, and the commit is taken directly: the gesture's value is
    /// already in the live document, and `commit` differs from `apply` only in
    /// recording the undo step, so committing the live document as it stands
    /// is the snapshot the routed commit would have produced.
    pub(super) fn end_gestures(&mut self, cx: &mut Context<Self>) {
        let mut ended = self.row_layout.resize.take().is_some();
        // The debounced color commit has no widget event racing the switch, so
        // it routes normally — while `self.target` is still the old one.
        let flushed = self.scrub_gesture.pending_color_commit.is_some();
        self.flush_pending_color_commit(cx);

        let mut moved = false;
        for (_, binding) in &self.fields.scrubs {
            if binding.state.read(cx).is_dragging() {
                ended = true;
                moved |= binding.state.update(cx, |state, cx| state.end_drag(cx)) == Some(true);
            }
        }
        for (_, binding) in &self.fields.curves {
            if binding.state.read(cx).gesture_in_flight(cx) {
                ended = true;
                moved |= binding.state.update(cx, |state, cx| state.end_gestures(cx));
            }
        }
        for (_, binding) in &self.fields.ramps {
            if binding.state.read(cx).gesture_in_flight(cx) {
                ended = true;
                moved |= binding.state.update(cx, |state, cx| state.end_gestures(cx));
            }
        }
        if !ended {
            return;
        }
        // Both `end_drag`s emit — a `Commit`, or a `Change` for a gesture that
        // settled back where it started. Dropping the bindings now is what
        // keeps either from reaching the target being switched to.
        self.fields.scrubs.clear();
        self.fields.curves.clear();
        self.fields.ramps.clear();
        // The color flush already recorded a step over the same live document.
        if !moved || flushed {
            return;
        }
        let Some(project) = self.project.clone() else {
            return;
        };
        project.update(cx, |project, cx| {
            let live = project.document(cx).clone();
            // The document is unchanged by this call, so nothing needs
            // re-evaluating: only the undo step is new.
            project.commit_document(live, InvalidationHint::None, cx);
        });
    }

    /// The frame under the playhead from the shared `PlaybackPosition`
    /// global (0 when unset, e.g. in tests without playback).
    pub(super) fn playback_frame(cx: &App) -> u64 {
        cx.try_global::<super::PlaybackPosition>()
            .map(|position| position.frame)
            .unwrap_or(0)
    }

    /// Resolve the current layer target from the live document: the layer
    /// itself plus the eval context inputs (playhead frame, comp fps and
    /// resolution). `None` when the layer or comp is gone (delete, undo) —
    /// the panel then shows the empty state.
    pub(super) fn resolved_layer(&self, cx: &App) -> Option<ResolvedLayer> {
        let PropertiesTarget::Layer { comp_id, layer_id } = &self.target else {
            return None;
        };
        let comp = self
            .project
            .as_ref()?
            .read(cx)
            .document(cx)
            .get_composition(*comp_id)?
            .clone();
        let layer = comp.get_layer(*layer_id)?.clone();
        let frame = Self::playback_frame(cx);
        Some((comp, layer, frame))
    }

    /// Metadata of the asset the layer's audio source points at, for the
    /// stream picker's options. Read from the document's asset table (filled
    /// at import time): nothing here opens a media file, so the section
    /// builder stays pure.
    pub(super) fn audio_asset_metadata(&self, layer: &Layer, cx: &App) -> Option<AssetMetadata> {
        let audio = layer.audio.as_ref()?;
        Some(
            self.project
                .as_ref()?
                .read(cx)
                .document(cx)
                .get_media_asset(audio.asset_id)?
                .metadata
                .clone(),
        )
    }

    /// Resolve a multi-layer target from the live document, dropping layers
    /// that are gone (delete, undo) and keeping selection order. `None` when
    /// the composition itself is gone or nothing is left to show.
    pub(super) fn resolved_layers(&self, cx: &App) -> Option<ResolvedLayers> {
        let PropertiesTarget::Layers { comp_id, layer_ids } = &self.target else {
            return None;
        };
        let comp = self
            .project
            .as_ref()?
            .read(cx)
            .document(cx)
            .get_composition(*comp_id)?
            .clone();
        let layers: Vec<Layer> = layer_ids
            .iter()
            .filter_map(|id| comp.get_layer(*id).cloned())
            .collect();
        if layers.is_empty() {
            return None;
        }
        let frame = Self::playback_frame(cx);
        Some((comp, layers, frame))
    }

    /// Resolve the current node target from the live document: the selected
    /// nodes, the first node's driven parameters, and the layer-local frame
    /// under the playhead (the same frame edits and the key toggle apply
    /// to, REQ-LAYER-004/006). `None` when the network or every selected
    /// node is gone.
    pub(super) fn resolved_nodes(
        &self,
        cx: &App,
    ) -> Option<(Vec<Arc<Node>>, Vec<DrivenParam>, u64)> {
        let PropertiesTarget::Nodes { network, ids } = &self.target else {
            return None;
        };
        let document = self.project.as_ref()?.read(cx).document(cx);
        let graph = resolve_network(document, network)?;
        let nodes: Vec<Arc<Node>> = ids
            .iter()
            .filter_map(|id| graph.node(*id).cloned())
            .collect();
        let first = nodes.first()?.clone();
        let driven = super::node_editor::driven_params(graph, &first, &self.registry);
        let frame = document
            .get_composition(network.comp)
            .and_then(|comp| comp.get_layer(network.layer))
            .map(|layer| layer_local_frame(layer, Self::playback_frame(cx)))
            .unwrap_or(0);
        Some((nodes, driven, frame))
    }

    /// The context an expression-driven node parameter is *displayed*
    /// through: the owning composition's frame rate and resolution.
    ///
    /// A parameter expression may name `fps`, `res.*` and `comp.*`, so the row
    /// cannot show its value without them. Nothing here evaluates the graph —
    /// the numbers come straight out of the composition's settings. Falls back
    /// to a 30 fps, 1×1 context when the network's composition cannot be
    /// resolved, which is also when there is no row to draw.
    pub(super) fn node_eval_context(&self, cx: &App) -> EvalContext {
        let resolved = (|| {
            let PropertiesTarget::Nodes { network, .. } = &self.target else {
                return None;
            };
            let document = self.project.as_ref()?.read(cx).document(cx);
            let comp = document.get_composition(network.comp)?;
            Some(EvalContext::new(
                Self::playback_frame(cx),
                comp.frame_rate,
                comp.resolution,
            ))
        })();
        resolved.unwrap_or_else(|| EvalContext::new(0, FrameRate::new(30, 1), (1, 1)))
    }

    /// The expression state of the selected node's parameters.
    ///
    /// Only a node target has one: layer shell properties are edited through
    /// `apply_layer_field`, which has no expression path yet, so offering the
    /// badge there would advertise something no click could reach.
    fn expression_rows(&self, cx: &App) -> Vec<(String, ExpressionRow)> {
        let Some((nodes, driven, _)) = self.resolved_nodes(cx) else {
            return Vec::new();
        };
        let Some(node) = nodes.first() else {
            return Vec::new();
        };
        node.parameters
            .iter()
            // A parameter driven by a connected port renders read-only; its
            // stored expression is inert, so the row must not offer to edit it.
            // A parameter the node resolves itself is inert in the same way.
            .filter(|parameter| !driven.iter().any(|d| d.key == parameter.key))
            .filter(|parameter| {
                ravel_core::registry::derived_param(&self.registry, node, &parameter.key).is_none()
            })
            .filter_map(|parameter| {
                let count = ui_expression::channel_count(&parameter.value)?;
                let components = (0..count)
                    .map(|component| {
                        ui_expression::component_expression(&parameter.value, component).map(
                            |stored| ExpressionComponent {
                                source: stored.source().to_string(),
                                error: stored.error().map(|error| error.to_string()),
                                error_span: stored.error().map(|error| error.span),
                            },
                        )
                    })
                    .collect();
                Some((
                    parameter.key.clone(),
                    ExpressionRow {
                        components,
                        attachable: ui_expression::can_attach(&parameter.value),
                    },
                ))
            })
            .collect()
    }

    /// Resolve the current composition target's settings from the live
    /// document. `None` once the composition is gone (deleted, undone) — the
    /// panel then shows its empty state instead of a stale composition.
    pub(super) fn resolved_composition(&self, cx: &App) -> Option<CompositionSettings> {
        let PropertiesTarget::Composition { comp_id } = &self.target else {
            return None;
        };
        let comp = self
            .project
            .as_ref()?
            .read(cx)
            .document(cx)
            .get_composition(*comp_id)?;
        Some(CompositionSettings::from_composition(comp))
    }

    /// Route a composition field edit into the document (REQ-UI-013).
    ///
    /// Resolution, frame rate, duration, and background change what the
    /// compiled chain renders, so they invalidate structurally; a rename only
    /// changes what the Outliner and the tab show.
    pub(super) fn apply_composition_change(
        &mut self,
        key: &str,
        value: PropertyValue,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        let PropertiesTarget::Composition { comp_id } = &self.target else {
            return;
        };
        let comp_id: CompId = *comp_id;
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(mut settings) = self.resolved_composition(cx) else {
            return;
        };
        if !apply_composition_field(&mut settings, key, &value) {
            return;
        }
        let hint = if key == ravel_ui::properties::composition::FIELD_NAME {
            InvalidationHint::None
        } else {
            InvalidationHint::Structural
        };
        project.update(cx, |project, cx| {
            let Some(doc) = update_composition(project.document(cx), comp_id, |comp| {
                settings.apply_to(comp)
            }) else {
                return;
            };
            if commit {
                project.commit_document(doc, hint, cx);
            } else {
                project.apply_document(doc, hint, cx);
            }
        });
    }

    /// Resolve the current media asset target from the live document. `None`
    /// once the asset is gone (removed from the project, undone) — the panel
    /// then shows its empty state instead of a stale reference.
    pub(super) fn resolved_media_asset(&self, cx: &App) -> Option<MediaAssetEntry> {
        let PropertiesTarget::MediaAsset { id } = &self.target else {
            return None;
        };
        self.project
            .as_ref()?
            .read(cx)
            .document(cx)
            .get_media_asset(*id)
            .cloned()
    }

    /// Route a media asset field edit into the document (media-import plan
    /// unit 6): the persisted path, or the form it is stored in.
    ///
    /// Always one committed step — there is no gesture to preview, and the
    /// hint is `Structural` because the reference is what the `media` node
    /// resolves: an asset that just came online has to be pulled again, and
    /// one that went offline has to stop serving the old file's frames.
    pub(super) fn apply_media_asset_change(
        &mut self,
        key: &str,
        value: PropertyValue,
        cx: &mut Context<Self>,
    ) {
        let PropertiesTarget::MediaAsset { id } = &self.target else {
            return;
        };
        let id = *id;
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(mut entry) = self.resolved_media_asset(cx) else {
            return;
        };
        let root = project.read(cx).project_root(cx);
        if !apply_media_asset_field(&mut entry, key, &value, root.as_deref()) {
            return;
        }
        project.update(cx, |project, cx| {
            let doc = project
                .document(cx)
                .clone()
                .with_media_asset_entry(id, entry);
            project.commit_document(doc, InvalidationHint::Structural, cx);
        });
    }

    /// Route a layer field edit into the document (REQ-LAYER-009).
    pub(super) fn apply_layer_change(
        &mut self,
        key: &str,
        value: PropertyValue,
        commit: bool,
        cx: &mut Context<Self>,
    ) {
        let PropertiesTarget::Layer { comp_id, layer_id } = &self.target else {
            return;
        };
        let comp_id: CompId = *comp_id;
        let layer_id = *layer_id;
        let Some(project) = self.project.clone() else {
            return;
        };
        // Channel-backed fields insert/update a key at the layer-local
        // frame under the playhead (REQ-LAYER-004/006); both the frame and
        // the layer's timing come from the live document at call time.
        let Some(layer) = project
            .read(cx)
            .document(cx)
            .get_composition(comp_id)
            .and_then(|comp| comp.get_layer(layer_id))
            .cloned()
        else {
            return;
        };
        let frame = self
            .scrub_gesture
            .frame_override
            .unwrap_or_else(|| Self::playback_frame(cx));
        let local_frame = layer_local_frame(&layer, frame);

        let hint = layer_field_hint(key, comp_id, &layer);

        let key = key.to_string();
        project.update(cx, |project, cx| {
            let mut applied = false;
            let doc = update_layer(project.document(cx), comp_id, layer_id, |l| {
                applied = apply_layer_field(l, &key, &value, local_frame);
            });
            let Some(doc) = doc else {
                return;
            };
            if !applied {
                return;
            }
            if commit {
                project.commit_document(doc, hint, cx);
            } else {
                project.apply_document(doc, hint, cx);
            }
        });
    }

    /// Toggle a keyframe at the current layer-local frame on the layer
    /// field `key` (REQ-LAYER-004): inserts a key holding the current
    /// value (converting a constant custom `Float` parameter to a
    /// channel), or removes the key from every component. One Document
    /// undo step per click.
    pub(super) fn toggle_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let PropertiesTarget::Layer { comp_id, layer_id } = &self.target else {
            return;
        };
        let comp_id = *comp_id;
        let layer_id = *layer_id;
        let frame = Self::playback_frame(cx);
        let Some(project) = self.project.clone() else {
            return;
        };
        let Some(layer) = project
            .read(cx)
            .document(cx)
            .get_composition(comp_id)
            .and_then(|comp| comp.get_layer(layer_id))
            .cloned()
        else {
            return;
        };
        let hint = layer_field_hint(key, comp_id, &layer);

        let key = key.to_string();
        project.update(cx, |project, cx| {
            let mut toggled = false;
            // Apply to the document's latest layer: the local frame is
            // derived from its current timing.
            let doc = update_layer(project.document(cx), comp_id, layer_id, |l| {
                let local_frame = layer_local_frame(l, frame);
                toggled = toggle_layer_keyframe(l, &key, local_frame).is_some();
            });
            let Some(doc) = doc else {
                return;
            };
            if toggled {
                project.commit_document(doc, hint, cx);
            }
        });
        // The document observer refreshes the displayed toggle state.
    }

    /// Record which parameter groups are folded after a click in the section
    /// accordion (PGRP-3).
    ///
    /// `keys` is the `(type_key, group)` fold identity of each section in
    /// order (`None` for a section that cannot be folded away) and `open` the
    /// indices the accordion reports as open. The accordion hands over the
    /// whole open set rather than the header that moved, and it fires on any
    /// click that bubbles out of the list — a scrub, a checkbox, a text field
    /// — so every fold is written through
    /// [`crate::panels::set_param_group_collapsed`], which reports whether it
    /// changed anything, and only a real change repaints.
    ///
    /// The fold is UI state: it never reaches the document, so it records no
    /// undo step, and the project save path carries it to `ui_state.json`.
    pub(super) fn apply_param_group_folds(
        &mut self,
        keys: &[Option<(String, String)>],
        open: &[usize],
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for (index, key) in keys.iter().enumerate() {
            let Some((type_key, group)) = key else {
                continue;
            };
            changed |= crate::panels::set_param_group_collapsed(
                type_key,
                group,
                !open.contains(&index),
                cx,
            );
        }
        if changed {
            cx.notify();
        }
    }

    /// Open or close the inline curve editor of the row `key`.
    ///
    /// Expansion is view state only: nothing here touches the document, so
    /// the toggle records no undo step and rows stay independent (opening
    /// one never closes another).
    pub(super) fn toggle_row_expanded(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.row_layout.expanded.remove(key) {
            self.row_layout.expanded.insert(key.to_string());
        }
        cx.notify();
    }

    /// Whether the curve row `key` is currently expanded.
    #[cfg(test)]
    pub(super) fn is_row_expanded(&self, key: &str) -> bool {
        self.row_layout.expanded.contains(key)
    }

    /// Height of the row `key`'s expanded editor.
    pub(super) fn row_height(&self, key: &str) -> f32 {
        self.row_layout
            .heights
            .get(key)
            .copied()
            .unwrap_or(INLINE_EDITOR_HEIGHT)
    }

    pub(super) fn begin_row_resize(&mut self, key: String, pointer_y: f32) {
        let start_height = self.row_height(&key);
        self.row_layout.resize = Some(RowResize {
            key,
            start_y: pointer_y,
            start_height,
        });
    }

    pub(super) fn row_resize_to(&mut self, pointer_y: f32, cx: &mut Context<Self>) {
        let Some(resize) = &self.row_layout.resize else {
            return;
        };
        let height = (resize.start_height + (pointer_y - resize.start_y))
            .clamp(INLINE_EDITOR_MIN_HEIGHT, INLINE_EDITOR_MAX_HEIGHT);
        self.row_layout.heights.insert(resize.key.clone(), height);
        cx.notify();
    }

    pub(super) fn end_row_resize(&mut self) {
        self.row_layout.resize = None;
    }

    pub(super) fn end_row_resize_without_pointer(&mut self) {
        self.end_row_resize();
    }

    // ----- Ports section (REQ-LAYER-002, REQ-LAYER-003) ---------------------

    /// The owning network and interface node whose ports the Ports section
    /// edits: the first selected node, the one every section is built from.
    pub(super) fn port_target(&self) -> Option<(ravel_ui::document::NetworkPath, NodeId)> {
        match &self.target {
            PropertiesTarget::Nodes { network, ids } => Some((network.clone(), *ids.first()?)),
            _ => None,
        }
    }

    /// Run one custom-port edit directly against `ProjectState` and keep its
    /// refusal notice on this panel.
    pub(super) fn route_port_edit(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(
            &Entity<ProjectState>,
            &ravel_ui::document::NetworkPath,
            NodeId,
            &mut App,
        ) -> Result<Option<ravel_core::graph::Graph>, NetworkError>
        + 'static,
    ) {
        let Some((network, node_id)) = self.port_target() else {
            return;
        };
        let Some(project) = self.project.clone() else {
            return;
        };
        let panel = cx.entity().downgrade();
        cx.defer(move |cx| {
            let result = edit(&project, &network, node_id, cx);
            panel
                .update(cx, |this, cx| {
                    this.ports.error = result.as_ref().err().map(port_error_message);
                    cx.notify();
                })
                .ok();
        });
    }

    /// Show `key`'s message under the port list without touching the graph —
    /// for the refusals the panel itself makes (an empty name never reaches
    /// the core, which would report it as a duplicate of nothing).
    pub(super) fn refuse_port_edit(&mut self, message: String, cx: &mut Context<Self>) {
        self.ports.error = Some(SharedString::from(message));
        cx.notify();
    }

    /// The Ports row named `name` as the panel last resolved it.
    pub(super) fn port_row(&self, name: &str) -> Option<&ravel_ui::properties::PortRow> {
        self.sections
            .iter()
            .flat_map(|section| &section.fields)
            .find_map(|field| match field {
                PropertyField::PortList { rows, .. } => rows.iter().find(|row| row.name == name),
                _ => None,
            })
    }

    /// The custom port type behind a Select's current label. The Select
    /// carries translated text, so the answer comes from the menu the panel
    /// built it from.
    pub(super) fn selected_port_type(
        &self,
        state: &Entity<SelectState<Vec<SharedString>>>,
        cx: &App,
    ) -> Option<CustomPortType> {
        let label = state.read(cx).selected_value().cloned()?;
        self.port_type_for_label(&label)
    }

    pub(super) fn port_type_for_label(&self, label: &str) -> Option<CustomPortType> {
        self.ports
            .type_options
            .iter()
            .copied()
            .find(|port_type| port_type_label(Some(*port_type)) == label)
    }

    /// Add the port the trailing row describes. The row's Input is not
    /// cleared here — the successful add changes the port list, which
    /// rebuilds the section with a fresh empty row.
    pub(super) fn add_port(&mut self, cx: &mut Context<Self>) {
        let Some(add) = &self.ports.add else {
            return;
        };
        let name = add.name.read(cx).value().trim().to_string();
        let port_type = self.selected_port_type(&add.port_type, cx);
        if name.is_empty() {
            self.refuse_port_edit(t!("properties.ports.error.empty_name"), cx);
            return;
        }
        let Some(port_type) = port_type else {
            return;
        };
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::add_custom_port(project, network, node_id, &name, port_type, cx)
        });
    }

    /// Commit a row's edited name on Enter or blur.
    ///
    /// The Input reports both, and Enter is normally followed by one: the
    /// second report carries the *same* pair, because the row's old name is
    /// baked into its subscription and the Input still holds the new text.
    /// Sending it twice would ask the graph to rename a port the first call
    /// already renamed away, and the `PortNotFound` that comes back would put
    /// a failure under a rename that succeeded. So the pair is recorded when
    /// it is sent and an identical repeat is dropped — the same guard shape as
    /// [`Self::apply_color_change`]'s pending commit, released by the rebuild
    /// (or the target change) that retires the widget.
    pub(super) fn rename_port(&mut self, old_name: &str, new_name: String, cx: &mut Context<Self>) {
        let new_name = new_name.trim().to_string();
        if new_name == old_name {
            return;
        }
        if new_name.is_empty() {
            self.refuse_port_edit(t!("properties.ports.error.empty_name"), cx);
            return;
        }
        let rename = (old_name.to_string(), new_name);
        if self.ports.committed_rename.as_ref() == Some(&rename) {
            return;
        }
        self.ports.committed_rename = Some(rename.clone());
        let (old_name, new_name) = rename;
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::rename_custom_port(project, network, node_id, &old_name, &new_name, cx)
        });
    }

    pub(super) fn retype_port(&mut self, name: &str, label: &str, cx: &mut Context<Self>) {
        let Some(port_type) = self.port_type_for_label(label) else {
            return;
        };
        // Re-picking the type a row already has is not an edit. A Select emits
        // `Confirm` for the entry that is already selected, so this is the
        // ordinary path rather than a corner case, and `set_custom_port_type`
        // answers it with the graph it was given — which `commit_graph` would
        // still record, leaving an undo step that undoes to an identical
        // document.
        if self
            .port_row(name)
            .is_some_and(|row| row.port_type == Some(port_type))
        {
            return;
        }
        let name = name.to_string();
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::set_custom_port_type(project, network, node_id, &name, port_type, cx)
        });
    }

    /// Commit a row's edited group on Enter or blur (PGRP-4).
    ///
    /// No repeat guard like [`Self::rename_port`]'s: this edit does not change
    /// the row's identity, so the second report of an Enter-then-blur pair
    /// carries the value the graph already holds and
    /// `network::set_custom_port_group` answers it with the graph it was given
    /// — no undo step, nothing to suppress.
    pub(super) fn set_port_group(&mut self, name: &str, group: String, cx: &mut Context<Self>) {
        if self
            .port_row(name)
            .is_some_and(|row| row.group.as_deref() == Some(group.trim()))
        {
            return;
        }
        let name = name.to_string();
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::set_custom_port_group(project, network, node_id, &name, &group, cx)
        });
    }

    pub(super) fn remove_port(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::remove_custom_port(project, network, node_id, &name, cx)
        });
    }

    /// Add or remove the picked output port `name` on the target info node.
    ///
    /// One checkbox activation is one Document undo step, and a toggle that
    /// asks for the state the node already holds commits nothing — the core
    /// answers with the graph it was given and `edit_custom_ports` drops it.
    /// Unchecking a wired port takes its edges with it, in that same step.
    pub(super) fn set_output_option(&mut self, name: &str, present: bool, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::set_output_option(project, network, node_id, &name, present, cx)
        });
    }

    /// Move a row one slot, which always changes the order.
    ///
    /// No "did anything happen?" guard like [`Self::retype_port`]'s: a handle
    /// is only rendered when the neighbour in that direction exists and is not
    /// fixed, which is exactly when `move_custom_port` moves the port. The two
    /// stopping conditions and the two enablement conditions are the same
    /// pair, so a rendered handle never produces an unchanged graph.
    pub(super) fn move_port(&mut self, name: &str, offset: i32, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.route_port_edit(cx, move |project, network, node_id, cx| {
            super::node_ops::move_custom_port(project, network, node_id, &name, offset, cx)
        });
    }

    // ----- Exposed parameter declarations (REQ-PROJ-006) --------------------

    /// The layer-local frame under the playhead for the current node target —
    /// the frame this panel shows animated values at, and the frame a
    /// declaration seeds its default from. `0` when the target is not a node
    /// selection, which is also when nothing reads it.
    pub(super) fn node_frame(&self, cx: &App) -> u64 {
        self.resolved_nodes(cx)
            .map(|(_, _, frame)| frame)
            .unwrap_or(0)
    }

    /// Which of the first selected node's parameters can be, or already are,
    /// part of the project's external contract (REQ-PROJ-006), keyed by field.
    ///
    /// Both answers come from the core: `seed_value` decides what a parameter
    /// can be declared as, `bound_to` what already is. A parameter nothing can
    /// declare is absent from the map and gets no toggle, rather than one that
    /// always refuses.
    pub(super) fn exposed_states(
        &self,
        sections: &[PropertySection],
        cx: &App,
    ) -> std::collections::HashMap<String, bool> {
        let PropertiesTarget::Nodes { ids, .. } = &self.target else {
            return std::collections::HashMap::new();
        };
        let (Some(node_id), Some(project)) = (ids.first().copied(), self.project.as_ref()) else {
            return std::collections::HashMap::new();
        };
        let frame = self.node_frame(cx);
        let project_ref = project.read(cx);
        let document = project_ref.document(cx);
        let registry = project_ref.registry(cx);
        sections
            .iter()
            .flat_map(|section| &section.fields)
            .filter(|field| {
                !matches!(
                    field,
                    PropertyField::PortList { .. }
                        | PropertyField::PortPicker { .. }
                        | PropertyField::ExposedList { .. }
                )
            })
            .filter_map(|field| {
                let key = field.key();
                let binding = ExposedBinding::new(node_id, key);
                let declared = document.exposed_parameters.bound_to(node_id, key).is_some();
                (declared
                    || ravel_core::exposed::apply::seed_value(document, registry, &binding, frame)
                        .is_some())
                .then(|| (key.to_string(), declared))
            })
            .collect()
    }

    /// Run one declaration edit against the document and keep its refusal.
    ///
    /// Declarations live on the `Document`, so unlike a port edit there is no
    /// node editor to route through: the panel edits the project directly, the
    /// way a layer field edit does. `edit` reports whether anything changed, so
    /// a no-op (renaming a row to the name it already has, pressing "up" on the
    /// first row) records no undo step that would undo to an identical
    /// document.
    ///
    /// Every accepted edit is **one** `commit_document`, which is what makes
    /// each operation one undo step. The hint is `None`: a declaration is not
    /// part of the compiled graph — `apply` writes its value into the document
    /// once, before evaluation — so nothing downstream needs invalidating.
    pub(super) fn edit_declarations(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut ExposedParameters) -> Result<bool, ExposedParameterError>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let mut refusal = None;
        project.update(cx, |project, cx| {
            let mut declarations = project.document(cx).exposed_parameters.clone();
            match edit(&mut declarations) {
                Ok(true) => {
                    let document = project
                        .document(cx)
                        .clone()
                        .with_exposed_parameters(declarations);
                    project.commit_document(document, InvalidationHint::None, cx);
                }
                Ok(false) => {}
                Err(err) => refusal = Some(exposed_error_message(&err)),
            }
        });
        self.exposed.error = refusal;
        cx.notify();
    }

    /// Show a message under the declarations list without touching the
    /// document — for the refusals the panel makes itself.
    pub(super) fn refuse_declaration_edit(&mut self, key: &str, cx: &mut Context<Self>) {
        self.exposed.error = Some(SharedString::from(ravel_i18n::translate(key)));
        cx.notify();
    }

    /// Commit a row's edited name on Enter or blur.
    ///
    /// The same Enter-then-Blur duplicate guard as [`Self::rename_port`]: one
    /// gesture reports both, carrying the same pair, and sending it twice would
    /// put an `UnknownName` under a rename that succeeded.
    pub(super) fn rename_declaration(
        &mut self,
        old_name: &str,
        new_name: String,
        cx: &mut Context<Self>,
    ) {
        let new_name = new_name.trim().to_string();
        if new_name == old_name {
            return;
        }
        if new_name.is_empty() {
            self.refuse_declaration_edit("properties.exposed.error.empty_name", cx);
            return;
        }
        let rename = (old_name.to_string(), new_name);
        if self.exposed.committed_rename.as_ref() == Some(&rename) {
            return;
        }
        self.exposed.committed_rename = Some(rename.clone());
        let (old_name, new_name) = rename;
        self.edit_declarations(cx, move |declarations| {
            declarations.rename(&old_name, &new_name).map(|()| true)
        });
    }

    /// Commit a row's edited description on Enter or blur. Unlike a rename this
    /// cannot collide, so the only guard is "did the text actually change".
    pub(super) fn describe_declaration(
        &mut self,
        name: &str,
        description: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let current = project
            .read(cx)
            .document(cx)
            .exposed_parameters
            .get(name)
            .map(|declaration| declaration.description().to_string());
        if current.as_deref() == Some(description.as_str()) {
            return;
        }
        let name = name.to_string();
        self.edit_declarations(cx, move |declarations| {
            declarations
                .set_description(&name, description)
                .map(|()| true)
        });
    }

    pub(super) fn remove_declaration(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.edit_declarations(cx, move |declarations| {
            Ok(declarations.remove(&name).is_some())
        });
    }

    /// Move a row one slot. The handle is only rendered when a neighbour
    /// exists in that direction, which is exactly when `shift` moves it, so a
    /// rendered handle never records an undo step that changes nothing.
    pub(super) fn move_declaration(&mut self, name: &str, offset: i32, cx: &mut Context<Self>) {
        let name = name.to_string();
        self.edit_declarations(cx, move |declarations| declarations.shift(&name, offset));
    }

    /// Declare `key` on `node_id` as a project input, named after the
    /// parameter.
    ///
    /// The type and the default come from
    /// [`ravel_core::exposed::apply::seed_value`] — the one place that maps a
    /// parameter onto the value space of the external contract — so a
    /// declaration made here always binds back to the parameter it came from.
    /// A parameter that has no place in a contract (a path, a curve, a media
    /// node with no asset) is refused with the core's reason rather than
    /// declared and then reported as broken.
    ///
    /// The default is seeded at the playhead's layer-local frame, the frame
    /// this panel is showing the value at: exposing a keyframed parameter
    /// gives the contract the number the user can see, not a `0.0` chosen by
    /// nothing. That the animated components will not *take* a caller's value
    /// is reported by `resolve` in the declarations list, next to the row.
    ///
    /// Declaring twice is refused rather than ignored: the caller that reaches
    /// here with the parameter already declared (the node graph menu) has no
    /// second declaration to make, and saying so beats a silent no-op.
    /// The Properties checkbox does not take this path when declared — it
    /// withdraws instead, through [`Self::toggle_exposed_parameter`].
    pub(super) fn expose_parameter(&mut self, node_id: NodeId, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let binding = ExposedBinding::new(node_id, key);
        let frame = self.node_frame(cx);
        let project_ref = project.read(cx);
        let document = project_ref.document(cx);
        let registry = project_ref.registry(cx);
        if document.exposed_parameters.bound_to(node_id, key).is_some() {
            self.refuse_declaration_edit("properties.exposed.error.already_exposed", cx);
            return;
        }
        let Some(seed) =
            ravel_core::exposed::apply::seed_value(document, registry, &binding, frame)
        else {
            self.refuse_declaration_edit("properties.exposed.error.not_exposable", cx);
            return;
        };
        let name = key.to_string();
        self.edit_declarations(cx, move |declarations| {
            let declaration = ExposedParameter::inferred(name, seed, binding)?;
            declarations.insert(declaration).map(|()| true)
        });
    }

    /// Flip whether `key` on `node_id` is declared as a project input.
    ///
    /// The icon beside a parameter is drawn as a checkbox, so it has to behave
    /// like one — the sibling `toggle_param_port` in the node editor branches
    /// the same way. Which half runs is decided from the document, not from
    /// the `declared` flag the row was rendered with, so a stale frame cannot
    /// turn a withdrawal into a second declaration.
    ///
    /// Withdrawing removes a name a caller may already be passing on a command
    /// line, which is why it stayed one-way for a while. It is one undo step
    /// like every other declaration edit, and the declarations list has always
    /// offered the same removal without a confirmation, so the asymmetry was
    /// protecting nothing and only made the checkbox lie.
    ///
    /// A binding is not unique — [`ExposedParameters::bound_to`] says so, and
    /// two declarations may drive one parameter. The checkbox is per
    /// *parameter*, not per declaration, so unchecking it withdraws **every**
    /// declaration bound to that parameter in one undo step. Removing only the
    /// first would leave the box filled and the click looking ignored.
    pub(super) fn toggle_exposed_parameter(
        &mut self,
        node_id: NodeId,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let declared: Vec<String> = project
            .read(cx)
            .document(cx)
            .exposed_parameters
            .iter()
            .filter(|declaration| {
                let binding = declaration.binding();
                binding.node == node_id && binding.key == key
            })
            .map(|declaration| declaration.name().to_string())
            .collect();
        if declared.is_empty() {
            self.expose_parameter(node_id, key, cx);
            return;
        }
        self.edit_declarations(cx, move |declarations| {
            Ok(declared
                .iter()
                .filter(|name| declarations.remove(name).is_some())
                .count()
                > 0)
        });
    }

    pub(super) fn sections_for_target(&self, cx: &App) -> Vec<PropertySection> {
        match &self.target {
            PropertiesTarget::Empty => Vec::new(),
            PropertiesTarget::Nodes { network, .. } => match self.resolved_nodes(cx) {
                // Animated channels display their value at the playhead's
                // layer-local frame — the same frame edits and the key
                // toggle apply to (REQ-LAYER-004/006).
                Some((nodes, driven, frame)) => {
                    let node = nodes.first().expect("non-empty");
                    // The Ports section of an interface node offers the types
                    // this network's position admits (REQ-LAYER-002/003).
                    let eval = self.node_eval_context(cx);
                    // The composition and the owning layer are what a
                    // contextual parameter's candidates are drawn from — the
                    // sibling layers `layer.ref`'s `layer` offers. `path.layer`
                    // is the owner even for a node inside a subnet: entering a
                    // subnet does not change which layer the network is part
                    // of.
                    let comp = self
                        .project
                        .as_ref()
                        .and_then(|project| {
                            project.read(cx).document(cx).get_composition(network.comp)
                        })
                        .map(|comp| &**comp);
                    let mut sections = sections_for_node(
                        node,
                        &self.registry,
                        frame,
                        &eval,
                        &driven,
                        NodeContext {
                            network: network.context(),
                            comp,
                            owner: Some(network.layer),
                        },
                    );
                    append_node_description(&mut sections, &node.type_key);
                    sections
                }
                None => Vec::new(),
            },
            PropertiesTarget::Layer { .. } => match self.resolved_layer(cx) {
                Some((comp, layer, frame)) => {
                    let ctx =
                        ravel_core::eval::EvalContext::new(frame, comp.frame_rate, comp.resolution);
                    // The audio stream picker lists the streams the asset
                    // table already recorded at import time — reading the
                    // document, never probing the file (audio-plan unit 4).
                    let audio_asset = self.audio_asset_metadata(&layer, cx);
                    sections_for_layer(&layer, &comp, &ctx, audio_asset.as_ref())
                }
                None => Vec::new(),
            },
            // A multi-layer selection is read-only in v1: the count plus the
            // fields the layers agree on (REQ-UI-013).
            PropertiesTarget::Layers { .. } => match self.resolved_layers(cx) {
                Some((comp, layers, frame)) => {
                    let ctx =
                        ravel_core::eval::EvalContext::new(frame, comp.frame_rate, comp.resolution);
                    let layers: Vec<&Layer> = layers.iter().collect();
                    sections_for_layers(&layers, &comp, &ctx)
                }
                None => Vec::new(),
            },
            // Composition settings are plain fields: no channels, no
            // playhead, nothing to sample (REQ-UI-013).
            PropertiesTarget::Composition { .. } => match self.resolved_composition(cx) {
                Some(settings) => sections_for_composition(&settings),
                None => Vec::new(),
            },
            // A media asset's probed metadata and its file reference
            // (REQ-UI-008). Nothing here is sampled at a frame, and nothing
            // here touches the file.
            PropertiesTarget::MediaAsset { .. } => match self.resolved_media_asset(cx) {
                Some(entry) => sections_for_media_asset(&entry),
                None => Vec::new(),
            },
            // The project's external parameter contract (REQ-PROJ-006). The
            // section exists even when nothing is declared, so the list has
            // somewhere to say so.
            PropertiesTarget::Project => match &self.project {
                Some(project) => vec![exposed_section(project.read(cx).document(cx))],
                None => Vec::new(),
            },
        }
    }

    /// Update section values (and idle scrub widgets) from the current
    /// target without recreating widget entities, so an in-flight scrub
    /// keeps its state.
    /// Whether anything this target shows is sampled at the playhead frame.
    ///
    /// Conservative by construction: only a channel that is a plain constant
    /// is frame-independent, and a node with any incoming edge is treated as
    /// following the playhead because a driven value follows whatever feeds
    /// it. Anything unresolvable answers "yes" — a panel that refreshes when
    /// it did not need to is a wasted rebuild, one that skips when it should
    /// not have is a frozen value on screen.
    pub(super) fn target_follows_the_playhead(&self, cx: &App) -> bool {
        let Some(project) = &self.project else {
            return true;
        };
        let document = project.read(cx).document(cx);
        match &self.target {
            PropertiesTarget::Empty => false,
            PropertiesTarget::Layer { comp_id, layer_id } => {
                animated_layer(document, *comp_id, std::slice::from_ref(layer_id))
            }
            PropertiesTarget::Layers { comp_id, layer_ids } => {
                animated_layer(document, *comp_id, layer_ids)
            }
            PropertiesTarget::Nodes { network, ids } => {
                let Some(graph) = ravel_ui::document::resolve_network(document, network) else {
                    return true;
                };
                ids.iter().any(|id| {
                    let Some(node) = graph.node(*id) else {
                        return true;
                    };
                    // A driven parameter shows whatever its upstream produces,
                    // which the playhead can move.
                    if graph.edges().any(|edge| edge.target == *id) {
                        return true;
                    }
                    node.parameters
                        .iter()
                        .any(|param| animated_parameter(&param.value))
                })
            }
            // Composition settings, a media asset's metadata and the project's
            // exposed parameter declarations are all frame-independent.
            PropertiesTarget::Composition { .. }
            | PropertiesTarget::MediaAsset { .. }
            | PropertiesTarget::Project => false,
        }
    }

    pub(super) fn refresh_values(&mut self, cx: &mut Context<Self>) {
        super::sync_probe::record(super::sync_probe::PanelSync::PropertiesRefresh);
        self.playhead_sensitive = self.target_follows_the_playhead(cx);
        self.sections = self.sections_for_target(cx);
        self.expressions.rows = self.expression_rows(cx);
        let mut updates: Vec<(String, f32)> = Vec::new();
        for section in &self.sections {
            for field in &section.fields {
                match field {
                    PropertyField::Float { value, .. } => {
                        updates.push((field.key().to_string(), *value));
                    }
                    PropertyField::Int { value, .. } => {
                        updates.push((field.key().to_string(), *value as f32));
                    }
                    PropertyField::Vector {
                        key, components, ..
                    } => {
                        let keys = vector_component_keys(key, components.len());
                        updates.extend(keys.into_iter().zip(components.iter().copied()));
                    }
                    // Color pickers and string inputs refresh during render:
                    // their focus/value APIs need a `Window`, which global
                    // observers do not have.
                    _ => {}
                }
            }
        }
        for (key, value) in updates {
            if let Some((_, binding)) = self.fields.scrubs.iter().find(|(k, _)| k == &key) {
                binding.state.update(cx, |state, cx| {
                    if !state.is_dragging() {
                        state.set_value(value);
                        cx.notify();
                    }
                });
            }
        }

        // Curve editors follow the document the same way: an in-flight point
        // drag owns its curve until the gesture ends (`set_curve` is a no-op
        // while dragging), so undo and external edits reach idle editors only.
        let curves: Vec<(String, ravel_core::param_curve::CurveParam)> = self
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .filter_map(|field| match field {
                PropertyField::Curve { key, curve } => Some((key.clone(), curve.clone())),
                _ => None,
            })
            .collect();
        for (key, curve) in curves {
            if let Some((_, binding)) = self.fields.curves.iter().find(|(k, _)| k == &key) {
                binding.state.update(cx, |state, cx| {
                    if state.curve() != &curve {
                        state.set_curve_synced(curve, cx);
                        cx.notify();
                    }
                });
            }
        }

        // Ramp editors follow the document on exactly the same terms.
        let ramps: Vec<(String, ravel_core::param_ramp::RampParam)> = self
            .sections
            .iter()
            .flat_map(|section| &section.fields)
            .filter_map(|field| match field {
                PropertyField::Ramp { key, ramp } => Some((key.clone(), ramp.clone())),
                _ => None,
            })
            .collect();
        for (key, ramp) in ramps {
            if let Some((_, binding)) = self.fields.ramps.iter().find(|(k, _)| k == &key) {
                binding.state.update(cx, |state, cx| {
                    if state.ramp() != &ramp {
                        state.set_ramp_synced(ramp, cx);
                        cx.notify();
                    }
                });
            }
        }
        self.refresh_render_meta(false, cx);
    }

    /// Incrementally refresh cached per-field toggle/fold metadata.
    ///
    /// During playback (when `force_structural` is `false` and the document
    /// revision has not changed), only `key_states` is updated in place without
    /// reallocating the map or cloning existing field keys; structural tables
    /// (`port_states`, `exposed_states`, `param_group_keys`) are left untouched.
    pub(super) fn refresh_render_meta(&mut self, force_structural: bool, cx: &App) {
        let doc_rev = self
            .project
            .as_ref()
            .map(|project| project.read(cx).document_revision(cx));
        let need_structural = force_structural || self.render_meta.structural_doc_rev != doc_rev;

        let resolved_layer = match &self.target {
            PropertiesTarget::Layer { .. } => self.resolved_layer(cx),
            _ => None,
        };
        let resolved_nodes = match &self.target {
            PropertiesTarget::Nodes { .. } => self.resolved_nodes(cx),
            _ => None,
        };

        // Differential in-place update of `key_states`: reuse existing map
        // capacity and String keys when only the playhead frame moved.
        match &self.target {
            PropertiesTarget::Layer { .. } => {
                if let Some((_, layer, frame)) = &resolved_layer {
                    let local_frame = layer_local_frame(layer, *frame);
                    if need_structural {
                        self.render_meta.key_states.retain(|key, _| {
                            self.sections.iter().flat_map(|s| &s.fields).any(|f| {
                                f.key() == key
                                    && ravel_ui::properties::layer::layer_field_keyframed(
                                        layer,
                                        f.key(),
                                        local_frame,
                                    )
                                    .is_some()
                            })
                        });
                    }
                    for section in &self.sections {
                        for field in &section.fields {
                            let key = field.key();
                            if let Some(keyed) = ravel_ui::properties::layer::layer_field_keyframed(
                                layer,
                                key,
                                local_frame,
                            ) {
                                if let Some(slot) = self.render_meta.key_states.get_mut(key) {
                                    *slot = keyed;
                                } else {
                                    self.render_meta.key_states.insert(key.to_string(), keyed);
                                }
                            } else {
                                self.render_meta.key_states.remove(key);
                            }
                        }
                    }
                } else {
                    self.render_meta.key_states.clear();
                }
            }
            PropertiesTarget::Nodes { .. } => {
                if let Some((nodes, driven, frame)) = &resolved_nodes {
                    let node = nodes.first().expect("resolved nodes are non-empty");
                    if need_structural {
                        self.render_meta.key_states.retain(|key, _| {
                            self.sections
                                .iter()
                                .flat_map(|s| &s.fields)
                                .any(|f| f.key() == key)
                        });
                    }
                    for section in &self.sections {
                        for field in &section.fields {
                            let key = field.key();
                            let eligible = !driven.iter().any(|d| d.key == key)
                                && ravel_core::registry::derived_param(&self.registry, node, key)
                                    .is_none()
                                && !ravel_core::registry::is_mode_parameter(
                                    &self.registry,
                                    &node.type_key,
                                    key,
                                );
                            if eligible
                                && let Some(keyed) = rows::node_param_keyed(node, key, Some(*frame))
                            {
                                if let Some(slot) = self.render_meta.key_states.get_mut(key) {
                                    *slot = keyed;
                                } else {
                                    self.render_meta.key_states.insert(key.to_string(), keyed);
                                }
                            } else {
                                self.render_meta.key_states.remove(key);
                            }
                        }
                    }
                } else {
                    self.render_meta.key_states.clear();
                }
            }
            PropertiesTarget::Composition { .. }
            | PropertiesTarget::Layers { .. }
            | PropertiesTarget::MediaAsset { .. }
            | PropertiesTarget::Project
            | PropertiesTarget::Empty => {
                self.render_meta.key_states.clear();
            }
        }

        if !need_structural {
            return;
        }
        self.render_meta.structural_doc_rev = doc_rev;

        // Per-parameter port toggle states for the first selected node.
        self.render_meta.port_states.clear();
        if let Some((nodes, driven, _)) = &resolved_nodes {
            let node = nodes.first().expect("resolved nodes are non-empty");
            if node.supports_param_ports() {
                for p in &node.parameters {
                    if p.value.port_data_type().is_none() {
                        continue;
                    }
                    if ravel_core::composition::validate::is_identifier_parameter(
                        &node.type_key,
                        &p.key,
                    ) && node.param_port_index(&p.key).is_none()
                    {
                        continue;
                    }
                    let state = if driven.iter().any(|d| d.key == p.key) {
                        rows::PortToggleState::Connected
                    } else if node.param_port_index(&p.key).is_some() {
                        rows::PortToggleState::Exposed
                    } else {
                        rows::PortToggleState::Unexposed
                    };
                    self.render_meta.port_states.insert(p.key.clone(), state);
                }
            }
        }

        self.render_meta.exposed_states = self.exposed_states(&self.sections, cx);
        self.render_meta.param_group_keys = match &resolved_nodes {
            Some((nodes, ..)) => rows::param_group_keys(
                nodes.first().expect("resolved nodes are non-empty"),
                &self.registry,
                &self.sections,
            )
            .into(),
            None => vec![None; self.sections.len()].into(),
        };
    }
}

impl Focusable for PropertiesGpuiPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PropertiesGpuiPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_properties(window, cx)
    }
}
