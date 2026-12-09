// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Node template registry for built-in and user-defined node types.

pub mod builtin;
#[cfg(test)]
pub(crate) mod test_fixtures;

use crate::composition::{Composition, Layer};
use crate::graph::{InputPort, Node, OutputPort, Parameter, ParameterValue};
use crate::id::{LayerId, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::RangeInclusive;

/// Data-domain grouping of node templates, used by the add-node menu and
/// the node header tint. Categories follow the data a node deals with
/// (its port types), not its function — a geometry transform belongs to
/// `Geometry`, an image transform to `Image` — so the category color can
/// reuse the port palette without contradictions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeCategory {
    /// Geometry sources and operators (shapes, scatter, attributes).
    Geometry,
    /// 3D scene assembly: objects, transform hierarchies, and cameras.
    Scene,
    /// Field sources and operators.
    Field,
    /// Frame-buffer sources, compositing, and effects.
    Image,
    /// Color values and color processing.
    Color,
    /// Time-domain utilities (currently unpopulated).
    Time,
    /// Scalar math, values, and structural helpers (subnet, layer ref).
    Utility,
}

/// Editing range metadata for a numeric parameter.
///
/// `hard` is the true clamp boundary — a value never leaves it. `ui` is the
/// comfortable editing span widgets present by default (slider bounds, scrub
/// sensitivity); it must be contained in `hard`. Int parameters share the
/// same f32-based ranges and cast at the edges.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamRange {
    pub hard: RangeInclusive<f32>,
    pub ui: RangeInclusive<f32>,
}

impl ParamRange {
    pub fn new(hard: RangeInclusive<f32>, ui: RangeInclusive<f32>) -> Self {
        debug_assert!(
            hard.start() <= ui.start() && ui.end() <= hard.end(),
            "ui range {ui:?} must be contained in hard range {hard:?}"
        );
        Self { hard, ui }
    }

    /// Clamps a value to the hard boundary.
    pub fn clamp(&self, value: f32) -> f32 {
        value.clamp(*self.hard.start(), *self.hard.end())
    }
}

/// What a parameter *means* geometrically, so direct manipulation can put a
/// handle on it instead of guessing from its name.
///
/// The declaration lives on the template because the meaning belongs to the
/// node type, not to the Viewer: a manipulator driven by names would have to
/// carry a table of every built-in's spelling, and adding a node would mean
/// editing the Viewer. Roles apply to vector parameters (`Channel2` /
/// `Channel3`); the canvas is two-dimensional, so a `Channel3` is driven by
/// its X and Y and keeps its Z.
///
/// [`Size`] is measured from the node's [`Position`] parameter — the first one
/// it declares — or from the local origin when it declares none.
///
/// Only the roles the manipulator actually draws a handle for live here. A
/// direction (which needs a display length) and an angle (which needs a pivot
/// convention) arrive with the unit that draws them: a declared role that
/// silently does nothing is the trap `M6-expression/style-attributes.md` declined for
/// `stroke_align`.
///
/// [`Position`]: ParamRole::Position
/// [`Size`]: ParamRole::Size
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamRole {
    /// A point in the node's local space (`shape.rect`'s `center`).
    Position,
    /// An offset from the position: a radius, a half extent.
    Size,
}

/// Display group [`NodeTemplate::with_transform_section`] puts its parameters
/// in. The locale key of the section header is
/// `node.<type_key>.group.transform`.
pub const TRANSFORM_SECTION_GROUP: &str = "transform";

/// The parameters [`NodeTemplate::with_transform_section`] declares, in the
/// order Properties shows them. Spelled exactly as `geometry.transform`
/// spells them, which is what lets one applying function serve both.
pub const TRANSFORM_SECTION_PARAMS: [&str; 5] =
    ["translate", "rotation", "scale", "use_centroid", "pivot"];

/// Declares that a four-component parameter is a **colour**, so the editors
/// draw it as one.
///
/// Deliberately **not** a [`ParamRole`] arm. `ParamRole` is the set of
/// geometric meanings the Viewer's manipulator draws a handle for, and its
/// own doc comment refuses roles that draw nothing; "this is a colour" draws
/// no handle and is not a position in the node's space. The two answer
/// different questions — where is it, versus how is it read — so they are
/// two declarations.
///
/// **What this decides is how the value is drawn, and nothing else**: the
/// Properties field kind (a colour swatch instead of four scrubs) and the
/// Timeline's component names (`R`/`G`/`B`/`A` instead of `X`/`Y`/`Z`/`W`).
/// The *exposed* parameter declaration type still comes from
/// `exposed::apply::seed_value` alone, which is the single owner of the
/// `ParameterValue` → external-contract mapping
/// (`docs/dev/add-node.md`). Adding a second table there would let the panel
/// declare something `apply` cannot write back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorParam {
    /// The parameter is always a colour.
    Always,
    /// The parameter is a colour only while the condition holds.
    ///
    /// `attribute.set` needs this: its `value` is the same `Channel4` for
    /// `type = "color"` and for `type = "vec4"`, and only the first is a
    /// colour (`Graph::port_accepted_types` states the same split).
    When(ParamCondition),
}

impl ColorParam {
    /// Whether this declaration holds for `node` right now.
    fn holds_for(&self, node: &Node) -> bool {
        match self {
            Self::Always => true,
            Self::When(condition) => condition.holds_for(node),
        }
    }
}

/// "While the node's `key` parameter reads `value`" — the one way a
/// declaration may depend on another parameter of the same node.
///
/// Two declarations need it and neither owns it: [`ColorParam::When`] (is
/// this four-component parameter a colour?) and [`DerivedParam`] (is this row
/// the node's answer rather than the user's?). A second spelling of "look at
/// another parameter" would let the two disagree about what counts as
/// reading a value — [`ParameterValue::as_str`] in particular, which answers
/// the constant spelling only, so an animated string decides nothing.
///
/// [`ParameterValue::as_str`]: crate::graph::ParameterValue::as_str
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamCondition {
    /// The parameter that decides.
    pub key: String,
    /// The value it has to read.
    pub value: String,
}

impl ParamCondition {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }

    /// Whether the condition holds for `node` right now.
    pub fn holds_for(&self, node: &Node) -> bool {
        mode_param(node, &self.key).is_some_and(|current| current == self.value)
    }
}

/// The value of a **mode** parameter: `node`'s `key` read as a constant
/// string, and `None` when the node has no such parameter or when it is not a
/// constant one.
///
/// The single mouth every reader of a mode goes through — the declarations
/// above and the processors that act on the same parameter. A processor that
/// read it off [`crate::eval::ResolvedParams`] instead would sample an
/// animated spelling and switch behaviour mid-timeline while the Properties
/// row, which cannot sample, still showed the parameters as the user's to
/// edit: a row that looks editable and decides nothing (UX invariant 6). An
/// animated mode therefore decides **nothing, everywhere** — the two readers
/// agree because there is one answer, not two.
///
/// A mode parameter cannot be driven by an edge either: a `String` exposes no
/// wire type ([`crate::graph::ParameterValue::port_data_type`]), so the node's
/// own value is the whole story.
pub fn mode_param<'a>(node: &'a Node, key: &str) -> Option<&'a str> {
    node.parameters
        .iter()
        .find(|p| p.key == key)
        .and_then(|p| p.value.as_str())
}

/// Declares that a parameter is **resolved by the node** while
/// `condition` holds, so the row is read-only and the stored value is an
/// inert fallback — the same standing a parameter driven by a connected port
/// has, for the same reason (UX invariant 6: a control that decides nothing
/// must not look editable).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedParam {
    /// When the derivation is in force.
    pub condition: ParamCondition,
    /// What the node derives the value from.
    pub from: DerivedFrom,
}

/// What a [`DerivedParam`]'s value is derived from.
///
/// One arm today, and an enum rather than an implied constant because the
/// *reader* that has to resolve the value — the Properties row — knows only
/// that the registry declared this key derived. Answering "derived from
/// what" by matching the node's `type_key` there is the shape `MED-APP-21`
/// already cost once. When the raster range (RoD) lands, "the input's
/// content range" joins this enum and no reader changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivedFrom {
    /// The composition frame: the rectangle `(0, 0)`–`(width, height)`.
    CompFrame,
}

/// The rectangle [`DerivedFrom::CompFrame`] resolves to.
///
/// Exactly the quad `net.in`'s `base_geometry` has always answered
/// (`base_quad`), which is what lets a Solid layer move onto a sized node
/// without a single pixel moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DerivedRect {
    pub center: [f32; 2],
    pub width: f32,
    pub height: f32,
}

/// The rectangle covering a composition of `resolution`.
pub fn comp_frame_rect(resolution: (u32, u32)) -> DerivedRect {
    let (w, h) = (resolution.0 as f32, resolution.1 as f32);
    DerivedRect {
        center: [w / 2.0, h / 2.0],
        width: w,
        height: h,
    }
}

/// The components `key` resolves to under `from` — one for a scalar, two for
/// a point — and `None` for a key the derivation does not name.
///
/// The untyped half of [`comp_frame_rect`], for the reader that has only a
/// parameter key: a Properties row showing what the node decided. The
/// processor takes the typed half, so the two cannot drift — a derivation
/// that answered one number here and another one there is the failure
/// `MED-APP-21` was.
pub fn derived_param_value(
    from: DerivedFrom,
    key: &str,
    resolution: (u32, u32),
) -> Option<Vec<f32>> {
    let rect = match from {
        DerivedFrom::CompFrame => comp_frame_rect(resolution),
    };
    match key {
        "center" => Some(rect.center.to_vec()),
        "width" => Some(vec![rect.width]),
        "height" => Some(vec![rect.height]),
        _ => None,
    }
}

/// The derivation in force for `key` on `node`, or `None` when the row is
/// the user's to edit.
///
/// The counterpart of [`is_color_parameter`]: the template declares, the
/// node's current parameters decide whether the declaration holds now.
pub fn derived_param<'a>(
    registry: &'a NodeRegistry,
    node: &Node,
    key: &str,
) -> Option<&'a DerivedParam> {
    registry
        .get(&node.type_key)
        .and_then(|template| template.derived_param(key))
        .filter(|declaration| declaration.condition.holds_for(node))
}

/// Whether `key` is a **mode** on the type `type_key`: a parameter some
/// [`DerivedParam`] declaration reads to decide whether other rows are the
/// node's answer rather than the user's.
///
/// A mode is not an ordinary string. It decides the *shape* of other rows, so
/// a reader that offers to animate it (or draws its sampled value) would be
/// promising a per-frame switch [`mode_param`] deliberately does not make —
/// see there for why an animated mode decides nothing anywhere.
pub fn is_mode_parameter(registry: &NodeRegistry, type_key: &str, key: &str) -> bool {
    registry.get(type_key).is_some_and(|template| {
        template
            .derived_params
            .values()
            .any(|declaration| declaration.condition.key == key)
    })
}

/// The parameter that picks how a node decides its extent, and its two
/// values.
///
/// `auto` means "whatever this node can derive" — the composition frame for
/// a node with no inputs — and deliberately not "the composition
/// resolution": when a node that reads an input gains the mode, the same
/// word has to keep meaning the node's own answer.
///
/// **`fixed` is the default a processor falls back to**, not just the
/// template's seed: a `shape.rect` stored before this parameter existed
/// loads without it, and reading it as `auto` would turn every saved
/// rectangle into a full-frame one.
pub const SIZING_PARAM: &str = "sizing";
pub const SIZING_AUTO: &str = "auto";
pub const SIZING_FIXED: &str = "fixed";

/// The parameter that picks what a `scatter.*` deals out, and its two
/// values.
///
/// A different axis from `source_mode`, which the similar spelling makes
/// worth saying twice: this one decides **what the pieces are**, and
/// `source_mode` decides **in what order** they are handed to the points.
///
/// - `whole` — one wire is one piece, the way it always was. A text stamps
///   the whole string at every point
/// - `instances` — every wire is split into its own instances
///   ([`crate::geometry::ops::instance_pieces`]) and the results are dealt
///   out as one list, so a text stamps one character per point
///
/// **`whole` is the default a processor falls back to**, not just the
/// template's seed: a `scatter.*` stored before this parameter existed loads
/// without it, and reading that absence as `instances` would silently change
/// what every saved graph draws.
pub const PIECE_MODE_PARAM: &str = "piece_mode";
pub const PIECE_MODE_WHOLE: &str = "whole";
pub const PIECE_MODE_INSTANCES: &str = "instances";

/// Whether `key` on `node` is drawn as a colour rather than as a plain
/// 4-component vector.
///
/// Only a four-component parameter can be one: `Channel2` / `Channel3` are
/// vectors whatever the template says, and the registry has no three-channel
/// colour. Everything else is `false`, so a caller may ask about any key.
///
/// Three sources, in order:
///
/// 1. **A custom-port node** — a network-interface In node, or a subnet node
///    carrying the promoted parameters of one. Their parameters have no
///    template to declare them; the custom port the user picked is the
///    declaration, and [`crate::network::CustomPortType`] offers `Color` and
///    no `Vec4`, so every four-component custom parameter is a colour.
/// 2. **The template's** [`NodeTemplate::color_param`] declaration.
/// 3. Nothing: an undeclared `Channel4` is a vector (`MED-APP-19`). A new
///    node type whose colour is undeclared therefore renders as four scrubs
///    — `builtin::tests` enumerates every built-in `Channel4` to catch that.
pub fn is_color_parameter(registry: &NodeRegistry, node: &Node, key: &str) -> bool {
    let Some(param) = node.parameters.iter().find(|p| p.key == key) else {
        return false;
    };
    if !matches!(param.value, crate::graph::ParameterValue::Channel4(_)) {
        return false;
    }
    if node.type_key == crate::network::NET_IN_TYPE_KEY || node.subnet.is_some() {
        return true;
    }
    registry
        .get(&node.type_key)
        .and_then(|template| template.color_param(key))
        .is_some_and(|declaration| declaration.holds_for(node))
}

/// The key of `node`'s **position** parameter — the one declared
/// [`ParamRole::Position`] — or `None` when the node has no position of its
/// own.
///
/// The single answer to "where does this node think it is": the Viewer's
/// manipulator draws its handle on it, and the bbox drag writes the move
/// into it. Both used to decide separately, the drag by spelling `"center"`
/// into the move path, which made the literal a second source of truth —
/// a node that declared the role got a handle it could not be dragged by
/// (`text.layout`'s `position` was the first).
///
/// **The first declared one wins** when a node declares several, which is
/// the convention [`ParamRole::Size`] already measures against.
///
/// Resolved from the **template**, not from `node.parameters`: a node saved
/// before the template declared the parameter does not carry it, and nothing
/// backfills one at load (the `normalize_*` passes are about ports and type
/// aliases). Reading the node's own list would answer `None` for every
/// document authored before a position was added, so its text would stay
/// undraggable for ever. The node is still the argument, because the
/// *template* is chosen by its `type_key`.
pub fn position_param<'a>(registry: &'a NodeRegistry, node: &Node) -> Option<&'a Parameter> {
    let template = registry.get(&node.type_key)?;
    template
        .default_params
        .iter()
        .find(|param| template.param_role(&param.key) == Some(ParamRole::Position))
}

/// The **key** of `node`'s position parameter — [`position_param`] read for
/// its name alone, for a caller that only has to know which key a move
/// touches. The resolution lives in that one function.
pub fn position_param_key<'a>(registry: &'a NodeRegistry, node: &Node) -> Option<&'a str> {
    position_param(registry, node).map(|param| param.key.as_str())
}

/// One entry of a closed option set: the value that is **stored** and the text
/// that is **shown**.
///
/// Two fields rather than one string because the two are not always the same
/// thing. A fixed set names its own values (`over`, `Normal`), so value and
/// label coincide; a contextual one addresses something the document holds,
/// and a layer is addressed by its [`LayerId`] while a user reads its name.
/// Packing both into one string — `"3: Background"`, parsed back apart at the
/// edit — is what this type replaces: the format was the only record of which
/// half was data, and every reader had to know it.
///
/// A label equal to its value is what the display boundary reads as "this is
/// a fixed option", which is how a state word emitted as a locale key still
/// gets translated while a layer name never does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamOption {
    /// What an edit writes.
    pub value: String,
    /// What the user reads. Equal to `value` for a fixed option.
    pub label: String,
}

impl ParamOption {
    /// An option the user reads as its own value — every [`ParamOptions::Fixed`]
    /// entry, plus a state word carried as a locale key.
    pub fn fixed(value: impl Into<String>) -> Self {
        let value = value.into();
        Self {
            label: value.clone(),
            value,
        }
    }

    /// An option whose display text differs from the value it stores.
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// Where a string parameter's closed option set comes from.
///
/// [`Fixed`] is the whole of what the registry could declare before: a list
/// written into the template. [`Contextual`] declares only that the candidates
/// are decided by **where the node sits**, and names the kind of thing they
/// are; [`contextual_options`] resolves it against a composition.
///
/// A closed enum rather than a closure because [`NodeTemplate`] is data that is
/// cloned and compared, and because the resolution must stay in `ravel-core`:
/// a template carrying UI-supplied logic would put the panel in charge of what
/// a node type means.
///
/// [`Fixed`]: ParamOptions::Fixed
/// [`Contextual`]: ParamOptions::Contextual
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamOptions {
    /// Candidates written into the template.
    Fixed(Vec<String>),
    /// Candidates the document decides.
    Contextual(ContextualKind),
}

/// The kinds of contextual candidate the registry knows how to resolve.
///
/// Closed and small on purpose: each arm is an arm of [`contextual_options`],
/// so an arm that nothing resolves cannot be declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextualKind {
    /// The other layers of the composition the node's network belongs to.
    SiblingLayer,
    /// Every layer of that composition, the owning layer **included**.
    ///
    /// Separate from [`SiblingLayer`](Self::SiblingLayer) because the
    /// exclusion there is not cosmetic: `layer.ref` pulls its target's
    /// network, so offering the owner would offer a cycle
    /// `validate_layer_ref_cycles` then rejects. `layer.info` reads shell
    /// fields and evaluates nothing, so naming its own layer is an ordinary
    /// thing to want — it is what the `-1` default already means, spelled as
    /// the id instead.
    CompLayer,
    /// The output ports of the layer the node's `layer` parameter names —
    /// which are the **input** ports of that layer's `net.out` node
    /// (REQ-LAYER-002/003), the same ports `layer.ref` reads at evaluation
    /// time. Decided by the node's own parameter, so this is the kind that
    /// makes [`contextual_options`] need the node.
    LayerOutputPort,
}

/// One layer as an option: its [`LayerId`] is the value, `"{row}. {name}"`
/// the label, where `row` is the layer's **Timeline row number** — the only
/// number for a layer the user ever sees. A raw `LayerId` is an internal
/// counter, and a position inside a *filtered* candidate list would disagree
/// with the Timeline as soon as one candidate is excluded.
///
/// `index` is the layer's position in `comp.layers` and `total` that vector's
/// length, because the row number is **neither of them**: the two orders run
/// opposite ways. [`crate::composition::timeline_row`] owns that conversion.
pub fn layer_param_option(index: usize, total: usize, layer: &Layer) -> ParamOption {
    ParamOption::new(
        layer.id.raw().to_string(),
        format!(
            "{}. {}",
            crate::composition::timeline_row(index, total),
            layer.name
        ),
    )
}

/// The `net.out` node of the layer a `layer.ref`'s `layer` parameter names,
/// and `None` when the reference resolves to nothing: no target set, a layer
/// this composition does not hold, a target that does not stand still
/// ([`ParameterValue::identifier`] answers `Dynamic`), or a network with no
/// `net.out` node.
///
/// One place parses the stored decimal `LayerId` for both readers of the
/// reference — the port candidates and the output type that follows them —
/// so "unresolvable" means the same thing to each.
///
/// [`ParameterValue::identifier`]: crate::graph::ParameterValue::identifier
pub(crate) fn layer_ref_out_node<'a>(
    comp: &'a Composition,
    layer: &crate::graph::ParameterValue,
) -> Option<&'a std::sync::Arc<Node>> {
    // The **text** mouth, not `identifier()`. The two spellings do not stand
    // in for each other: the processor reads this parameter with `str_or`, so
    // an `Int` on it reaches evaluation as a number nothing reads and the
    // reference does not resolve (`ParameterValue::static_identifier` states
    // the rule). Accepting the numeric spelling here would make the picker
    // offer candidates and the output retype itself for a reference the
    // evaluator then refuses — the UI and the evaluator disagreeing about
    // whether the same document resolves.
    let target = comp.get_layer(LayerId::new(layer.static_text_identifier()?))?;
    crate::network::find_out_node(&target.network)
}

/// Resolve a [`ParamOptions::Contextual`] declaration against the composition
/// the node's network lives in.
///
/// `owner` is the layer that owns the network the node sits in, and `None`
/// when the node belongs to no layer. A node with no owning layer has no
/// siblings, so the candidate list is **empty** rather than "every layer":
/// offering the whole stack to a node whose own place in it is unknown would
/// offer a self-reference, which `validate_layer_ref_cycles` then rejects.
///
/// [`ContextualKind::SiblingLayer`] keeps the compositing order of
/// `comp.layers` and drops the owner — a layer is never its own sibling. The
/// labels are numbered by Timeline row, which runs the other way
/// ([`layer_param_option`]).
///
/// [`ContextualKind::LayerOutputPort`] reads `node`'s own `layer` parameter:
/// the candidates are the ports of the layer *that* names, so neither the
/// composition nor the owner decides them. A reference that resolves to
/// nothing offers nothing ([`layer_ref_out_node`]), which is also what keeps
/// the row from silently pointing somewhere else.
pub fn contextual_options(
    kind: ContextualKind,
    node: &Node,
    comp: &Composition,
    owner: Option<LayerId>,
) -> Vec<ParamOption> {
    match kind {
        ContextualKind::SiblingLayer => {
            // An owner the composition does not hold is "no owning layer",
            // not "every layer is a sibling": a stale target — a layer deleted
            // while its network was on screen — must offer nothing rather than
            // a stack the node is no longer part of.
            let Some(owner) = owner.filter(|id| comp.get_layer(*id).is_some()) else {
                return Vec::new();
            };
            let total = comp.layers.len();
            comp.layers
                .iter()
                .enumerate()
                .filter(|(_, layer)| layer.id != owner)
                .map(|(index, layer)| layer_param_option(index, total, layer))
                .collect()
        }
        // The owner is kept, but an owner the composition does not hold still
        // answers with nothing: a node whose own place in the stack is
        // unknown is a node whose network has been detached, and the picker
        // would be offering a stack it is no longer part of.
        ContextualKind::CompLayer => {
            if owner.is_none_or(|id| comp.get_layer(id).is_none()) {
                return Vec::new();
            }
            let total = comp.layers.len();
            comp.layers
                .iter()
                .enumerate()
                .map(|(index, layer)| layer_param_option(index, total, layer))
                .collect()
        }
        // The port names are the document's own text — a user named those
        // custom ports — but a port is read as itself, so value and label
        // coincide and `ParamOption::fixed` is what says so.
        ContextualKind::LayerOutputPort => node
            .parameters
            .iter()
            .find(|p| p.key == "layer")
            .and_then(|p| layer_ref_out_node(comp, &p.value))
            .map(|out| {
                out.inputs
                    .iter()
                    .map(|port| ParamOption::fixed(port.name.clone()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[derive(Clone, Debug)]
pub struct NodeTemplate {
    pub type_key: String,
    pub label: String,
    pub category: NodeCategory,
    pub inputs: Vec<InputPort>,
    /// Base specification for a contiguous variadic group appended after all
    /// fixed inputs. A created node starts with one disconnected group slot.
    pub variadic_input_group: Option<InputPort>,
    pub outputs: Vec<OutputPort>,
    pub default_params: Vec<Parameter>,
    pub param_ranges: HashMap<String, ParamRange>,
    /// Closed option sets for string parameters (rendered as enum
    /// dropdowns instead of free-text fields), each either written into the
    /// template or delegated to the node's context ([`ParamOptions`]).
    pub param_options: HashMap<String, ParamOptions>,
    /// Geometric meanings the Viewer's manipulator reads.
    pub param_roles: HashMap<String, ParamRole>,
    /// Four-component parameters that are colours, which is what decides
    /// whether an editor draws a swatch or four numbered components
    /// ([`is_color_parameter`]).
    pub color_params: HashMap<String, ColorParam>,
    /// Parameters the node resolves itself under a declared condition, which
    /// is what makes their rows read-only ([`derived_param`]).
    pub derived_params: HashMap<String, DerivedParam>,
    /// Display groups for this type's parameters: a group name (whose locale
    /// key is `node.<type_key>.group.<name>`) and the parameter keys it
    /// holds, in the order the Properties sections should appear.
    ///
    /// A `Vec` rather than the `HashMap` the metadata above uses because the
    /// order *is* part of the declaration here — it decides the section
    /// order, and a hash map has none. Parameters no group names stay
    /// together in one leading section, so a type that declares nothing
    /// looks exactly as it did
    /// (`docs/implementation/M2-format/parameter-groups.md`, PGRP-1).
    pub param_groups: Vec<(String, Vec<String>)>,
    /// The closed set of output ports this type's nodes may carry, for a node
    /// whose outputs the user **picks** rather than the template fixing them.
    ///
    /// Empty for every ordinary node, whose [`outputs`](Self::outputs) are
    /// the whole story. `layer.info` declares seventeen candidates and starts
    /// with three of them, because a node that always grew all seventeen
    /// would be taller than the rest of the graph put together.
    ///
    /// The name and the type travel together — picking a candidate is picking
    /// both — so this is a list of [`OutputPort`] and not of names. That is
    /// also what keeps the type out of the panel: an editor offering these
    /// adds and removes whole ports and never decides what one carries, the
    /// same division [`ParamOptions`] draws for parameters.
    pub output_options: Vec<OutputPort>,
}

impl NodeTemplate {
    pub fn new(
        type_key: impl Into<String>,
        label: impl Into<String>,
        category: NodeCategory,
    ) -> Self {
        Self {
            type_key: type_key.into(),
            label: label.into(),
            category,
            inputs: Vec::new(),
            variadic_input_group: None,
            outputs: Vec::new(),
            default_params: Vec::new(),
            param_ranges: HashMap::new(),
            param_options: HashMap::new(),
            param_roles: HashMap::new(),
            color_params: HashMap::new(),
            derived_params: HashMap::new(),
            param_groups: Vec::new(),
            output_options: Vec::new(),
        }
    }

    pub fn with_input(mut self, port: InputPort) -> Self {
        self.inputs.push(port);
        self
    }

    /// Declares one variadic input group after the template's fixed inputs.
    /// `port` supplies the first slot's display name and accepted types.
    pub fn with_variadic_input_group(mut self, port: InputPort) -> Self {
        self.variadic_input_group = Some(port);
        self
    }

    pub fn with_output(mut self, port: OutputPort) -> Self {
        self.outputs.push(port);
        self
    }

    /// Declares the closed candidate set for a node whose output ports are
    /// picked ([`output_options`](Self::output_options)).
    pub fn with_output_options(mut self, options: impl IntoIterator<Item = OutputPort>) -> Self {
        self.output_options = options.into_iter().collect();
        self
    }

    /// The candidate output port named `name`, or `None` when this type
    /// declares no such candidate.
    ///
    /// The one place a name is turned back into a port, so a processor
    /// answering its node's ports and an editor offering them agree about
    /// what each one carries.
    pub fn output_option(&self, name: &str) -> Option<&OutputPort> {
        self.output_options.iter().find(|port| port.name == name)
    }

    pub fn with_param(mut self, param: Parameter) -> Self {
        self.default_params.push(param);
        self
    }

    /// Attaches hard/UI editing ranges to a numeric parameter.
    pub fn with_param_range(
        mut self,
        key: impl Into<String>,
        hard: RangeInclusive<f32>,
        ui: RangeInclusive<f32>,
    ) -> Self {
        self.param_ranges
            .insert(key.into(), ParamRange::new(hard, ui));
        self
    }

    pub fn param_range(&self, key: &str) -> Option<&ParamRange> {
        self.param_ranges.get(key)
    }

    /// Declares the fixed closed option set of a string parameter.
    pub fn with_param_options<S: Into<String>>(
        mut self,
        key: impl Into<String>,
        options: impl IntoIterator<Item = S>,
    ) -> Self {
        self.param_options.insert(
            key.into(),
            ParamOptions::Fixed(options.into_iter().map(Into::into).collect()),
        );
        self
    }

    /// Declares that a string parameter's candidates come from the node's
    /// context rather than from this template ([`contextual_options`]).
    pub fn with_contextual_param_options(
        mut self,
        key: impl Into<String>,
        kind: ContextualKind,
    ) -> Self {
        self.param_options
            .insert(key.into(), ParamOptions::Contextual(kind));
        self
    }

    /// The **fixed** option values of `key`, and `None` for a contextual
    /// declaration: a caller that cannot supply a context cannot be answered,
    /// and answering it with an empty list would read as "no candidates".
    /// [`Self::param_option_source`] is what asks for the declaration itself.
    pub fn param_option_values(&self, key: &str) -> Option<&[String]> {
        match self.param_options.get(key)? {
            ParamOptions::Fixed(values) => Some(values.as_slice()),
            ParamOptions::Contextual(_) => None,
        }
    }

    /// The option-set declaration of `key`, fixed or contextual.
    pub fn param_option_source(&self, key: &str) -> Option<&ParamOptions> {
        self.param_options.get(key)
    }

    /// Declares what a vector parameter means on the canvas.
    pub fn with_param_role(mut self, key: impl Into<String>, role: ParamRole) -> Self {
        self.param_roles.insert(key.into(), role);
        self
    }

    pub fn param_role(&self, key: &str) -> Option<ParamRole> {
        self.param_roles.get(key).copied()
    }

    /// Declares a four-component parameter to be a colour.
    pub fn with_color_param(mut self, key: impl Into<String>) -> Self {
        self.color_params.insert(key.into(), ColorParam::Always);
        self
    }

    /// Declares a four-component parameter to be a colour only while the
    /// node's `on` parameter reads `equals` ([`ColorParam::When`]).
    pub fn with_color_param_when(
        mut self,
        key: impl Into<String>,
        on: impl Into<String>,
        equals: impl Into<String>,
    ) -> Self {
        self.color_params.insert(
            key.into(),
            ColorParam::When(ParamCondition::new(on, equals)),
        );
        self
    }

    pub fn color_param(&self, key: &str) -> Option<&ColorParam> {
        self.color_params.get(key)
    }

    /// Declares `keys` resolved from `from` while the node's `on` parameter
    /// reads `equals`.
    ///
    /// One call per derivation rather than one per key: the keys of a
    /// derivation share its condition, and splitting them would let a
    /// template read `auto` for the width and `fixed` for the height.
    pub fn with_derived_params<S: Into<String>>(
        mut self,
        keys: impl IntoIterator<Item = S>,
        on: impl Into<String>,
        equals: impl Into<String>,
        from: DerivedFrom,
    ) -> Self {
        let condition = ParamCondition::new(on, equals);
        for key in keys {
            self.derived_params.insert(
                key.into(),
                DerivedParam {
                    condition: condition.clone(),
                    from,
                },
            );
        }
        self
    }

    pub fn derived_param(&self, key: &str) -> Option<&DerivedParam> {
        self.derived_params.get(key)
    }

    /// Declares one display group: `name` (the group's locale key is
    /// `node.<type_key>.group.<name>`) holding `keys`, appended after the
    /// groups declared before it.
    ///
    /// Nothing validates `keys` against [`Self::default_params`]: a key the
    /// type does not have is dropped where the sections are built, so a typo
    /// costs the parameter its group rather than the panel its rows.
    pub fn with_param_group<S: Into<String>>(
        mut self,
        name: impl Into<String>,
        keys: impl IntoIterator<Item = S>,
    ) -> Self {
        self.param_groups
            .push((name.into(), keys.into_iter().map(Into::into).collect()));
        self
    }

    /// The declared display groups, in section order.
    pub fn param_group_declarations(&self) -> &[(String, Vec<String>)] {
        &self.param_groups
    }

    /// Declares this node's **transform section**: the geometry it outputs is
    /// moved, turned and scaled by parameters of its own, applied after the
    /// processor runs (`docs/implementation/M5-ux/node-transform-section.md`).
    ///
    /// The spelling, the defaults and the ranges are `geometry.transform`'s,
    /// so the same quantity never carries two names, and the applying code is
    /// literally that node's (`ravel_nodes::geometry::apply_transform`). The
    /// parameters land in the `transform` display group, appended after any
    /// group the type declared before it.
    ///
    /// **`translate` gets no [`ParamRole::Position`] here.** A node with an
    /// intrinsic position of its own (`shape.rect`'s `center`,
    /// `text.layout`'s `position`) keeps that one as the grabbable point; a
    /// node without one declares the role at its own call site. Two Position
    /// parameters on one node and the Viewer's manipulator writes whichever
    /// `find` reaches first, which is not a decision a template should leave
    /// to iteration order.
    pub fn with_transform_section(self) -> Self {
        self.with_param(Parameter {
            key: "translate".into(),
            value: ParameterValue::vec3(0.0, 0.0, 0.0),
        })
        // Euler angles in degrees, Z last — the same convention
        // `geometry.transform` documents.
        .with_param(Parameter {
            key: "rotation".into(),
            value: ParameterValue::vec3(0.0, 0.0, 0.0),
        })
        .with_param(Parameter {
            key: "scale".into(),
            value: ParameterValue::vec3(1.0, 1.0, 1.0),
        })
        .with_param(Parameter {
            key: "use_centroid".into(),
            value: ParameterValue::Bool(true),
        })
        .with_param(Parameter {
            key: "pivot".into(),
            value: ParameterValue::vec3(0.0, 0.0, 0.0),
        })
        .with_param_range("translate", -1e9..=1e9, -1000.0..=1000.0)
        .with_param_range("rotation", -1e9..=1e9, -360.0..=360.0)
        .with_param_range("scale", -1e9..=1e9, -10.0..=10.0)
        .with_param_range("pivot", -1e9..=1e9, -1000.0..=1000.0)
        .with_param_group(TRANSFORM_SECTION_GROUP, TRANSFORM_SECTION_PARAMS)
    }

    /// Instantiate this template as a node with `id`.
    ///
    /// A `subnet` template instantiates its **inner graph** too
    /// ([`crate::network::seed_subnet_node`]) and takes its pins from that
    /// graph rather than from the template, which declares none: a subnet's
    /// interface is whatever its In / Out pair says it is (REQ-LAYER-003).
    /// That step mints two node ids, so it is the one part of node creation
    /// that is not a pure function of the template.
    pub fn create_node(&self, id: NodeId) -> Node {
        let mut node = Node::new(id, &self.type_key);
        node.inputs = self.inputs.clone();
        if let Some(base) = &self.variadic_input_group {
            let mut slot = base.clone();
            slot.is_param = false;
            slot.is_variadic = true;
            node.inputs.push(slot);
        }
        node.outputs = self.outputs.clone();
        node.parameters = self.default_params.clone();
        if let Some(label) = Some(&self.label) {
            node.metadata.label = Some(label.clone());
        }
        if self.type_key == crate::network::SUBNET_TYPE_KEY {
            crate::network::seed_subnet_node(&mut node);
        } else if self.type_key == crate::network::ITERATE_TYPE_KEY {
            crate::network::seed_iterate_node(&mut node);
        }
        node
    }
}

#[derive(Debug, Default)]
pub struct NodeRegistry {
    templates: HashMap<String, NodeTemplate>,
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, template: NodeTemplate) {
        self.templates.insert(template.type_key.clone(), template);
    }

    pub fn get(&self, type_key: &str) -> Option<&NodeTemplate> {
        self.templates.get(type_key)
    }

    pub fn create_node(&self, type_key: &str, id: NodeId) -> Option<Node> {
        self.templates.get(type_key).map(|t| t.create_node(id))
    }

    pub fn list_by_category(&self, category: NodeCategory) -> Vec<&NodeTemplate> {
        self.templates
            .values()
            .filter(|t| t.category == category)
            .collect()
    }

    pub fn all_templates(&self) -> impl Iterator<Item = &NodeTemplate> {
        self.templates.values()
    }

    /// Range metadata for `param_key` on `type_key`, if declared.
    pub fn param_range(&self, type_key: &str, param_key: &str) -> Option<&ParamRange> {
        self.templates.get(type_key)?.param_range(param_key)
    }

    /// Fixed closed option set for a string parameter, if declared as one.
    /// A contextual declaration answers `None` here — ask
    /// [`Self::param_option_source`] for it.
    pub fn param_options(&self, type_key: &str, param_key: &str) -> Option<&[String]> {
        self.templates.get(type_key)?.param_option_values(param_key)
    }

    /// Option-set declaration for a string parameter, fixed or contextual.
    pub fn param_option_source(&self, type_key: &str, param_key: &str) -> Option<&ParamOptions> {
        self.templates.get(type_key)?.param_option_source(param_key)
    }

    /// The closed candidate set of output ports `type_key` declares, empty
    /// for a type whose outputs the template fixes.
    pub fn output_options(&self, type_key: &str) -> &[OutputPort] {
        self.templates
            .get(type_key)
            .map(|t| t.output_options.as_slice())
            .unwrap_or_default()
    }

    /// Geometric meaning of `param_key` on `type_key`, if declared.
    pub fn param_role(&self, type_key: &str, param_key: &str) -> Option<ParamRole> {
        self.templates.get(type_key)?.param_role(param_key)
    }

    pub fn categories(&self) -> Vec<NodeCategory> {
        let mut cats: Vec<_> = self
            .templates
            .values()
            .map(|t| t.category)
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        cats.sort_by_key(|c| *c as u8);
        cats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::DataTypeId;

    // ----- contextual option sets (CPO-1) -----------------------------------

    /// A composition whose layer ids are deliberately **not** their row
    /// numbers, so a label built from the wrong one is visible.
    fn comp_with(names: &[&str]) -> Composition {
        let mut comp = Composition::new(
            crate::id::CompId::new(1),
            "Comp",
            (1920, 1080),
            crate::types::FrameRate::new(30, 1),
            300,
        );
        for (index, name) in names.iter().enumerate() {
            comp = comp.add_layer(
                Layer::new(
                    LayerId::new(index as u64 * 10 + 7),
                    *name,
                    crate::graph::Graph::new(),
                )
                .with_time(0, 0, 300),
            );
        }
        comp
    }

    /// The declaration a template written before `ParamOptions` existed makes
    /// is still a fixed set, and still reachable through the accessor every
    /// reader uses.
    #[test]
    fn with_param_options_declares_a_fixed_set() {
        let template = make_template().with_param_options("mode", ["a", "b"]);
        assert_eq!(
            template.param_option_source("mode"),
            Some(&ParamOptions::Fixed(vec!["a".into(), "b".into()]))
        );
        assert_eq!(template.param_option_values("mode").unwrap(), ["a", "b"]);
    }

    /// A contextual declaration has no values of its own, so the accessor the
    /// context-free readers use answers `None` rather than an empty list —
    /// "ask somewhere else", not "no candidates".
    #[test]
    fn a_contextual_declaration_has_no_fixed_values() {
        let template =
            make_template().with_contextual_param_options("layer", ContextualKind::SiblingLayer);
        assert_eq!(template.param_option_values("layer"), None);
        assert_eq!(
            template.param_option_source("layer"),
            Some(&ParamOptions::Contextual(ContextualKind::SiblingLayer))
        );

        let mut reg = NodeRegistry::new();
        reg.register(template);
        assert_eq!(reg.param_options("blur", "layer"), None);
        assert_eq!(
            reg.param_option_source("blur", "layer"),
            Some(&ParamOptions::Contextual(ContextualKind::SiblingLayer))
        );
    }

    /// The siblings in compositing order, the owner left out, and the label
    /// numbered by the layer's **Timeline row** — which counts from the top,
    /// the opposite end of `comp.layers` — and not by its place in the
    /// candidate list, which the excluded owner would shift.
    #[test]
    fn sibling_layer_options_exclude_the_owner_and_number_by_timeline_row() {
        let comp = comp_with(&["Background", "Middle", "Foreground"]);
        let options = contextual_options(
            ContextualKind::SiblingLayer,
            &probe_node(),
            &comp,
            Some(LayerId::new(17)),
        );
        assert_eq!(
            options,
            vec![
                ParamOption::new("7", "3. Background"),
                ParamOption::new("27", "1. Foreground"),
            ],
            "the bottom-most layer is the Timeline's last row, and Foreground \
             stays row 1 even though the candidate list now starts with it"
        );
    }

    /// A stale owner — a layer the composition no longer holds — is "no
    /// owning layer", not "every layer is a sibling".
    #[test]
    fn sibling_layer_options_are_empty_for_an_owner_the_composition_lost() {
        let comp = comp_with(&["Background", "Foreground"]);
        assert!(
            contextual_options(
                ContextualKind::SiblingLayer,
                &probe_node(),
                &comp,
                Some(LayerId::new(404))
            )
            .is_empty()
        );
    }

    /// A node whose parameters no contextual kind reads: the sibling
    /// candidates are decided by the composition and the owner alone, so the
    /// tests below feed the argument something rather than something
    /// particular.
    fn probe_node() -> Node {
        make_template().create_node(NodeId::new(1))
    }

    /// A node that belongs to no layer has no siblings: the list is empty and
    /// nothing panics looking for an owner that is not there.
    #[test]
    fn sibling_layer_options_are_empty_without_an_owning_layer() {
        let comp = comp_with(&["Background", "Foreground"]);
        assert!(
            contextual_options(ContextualKind::SiblingLayer, &probe_node(), &comp, None).is_empty()
        );
        assert!(
            contextual_options(
                ContextualKind::SiblingLayer,
                &probe_node(),
                &comp_with(&[]),
                Some(LayerId::new(7))
            )
            .is_empty(),
            "an empty composition offers nothing either"
        );
    }

    // ----- the referenced layer's output ports (CPO-3) ---------------------

    /// A composition of one layer whose network holds a `net.out` node with
    /// `ports` as its inputs — a layer's output ports are the Out node's
    /// *inputs* (REQ-LAYER-002/003).
    fn comp_with_out_ports(ports: &[(&str, DataTypeId)]) -> Composition {
        let mut out = Node::new(NodeId::new(2), crate::network::NET_OUT_TYPE_KEY);
        for (name, data_type) in ports {
            out = out.with_input(*name, &[*data_type]);
        }
        let network = crate::graph::Graph::new()
            .add_node(out)
            .expect("a fresh graph takes the Out node");
        Composition::new(
            crate::id::CompId::new(1),
            "Comp",
            (16, 16),
            crate::types::FrameRate::new(30, 1),
            300,
        )
        .add_layer(Layer::new(LayerId::new(7), "Target", network).with_time(0, 0, 300))
    }

    /// A `layer.ref` node pointing at `target`.
    fn layer_ref(target: &str) -> Node {
        let mut reg = NodeRegistry::new();
        test_fixtures::register_test_builtins(&mut reg);
        let mut node = reg
            .create_node("layer.ref", NodeId::new(1))
            .expect("layer.ref is registered");
        for param in &mut node.parameters {
            if param.key == "layer" {
                param.value = crate::graph::ParameterValue::String(target.into());
            }
        }
        node
    }

    /// The candidates are the referenced layer's `net.out` inputs, in the
    /// order that node declares them, each reading as itself.
    #[test]
    fn layer_output_port_options_are_the_targets_out_node_inputs() {
        let comp = comp_with_out_ports(&[
            (crate::network::PORT_FRAME, DataTypeId::FRAME_BUFFER),
            ("geo", DataTypeId::GEOMETRY),
        ]);
        assert_eq!(
            contextual_options(
                ContextualKind::LayerOutputPort,
                &layer_ref("7"),
                &comp,
                Some(LayerId::new(9))
            ),
            vec![ParamOption::fixed("frame"), ParamOption::fixed("geo")],
            "the owner does not decide these — the node's own target does"
        );
    }

    /// Every way the reference fails to resolve offers nothing, which is what
    /// keeps the row from pointing somewhere the user did not choose.
    #[test]
    fn layer_output_port_options_are_empty_when_the_reference_resolves_to_nothing() {
        use crate::animation::step::StepCurve;

        let comp = comp_with_out_ports(&[(crate::network::PORT_FRAME, DataTypeId::FRAME_BUFFER)]);
        let empty = |node: &Node| {
            contextual_options(ContextualKind::LayerOutputPort, node, &comp, None).is_empty()
        };

        assert!(empty(&layer_ref("")), "no target picked yet");
        assert!(empty(&layer_ref("404")), "a layer this composition lost");
        assert!(empty(&layer_ref("not a number")), "a name, not an id");

        // A target that does not stand still names no layer at all.
        let mut moving = layer_ref("7");
        for param in &mut moving.parameters {
            if param.key == "layer" {
                let mut steps = StepCurve::keyed(0, "7".to_string());
                steps.insert(10, "9".to_string());
                param.value = crate::graph::ParameterValue::StringSteps(steps);
            }
        }
        assert!(empty(&moving), "an animated target names no layer");

        // The numeric spelling names a layer the *evaluator* does not read:
        // the processor takes this parameter with `str_or`, so an `Int` makes
        // the reference fail to resolve at evaluation time
        // (`ParameterValue::static_identifier` states the rule). Offering
        // candidates for it would have the picker and the evaluator disagree
        // about whether the same document resolves — a pre-v13 document whose
        // upgrade could not run is exactly that state (`LOW-CORE-06`).
        let mut numeric = layer_ref("7");
        for param in &mut numeric.parameters {
            if param.key == "layer" {
                param.value = crate::graph::ParameterValue::Int(7);
            }
        }
        assert!(
            empty(&numeric),
            "the numeric spelling is not the one the evaluator reads"
        );

        // A layer whose network has no Out node offers nothing either.
        let no_out = Composition::new(
            crate::id::CompId::new(1),
            "Comp",
            (16, 16),
            crate::types::FrameRate::new(30, 1),
            300,
        )
        .add_layer(Layer::new(
            LayerId::new(7),
            "Target",
            crate::graph::Graph::new(),
        ));
        assert!(
            contextual_options(
                ContextualKind::LayerOutputPort,
                &layer_ref("7"),
                &no_out,
                None
            )
            .is_empty()
        );
    }

    fn make_template() -> NodeTemplate {
        NodeTemplate::new("blur", "Gaussian Blur", NodeCategory::Image)
            .with_input(InputPort {
                name: "image".into(),
                accepted_types: vec![DataTypeId::FRAME_BUFFER],
                is_param: false,
                is_variadic: false,
            })
            .with_input(InputPort {
                name: "radius".into(),
                accepted_types: vec![DataTypeId::SCALAR],
                is_param: false,
                is_variadic: false,
            })
            .with_output(OutputPort {
                name: "output".into(),
                data_type: DataTypeId::FRAME_BUFFER,
            })
    }

    #[test]
    fn register_and_lookup() {
        let mut reg = NodeRegistry::new();
        reg.register(make_template());
        assert!(reg.get("blur").is_some());
        assert!(reg.get("nonexistent").is_none());
    }

    #[test]
    fn create_node_from_template() {
        let mut reg = NodeRegistry::new();
        reg.register(make_template());
        let node = reg.create_node("blur", NodeId::new(1)).unwrap();
        assert_eq!(node.type_key, "blur");
        assert_eq!(node.inputs.len(), 2);
        assert_eq!(node.outputs.len(), 1);
        assert_eq!(node.metadata.label.as_deref(), Some("Gaussian Blur"));
    }

    #[test]
    fn create_node_materializes_one_variadic_input_slot() {
        let template = NodeTemplate::new("merge", "Merge", NodeCategory::Geometry)
            .with_input(InputPort {
                name: "fixed".into(),
                accepted_types: vec![DataTypeId::GEOMETRY],
                is_param: false,
                is_variadic: false,
            })
            .with_variadic_input_group(InputPort {
                name: "source".into(),
                accepted_types: vec![DataTypeId::GEOMETRY],
                is_param: false,
                is_variadic: false,
            });

        let node = template.create_node(NodeId::new(9));

        assert_eq!(node.inputs.len(), 2);
        assert_eq!(node.inputs[0].name, "fixed");
        assert!(!node.inputs[0].is_variadic);
        assert_eq!(node.inputs[1].name, "source");
        assert!(node.inputs[1].is_variadic);
    }

    /// Adding a Subnet from the node palette must not produce a node the
    /// evaluator rejects: the template declares no ports, so `create_node`
    /// builds the inner In / Out pair the interface is derived from and takes
    /// its pins from there (REQ-LAYER-003).
    #[test]
    fn create_node_seeds_a_subnet_with_its_inner_network() {
        let mut reg = NodeRegistry::new();
        test_fixtures::register_test_builtins(&mut reg);

        let node = reg
            .create_node(crate::network::SUBNET_TYPE_KEY, NodeId::new(1))
            .unwrap();

        let inner = node.subnet.as_deref().expect("a seeded inner graph");
        assert!(crate::network::find_in_node(inner).is_some());
        assert!(crate::network::find_out_node(inner).is_some());
        // `NodeId::new(1)` is where the counter starts, so this is the case
        // that would collide if seeding minted ids blindly. Ids are unique
        // across ownership levels — the evaluator's processor table is keyed
        // by `NodeId` with no path in it.
        assert!(
            !inner.node_ids().any(|id| id == node.id),
            "an inner node took the subnet node's own id"
        );
        assert!(node.inputs.is_empty());
        assert_eq!(
            node.outputs
                .iter()
                .map(|p| (p.name.as_str(), p.data_type))
                .collect::<Vec<_>>(),
            vec![(crate::network::PORT_FRAME, DataTypeId::FRAME_BUFFER)]
        );

        // Two subnets never share an inner node id.
        let other = reg
            .create_node(crate::network::SUBNET_TYPE_KEY, NodeId::new(2))
            .unwrap();
        let ids = |node: &Node| {
            let mut ids: Vec<_> = node.subnet.as_deref().unwrap().node_ids().collect();
            ids.sort();
            ids
        };
        assert_ne!(ids(&node), ids(&other));
    }

    // ----- derived parameters (EXT-1) --------------------------------------

    fn rect(sizing: &str) -> Node {
        Node::new(crate::id::NodeId::new(1), "shape.rect").with_param(
            SIZING_PARAM,
            crate::graph::ParameterValue::String(sizing.into()),
        )
    }

    fn builtin_registry() -> NodeRegistry {
        let mut reg = NodeRegistry::new();
        test_fixtures::register_test_builtins(&mut reg);
        reg
    }

    /// The declaration is read through the node's current parameters, so the
    /// same template answers differently for two nodes — that is what makes
    /// the Properties row flip back to editable when the mode is changed.
    #[test]
    fn a_derived_declaration_holds_only_while_its_condition_does() {
        let reg = builtin_registry();
        for key in ["center", "width", "height"] {
            assert_eq!(
                derived_param(&reg, &rect(SIZING_AUTO), key).map(|d| d.from),
                Some(DerivedFrom::CompFrame),
                "{key} is derived under auto"
            );
            assert!(
                derived_param(&reg, &rect(SIZING_FIXED), key).is_none(),
                "{key} is the user's under fixed"
            );
        }
        // The mode itself is never derived: it is the thing that decides.
        assert!(derived_param(&reg, &rect(SIZING_AUTO), SIZING_PARAM).is_none());
    }

    /// A `shape.rect` stored before `sizing` existed carries no such
    /// parameter, so the condition cannot hold and every row stays the
    /// user's.
    #[test]
    fn a_node_without_the_deciding_parameter_derives_nothing() {
        let reg = builtin_registry();
        let node = Node::new(crate::id::NodeId::new(1), "shape.rect");
        assert!(derived_param(&reg, &node, "width").is_none());
    }

    /// The untyped reader (a Properties row) and the typed one (the
    /// processor) have to answer the same numbers, which is the whole reason
    /// one of them delegates to the other.
    #[test]
    fn the_untyped_derivation_agrees_with_the_typed_one() {
        let rect = comp_frame_rect((1920, 1080));
        assert_eq!(rect.center, [960.0, 540.0]);
        let value = |key| derived_param_value(DerivedFrom::CompFrame, key, (1920, 1080));
        assert_eq!(value("center"), Some(vec![960.0, 540.0]));
        assert_eq!(value("width"), Some(vec![1920.0]));
        assert_eq!(value("height"), Some(vec![1080.0]));
        assert_eq!(value("radius"), None);
    }

    #[test]
    fn list_by_category() {
        let mut reg = NodeRegistry::new();
        reg.register(make_template());
        reg.register(NodeTemplate::new(
            "constant",
            "Constant",
            NodeCategory::Utility,
        ));
        let images = reg.list_by_category(NodeCategory::Image);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].type_key, "blur");
    }
}
