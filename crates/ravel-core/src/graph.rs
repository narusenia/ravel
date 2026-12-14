// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Immutable node graph (DAG) with `imbl` persistent data structures.
//!
//! The graph stores nodes and edges in [`imbl::HashMap`] / [`imbl::Vector`] so
//! that structural sharing makes undo (version switching) cheap. All mutations
//! return a **new** `Graph`; the original is untouched.

use crate::animation::channel::AnimationChannel;
use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use thiserror::Error;

// ===========================================================================
// Error
// ===========================================================================

#[derive(Debug, Error)]
pub enum GraphError {
    #[error("node {0:?} not found")]
    NodeNotFound(NodeId),

    #[error("edge {0:?} not found")]
    EdgeNotFound(EdgeId),

    #[error("adding edge {from:?} -> {to:?} would create a cycle")]
    CycleDetected { from: NodeId, to: NodeId },

    #[error("duplicate edge from {from:?}:{from_port:?} to {to:?}:{to_port:?}")]
    DuplicateEdge {
        from: NodeId,
        from_port: OutputPortIndex,
        to: NodeId,
        to_port: InputPortIndex,
    },

    #[error("duplicate node id {0:?}")]
    DuplicateNode(NodeId),

    #[error("node {node:?} has no parameter {key:?}")]
    ParamNotFound { node: NodeId, key: String },

    #[error("parameter {key:?} on node {node:?} has a type that cannot be exposed as a port")]
    UnsupportedParamType { node: NodeId, key: String },

    #[error("parameter {key:?} on node {node:?} is already exposed as a port")]
    ParamAlreadyExposed { node: NodeId, key: String },

    #[error("parameter {key:?} on node {node:?} is not exposed as a port")]
    ParamNotExposed { node: NodeId, key: String },

    #[error("node {0:?} does not support parameter ports (synthetic or network-interface node)")]
    ParamPortsUnsupported(NodeId),

    #[error("input port {port:?} on node {node:?} is not a variadic input port")]
    VariadicInputPortNotFound { node: NodeId, port: InputPortIndex },

    #[error("node {0:?} has no variadic input group")]
    VariadicInputGroupNotFound(NodeId),

    #[error("variadic input port {port:?} on node {node:?} is still connected")]
    VariadicInputPortConnected { node: NodeId, port: InputPortIndex },

    #[error("node {node:?} has no {side} port named {name:?}")]
    PortNotFound {
        node: NodeId,
        side: PortSide,
        name: String,
    },

    #[error("node {node:?} has no {side} port at index {index}")]
    PortIndexOutOfRange {
        node: NodeId,
        side: PortSide,
        index: usize,
    },

    #[error("node {node:?} already has an {side} port named {name:?}")]
    DuplicatePortName {
        node: NodeId,
        side: PortSide,
        name: String,
    },

    #[error("node {node:?} already has a parameter {key:?}")]
    DuplicateParamKey { node: NodeId, key: String },

    #[error("the requested {side} port order for node {node:?} is not a permutation of its ports")]
    PortOrderMismatch { node: NodeId, side: PortSide },
}

// ===========================================================================
// Port descriptors
// ===========================================================================

/// Descriptor for an input port on a node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputPort {
    pub name: String,
    pub accepted_types: Vec<DataTypeId>,
    /// An exposed parameter port (`Graph::expose_param_port`): named after
    /// the parameter it drives. The evaluator strips its input before
    /// `process` and overlays the converted value onto the resolved
    /// parameters (attribute > pin > parameter, REQ-LAYER-008).
    /// Additive field — `default` so older files load without it.
    #[serde(default)]
    pub is_param: bool,
    /// A slot in the node's variadic input group. Variadic slots form one
    /// contiguous trailing region; the final slot is kept disconnected so
    /// editors can grow the group without shifting existing edge indices.
    /// Additive field — `default` so older files load without it.
    #[serde(default)]
    pub is_variadic: bool,
}

/// Display name for the one-based `slot` in a variadic input group.
pub(crate) fn variadic_input_name(base_name: &str, slot: usize) -> String {
    if slot == 1 {
        base_name.to_string()
    } else {
        format!("{base_name}_{slot}")
    }
}

/// Descriptor for an output port on a node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputPort {
    pub name: String,
    pub data_type: DataTypeId,
}

/// Which side of a node a port-editing operation addresses. Inputs and
/// outputs are indexed independently (`Edge::target_port` vs
/// `Edge::source_port`), so every name-keyed port operation has to say which
/// list it means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortSide {
    Input,
    Output,
}

impl std::fmt::Display for PortSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
        })
    }
}

/// Index of the `side` port named `name`, if the node has one.
fn port_index(node: &Node, side: PortSide, name: &str) -> Option<usize> {
    match side {
        PortSide::Input => node.inputs.iter().position(|port| port.name == name),
        PortSide::Output => node.outputs.iter().position(|port| port.name == name),
    }
}

/// Reorder `ports` so that the port at old index `old` lands at `remap[old]`.
/// `remap` must be a permutation of `0..ports.len()`.
fn apply_port_order<T: Clone>(ports: &[T], remap: &HashMap<usize, usize>) -> Vec<T> {
    let mut reordered: Vec<Option<T>> = vec![None; ports.len()];
    for (old, new) in remap {
        reordered[*new] = Some(ports[*old].clone());
    }
    reordered
        .into_iter()
        .map(|port| port.expect("the port order is a permutation"))
        .collect()
}

// ===========================================================================
// Node
// ===========================================================================

/// One control point of a hand-drawn path (pen tool, REQ-UI-011): position
/// plus bezier tangent offsets. Tangents follow the keyframe convention —
/// the segment control points are `p + out_tan` of the outgoing point and
/// `p + in_tan` of the incoming point — so a zero tangent makes the adjacent
/// segment a straight line (a corner point).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathPoint {
    pub p: crate::types::Vec2,
    pub in_tan: crate::types::Vec2,
    pub out_tan: crate::types::Vec2,
}

/// Value of a node parameter.
///
/// Scalar static values are stored directly; animatable values are stored as
/// [`AnimationChannel`]s (per component for vectors/colors) so any parameter
/// can carry keyframes, expressions, node-output bindings, or blends
/// (REQ-LAYER-004). An animated `Int` is an [`IntChannel`](Self::IntChannel) —
/// the same f32 channel, rounded on read — while a plain `Int` is the constant
/// spelling of one, exactly as `Float` is the constant spelling of `Channel`.
/// An animated `String` is a [`StringSteps`](Self::StringSteps), a step curve
/// whose keys are held because a string has no midpoint to interpolate to.
/// `Bool` remains constant-only in v1; `PathPoints`,
/// `Curve` and `Ramp` are constant-only as well (path animation is the future
/// PathChannel design, see the tool-system plan; animating a curve's or a
/// ramp's own shape is out of scope for v1, see the properties
/// parameter-editor plan).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ParameterValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    String(String),
    /// Animatable single-component value.
    Channel(crate::animation::channel::AnimationChannel),
    /// Animatable 2-component value (x, y).
    Channel2([crate::animation::channel::AnimationChannel; 2]),
    /// Animatable 3-component value (e.g. RGB).
    Channel3([crate::animation::channel::AnimationChannel; 3]),
    /// Animatable 4-component value (e.g. RGBA).
    Channel4([crate::animation::channel::AnimationChannel; 4]),
    /// Control points of a hand-drawn path (`shape.custom_path`). Variants
    /// serialise by name, so adding one does not disturb older values.
    PathPoints(Vec<PathPoint>),
    /// A scalar transfer curve (`field.curve_remap`'s control points, and the
    /// value- and raster-domain curves that follow).
    Curve(crate::param_curve::CurveParam),
    /// A colour ramp (`field.ramp`'s stops, and the value-domain ramp that
    /// follows). No stored value carries it yet, so nothing has to be
    /// migrated.
    Ramp(crate::param_ramp::RampParam),
    /// An animatable exact 32-bit integer (`shape.polygon`'s `sides`, a repeat
    /// count, a noise `seed` / `octaves`). Backed by
    /// [`IntChannel`](crate::animation::IntChannel) so constants and keyframes
    /// store exact `i32` values without `f32` precision loss past `2^24`
    /// (`OVERHAUL-1-02` / `SWEEP-3-05`).
    IntChannel(crate::animation::int_channel::IntChannel),
    /// An animatable string (a text layer's content, an enum selection). A
    /// string has no midpoint, so this is a
    /// [`StepCurve`](crate::animation::StepCurve) rather than an
    /// [`AnimationChannel`]: its keys are held, never blended, and
    /// [`channels`](Self::channels) keeps answering `None` so the curve editor
    /// never sees one. A plain `String` is the constant spelling of it, the
    /// same relation `Int` has to `IntChannel`.
    StringSteps(crate::animation::step::StepCurve<String>),
}

/// Why an identifier parameter names no reference: its value does not stand
/// still, so there is no finite set of ids to reserve for it (REQ-LAYER-009).
///
/// Carried rather than collapsed into "not static" because the CLI reports
/// which shape was ignored — a wire and a step curve are found and fixed in
/// different places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicIdentifier {
    /// A connected parameter port drives the parameter. Not produced by
    /// [`ParameterValue::identifier`] — a wire is a property of the graph,
    /// not of the stored value — but reported by
    /// [`Document::dynamic_identifiers`](crate::composition::Document::dynamic_identifiers),
    /// which can see the edges.
    ParameterPort,
    /// A keyframe curve (or a placeholder source that will become one).
    Keyframes,
    /// An expression.
    Expression,
    /// A blend of two channel sources.
    Blend,
    /// Another node's output port, bound as the channel's source.
    NodeOutput,
    /// A step curve whose keys do not all agree with its default value.
    StringSteps,
}

impl DynamicIdentifier {
    /// Stable, untranslated word for the shape — the `{shape}` a CLI warning
    /// names, and the same spelling in every locale.
    pub fn as_str(self) -> &'static str {
        match self {
            DynamicIdentifier::ParameterPort => "parameter port",
            DynamicIdentifier::Keyframes => "keyframes",
            DynamicIdentifier::Expression => "expression",
            DynamicIdentifier::Blend => "blend",
            DynamicIdentifier::NodeOutput => "node output",
            DynamicIdentifier::StringSteps => "string steps",
        }
    }
}

/// What an identifier parameter names, as read by
/// [`ParameterValue::identifier`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identifier {
    /// A static stored id.
    Static(u64),
    /// No id at all: an unset default, a negative int, a name from before
    /// the v9 asset-identity format.
    Unset,
    /// No id, because the value does not stand still.
    Dynamic(DynamicIdentifier),
}

impl Identifier {
    /// The id this names, or `None` for both flavours of naming none.
    pub fn static_raw(self) -> Option<u64> {
        match self {
            Identifier::Static(id) => Some(id),
            Identifier::Unset | Identifier::Dynamic(_) => None,
        }
    }

    /// Why this names no id, or `None` when it names one (or names none for
    /// a reason that is not motion).
    pub fn dynamic(self) -> Option<DynamicIdentifier> {
        match self {
            Identifier::Dynamic(reason) => Some(reason),
            Identifier::Static(_) | Identifier::Unset => None,
        }
    }
}

impl ParameterValue {
    /// The float channel of component `component` of an animatable float/vector
    /// value, `None` for any other variant (including `IntChannel` — use
    /// [`int_channel_mut`](Self::int_channel_mut) for exact integer editing) or
    /// an index past the arity.
    pub fn channel_mut(&mut self, component: usize) -> Option<&mut AnimationChannel> {
        match self {
            ParameterValue::Channel(ch) if component == 0 => Some(ch),
            ParameterValue::Channel2(chs) => chs.get_mut(component),
            ParameterValue::Channel3(chs) => chs.get_mut(component),
            ParameterValue::Channel4(chs) => chs.get_mut(component),
            _ => None,
        }
    }

    /// Borrow the exact integer channel if this is [`ParameterValue::IntChannel`].
    pub fn int_channel(&self) -> Option<&crate::animation::int_channel::IntChannel> {
        match self {
            ParameterValue::IntChannel(ch) => Some(ch),
            _ => None,
        }
    }

    /// Mutably borrow the exact integer channel if this is [`ParameterValue::IntChannel`].
    pub fn int_channel_mut(&mut self) -> Option<&mut crate::animation::int_channel::IntChannel> {
        match self {
            ParameterValue::IntChannel(ch) => Some(ch),
            _ => None,
        }
    }

    /// Whether this parameter belongs to the scalar-float family (`Float` or `Channel`).
    pub fn is_float_family(&self) -> bool {
        matches!(self, ParameterValue::Float(_) | ParameterValue::Channel(_))
    }

    /// Whether this parameter belongs to the integer family (`Int` or `IntChannel`).
    pub fn is_int_family(&self) -> bool {
        matches!(self, ParameterValue::Int(_) | ParameterValue::IntChannel(_))
    }

    /// Whether this parameter belongs to the string family (`String` or `StringSteps`).
    pub fn is_string_family(&self) -> bool {
        matches!(
            self,
            ParameterValue::String(_) | ParameterValue::StringSteps(_)
        )
    }

    /// Whether any component holds keyframes (or step keys).
    pub fn is_keyframed(&self) -> bool {
        use crate::animation::channel::ChannelSource;
        use crate::animation::int_channel::IntChannelSource;
        let float_keyed = |c: &AnimationChannel| matches!(c.source, ChannelSource::Keyframes(_));
        match self {
            ParameterValue::Channel(c) => float_keyed(c),
            ParameterValue::IntChannel(c) => matches!(c.source, IntChannelSource::Keyframes(_)),
            ParameterValue::Channel2(cs) => cs.iter().any(float_keyed),
            ParameterValue::Channel3(cs) => cs.iter().any(float_keyed),
            ParameterValue::Channel4(cs) => cs.iter().any(float_keyed),
            ParameterValue::StringSteps(steps) => !steps.is_empty(),
            _ => false,
        }
    }

    /// Whether any component is driven by an expression, node output, audio
    /// analysis, or blend (i.e. neither a constant nor editable keyframes).
    pub fn is_driven(&self) -> bool {
        use crate::animation::channel::ChannelSource;
        use crate::animation::int_channel::IntChannelSource;
        let float_driven = |c: &AnimationChannel| {
            !matches!(
                c.source,
                ChannelSource::Constant(_) | ChannelSource::Keyframes(_)
            )
        };
        match self {
            ParameterValue::Channel(c) => float_driven(c),
            ParameterValue::IntChannel(c) => !matches!(
                c.source,
                IntChannelSource::Constant(_) | IntChannelSource::Keyframes(_)
            ),
            ParameterValue::Channel2(cs) => cs.iter().any(float_driven),
            ParameterValue::Channel3(cs) => cs.iter().any(float_driven),
            ParameterValue::Channel4(cs) => cs.iter().any(float_driven),
            _ => false,
        }
    }

    /// A constant 2-component vector value. Geometric vector parameters are
    /// `Channel2` / `Channel3` rather than a `_x` / `_y` pair of Floats, so
    /// every producer of one goes through these constructors.
    pub fn vec2(x: f32, y: f32) -> Self {
        ParameterValue::Channel2([AnimationChannel::constant(x), AnimationChannel::constant(y)])
    }

    /// A constant 3-component vector value.
    pub fn vec3(x: f32, y: f32, z: f32) -> Self {
        ParameterValue::Channel3([
            AnimationChannel::constant(x),
            AnimationChannel::constant(y),
            AnimationChannel::constant(z),
        ])
    }

    /// The animation channels this value is made of, one per component.
    ///
    /// `Float` and `Channel` are 1-component values, so a plain float reads
    /// as a constant channel. `IntChannel` yields the channel underneath it —
    /// the curve editor and the keyframe model see the f32 curve, and the
    /// rounding happens where the value is read. `None` for the kinds that
    /// carry no float components (`Int`, `Bool`, `String`, `PathPoints`,
    /// `Curve`, `Ramp`). A constant `Int` stays `None`: an int becomes
    /// channel-backed only when it is re-typed to `IntChannel`, so nothing
    /// that walks channels mistakes a constant count for an animatable float.
    /// `StringSteps` stays `None` too, animated or not — a step curve is not
    /// made of float components, so the curve editor and everything else that
    /// walks channels must not see it.
    pub fn channels(&self) -> Option<Vec<AnimationChannel>> {
        match self {
            ParameterValue::Float(v) => Some(vec![AnimationChannel::constant(*v)]),
            ParameterValue::Channel(ch) => Some(vec![ch.clone()]),
            ParameterValue::IntChannel(ch) => Some(vec![ch.to_float_channel()]),
            ParameterValue::Channel2(chs) => Some(chs.to_vec()),
            ParameterValue::Channel3(chs) => Some(chs.to_vec()),
            ParameterValue::Channel4(chs) => Some(chs.to_vec()),
            _ => None,
        }
    }

    /// Rebuild a channel-backed value from 1–4 components, re-typed after
    /// `previous` — the value being replaced, or `None` when the components do
    /// not come from one.
    ///
    /// The component count picks the variant (`Channel` … `Channel4`), with
    /// one exception: a single channel replacing an `Int` or an `IntChannel`
    /// stays an integer parameter. That is the whole promotion path for
    /// discrete keyframes — reading `channels()`, editing them, and writing
    /// them back must not silently turn a repeat count into a float. Every
    /// other kind keeps the old behaviour, including `Float`, which becomes a
    /// `Channel` (`Float` and `Channel` are two spellings of the same value,
    /// and the channel spelling is the one the keyframe model edits).
    ///
    /// `None` for any other length: `ParameterValue` has no variant for it.
    pub fn from_channels(
        previous: Option<&ParameterValue>,
        channels: Vec<AnimationChannel>,
    ) -> Option<Self> {
        let arity = channels.len();
        let mut it = channels.into_iter();
        let mut next = || it.next().expect("length checked");
        let is_int = matches!(
            previous,
            Some(ParameterValue::Int(_) | ParameterValue::IntChannel(_))
        );
        match arity {
            1 if is_int => Some(ParameterValue::IntChannel(
                crate::animation::int_channel::IntChannel::from_float_channel(&next()),
            )),
            1 => Some(ParameterValue::Channel(next())),
            2 => Some(ParameterValue::Channel2([next(), next()])),
            3 => Some(ParameterValue::Channel3([next(), next(), next()])),
            4 => Some(ParameterValue::Channel4([next(), next(), next(), next()])),
            _ => None,
        }
    }

    /// What this parameter names when it is read as an **identifier** — a
    /// `layer.ref` target, a `precomp` composition, a `media` asset.
    ///
    /// **This is the one mouth every identifier is read through.** Which
    /// parameters are identifiers is
    /// [`is_identifier_parameter`](crate::composition::validate::is_identifier_parameter)'s
    /// question; what one of them names is this one, and the rule it states
    /// is that *only a static stored value names anything*. An identifier
    /// that changed over time would have to reserve every id it could ever
    /// take ([`Document::id_watermarks`](crate::composition::Document::id_watermarks),
    /// REQ-LAYER-009) and invalidate the scope of every layer it could ever
    /// point at, and a curve gives no finite answer to either — the values
    /// between two keys are as real as the keys. So a value that is not
    /// static names **nothing**, and says which shape made it so, which is
    /// what lets `ravel-cli render` report it instead of rendering a
    /// silently different picture ([`Document::dynamic_identifiers`](crate::composition::Document::dynamic_identifiers)).
    ///
    /// Both spellings of an identifier land here: the `Int` family holds a
    /// raw [`CompId`](crate::id::CompId), and the `String` family holds the
    /// decimal form of an [`AssetId`](crate::id::AssetId)
    /// ([`AssetId::to_param_value`](crate::id::AssetId::to_param_value)) or of
    /// a [`LayerId`](crate::id::LayerId) (`.ravprj` v13 — a `layer.ref`
    /// target is text so the picker can label its candidates). Reading them in
    /// one place is what keeps the watermark scan and evaluation from
    /// disagreeing about which ids exist.
    pub fn identifier(&self) -> Identifier {
        use crate::animation::int_channel::IntChannelSource;
        let from_int = |raw: i32| match u64::try_from(raw) {
            Ok(id) => Identifier::Static(id),
            Err(_) => Identifier::Unset,
        };
        match self {
            ParameterValue::Int(v) => from_int(*v),
            ParameterValue::IntChannel(channel) => match &channel.source {
                IntChannelSource::Constant(v) => from_int(*v),
                IntChannelSource::Expression(_) => {
                    Identifier::Dynamic(DynamicIdentifier::Expression)
                }
                IntChannelSource::Blend(..) => Identifier::Dynamic(DynamicIdentifier::Blend),
                IntChannelSource::NodeOutput(..) => {
                    Identifier::Dynamic(DynamicIdentifier::NodeOutput)
                }
                // Keyframes, and the audio-reactive placeholder that is a
                // curve in waiting: neither has one value.
                _ => Identifier::Dynamic(DynamicIdentifier::Keyframes),
            },
            ParameterValue::String(text) => match text.parse::<u64>() {
                Ok(id) => Identifier::Static(id),
                // The template default `""`, or a pre-v9 name the v8 → v9
                // upgrade has not run over yet: it names no id, and that is
                // not the same as naming a moving one.
                Err(_) => Identifier::Unset,
            },
            // A step curve is static exactly when no key can change what it
            // samples to — which is the shape the keyframe toggle produces
            // (`StepCurve::keyed` keeps the old constant as the default), so
            // a curve that was toggled on and never edited still names its
            // id.
            ParameterValue::StringSteps(steps) => {
                if steps
                    .keys()
                    .iter()
                    .all(|key| key.value == *steps.default_value())
                {
                    match steps.default_value().parse::<u64>() {
                        Ok(id) => Identifier::Static(id),
                        Err(_) => Identifier::Unset,
                    }
                } else {
                    Identifier::Dynamic(DynamicIdentifier::StringSteps)
                }
            }
            _ => Identifier::Unset,
        }
    }

    /// The non-negative integer this parameter names as an identifier **in the
    /// numeric spelling**, or `None` if it names none —
    /// [`identifier`](Self::identifier) with the reason dropped, restricted to
    /// the two shapes an `Int`-flavoured identifier is stored in.
    ///
    /// # Why the spelling matters
    ///
    /// The two identifier flavours are not interchangeable. `precomp`'s
    /// `comp_id` is read back with `i32_or`, while `media`'s `asset_id` and
    /// `layer.ref`'s `layer` are read with `str_or`, so an `Int(5)` on
    /// `layer.ref` reaches the processor as a number it does not read: the
    /// reference does **not** resolve. Reserving id 5 for it anyway would make
    /// the watermark scan claim an id nothing points at, which is the
    /// disagreement between reservation and evaluation this whole path exists
    /// to remove. A caller that resolves a text-spelled identifier uses
    /// [`static_text_identifier`](Self::static_text_identifier).
    pub fn static_identifier(&self) -> Option<u64> {
        match self {
            ParameterValue::Int(_) | ParameterValue::IntChannel(_) => {
                self.identifier().static_raw()
            }
            _ => None,
        }
    }

    /// The non-negative integer this parameter names as an identifier **in the
    /// text spelling** — `media`'s `asset_id`, which holds an [`AssetId`] as
    /// decimal digits, and `layer.ref`'s `layer`, which holds a
    /// [`LayerId`](crate::id::LayerId) the same way — or `None` if it names
    /// none.
    ///
    /// The mirror of [`static_identifier`](Self::static_identifier); see there
    /// for why the two spellings do not stand in for each other.
    ///
    /// [`AssetId`]: crate::id::AssetId
    pub fn static_text_identifier(&self) -> Option<u64> {
        match self {
            ParameterValue::String(_) | ParameterValue::StringSteps(_) => {
                self.identifier().static_raw()
            }
            _ => None,
        }
    }

    /// Static float value, if this is a `Float`.
    pub fn as_float(&self) -> Option<f32> {
        match self {
            ParameterValue::Float(v) => Some(*v),
            _ => None,
        }
    }

    /// Static int value, if this is an `Int`.
    pub fn as_int(&self) -> Option<i32> {
        match self {
            ParameterValue::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// Static bool value, if this is a `Bool`.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            ParameterValue::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// Static string value, if this is a `String`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            ParameterValue::String(v) => Some(v),
            _ => None,
        }
    }

    /// Transfer curve, if this is a `Curve`.
    pub fn as_curve(&self) -> Option<&crate::param_curve::CurveParam> {
        match self {
            ParameterValue::Curve(curve) => Some(curve),
            _ => None,
        }
    }

    /// Colour ramp, if this is a `Ramp`.
    pub fn as_ramp(&self) -> Option<&crate::param_ramp::RampParam> {
        match self {
            ParameterValue::Ramp(ramp) => Some(ramp),
            _ => None,
        }
    }

    /// The *principal* wire type of this value — what the parameter reads as
    /// when one type has to stand for it (port colour, a nominal type in a
    /// message). `None` for the kinds that cannot be exposed as a port in v1
    /// (`String` has no driving node; `PathPoints` has no path wire type, and
    /// neither `Curve` nor `Ramp` has one either).
    ///
    /// This is **not** the acceptance rule: a port may take more than its
    /// principal type. Use [`port_accepted_types`](Self::port_accepted_types)
    /// to decide whether a connection is legal, and compare *those* sets when
    /// asking whether a value change invalidates a port.
    pub fn port_data_type(&self) -> Option<DataTypeId> {
        match self {
            ParameterValue::Float(_)
            | ParameterValue::Int(_)
            | ParameterValue::Bool(_)
            | ParameterValue::Channel(_)
            | ParameterValue::IntChannel(_) => Some(DataTypeId::SCALAR),
            ParameterValue::Channel2(_) => Some(DataTypeId::VEC2),
            ParameterValue::Channel3(_) => Some(DataTypeId::VEC3),
            ParameterValue::Channel4(_) => Some(DataTypeId::COLOR),
            ParameterValue::String(_)
            | ParameterValue::StringSteps(_)
            | ParameterValue::PathPoints(_)
            | ParameterValue::Curve(_)
            | ParameterValue::Ramp(_) => None,
        }
    }

    /// Every wire type a parameter port for this value accepts, principal type
    /// first. Empty for the kinds that cannot be exposed at all.
    ///
    /// A 4-component value takes both `COLOR` and `VEC4`: the two carry the
    /// same four floats, and the parameter itself does not know which reading
    /// the node wants (`attribute.set` writes a colour for `type = "color"`
    /// and a plain vector for `type = "vec4"`, from the same `Channel4`).
    /// Accepting only one of them would leave four-component parameters
    /// undrivable by `vector.construct.vec4`, which is a regression against
    /// the four separate scalar ports they used to expose.
    pub fn port_accepted_types(&self) -> Vec<DataTypeId> {
        match self {
            ParameterValue::Channel4(_) => vec![DataTypeId::COLOR, DataTypeId::VEC4],
            other => other.port_data_type().into_iter().collect(),
        }
    }
}

/// A user-facing parameter on a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    pub key: String,
    pub value: ParameterValue,
}

/// An output port that must change its declared wire type, because a
/// parameter of the same node decided it.
///
/// `layer.ref` is the one node like this: its output carries whatever the
/// port it references carries, so `port` (and the `layer` the port belongs
/// to) decides the type
/// (`registry::builtin::dependent_port_updates`). Applied by
/// [`Graph::set_params_and_output_types`] in the same call as the values, so
/// the value and the type it implies are never committed apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortRetype {
    /// The output port's name.
    pub port: String,
    /// The wire type it must declare.
    pub data_type: DataTypeId,
}

/// Metadata attached to a node for the graph editor UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeMetadata {
    pub label: Option<String>,
    pub color: Option<[f32; 4]>,
    pub position: (f32, f32),
    pub collapsed: bool,
    /// Nodes generated by the Composition compiler are marked synthetic.
    /// Excluded from persistence (.ravprj) and hidden in the node editor UI.
    #[serde(default)]
    pub synthetic: bool,
    /// Bypassed nodes pass their first type-matching input value through to
    /// each output port unchanged (no `process` call); see the bypass notes
    /// in `eval.rs`. Additive field — `default` so older files
    /// load without it.
    #[serde(default)]
    pub bypassed: bool,
    /// Editor stacking order: nodes with a higher `z` paint (and hit-test)
    /// in front of lower ones. Values are assigned monotonically by the
    /// editor when a node is created or raised (grabbed for a drag); ties
    /// fall back to graph iteration order. Additive field — `default` so older
    /// project files load it as 0.
    #[serde(default)]
    pub z: u64,
}

impl Default for NodeMetadata {
    fn default() -> Self {
        Self {
            label: None,
            color: None,
            position: (0.0, 0.0),
            collapsed: false,
            synthetic: false,
            bypassed: false,
            z: 0,
        }
    }
}

/// A node in the DAG.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    /// Registered node type key, e.g. `"blur"`, `"color_correct"`.
    pub type_key: String,
    pub inputs: Vec<InputPort>,
    pub outputs: Vec<OutputPort>,
    pub parameters: Vec<Parameter>,
    pub metadata: NodeMetadata,
    /// The inner graph of a subnet node (REQ-LAYER-003): the node owns its
    /// nested network, mirroring `Layer::network` ownership (REQ-LAYER-009).
    /// `Arc`-shared so cloning the node (immutable graph edits) stays cheap;
    /// editing the inner graph replaces the whole node via
    /// [`Graph::replace_node`]. `None` for every non-subnet node.
    // The `None` is always written, so the field is present in every node.
    #[serde(default, with = "subnet_serde")]
    pub subnet: Option<Arc<Graph>>,
    /// Display group of each parameter, for the parameters whose grouping
    /// cannot come from a node **type**: a network-interface In node's custom
    /// parameters, which the user adds at run time (`NETIF-2`). Empty on every
    /// other node, where the grouping is the registry template's
    /// `NodeTemplate::param_groups` and nothing writes here.
    ///
    /// Parameter key → group name. A per-parameter map rather than the
    /// template's ordered "group → keys" list because the instance has a
    /// second source of order the template does not: the port list the user
    /// reorders in the Properties Ports section. Sections therefore appear in
    /// the order their first member does, and a rename or a removal is one
    /// map entry to move rather than a list to keep in step.
    ///
    /// An empty group name (or a missing entry) means "no group" — the
    /// parameter shows up in the leading ungrouped section. Additive field —
    /// `default` only, never `skip_serializing_if` (see
    /// [`NodeMetadata::bypassed`]); covered by the `.ravprj` bump to v12.
    #[serde(default)]
    pub param_groups: BTreeMap<String, String>,
}

/// Serde adapter for `Option<Arc<Graph>>` (serde's `Arc` support needs the
/// `rc` feature; the graph is never shared across nodes on disk anyway).
mod subnet_serde {
    use super::Graph;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(
        value: &Option<Arc<Graph>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_deref().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Arc<Graph>>, D::Error> {
        Ok(Option::<Graph>::deserialize(deserializer)?.map(Arc::new))
    }
}

impl Node {
    pub fn new(id: NodeId, type_key: impl Into<String>) -> Self {
        Self {
            id,
            type_key: type_key.into(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            parameters: Vec::new(),
            metadata: NodeMetadata::default(),
            subnet: None,
            param_groups: BTreeMap::new(),
        }
    }

    /// Builder: add an input port.
    pub fn with_input(mut self, name: impl Into<String>, accepted: &[DataTypeId]) -> Self {
        self.inputs.push(InputPort {
            name: name.into(),
            accepted_types: accepted.to_vec(),
            is_param: false,
            is_variadic: false,
        });
        self
    }

    /// Builder: add an output port.
    pub fn with_output(mut self, name: impl Into<String>, data_type: DataTypeId) -> Self {
        self.outputs.push(OutputPort {
            name: name.into(),
            data_type,
        });
        self
    }

    /// Builder: set label.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.metadata.label = Some(label.into());
        self
    }

    /// Builder: add a parameter.
    pub fn with_param(mut self, key: impl Into<String>, value: ParameterValue) -> Self {
        self.parameters.push(Parameter {
            key: key.into(),
            value,
        });
        self
    }

    /// Builder: set editor position.
    pub fn with_position(mut self, x: f32, y: f32) -> Self {
        self.metadata.position = (x, y);
        self
    }

    /// Builder: attach an inner graph, making this a subnet node
    /// (REQ-LAYER-003).
    pub fn with_subnet(mut self, graph: Graph) -> Self {
        self.subnet = Some(Arc::new(graph));
        self
    }

    /// Index of the exposed parameter port named `key`, if any.
    pub fn param_port_index(&self, key: &str) -> Option<InputPortIndex> {
        self.inputs
            .iter()
            .position(|p| p.is_param && p.name == key)
            .map(|i| InputPortIndex(i as u32))
    }

    /// Whether this node can expose parameters as input ports. Synthetic
    /// (Composition-compiler) nodes are regenerated on every compile,
    /// network-interface nodes (`net.in` / `net.out`) already have dynamic
    /// port semantics, and subnet promotion is the inverse mechanism —
    /// all are excluded in v1.
    pub fn supports_param_ports(&self) -> bool {
        !self.metadata.synthetic
            && self.subnet.is_none()
            && self.type_key != crate::network::NET_IN_TYPE_KEY
            && self.type_key != crate::network::NET_OUT_TYPE_KEY
            && self.type_key != crate::network::SUBNET_TYPE_KEY
    }

    /// Whether this node can be bypassed: every output port has at least
    /// one non-parameter input port that accepts its data type, so the
    /// evaluator can pass a connected input value through to each output
    /// unchanged (see the bypass notes in `eval.rs`). Pure generators — no
    /// input matching any output type — and multi-output nodes where only
    /// some outputs match cannot be bypassed: the evaluator would fall
    /// back to normal processing for them anyway.
    pub fn is_bypassable(&self) -> bool {
        !self.outputs.is_empty()
            && self.outputs.iter().all(|output| {
                self.inputs.iter().any(|input| {
                    !input.is_param
                        && (input.accepted_types.is_empty()
                            || input.accepted_types.contains(&output.data_type))
                })
            })
    }

    /// Output ports this node's parameters pull from
    /// ([`ChannelSource::NodeOutput`](crate::animation::ChannelSource::NodeOutput), REQ-LAYER-004).
    ///
    /// These are real evaluation dependencies that the edge list does not
    /// carry, so anything walking the graph to answer "what does a change
    /// here reach" has to include them.
    pub fn parameter_sources(&self) -> Vec<(NodeId, OutputPortIndex)> {
        let mut sources = Vec::new();
        for parameter in &self.parameters {
            collect_parameter_sources(&parameter.value, &mut sources);
        }
        sources
    }
}

fn collect_parameter_sources(value: &ParameterValue, out: &mut Vec<(NodeId, OutputPortIndex)>) {
    match value {
        ParameterValue::Channel(channel) => collect_channel_sources(&channel.source, out),
        ParameterValue::IntChannel(channel) => collect_int_channel_sources(&channel.source, out),
        ParameterValue::Channel2(channels) => {
            for channel in channels {
                collect_channel_sources(&channel.source, out);
            }
        }
        ParameterValue::Channel3(channels) => {
            for channel in channels {
                collect_channel_sources(&channel.source, out);
            }
        }
        ParameterValue::Channel4(channels) => {
            for channel in channels {
                collect_channel_sources(&channel.source, out);
            }
        }
        ParameterValue::Float(_)
        | ParameterValue::Int(_)
        | ParameterValue::Bool(_)
        | ParameterValue::String(_)
        | ParameterValue::PathPoints(_)
        | ParameterValue::Curve(_)
        | ParameterValue::Ramp(_)
        | ParameterValue::StringSteps(_) => {}
    }
}

pub(crate) fn collect_channel_sources(
    source: &crate::animation::channel::ChannelSource,
    out: &mut Vec<(NodeId, OutputPortIndex)>,
) {
    use crate::animation::channel::ChannelSource;
    match source {
        ChannelSource::NodeOutput(node, port) => out.push((*node, *port)),
        ChannelSource::Blend(a, b, _, _) => {
            collect_channel_sources(a, out);
            collect_channel_sources(b, out);
        }
        ChannelSource::Constant(_)
        | ChannelSource::Keyframes(_)
        | ChannelSource::Expression(_)
        | ChannelSource::AudioReactive(_) => {}
    }
}

fn collect_int_channel_sources(
    source: &crate::animation::int_channel::IntChannelSource,
    out: &mut Vec<(NodeId, OutputPortIndex)>,
) {
    use crate::animation::int_channel::IntChannelSource;
    match source {
        IntChannelSource::NodeOutput(node, port) => out.push((*node, *port)),
        IntChannelSource::Blend(a, b, _, _) => {
            collect_int_channel_sources(a, out);
            collect_int_channel_sources(b, out);
        }
        IntChannelSource::Constant(_)
        | IntChannelSource::Keyframes(_)
        | IntChannelSource::Expression(_)
        | IntChannelSource::AudioReactive(_) => {}
    }
}

// ===========================================================================
// Edge
// ===========================================================================

/// A directed edge connecting one output port to one input port.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub id: EdgeId,
    pub source: NodeId,
    pub source_port: OutputPortIndex,
    pub target: NodeId,
    pub target_port: InputPortIndex,
}

// ===========================================================================
// Graph
// ===========================================================================

/// An immutable directed acyclic graph of nodes and edges.
///
/// All mutating methods consume `self` and return a new `Graph`, enabling
/// structural sharing via the `imbl` crate for zero-cost undo.
#[derive(Clone, Debug)]
pub struct Graph {
    nodes: imbl::HashMap<NodeId, Arc<Node>>,
    edges: imbl::HashMap<EdgeId, Edge>,
    /// Persistent outgoing adjacency index: `source -> [edge_id]`.
    outgoing: imbl::HashMap<NodeId, imbl::Vector<EdgeId>>,
    /// Persistent incoming adjacency index: `target -> [edge_id]`.
    incoming: imbl::HashMap<NodeId, imbl::Vector<EdgeId>>,
}

impl Graph {
    /// Create an empty graph.
    pub fn new() -> Self {
        Self {
            nodes: imbl::HashMap::new(),
            edges: imbl::HashMap::new(),
            outgoing: imbl::HashMap::new(),
            incoming: imbl::HashMap::new(),
        }
    }

    fn insert_edge_indexed(&mut self, edge: Edge) {
        if let Some(old) = self.edges.insert(edge.id, edge.clone()) {
            Self::remove_from_adj(&mut self.outgoing, old.source, old.id);
            Self::remove_from_adj(&mut self.incoming, old.target, old.id);
        }
        self.outgoing
            .entry(edge.source)
            .or_default()
            .push_back(edge.id);
        self.incoming
            .entry(edge.target)
            .or_default()
            .push_back(edge.id);
    }

    fn remove_edge_indexed(&mut self, id: EdgeId) -> Option<Edge> {
        let edge = self.edges.remove(&id)?;
        Self::remove_from_adj(&mut self.outgoing, edge.source, id);
        Self::remove_from_adj(&mut self.incoming, edge.target, id);
        Some(edge)
    }

    fn remove_from_adj(
        map: &mut imbl::HashMap<NodeId, imbl::Vector<EdgeId>>,
        node: NodeId,
        edge_id: EdgeId,
    ) {
        let remove_entry = if let Some(list) = map.get_mut(&node) {
            list.retain(|&id| id != edge_id);
            list.is_empty()
        } else {
            false
        };
        if remove_entry {
            map.remove(&node);
        }
    }

    /// Deep-copy this graph hierarchy with globally fresh node and edge ids.
    ///
    /// The returned map contains every node in this graph and its nested
    /// subnet graphs. Edge endpoints and node-output parameter bindings are
    /// rewritten to the corresponding fresh node ids; references to nodes
    /// outside the copied hierarchy are left unchanged.
    pub fn duplicate_with_fresh_ids(&self) -> (Graph, HashMap<NodeId, NodeId>) {
        let mut id_map = HashMap::new();
        self.allocate_duplicate_node_ids(&mut id_map);
        (self.duplicate_with_id_map(&id_map), id_map)
    }

    /// Deep-copy a loose set of nodes — each with its whole subnet hierarchy —
    /// under globally fresh node ids, in the order they were given.
    ///
    /// The clipboard holds nodes rather than a graph, so this is
    /// [`Graph::duplicate_with_fresh_ids`] reached without one: the same
    /// recursion allocates the ids and the same rewrite applies them, which is
    /// what keeps a pasted subnet's inner nodes from sharing identity (and
    /// therefore an [`crate::eval::Evaluator`] processor entry) with the nodes
    /// they were copied from. Edges are the caller's to re-point through the
    /// returned map.
    pub fn duplicate_nodes_with_fresh_ids<'a>(
        nodes: impl IntoIterator<Item = &'a Node>,
    ) -> (Vec<Node>, HashMap<NodeId, NodeId>) {
        // The edgeless scratch graph is only a carrier for the recursion:
        // duplicating a loose set of nodes walks the same hierarchy as
        // duplicating a graph, so it runs through the same two passes rather
        // than growing a second numbering rule beside them.
        let originals: Vec<&Node> = nodes.into_iter().collect();
        let scratch = Graph {
            nodes: originals
                .iter()
                .map(|node| (node.id, Arc::new((*node).clone())))
                .collect(),
            edges: imbl::HashMap::new(),
            outgoing: imbl::HashMap::new(),
            incoming: imbl::HashMap::new(),
        };
        let (copies, id_map) = scratch.duplicate_with_fresh_ids();
        let ordered = originals
            .iter()
            .map(|node| {
                (**copies
                    .node(id_map[&node.id])
                    .expect("every scratch node was duplicated under its mapped id"))
                .clone()
            })
            .collect();
        (ordered, id_map)
    }

    fn allocate_duplicate_node_ids(&self, id_map: &mut HashMap<NodeId, NodeId>) {
        for node in self.nodes.values() {
            id_map.insert(node.id, NodeId::next());
            if let Some(subnet) = &node.subnet {
                subnet.allocate_duplicate_node_ids(id_map);
            }
        }
    }

    fn duplicate_with_id_map(&self, id_map: &HashMap<NodeId, NodeId>) -> Graph {
        let nodes = self
            .nodes
            .values()
            .map(|node| {
                let mut duplicate = (**node).clone();
                duplicate.id = id_map[&node.id];
                for parameter in &mut duplicate.parameters {
                    remap_parameter_node_outputs(&mut parameter.value, id_map);
                }
                duplicate.subnet = node
                    .subnet
                    .as_ref()
                    .map(|subnet| Arc::new(subnet.duplicate_with_id_map(id_map)));
                (duplicate.id, Arc::new(duplicate))
            })
            .collect();
        let mut graph = Graph {
            nodes,
            edges: imbl::HashMap::new(),
            outgoing: imbl::HashMap::new(),
            incoming: imbl::HashMap::new(),
        };
        for edge in self.edges.values() {
            let duplicate = Edge {
                id: EdgeId::next(),
                source: id_map[&edge.source],
                source_port: edge.source_port,
                target: id_map[&edge.target],
                target_port: edge.target_port,
            };
            graph.insert_edge_indexed(duplicate);
        }
        graph
    }

    // ----- queries ---------------------------------------------------------

    /// Number of nodes in the graph.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Number of edges in the graph.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Look up a node by id.
    pub fn node(&self, id: NodeId) -> Option<&Arc<Node>> {
        self.nodes.get(&id)
    }

    /// Look up a node by id in this graph **or in any subnet nested inside
    /// it**, at any depth.
    ///
    /// A [`NodeId`] comes from one global counter (REQ-LAYER-009), so it is
    /// unique across the whole hierarchy and the first hit is the only one.
    /// The walk terminates because the hierarchy is a tree of owned graphs: a
    /// node either carries a `subnet` — a graph it alone owns, which cannot be
    /// an ancestor of itself — or is a leaf.
    pub fn find_nested_node(&self, id: NodeId) -> Option<&Arc<Node>> {
        if let Some(node) = self.nodes.get(&id) {
            return Some(node);
        }
        self.nodes
            .values()
            .filter_map(|node| node.subnet.as_deref())
            .find_map(|inner| inner.find_nested_node(id))
    }

    /// [`Graph::replace_node`] for a node that may live in a nested subnet,
    /// re-wrapping the owning chain on the way back up. `None` when no graph in
    /// the hierarchy holds the id.
    ///
    /// Only the ancestors of the replaced node are rebuilt; every other branch
    /// stays structurally shared. This does **not** re-derive the pins of the
    /// subnets it re-wraps ([`crate::network::sync_subnet_pins`]) because it
    /// cannot change them: `replace_node` keeps the node's own port lists as
    /// given, and a caller that edits an inner In or Out **port** must go
    /// through the network-interface operations instead. Editing a parameter
    /// value — what this exists for — moves no pin.
    pub fn replace_nested_node(&self, node: Arc<Node>) -> Option<Graph> {
        if self.nodes.contains_key(&node.id) {
            return Some(self.clone().replace_node(node));
        }
        self.nodes.values().find_map(|owner| {
            let rebuilt = owner
                .subnet
                .as_deref()?
                .replace_nested_node(Arc::clone(&node))?;
            let mut updated = (**owner).clone();
            updated.subnet = Some(Arc::new(rebuilt));
            Some(self.clone().replace_node(Arc::new(updated)))
        })
    }

    /// Look up an edge by id.
    pub fn edge(&self, id: EdgeId) -> Option<&Edge> {
        self.edges.get(&id)
    }

    /// Iterate over all node ids.
    pub fn node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    /// Iterate over all nodes (shared references).
    pub fn nodes(&self) -> impl Iterator<Item = &Arc<Node>> + '_ {
        self.nodes.values()
    }

    /// Iterate over all edges.
    pub fn edges(&self) -> impl Iterator<Item = &Edge> + '_ {
        self.edges.values()
    }

    /// Return the ids of nodes that feed **into** `node_id` (upstream
    /// neighbours). O(in-degree).
    pub fn inputs_of(&self, node_id: NodeId) -> Vec<NodeId> {
        let Some(edge_ids) = self.incoming.get(&node_id) else {
            return Vec::new();
        };
        edge_ids
            .iter()
            .filter_map(|id| self.edges.get(id).map(|e| e.source))
            .collect()
    }

    /// Return the ids of nodes that `node_id` feeds **into** (downstream
    /// neighbours). O(out-degree).
    pub fn outputs_of(&self, node_id: NodeId) -> Vec<NodeId> {
        let Some(edge_ids) = self.outgoing.get(&node_id) else {
            return Vec::new();
        };
        edge_ids
            .iter()
            .filter_map(|id| self.edges.get(id).map(|e| e.target))
            .collect()
    }

    /// Whether `other` shares this graph's node and edge storage.
    ///
    /// `true` proves the two graphs have identical content (the persistent
    /// maps are the same structurally shared root), so an index derived from
    /// one is valid for the other. `false` is inconclusive — two equal
    /// graphs built separately compare unequal — and only costs a recompute.
    /// O(1); the point is to let callers cache derived indices across frames
    /// without hashing the graph.
    pub fn ptr_eq(&self, other: &Graph) -> bool {
        self.nodes.ptr_eq(&other.nodes) && self.edges.ptr_eq(&other.edges)
    }

    /// Whole-graph downstream adjacency: node → the nodes its value feeds.
    ///
    /// Spans wire edges *and* the hidden `NodeOutput` parameter bindings
    /// ([`Node::parameter_sources`]), because a value change propagates
    /// through either. Built in one pass so a caller flooding from several
    /// seed nodes pays for the graph only once.
    pub fn downstream_adjacency(&self) -> HashMap<NodeId, Vec<NodeId>> {
        let mut adjacency: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for edge in self.edges.values() {
            adjacency.entry(edge.source).or_default().push(edge.target);
        }
        for node in self.nodes.values() {
            for (source, _port) in node.parameter_sources() {
                adjacency.entry(source).or_default().push(node.id);
            }
        }
        adjacency
    }

    // ----- construction from parts -----------------------------------------

    /// Rebuild a graph from a flat list of nodes and edges.
    ///
    /// Intended for deserialization: nodes are inserted first, then every edge
    /// is validated through [`Graph::add_edge`], so a malformed (cyclic or
    /// dangling) edge set is rejected with a [`GraphError`] instead of producing
    /// an invalid graph. Insertion order does not affect the result.
    pub fn from_parts(
        nodes: impl IntoIterator<Item = Node>,
        edges: impl IntoIterator<Item = Edge>,
    ) -> Result<Self, GraphError> {
        let mut graph = Graph::new();
        for node in nodes {
            graph = graph.add_node(node)?;
        }
        for edge in edges {
            graph = graph.add_edge(
                edge.id,
                edge.source,
                edge.source_port,
                edge.target,
                edge.target_port,
            )?;
        }
        Ok(graph)
    }

    // ----- mutations (return new Graph) ------------------------------------

    /// Insert a node. Returns an error if a node with the same id already exists.
    pub fn add_node(mut self, node: Node) -> Result<Self, GraphError> {
        if self.nodes.contains_key(&node.id) {
            return Err(GraphError::DuplicateNode(node.id));
        }
        self.nodes.insert(node.id, Arc::new(node));
        Ok(self)
    }

    /// Replace a node in-place (same id, new data). Structural sharing means
    /// only the single entry is updated; all other nodes keep their `Arc`.
    ///
    /// Parameter ports whose backing parameter is gone from the replacement
    /// are pruned (with their edges, later ports re-indexed) so the
    /// document-level invariant "every `is_param` port has a same-named
    /// parameter" survives arbitrary replacements.
    pub fn replace_node(mut self, node: Arc<Node>) -> Self {
        let orphaned: Vec<String> = node
            .inputs
            .iter()
            .filter(|port| port.is_param && !node.parameters.iter().any(|p| p.key == port.name))
            .map(|port| port.name.clone())
            .collect();
        let id = node.id;
        self.nodes.insert(id, node);
        for key in orphaned {
            // The port was just observed on the inserted node; removal only
            // fails if a caller razes it concurrently, which the immutable
            // model precludes.
            self = self
                .remove_param_port(id, &key)
                .expect("orphaned param port exists on the just-inserted node");
        }
        self
    }

    /// Remove a node and all its connected edges.
    pub fn remove_node(mut self, id: NodeId) -> Result<Self, GraphError> {
        if !self.nodes.contains_key(&id) {
            return Err(GraphError::NodeNotFound(id));
        }
        self.nodes.remove(&id);
        let mut incident: Vec<EdgeId> = Vec::new();
        if let Some(in_edges) = self.incoming.get(&id) {
            incident.extend(in_edges.iter().copied());
        }
        if let Some(out_edges) = self.outgoing.get(&id) {
            incident.extend(out_edges.iter().copied());
        }
        for edge_id in incident {
            self.remove_edge_indexed(edge_id);
        }
        Ok(self)
    }

    /// Add an edge. Returns `Err` if the edge would create a cycle or if
    /// either endpoint node does not exist.
    pub fn add_edge(
        mut self,
        id: EdgeId,
        source: NodeId,
        source_port: OutputPortIndex,
        target: NodeId,
        target_port: InputPortIndex,
    ) -> Result<Self, GraphError> {
        // Validate endpoints exist.
        if !self.nodes.contains_key(&source) {
            return Err(GraphError::NodeNotFound(source));
        }
        if !self.nodes.contains_key(&target) {
            return Err(GraphError::NodeNotFound(target));
        }

        // Check for duplicate in O(out-degree) using the outgoing index.
        if let Some(out_edges) = self.outgoing.get(&source) {
            for edge_id in out_edges {
                if let Some(e) = self.edges.get(edge_id)
                    && e.source_port == source_port
                    && e.target == target
                    && e.target_port == target_port
                {
                    return Err(GraphError::DuplicateEdge {
                        from: source,
                        from_port: source_port,
                        to: target,
                        to_port: target_port,
                    });
                }
            }
        }

        // Cycle detection: would adding source→target introduce a cycle?
        // A cycle exists iff `target` can already reach `source`.
        if self.can_reach(target, source) {
            return Err(GraphError::CycleDetected {
                from: source,
                to: target,
            });
        }

        self.insert_edge_indexed(Edge {
            id,
            source,
            source_port,
            target,
            target_port,
        });
        Ok(self)
    }

    /// Remove an edge by id.
    pub fn remove_edge(mut self, id: EdgeId) -> Result<Self, GraphError> {
        if self.remove_edge_indexed(id).is_none() {
            return Err(GraphError::EdgeNotFound(id));
        }
        Ok(self)
    }

    /// Expose the parameter `key` on `node_id` as an input port
    /// (node-driven parameters). The port is appended to the node's inputs
    /// so existing edge indices stay valid, accepts the wire type derived
    /// from the parameter's value type, and is marked `is_param`.
    ///
    /// Errors when the node does not support parameter ports (synthetic /
    /// network-interface / subnet), the parameter does not exist, its type
    /// cannot be exposed, or an input port with that name already exists
    /// (exposed or built-in, e.g. the rasterize `color` pin).
    pub fn expose_param_port(mut self, node_id: NodeId, key: &str) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        if !node.supports_param_ports() {
            return Err(GraphError::ParamPortsUnsupported(node_id));
        }
        let param = node
            .parameters
            .iter()
            .find(|p| p.key == key)
            .ok_or_else(|| GraphError::ParamNotFound {
                node: node_id,
                key: key.to_string(),
            })?;
        let accepted_types = param.value.port_accepted_types();
        if accepted_types.is_empty() {
            return Err(GraphError::UnsupportedParamType {
                node: node_id,
                key: key.to_string(),
            });
        }
        if node.inputs.iter().any(|p| p.name == key) {
            return Err(GraphError::ParamAlreadyExposed {
                node: node_id,
                key: key.to_string(),
            });
        }
        let mut updated = (**node).clone();
        updated.inputs.push(InputPort {
            name: key.to_string(),
            accepted_types,
            is_param: true,
            is_variadic: false,
        });
        self.nodes.insert(node_id, Arc::new(updated));
        Ok(self)
    }

    /// Set several of `node_id`'s parameters in one step, keeping its exposed
    /// parameter ports consistent.
    ///
    /// A parameter whose port *acceptance set* changes (`attribute.set`'s
    /// `value` when its `type` switches from `f32` to `vec3`) cannot keep the
    /// port it was exposed on: the port declares the old types, and the node
    /// driving it produces one of them. Such a port is re-created with the new
    /// set and **its incoming edges are dropped** — the alternative is a port
    /// whose declared types lie about what flows through it. A parameter whose
    /// acceptance set is unchanged keeps its port and its edges, which is why
    /// `vec4` ↔ `color` (both `[COLOR, VEC4]`) costs nothing.
    ///
    /// Updates naming a parameter the node does not have return
    /// [`GraphError::ParamNotFound`] (`SWEEP-5-09`, `LOW-CORE-07`); a value
    /// that cannot be exposed at all (`String`) simply loses its port. One
    /// call = one consistent graph, so the caller's Document commit stays a
    /// single undo step.
    pub fn set_params(self, node_id: NodeId, updates: &[Parameter]) -> Result<Self, GraphError> {
        self.set_params_and_output_types(node_id, updates, &[])
    }

    /// [`Self::set_params`], plus the **output** ports those values decide
    /// ([`PortRetype`]).
    ///
    /// A separate entry point rather than a fourth argument on `set_params`
    /// because only a caller holding the whole document can work out such a
    /// type: `layer.ref`'s output carries what the port it references
    /// carries, and that port lives in **another layer's** network, which a
    /// `Graph` cannot see. Every other caller has nothing to say here and
    /// keeps calling `set_params`.
    ///
    /// A retyped output port **keeps its slot**, so no `Edge::source_port`
    /// and no `ChannelSource::NodeOutput` binding moves; the edges the new
    /// type cannot travel are dropped by the same rule
    /// [`crate::network::set_custom_port_type`] applies — the other end keeps
    /// its edge when it accepts the new type. A retype to the type the port
    /// already declares costs nothing.
    ///
    /// Still one call = one consistent graph: the values, the parameter ports
    /// and the output ports land in the single snapshot the caller commits,
    /// which is what keeps the whole change one undo step.
    pub fn set_params_and_output_types(
        self,
        node_id: NodeId,
        updates: &[Parameter],
        retypes: &[PortRetype],
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let mut updated = (**node).clone();
        for update in updates {
            let Some(param) = updated.parameters.iter_mut().find(|p| p.key == update.key) else {
                return Err(GraphError::ParamNotFound {
                    node: node_id,
                    key: update.key.clone(),
                });
            };
            param.value = update.value.clone();
        }
        // Exposed ports whose acceptance set no longer matches the value
        // behind them. Derived from each key's *final* value, so repeated
        // updates for one key resolve to a single decision and a value that
        // returns to its original wire types keeps its port.
        let mut retyped: Vec<String> = updated
            .parameters
            .iter()
            .filter(|p| node.param_port_index(&p.key).is_some())
            .filter(|p| {
                node.parameters
                    .iter()
                    .find(|old| old.key == p.key)
                    .is_some_and(|old| {
                        old.value.port_accepted_types() != p.value.port_accepted_types()
                    })
            })
            .map(|p| p.key.clone())
            .collect();
        retyped.dedup();

        // `replace_node` re-inserts the node wholesale and only prunes ports
        // whose parameter vanished — none did here — so the stale ports have
        // to come off the replacement itself, not just off the graph.
        updated
            .inputs
            .retain(|port| !(port.is_param && retyped.contains(&port.name)));

        // Output ports a parameter just gave a different wire type, and the
        // edges out of them that can no longer be honoured. A retype naming a
        // port the node does not have contributes nothing, exactly as an
        // update naming an absent parameter does.
        let mut doomed: Vec<EdgeId> = Vec::new();
        for retype in retypes {
            let Some(index) = updated
                .outputs
                .iter()
                .position(|port| port.name == retype.port)
            else {
                continue;
            };
            if updated.outputs[index].data_type == retype.data_type {
                continue;
            }
            doomed.extend(self.edges_output_type_cannot_carry(node_id, index, retype.data_type));
            updated.outputs[index].data_type = retype.data_type;
        }

        let mut graph = self;
        for id in doomed {
            graph = graph.remove_edge(id)?;
        }
        for key in &retyped {
            graph = graph.remove_param_port(node_id, key)?;
        }
        graph = graph.replace_node(Arc::new(updated));
        for key in &retyped {
            match graph.clone().expose_param_port(node_id, key) {
                Ok(next) => graph = next,
                // The new value has no wire type: the parameter stays
                // editable in Properties with no port, which is exactly what
                // an unexposable parameter looks like everywhere else.
                Err(GraphError::UnsupportedParamType { .. }) => {}
                Err(err) => return Err(err),
            }
        }
        Ok(graph)
    }

    /// The edges out of `node_id`'s output port `index` that would carry a
    /// value the other end does not accept once the port declares
    /// `data_type`.
    ///
    /// **The rule for what a retype costs, in one place.** A port whose
    /// declared type lies about what flows through it is worse than a lost
    /// connection, so such an edge goes; an edge whose target still accepts
    /// the new type is kept, which is why a change that does not move on the
    /// wire (`Float` → `Int`, both `SCALAR`) costs nothing. Both retyping
    /// paths ask here — a custom interface port
    /// ([`crate::network::set_custom_port_type`]) and an output type a
    /// parameter decides ([`Self::set_params_and_output_types`]) — so there
    /// is one rule rather than one per caller.
    ///
    /// An edge whose target node or target port has gone is doomed too: a
    /// dangling edge cannot be shown to accept anything.
    pub(crate) fn edges_output_type_cannot_carry(
        &self,
        node_id: NodeId,
        index: usize,
        data_type: DataTypeId,
    ) -> Vec<EdgeId> {
        self.edges()
            .filter(|edge| {
                edge.source == node_id
                    && edge.source_port.0 as usize == index
                    && self
                        .node(edge.target)
                        .and_then(|n| n.inputs.get(edge.target_port.0 as usize))
                        .is_none_or(|port| !port.accepted_types.contains(&data_type))
            })
            .map(|edge| edge.id)
            .collect()
    }

    /// Remove the exposed parameter port `key` from `node_id`, atomically:
    /// edges into the removed port are deleted and edges into later ports
    /// of the node have their `target_port` re-indexed to compensate for
    /// the shift. One call = one consistent graph state (the caller's
    /// Document commit is the undo unit).
    pub fn remove_param_port(mut self, node_id: NodeId, key: &str) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let index = node
            .inputs
            .iter()
            .position(|p| p.is_param && p.name == key)
            .ok_or_else(|| GraphError::ParamNotExposed {
                node: node_id,
                key: key.to_string(),
            })?;
        self.remove_input_port_and_reindex(node_id, index);
        Ok(self)
    }

    /// Insert the empty trailing slot for `node_id`'s variadic input group.
    /// The insertion occurs only when every current group slot is connected,
    /// so repeated calls preserve exactly one empty slot. Exposed parameter
    /// ports that follow the group are shifted atomically with their edges.
    pub fn grow_variadic_input_group(mut self, node_id: NodeId) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let Some((group_start, base_port)) = node
            .inputs
            .iter()
            .enumerate()
            .find(|(_, port)| port.is_variadic)
        else {
            return Err(GraphError::VariadicInputGroupNotFound(node_id));
        };
        let group_end = node.inputs[group_start..]
            .iter()
            .take_while(|port| port.is_variadic)
            .count()
            + group_start;
        let all_connected = (group_start..group_end).all(|index| {
            self.edges.values().any(|edge| {
                edge.target == node_id && edge.target_port == InputPortIndex(index as u32)
            })
        });
        if !all_connected {
            return Ok(self);
        }

        let mut appended = base_port.clone();
        appended.name = variadic_input_name(&base_port.name, group_end - group_start + 1);
        appended.is_param = false;
        appended.is_variadic = true;
        self.insert_input_port_and_reindex(node_id, group_end, appended);
        Ok(self)
    }

    /// Normalize a loaded node's variadic inputs into one contiguous group
    /// after its fixed inputs and before exposed parameter ports. Connected
    /// source slots retain their order, parameter ports retain their order,
    /// all affected edge indices are remapped, and one empty source slot is
    /// appended to the group.
    pub(crate) fn normalize_variadic_input_group(
        mut self,
        node_id: NodeId,
        fixed_input_count: usize,
        base_port: &InputPort,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        if node.inputs.len() < fixed_input_count {
            return Ok(self);
        }

        let connected: std::collections::HashSet<_> = self
            .edges
            .values()
            .filter(|edge| edge.target == node_id)
            .map(|edge| edge.target_port.0 as usize)
            .collect();
        let mut remap = HashMap::new();
        let mut inputs = Vec::with_capacity(node.inputs.len() + 1);
        for (index, input) in node.inputs[..fixed_input_count].iter().cloned().enumerate() {
            remap.insert(index, inputs.len());
            inputs.push(input);
        }

        let connected_sources: Vec<_> = node.inputs[fixed_input_count..]
            .iter()
            .cloned()
            .enumerate()
            .filter_map(|(offset, input)| {
                let old_index = fixed_input_count + offset;
                (!input.is_param && connected.contains(&old_index)).then_some((old_index, input))
            })
            .collect();
        for (slot, (old_index, mut input)) in connected_sources.into_iter().enumerate() {
            input.name = variadic_input_name(&base_port.name, slot + 1);
            input.is_param = false;
            input.is_variadic = true;
            remap.insert(old_index, inputs.len());
            inputs.push(input);
        }
        let mut empty = base_port.clone();
        empty.name = variadic_input_name(&base_port.name, inputs.len() - fixed_input_count + 1);
        empty.is_param = false;
        empty.is_variadic = true;
        inputs.push(empty);

        for (offset, input) in node.inputs[fixed_input_count..].iter().cloned().enumerate() {
            if input.is_param {
                remap.insert(fixed_input_count + offset, inputs.len());
                inputs.push(input);
            }
        }

        let mut updated = (**node).clone();
        updated.inputs = inputs;
        self.nodes.insert(node_id, Arc::new(updated));
        let shifts: Vec<_> = self
            .edges
            .values()
            .filter(|edge| edge.target == node_id)
            .filter_map(|edge| {
                let mut shifted = edge.clone();
                shifted.target_port =
                    InputPortIndex(*remap.get(&(edge.target_port.0 as usize))? as u32);
                Some(shifted)
            })
            .collect();
        for edge in shifts {
            self.edges.insert(edge.id, edge);
        }
        Ok(self)
    }

    /// Remove a disconnected slot from `node_id`'s variadic input group.
    /// Edges targeting later ports are shifted down by one and remaining
    /// group slots are renamed from their base name. The sole empty group
    /// slot is retained instead of being removed.
    pub fn compact_variadic_input_group(
        mut self,
        node_id: NodeId,
        port: InputPortIndex,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let index = port.0 as usize;
        if !node
            .inputs
            .get(index)
            .is_some_and(|input| input.is_variadic)
        {
            return Err(GraphError::VariadicInputPortNotFound {
                node: node_id,
                port,
            });
        }
        if self
            .edges
            .values()
            .any(|edge| edge.target == node_id && edge.target_port == port)
        {
            return Err(GraphError::VariadicInputPortConnected {
                node: node_id,
                port,
            });
        }
        let group_start = node
            .inputs
            .iter()
            .position(|input| input.is_variadic)
            .expect("checked variadic input above");
        let group_end = node.inputs[group_start..]
            .iter()
            .take_while(|input| input.is_variadic)
            .count()
            + group_start;
        if group_end - group_start == 1 || index == group_end - 1 {
            return Ok(self);
        }
        let base_name = node.inputs[group_start].name.clone();
        self.remove_input_port_and_reindex(node_id, index);
        let node = self
            .nodes
            .get(&node_id)
            .expect("node retained while compacting variadic inputs");
        let mut updated = (**node).clone();
        for (slot, input) in updated.inputs[group_start..group_end - 1]
            .iter_mut()
            .enumerate()
        {
            input.name = variadic_input_name(&base_name, slot + 1);
        }
        self.nodes.insert(node_id, Arc::new(updated));
        Ok(self)
    }

    /// Remove output port `port` from `node_id`, atomically: edges out of the
    /// removed port are deleted, edges out of later ports have their
    /// `source_port` re-indexed to compensate for the shift, and `NodeOutput`
    /// parameter bindings (REQ-LAYER-004) follow the same remap. The mirror of
    /// [`Graph::remove_param_port`] on the output side. One call = one
    /// consistent graph state (the caller's Document commit is the undo unit).
    pub fn remove_output_port(
        mut self,
        node_id: NodeId,
        port: OutputPortIndex,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let index = port.0 as usize;
        if index >= node.outputs.len() {
            return Err(GraphError::PortIndexOutOfRange {
                node: node_id,
                side: PortSide::Output,
                index,
            });
        }
        self.remove_output_port_and_reindex(node_id, index);
        Ok(self)
    }

    /// Insert `port` at `index` in `node_id`'s outputs, shifting the edges and
    /// `NodeOutput` parameter bindings of that index and later up by one so
    /// every existing connection keeps the port it was drawn to. Appending
    /// (`index == outputs.len()`) moves nothing.
    pub fn insert_output_port(
        mut self,
        node_id: NodeId,
        index: usize,
        port: OutputPort,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        if index > node.outputs.len() {
            return Err(GraphError::PortIndexOutOfRange {
                node: node_id,
                side: PortSide::Output,
                index,
            });
        }
        self.insert_output_port_and_reindex(node_id, index, port);
        Ok(self)
    }

    /// Remove input port `port` from `node_id`, atomically: the edge into the
    /// removed port is deleted and edges into later ports have their
    /// `target_port` re-indexed to compensate for the shift.
    ///
    /// The index-keyed sibling of [`Graph::remove_param_port`], which reaches
    /// the same machinery through a parameter key. Input ports that are
    /// neither exposed parameters nor variadic slots — the `net.out` custom
    /// ports (REQ-LAYER-002) — had no public removal path before this.
    /// One call = one consistent graph state (the caller's Document commit is
    /// the undo unit).
    pub fn remove_input_port(
        mut self,
        node_id: NodeId,
        port: InputPortIndex,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let index = port.0 as usize;
        if index >= node.inputs.len() {
            return Err(GraphError::PortIndexOutOfRange {
                node: node_id,
                side: PortSide::Input,
                index,
            });
        }
        self.remove_input_port_and_reindex(node_id, index);
        Ok(self)
    }

    /// Insert `port` at `index` in `node_id`'s inputs, shifting the edges into
    /// that index and later up by one so every existing connection keeps the
    /// port it was drawn to. Appending (`index == inputs.len()`) moves nothing.
    ///
    /// Raw with respect to the input-list conventions: the variadic group's
    /// contiguity and the "parameter ports last" ordering are the caller's to
    /// preserve, exactly as for [`Graph::reorder_ports`]. The
    /// network-interface nodes this exists for have neither.
    pub fn insert_input_port(
        mut self,
        node_id: NodeId,
        index: usize,
        port: InputPort,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        if index > node.inputs.len() {
            return Err(GraphError::PortIndexOutOfRange {
                node: node_id,
                side: PortSide::Input,
                index,
            });
        }
        self.insert_input_port_and_reindex(node_id, index, port);
        Ok(self)
    }

    /// Rename the `side` port named `old_name` on `node_id` to `new_name`,
    /// carrying a paired parameter of the same name with it.
    ///
    /// Edges address ports by index, so no edge moves. What a half-applied
    /// rename *would* break is a name **pairing**, and there are exactly two
    /// mechanisms that create one:
    ///
    /// - an `is_param` **input** port is named after the parameter it drives
    ///   ([`Graph::expose_param_port`]);
    /// - a **`net.in` output** port falls back to the parameter of the same
    ///   name when nothing is bound to it (REQ-LAYER-002).
    ///
    /// Only those two rename the parameter. "Port name equals parameter key"
    /// is not a general law: `constant` has an output `value` and a parameter
    /// `value`, `constant.color` an output `color` and a parameter `color`,
    /// and their processors read the parameter by literal key — renaming it
    /// alongside the port would leave the node unable to find its own value.
    /// Everywhere outside the two pairings the parameters are left alone.
    ///
    /// One call = one consistent graph state (the caller's Document commit is
    /// the undo unit).
    ///
    /// Errors when the port does not exist, when another port on the same side
    /// already carries `new_name`, or when a **pairable** port would land on a
    /// parameter key that is already taken — whether or not it brings a
    /// parameter of its own along, because on such a port the name and the key
    /// are the same thing. A port outside the two pairings cannot collide and
    /// is not checked. Renaming a port to its own name is a no-op.
    ///
    /// Variadic slot names are derived from the group's base name and are
    /// regenerated by compaction and load-time normalization, so a rename of
    /// one does not survive; callers offer rename on custom ports only.
    ///
    /// # This moves a graph, not a document
    ///
    /// A parameter key can be named from **outside** the graph: an exposed
    /// parameter declaration binds to a node id plus a parameter key
    /// ([`crate::exposed::ExposedBinding`]), and this method has no way to
    /// reach one. A caller that renames a paired port therefore owes the
    /// document the other half — [`crate::exposed::apply::follow_key_rename`],
    /// in the same Document snapshot — or the project's external contract is
    /// left naming a parameter nothing has.
    ///
    /// That obligation is why this is crate-visible:
    /// [`crate::network::rename_custom_port`] is the only caller, and it
    /// returns the [`KeyRename`](crate::exposed::KeyRename) that discharges it
    /// rather than a bare graph. Widening this back to `pub` would let a
    /// caller outside the crate rename a key with no way of knowing it had to.
    pub(crate) fn rename_port(
        mut self,
        node_id: NodeId,
        side: PortSide,
        old_name: &str,
        new_name: &str,
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let index = port_index(node, side, old_name).ok_or_else(|| GraphError::PortNotFound {
            node: node_id,
            side,
            name: old_name.to_string(),
        })?;
        if old_name == new_name {
            return Ok(self);
        }
        if port_index(node, side, new_name).is_some() {
            return Err(GraphError::DuplicatePortName {
                node: node_id,
                side,
                name: new_name.to_string(),
            });
        }
        // The port is paired with a parameter only through the two mechanisms
        // above; a coincidental name match (`constant`'s `value`) is not one.
        let port_is_paired = match side {
            PortSide::Input => node.inputs[index].is_param,
            PortSide::Output => node.type_key == crate::network::NET_IN_TYPE_KEY,
        };
        let renames_param = port_is_paired && node.parameters.iter().any(|p| p.key == old_name);
        // The collision is checked for every *pairable* port, not only for the
        // ones that carry a parameter today. On a paired port the name IS the
        // parameter key, so landing on an occupied key claims a value the port
        // never declared: a `net.in` GEOMETRY output renamed onto an existing
        // scalar parameter would start reading it and hand a `Scalar` to a
        // GEOMETRY consumer. Refusing the rename keeps the pairing one-to-one
        // whether or not the port had a parameter to bring along.
        if port_is_paired && node.parameters.iter().any(|p| p.key == new_name) {
            return Err(GraphError::DuplicateParamKey {
                node: node_id,
                key: new_name.to_string(),
            });
        }

        let mut updated = (**node).clone();
        match side {
            PortSide::Input => updated.inputs[index].name = new_name.to_string(),
            PortSide::Output => updated.outputs[index].name = new_name.to_string(),
        }
        if renames_param
            && let Some(param) = updated.parameters.iter_mut().find(|p| p.key == old_name)
        {
            param.key = new_name.to_string();
            // The display group is keyed by parameter key, so it moves with
            // it. Doing this anywhere but here would leave one rename path
            // that drops the group silently.
            if let Some(group) = updated.param_groups.remove(old_name) {
                updated.param_groups.insert(new_name.to_string(), group);
            }
        }
        self.nodes.insert(node_id, Arc::new(updated));
        Ok(self)
    }

    /// Reorder `node_id`'s `side` ports into `order` (port names, front to
    /// back), remapping every affected edge — and, on the output side, every
    /// `NodeOutput` parameter binding — so each connection keeps the port it
    /// was drawn to. `order` must be a permutation of the node's current port
    /// names on that side; repeated names are matched in order of appearance.
    /// One call = one consistent graph state (the caller's Document commit is
    /// the undo unit).
    ///
    /// Reordering inputs is a raw operation: the variadic input group's
    /// contiguity and the "parameter ports last" convention are the caller's
    /// to preserve (load-time `normalize_variadic_input_group` restores them
    /// for variadic nodes). The network-interface nodes this exists for have
    /// neither.
    pub fn reorder_ports(
        mut self,
        node_id: NodeId,
        side: PortSide,
        order: &[String],
    ) -> Result<Self, GraphError> {
        let node = self
            .nodes
            .get(&node_id)
            .ok_or(GraphError::NodeNotFound(node_id))?;
        let names: Vec<&str> = match side {
            PortSide::Input => node.inputs.iter().map(|port| port.name.as_str()).collect(),
            PortSide::Output => node.outputs.iter().map(|port| port.name.as_str()).collect(),
        };
        if order.len() != names.len() {
            return Err(GraphError::PortOrderMismatch {
                node: node_id,
                side,
            });
        }
        let mut taken = vec![false; names.len()];
        let mut remap = HashMap::with_capacity(names.len());
        for (new_index, name) in order.iter().enumerate() {
            let old_index = names
                .iter()
                .enumerate()
                .find(|(index, current)| !taken[*index] && **current == name.as_str())
                .map(|(index, _)| index)
                .ok_or(GraphError::PortOrderMismatch {
                    node: node_id,
                    side,
                })?;
            taken[old_index] = true;
            remap.insert(old_index, new_index);
        }

        let mut updated = (**node).clone();
        match side {
            PortSide::Input => updated.inputs = apply_port_order(&node.inputs, &remap),
            PortSide::Output => updated.outputs = apply_port_order(&node.outputs, &remap),
        }
        self.nodes.insert(node_id, Arc::new(updated));
        match side {
            PortSide::Input => {
                let shifts: Vec<_> = self
                    .edges
                    .values()
                    .filter(|edge| edge.target == node_id)
                    .filter_map(|edge| {
                        let mut shifted = edge.clone();
                        shifted.target_port =
                            InputPortIndex(*remap.get(&(edge.target_port.0 as usize))? as u32);
                        Some(shifted)
                    })
                    .collect();
                for edge in shifts {
                    self.edges.insert(edge.id, edge);
                }
            }
            PortSide::Output => self.remap_output_ports(node_id, &remap),
        }
        Ok(self)
    }

    fn remove_output_port_and_reindex(&mut self, node_id: NodeId, index: usize) {
        let node = self
            .nodes
            .get(&node_id)
            .expect("output-port removal requires an existing node");
        let remap: HashMap<usize, usize> = (0..node.outputs.len())
            .filter(|old| *old != index)
            .map(|old| (old, if old > index { old - 1 } else { old }))
            .collect();
        let mut updated = (**node).clone();
        updated.outputs.remove(index);
        self.nodes.insert(node_id, Arc::new(updated));
        self.remap_output_ports(node_id, &remap);
    }

    fn insert_output_port_and_reindex(&mut self, node_id: NodeId, index: usize, port: OutputPort) {
        let node = self
            .nodes
            .get(&node_id)
            .expect("output-port insertion requires an existing node");
        let remap: HashMap<usize, usize> = (0..node.outputs.len())
            .map(|old| (old, if old >= index { old + 1 } else { old }))
            .collect();
        let mut updated = (**node).clone();
        updated.outputs.insert(index, port);
        self.nodes.insert(node_id, Arc::new(updated));
        self.remap_output_ports(node_id, &remap);
    }

    /// Move everything **in this graph** that addresses `node_id`'s output
    /// ports by index onto the new numbering: edges out of the node and the
    /// [`ChannelSource::NodeOutput`] parameter bindings of every node.
    /// `remap` maps each surviving old index to its new one; an old index
    /// absent from the map is a port that no longer exists.
    ///
    /// This is the output-side counterpart the input helpers never needed:
    /// only output ports are addressed from more than one place.
    ///
    /// **A vanished port's edges are deleted and its bindings collapse to
    /// [`ChannelSource::Constant`].** Both are irreversible losses — the
    /// binding's keyframes or blend are gone, not parked — and they are
    /// deliberately symmetric: leaving a binding on a stale index would make
    /// it silently read whichever port slid into that slot, which is the
    /// failure this remap exists to prevent, and refusing the removal instead
    /// would be asymmetric with the edge deletion right beside it. The undo
    /// unit is the caller's Document commit, as for every other graph edit.
    ///
    /// **Scope: bindings stored in the graph only.** `NodeOutput` also rides
    /// on `Layer`'s shell channels (`transform`, `opacity`, audio gain) — see
    /// `composition::remap_layer_channel_node_outputs` for the duplication-time
    /// counterpart — and those are persisted in `.ravprj`. `Graph` does not
    /// know about `Composition`, so following them is the Document layer's
    /// responsibility. It costs nothing today: shell channels are read through
    /// `AnimationChannel::evaluate`, where `NodeOutput` is still a placeholder
    /// returning `ChannelSource::DEFAULT_VALUE`, so a stale index changes no
    /// observed value. The day shell channels resolve against a graph, a
    /// caller that edits output ports has to remap them too.
    fn remap_output_ports(&mut self, node_id: NodeId, remap: &HashMap<usize, usize>) {
        let mut removals: Vec<EdgeId> = Vec::new();
        let mut shifts: Vec<Edge> = Vec::new();
        for edge in self.edges.values() {
            if edge.source != node_id {
                continue;
            }
            let old = edge.source_port.0 as usize;
            match remap.get(&old) {
                Some(new) if *new != old => {
                    let mut shifted = edge.clone();
                    shifted.source_port = OutputPortIndex(*new as u32);
                    shifts.push(shifted);
                }
                Some(_) => {}
                None => removals.push(edge.id),
            }
        }
        for id in removals {
            self.remove_edge_indexed(id);
        }
        for edge in shifts {
            self.edges.insert(edge.id, edge);
        }

        let affected: Vec<NodeId> = self
            .nodes
            .values()
            .filter(|node| {
                node.parameter_sources().iter().any(|(bound, port)| {
                    let old = port.0 as usize;
                    *bound == node_id && remap.get(&old) != Some(&old)
                })
            })
            .map(|node| node.id)
            .collect();
        for id in affected {
            let node = self
                .nodes
                .get(&id)
                .expect("node collected from this graph a moment ago");
            let mut updated = (**node).clone();
            for parameter in &mut updated.parameters {
                remap_parameter_output_ports(&mut parameter.value, node_id, remap);
            }
            self.nodes.insert(id, Arc::new(updated));
        }
    }

    fn remove_input_port_and_reindex(&mut self, node_id: NodeId, index: usize) {
        let node = self
            .nodes
            .get(&node_id)
            .expect("input-port removal requires an existing node");
        let mut updated = (**node).clone();
        updated.inputs.remove(index);
        self.nodes.insert(node_id, Arc::new(updated));

        let removed_port = InputPortIndex(index as u32);
        let mut removals: Vec<EdgeId> = Vec::new();
        let mut shifts: Vec<Edge> = Vec::new();
        for edge in self.edges.values() {
            if edge.target != node_id {
                continue;
            }
            if edge.target_port == removed_port {
                removals.push(edge.id);
            } else if edge.target_port.0 > removed_port.0 {
                let mut shifted = edge.clone();
                shifted.target_port = InputPortIndex(edge.target_port.0 - 1);
                shifts.push(shifted);
            }
        }
        for id in removals {
            self.remove_edge_indexed(id);
        }
        for edge in shifts {
            self.edges.insert(edge.id, edge);
        }
    }

    fn insert_input_port_and_reindex(&mut self, node_id: NodeId, index: usize, port: InputPort) {
        let node = self
            .nodes
            .get(&node_id)
            .expect("input-port insertion requires an existing node");
        let mut updated = (**node).clone();
        updated.inputs.insert(index, port);
        self.nodes.insert(node_id, Arc::new(updated));

        let shifts: Vec<_> = self
            .edges
            .values()
            .filter_map(|edge| {
                if edge.target == node_id && edge.target_port.0 >= index as u32 {
                    let mut shifted = edge.clone();
                    shifted.target_port = InputPortIndex(edge.target_port.0 + 1);
                    Some(shifted)
                } else {
                    None
                }
            })
            .collect();
        for edge in shifts {
            self.edges.insert(edge.id, edge);
        }
    }

    // ----- algorithms ------------------------------------------------------

    /// Test whether `from` can reach `to` via directed edges (BFS) using the
    /// persistent outgoing adjacency index. O(reachable subgraph).
    fn can_reach(&self, from: NodeId, to: NodeId) -> bool {
        if from == to {
            return true;
        }
        let mut visited = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(from);
        while let Some(current) = queue.pop_front() {
            if let Some(out_edges) = self.outgoing.get(&current) {
                for edge_id in out_edges {
                    let Some(edge) = self.edges.get(edge_id) else {
                        continue;
                    };
                    let next = edge.target;
                    if next == to {
                        return true;
                    }
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
        false
    }

    /// Kahn's algorithm for topological sort. O(V+E).
    ///
    /// Returns nodes in evaluation order (sources first, sinks last).
    /// Returns `Err` if the graph contains a cycle (should be impossible if
    /// edges are only added through [`Self::add_edge`], which rejects cycles).
    pub fn topological_sort(&self) -> Result<Vec<NodeId>, GraphError> {
        let mut in_degree: std::collections::HashMap<NodeId, usize> = self
            .nodes
            .keys()
            .map(|&id| (id, self.incoming.get(&id).map_or(0, imbl::Vector::len)))
            .collect();

        let mut queue: std::collections::BinaryHeap<std::cmp::Reverse<NodeId>> = in_degree
            .iter()
            .filter(|entry| *entry.1 == 0)
            .map(|entry| std::cmp::Reverse(*entry.0))
            .collect();

        let mut order = Vec::with_capacity(self.nodes.len());

        while let Some(std::cmp::Reverse(current)) = queue.pop() {
            order.push(current);
            if let Some(out_edges) = self.outgoing.get(&current) {
                for edge_id in out_edges {
                    let Some(edge) = self.edges.get(edge_id) else {
                        continue;
                    };
                    if let Some(deg) = in_degree.get_mut(&edge.target) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push(std::cmp::Reverse(edge.target));
                        }
                    }
                }
            }
        }

        if order.len() == self.nodes.len() {
            Ok(order)
        } else {
            let visited: std::collections::HashSet<_> = order.iter().copied().collect();
            let remaining: Vec<_> = self
                .nodes
                .keys()
                .filter(|id| !visited.contains(id))
                .copied()
                .collect();
            Err(GraphError::CycleDetected {
                from: remaining[0],
                to: remaining.get(1).copied().unwrap_or(remaining[0]),
            })
        }
    }
}

/// Rewrite every [`ChannelSource::NodeOutput`] in `value` whose node `id_map`
/// names. Nodes outside the map are left alone.
///
/// Shared with [`crate::network::extract_subnet`], which renumbers the nodes it
/// lifts out of an inner graph when the parent already uses their ids: a
/// parameter driven by another moved node has to follow it, exactly as it does
/// through [`Graph::duplicate_with_fresh_ids`].
pub(crate) fn remap_parameter_node_outputs(
    value: &mut ParameterValue,
    id_map: &HashMap<NodeId, NodeId>,
) {
    match value {
        ParameterValue::Channel(channel) => remap_channel_source(&mut channel.source, id_map),
        ParameterValue::IntChannel(channel) => {
            remap_int_channel_source(&mut channel.source, id_map)
        }
        ParameterValue::Channel2(channels) => {
            for channel in channels {
                remap_channel_source(&mut channel.source, id_map);
            }
        }
        ParameterValue::Channel3(channels) => {
            for channel in channels {
                remap_channel_source(&mut channel.source, id_map);
            }
        }
        ParameterValue::Channel4(channels) => {
            for channel in channels {
                remap_channel_source(&mut channel.source, id_map);
            }
        }
        ParameterValue::Float(_)
        | ParameterValue::Int(_)
        | ParameterValue::Bool(_)
        | ParameterValue::String(_)
        | ParameterValue::PathPoints(_)
        | ParameterValue::Curve(_)
        | ParameterValue::Ramp(_)
        | ParameterValue::StringSteps(_) => {}
    }
}

/// Move this parameter's [`ChannelSource::NodeOutput`] bindings on `node_id`
/// onto the node's new output-port numbering (see `remap_output_ports`).
fn remap_parameter_output_ports(
    value: &mut ParameterValue,
    node_id: NodeId,
    remap: &HashMap<usize, usize>,
) {
    match value {
        ParameterValue::Channel(channel) => {
            remap_channel_output_port(&mut channel.source, node_id, remap)
        }
        ParameterValue::IntChannel(channel) => {
            remap_int_channel_output_port(&mut channel.source, node_id, remap)
        }
        ParameterValue::Channel2(channels) => {
            for channel in channels {
                remap_channel_output_port(&mut channel.source, node_id, remap);
            }
        }
        ParameterValue::Channel3(channels) => {
            for channel in channels {
                remap_channel_output_port(&mut channel.source, node_id, remap);
            }
        }
        ParameterValue::Channel4(channels) => {
            for channel in channels {
                remap_channel_output_port(&mut channel.source, node_id, remap);
            }
        }
        ParameterValue::Float(_)
        | ParameterValue::Int(_)
        | ParameterValue::Bool(_)
        | ParameterValue::String(_)
        | ParameterValue::PathPoints(_)
        | ParameterValue::Curve(_)
        | ParameterValue::Ramp(_)
        | ParameterValue::StringSteps(_) => {}
    }
}

fn remap_channel_output_port(
    source: &mut crate::animation::channel::ChannelSource,
    node_id: NodeId,
    remap: &HashMap<usize, usize>,
) {
    use crate::animation::channel::ChannelSource;
    // Two-phase so the replacement is written after the pattern's borrow of
    // `*source` ends.
    let replacement = match source {
        ChannelSource::NodeOutput(bound, port) if *bound == node_id => {
            match remap.get(&(port.0 as usize)) {
                Some(new) => {
                    *port = OutputPortIndex(*new as u32);
                    None
                }
                // The bound port is gone. A binding left pointing at a
                // vanished index is the silent failure this remap exists to
                // prevent, so it collapses to the constant the evaluator
                // already substitutes for an unresolvable source — the
                // parameter-side equivalent of deleting the port's edges.
                None => Some(ChannelSource::Constant(ChannelSource::DEFAULT_VALUE)),
            }
        }
        ChannelSource::Blend(a, b, _, _) => {
            remap_channel_output_port(a, node_id, remap);
            remap_channel_output_port(b, node_id, remap);
            None
        }
        ChannelSource::NodeOutput(_, _)
        | ChannelSource::Constant(_)
        | ChannelSource::Keyframes(_)
        | ChannelSource::Expression(_)
        | ChannelSource::AudioReactive(_) => None,
    };
    if let Some(collapsed) = replacement {
        *source = collapsed;
    }
}

fn remap_int_channel_output_port(
    source: &mut crate::animation::int_channel::IntChannelSource,
    node_id: NodeId,
    remap: &HashMap<usize, usize>,
) {
    use crate::animation::int_channel::IntChannelSource;
    let replacement = match source {
        IntChannelSource::NodeOutput(bound, port) if *bound == node_id => {
            match remap.get(&(port.0 as usize)) {
                Some(new) => {
                    *port = OutputPortIndex(*new as u32);
                    None
                }
                None => Some(IntChannelSource::Constant(IntChannelSource::DEFAULT_VALUE)),
            }
        }
        IntChannelSource::Blend(a, b, _, _) => {
            remap_int_channel_output_port(a, node_id, remap);
            remap_int_channel_output_port(b, node_id, remap);
            None
        }
        IntChannelSource::NodeOutput(_, _)
        | IntChannelSource::Constant(_)
        | IntChannelSource::Keyframes(_)
        | IntChannelSource::Expression(_)
        | IntChannelSource::AudioReactive(_) => None,
    };
    if let Some(collapsed) = replacement {
        *source = collapsed;
    }
}

fn remap_int_channel_source(
    source: &mut crate::animation::int_channel::IntChannelSource,
    id_map: &HashMap<NodeId, NodeId>,
) {
    use crate::animation::int_channel::IntChannelSource;
    match source {
        IntChannelSource::NodeOutput(node, _) => {
            if let Some(duplicate) = id_map.get(node) {
                *node = *duplicate;
            }
        }
        IntChannelSource::Blend(a, b, _, _) => {
            remap_int_channel_source(a, id_map);
            remap_int_channel_source(b, id_map);
        }
        IntChannelSource::Constant(_)
        | IntChannelSource::Keyframes(_)
        | IntChannelSource::Expression(_)
        | IntChannelSource::AudioReactive(_) => {}
    }
}

fn remap_channel_source(
    source: &mut crate::animation::channel::ChannelSource,
    id_map: &HashMap<NodeId, NodeId>,
) {
    use crate::animation::channel::ChannelSource;
    match source {
        ChannelSource::NodeOutput(node, _) => {
            if let Some(duplicate) = id_map.get(node) {
                *node = *duplicate;
            }
        }
        ChannelSource::Blend(a, b, _, _) => {
            remap_channel_source(a, id_map);
            remap_channel_source(b, id_map);
        }
        ChannelSource::Constant(_)
        | ChannelSource::Keyframes(_)
        | ChannelSource::Expression(_)
        | ChannelSource::AudioReactive(_) => {}
    }
}

/// Serialized shape of a [`Graph`]: id-sorted node/edge lists, matching the
/// diff-friendly on-disk projection. Deserialization re-validates through
/// [`Graph::from_parts`], so malformed subnet graphs are rejected.
#[derive(Serialize, Deserialize)]
struct GraphParts {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

impl Serialize for Graph {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut nodes: Vec<Node> = self.nodes.values().map(|n| (**n).clone()).collect();
        nodes.sort_by_key(|n| n.id);
        let mut edges: Vec<Edge> = self.edges.values().cloned().collect();
        edges.sort_by_key(|e| e.id);
        GraphParts { nodes, edges }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Graph {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let parts = GraphParts::deserialize(deserializer)?;
        Graph::from_parts(parts.nodes, parts.edges).map_err(serde::de::Error::custom)
    }
}

impl PartialEq for Graph {
    /// Structural equality, short-circuited on pointer identity wherever the
    /// persistent maps make that possible.
    ///
    /// Comparing two graphs the slow way is a full deep compare of every node
    /// — ports, parameters, whole keyframe curves, `PathPoints` vectors,
    /// recursive subnets. Structural sharing means an untouched graph (or an
    /// untouched node inside an edited one) is literally the same allocation
    /// as before, so three pointer checks stand in front of that work:
    ///
    /// 1. [`Graph::ptr_eq`] — the whole graph is the same map root.
    /// 2. `imbl::HashMap::ptr_eq` per map, so an edit confined to the edges
    ///    does not re-walk the nodes.
    /// 3. `Arc::ptr_eq` per node, so an edit to one node deep-compares one
    ///    node.
    ///
    /// Each is one-directional: `true` proves equality, `false` only means
    /// "look closer". The result is unchanged, the cost is not.
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        let nodes_equal = self.nodes.ptr_eq(&other.nodes)
            || (self.nodes.len() == other.nodes.len()
                && self.nodes.iter().all(|(k, v)| {
                    other
                        .nodes
                        .get(k)
                        .is_some_and(|ov| Arc::ptr_eq(v, ov) || v.as_ref() == ov.as_ref())
                }));
        nodes_equal && (self.edges.ptr_eq(&other.edges) || self.edges == other.edges)
    }
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl Graph {
    /// Test-only: insert an edge **without** cycle validation.
    ///
    /// The public [`Graph::add_edge`] rejects cycles, so cyclic graphs cannot
    /// be built through the normal API. This escape hatch lets evaluator
    /// robustness tests construct pathological (cyclic) graphs to verify that
    /// evaluation fails gracefully instead of panicking or looping forever.
    pub(crate) fn add_edge_unchecked(
        mut self,
        id: EdgeId,
        source: NodeId,
        source_port: OutputPortIndex,
        target: NodeId,
        target_port: InputPortIndex,
    ) -> Self {
        self.insert_edge_indexed(Edge {
            id,
            source,
            source_port,
            target,
            target_port,
        });
        self
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {

    /// Every source that can drive an `IntChannel` names the shape it is, and
    /// none of them resolves to an id. The reason travels into the render's
    /// `identifier-not-static` note, so a wrong arm here mislabels the warning
    /// rather than losing it — which no other test would notice.
    #[test]
    fn a_driven_identifier_names_the_shape_that_drives_it() {
        use crate::animation::BlendMode;
        use crate::animation::channel::ParameterExpression;
        use crate::animation::int_channel::{IntChannel, IntChannelSource, IntKeyframeCurve};
        use crate::animation::interpolation::Interpolation;
        use crate::id::{NodeId, OutputPortIndex};

        let of = |source: IntChannelSource| {
            ParameterValue::IntChannel(IntChannel { source }).identifier()
        };

        let mut curve = IntKeyframeCurve::new();
        curve.insert(0, 1, Interpolation::Linear);
        curve.insert(10, 2, Interpolation::Linear);

        assert_eq!(
            of(IntChannelSource::Keyframes(curve.clone())),
            Identifier::Dynamic(DynamicIdentifier::Keyframes)
        );
        assert_eq!(
            of(IntChannelSource::Expression(ParameterExpression::new(
                "1 + 1"
            ))),
            Identifier::Dynamic(DynamicIdentifier::Expression)
        );
        assert_eq!(
            of(IntChannelSource::NodeOutput(
                NodeId::new(3),
                OutputPortIndex(0)
            )),
            Identifier::Dynamic(DynamicIdentifier::NodeOutput)
        );
        assert_eq!(
            of(IntChannelSource::Blend(
                Box::new(IntChannelSource::Constant(1)),
                Box::new(IntChannelSource::Constant(2)),
                BlendMode::Add,
                0.5,
            )),
            Identifier::Dynamic(DynamicIdentifier::Blend)
        );
        // The one shape that does resolve, for contrast.
        assert_eq!(of(IntChannelSource::Constant(4)), Identifier::Static(4));
    }

    use super::*;
    use crate::animation::channel::{AnimationChannel, ChannelSource};
    use crate::animation::curve::KeyframeCurve;
    use crate::animation::interpolation::Interpolation;
    use crate::id::{DataTypeId, InputPortIndex, OutputPortIndex};

    fn make_node(id: u64) -> Node {
        Node::new(NodeId::new(id), "test")
            .with_output("out", DataTypeId::FRAME_BUFFER)
            .with_input("in", &[DataTypeId::FRAME_BUFFER])
    }

    // ---- basic operations -------------------------------------------------

    #[test]
    fn empty_graph() {
        let g = Graph::new();
        assert_eq!(g.node_count(), 0);
        assert_eq!(g.edge_count(), 0);
    }

    #[test]
    fn add_and_lookup_node() {
        let n = make_node(1);
        let g = Graph::new().add_node(n).unwrap();
        assert_eq!(g.node_count(), 1);
        let node = g.node(NodeId::new(1)).expect("node must exist");
        assert_eq!(node.type_key, "test");
    }

    #[test]
    fn ptr_eq_tracks_structural_sharing() {
        let g = Graph::new().add_node(make_node(1)).unwrap();
        assert!(g.ptr_eq(&g.clone()), "a clone shares the same roots");
        let edited = g.clone().add_node(make_node(2)).unwrap();
        assert!(!g.ptr_eq(&edited), "an added node makes a new root");
    }

    #[test]
    fn downstream_adjacency_spans_edges_and_parameter_bindings() {
        // 1 ──edge──▶ 2, and 3's parameter pulls 1's output port.
        let bound = Node::new(NodeId::new(3), "test").with_param(
            "driven",
            ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(1),
                OutputPortIndex(0),
            ))),
        );
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(bound)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let adjacency = g.downstream_adjacency();
        let mut from_one = adjacency.get(&NodeId::new(1)).cloned().unwrap_or_default();
        from_one.sort_by_key(|id| id.raw());
        assert_eq!(from_one, vec![NodeId::new(2), NodeId::new(3)]);
        assert!(!adjacency.contains_key(&NodeId::new(2)));
        assert_eq!(
            g.node(NodeId::new(3)).unwrap().parameter_sources(),
            vec![(NodeId::new(1), OutputPortIndex(0))]
        );
    }

    #[test]
    fn duplicate_with_fresh_ids_remaps_graph_and_parameter_bindings() {
        let source = NodeId::next();
        let target = NodeId::next();
        let edge_id = EdgeId::next();
        let mut curve = KeyframeCurve::with_default(3.0);
        curve.insert(4, 7.0, Interpolation::Bezier);
        let source_node = Node::new(source, "source")
            .with_output("value", DataTypeId::SCALAR)
            .with_position(12.0, 34.0)
            .with_label("Source");
        let mut target_node = Node::new(target, "target")
            .with_input("value", &[DataTypeId::SCALAR])
            .with_param(
                "driven",
                ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                    source,
                    OutputPortIndex(0),
                ))),
            )
            .with_param(
                "animated",
                ParameterValue::Channel(AnimationChannel::keyframes(curve.clone())),
            );
        target_node.metadata.bypassed = true;
        let graph = Graph::new()
            .add_node(source_node)
            .unwrap()
            .add_node(target_node)
            .unwrap()
            .add_edge(
                edge_id,
                source,
                OutputPortIndex(0),
                target,
                InputPortIndex(0),
            )
            .unwrap();

        let (duplicate, id_map) = graph.duplicate_with_fresh_ids();
        let duplicate_source = id_map[&source];
        let duplicate_target = id_map[&target];
        assert_eq!(duplicate.node_count(), 2);
        assert_eq!(duplicate.edge_count(), 1);
        assert!(!graph.node_ids().any(|id| duplicate.node(id).is_some()));
        let duplicate_edge = duplicate.edges().next().unwrap();
        assert_ne!(duplicate_edge.id, edge_id);
        assert_eq!(duplicate_edge.source, duplicate_source);
        assert_eq!(duplicate_edge.target, duplicate_target);

        let source_copy = duplicate.node(duplicate_source).unwrap();
        assert_eq!(source_copy.metadata.position, (12.0, 34.0));
        assert_eq!(source_copy.metadata.label.as_deref(), Some("Source"));
        assert_eq!(source_copy.outputs, graph.node(source).unwrap().outputs);
        let target_copy = duplicate.node(duplicate_target).unwrap();
        assert!(target_copy.metadata.bypassed);
        assert!(matches!(
            &target_copy.parameters[0].value,
            ParameterValue::Channel(AnimationChannel {
                source: ChannelSource::NodeOutput(node, OutputPortIndex(0))
            }) if *node == duplicate_source
        ));
        assert_eq!(
            target_copy.parameters[1].value,
            ParameterValue::Channel(AnimationChannel::keyframes(curve))
        );
    }

    #[test]
    fn duplicate_with_fresh_ids_recurses_into_subnets() {
        let inner_id = NodeId::next();
        let outer_id = NodeId::next();
        let inner = Graph::new()
            .add_node(Node::new(inner_id, "constant"))
            .unwrap();
        let graph = Graph::new()
            .add_node(Node::new(outer_id, "subnet").with_subnet(inner))
            .unwrap();

        let (duplicate, id_map) = graph.duplicate_with_fresh_ids();
        let outer_copy = duplicate.node(id_map[&outer_id]).unwrap();
        let inner_copy = outer_copy.subnet.as_ref().unwrap();
        assert!(inner_copy.node(id_map[&inner_id]).is_some());
        assert!(inner_copy.node(inner_id).is_none());
    }

    #[test]
    fn duplicate_nodes_with_fresh_ids_keeps_order_and_recurses() {
        let deep_id = NodeId::next();
        let mid_id = NodeId::next();
        let outer_id = NodeId::next();
        let plain_id = NodeId::next();
        let deep = Graph::new()
            .add_node(Node::new(deep_id, "constant"))
            .unwrap();
        let mid = Graph::new()
            .add_node(Node::new(mid_id, "subnet").with_subnet(deep))
            .unwrap();
        let outer = Node::new(outer_id, "subnet").with_subnet(mid);
        let plain = Node::new(plain_id, "constant");

        let (copies, id_map) = Graph::duplicate_nodes_with_fresh_ids([&outer, &plain]);

        assert_eq!(copies.len(), 2);
        assert_eq!(copies[0].id, id_map[&outer_id], "input order is preserved");
        assert_eq!(copies[1].id, id_map[&plain_id]);
        let mid_copy = copies[0].subnet.as_deref().unwrap();
        assert!(
            mid_copy.node(mid_id).is_none(),
            "the inner node was renumbered"
        );
        let deep_copy = mid_copy
            .node(id_map[&mid_id])
            .unwrap()
            .subnet
            .as_deref()
            .unwrap();
        assert!(
            deep_copy.node(deep_id).is_none(),
            "and so was the deeper one"
        );
        assert!(deep_copy.node(id_map[&deep_id]).is_some());
    }

    #[test]
    fn remove_node_removes_connected_edges() {
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        assert_eq!(g.edge_count(), 1);
        let g = g.remove_node(NodeId::new(1)).unwrap();
        assert_eq!(g.node_count(), 1);
        assert_eq!(g.edge_count(), 0);
    }

    #[test]
    fn remove_nonexistent_node_errors() {
        let g = Graph::new();
        assert!(g.remove_node(NodeId::new(99)).is_err());
    }

    // ---- edge operations --------------------------------------------------

    #[test]
    fn add_edge_simple() {
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        assert_eq!(g.edge_count(), 1);
        assert_eq!(g.inputs_of(NodeId::new(2)), vec![NodeId::new(1)]);
        assert_eq!(g.outputs_of(NodeId::new(1)), vec![NodeId::new(2)]);
    }

    #[test]
    fn add_edge_rejects_cycle() {
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        // 2→1 would form a cycle
        let err = g
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(1),
                InputPortIndex(0),
            )
            .unwrap_err();
        assert!(matches!(err, GraphError::CycleDetected { .. }));
    }

    #[test]
    fn add_edge_rejects_self_loop() {
        let g = Graph::new().add_node(make_node(1)).unwrap();
        let err = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(1),
                InputPortIndex(0),
            )
            .unwrap_err();
        assert!(matches!(err, GraphError::CycleDetected { .. }));
    }

    #[test]
    fn add_edge_rejects_duplicate() {
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let err = g
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap_err();
        assert!(matches!(err, GraphError::DuplicateEdge { .. }));
    }

    #[test]
    fn add_edge_rejects_missing_node() {
        let g = Graph::new().add_node(make_node(1)).unwrap();
        let err = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(99),
                InputPortIndex(0),
            )
            .unwrap_err();
        assert!(matches!(err, GraphError::NodeNotFound(_)));
    }

    #[test]
    fn remove_edge() {
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let g = g.remove_edge(EdgeId::new(1)).unwrap();
        assert_eq!(g.edge_count(), 0);
    }

    #[test]
    fn remove_nonexistent_edge_errors() {
        let g = Graph::new();
        assert!(g.remove_edge(EdgeId::new(99)).is_err());
    }

    // ---- topological sort -------------------------------------------------

    #[test]
    fn topo_sort_empty_graph() {
        let g = Graph::new();
        let order = g.topological_sort().unwrap();
        assert!(order.is_empty());
    }

    #[test]
    fn topo_sort_single_node() {
        let g = Graph::new().add_node(make_node(1)).unwrap();
        let order = g.topological_sort().unwrap();
        assert_eq!(order, vec![NodeId::new(1)]);
    }

    #[test]
    fn topo_sort_linear_chain() {
        // 1 → 2 → 3
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(make_node(3))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap();

        let order = g.topological_sort().unwrap();
        assert_eq!(order, vec![NodeId::new(1), NodeId::new(2), NodeId::new(3)]);
    }

    #[test]
    fn topo_sort_diamond() {
        // 1 → 2
        // 1 → 3
        // 2 → 4
        // 3 → 4
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(make_node(3))
            .unwrap()
            .add_node(make_node(4))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(4),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(4),
                NodeId::new(3),
                OutputPortIndex(0),
                NodeId::new(4),
                InputPortIndex(1),
            )
            .unwrap();

        let order = g.topological_sort().unwrap();
        assert_eq!(order.len(), 4);
        // 1 must come first, 4 must come last.
        assert_eq!(order[0], NodeId::new(1));
        assert_eq!(order[3], NodeId::new(4));
        // 2 and 3 are between.
        assert!(order[1] == NodeId::new(2) || order[1] == NodeId::new(3));
    }

    #[test]
    fn topo_sort_disconnected_components() {
        // Two disconnected chains: 1→2, 3→4
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(make_node(3))
            .unwrap()
            .add_node(make_node(4))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(3),
                OutputPortIndex(0),
                NodeId::new(4),
                InputPortIndex(0),
            )
            .unwrap();

        let order = g.topological_sort().unwrap();
        assert_eq!(order.len(), 4);
        // 1 before 2, 3 before 4
        let pos = |id: u64| order.iter().position(|n| *n == NodeId::new(id)).unwrap();
        assert!(pos(1) < pos(2));
        assert!(pos(3) < pos(4));
    }

    // ---- structural sharing (imbl crate) ----------------------------------

    #[test]
    fn graph_clone_shares_structure() {
        let g1 = Graph::new().add_node(make_node(1)).unwrap();
        let g2 = g1.clone().add_node(make_node(2)).unwrap();

        // g1 still has 1 node, g2 has 2.
        assert_eq!(g1.node_count(), 1);
        assert_eq!(g2.node_count(), 2);

        // The Arc<Node> for node 1 is shared (same pointer).
        let n1_from_g1 = g1.node(NodeId::new(1)).unwrap();
        let n1_from_g2 = g2.node(NodeId::new(1)).unwrap();
        assert!(Arc::ptr_eq(n1_from_g1, n1_from_g2));
    }

    // ---- cycle rejection in a longer chain --------------------------------

    #[test]
    fn add_edge_rejects_transitive_cycle() {
        // 1 → 2 → 3, then try 3 → 1
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(make_node(3))
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap();

        let err = g
            .add_edge(
                EdgeId::new(3),
                NodeId::new(3),
                OutputPortIndex(0),
                NodeId::new(1),
                InputPortIndex(0),
            )
            .unwrap_err();
        assert!(matches!(err, GraphError::CycleDetected { .. }));
    }

    // ---- node_ids iteration -----------------------------------------------

    #[test]
    fn node_ids_returns_all() {
        let g = Graph::new()
            .add_node(make_node(10))
            .unwrap()
            .add_node(make_node(20))
            .unwrap()
            .add_node(make_node(30))
            .unwrap();
        let mut ids: Vec<_> = g.node_ids().collect();
        ids.sort();
        assert_eq!(ids, vec![NodeId::new(10), NodeId::new(20), NodeId::new(30)]);
    }

    // ---- serde and subnets --------------------------------------------------

    #[test]
    fn graph_with_subnet_roundtrips_through_ron() {
        let inner = Graph::new()
            .add_node(make_node(100))
            .unwrap()
            .add_node(make_node(101))
            .unwrap()
            .add_edge(
                EdgeId::new(1000),
                NodeId::new(100),
                OutputPortIndex(0),
                NodeId::new(101),
                InputPortIndex(0),
            )
            .unwrap();
        let subnet_node = Node::new(NodeId::new(1), "subnet")
            .with_input("in", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR)
            .with_subnet(inner);
        let g = Graph::new()
            .add_node(subnet_node)
            .unwrap()
            .add_node(make_node(2))
            .unwrap();

        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
        let inner = restored.node(NodeId::new(1)).unwrap().subnet.as_deref();
        assert_eq!(inner.map(|g| g.node_count()), Some(2));
    }

    #[test]
    fn non_subnet_nodes_roundtrip_with_empty_subnet_field() {
        let g = Graph::new().add_node(make_node(1)).unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
        assert!(restored.node(NodeId::new(1)).unwrap().subnet.is_none());
    }

    /// RON persistence of pen-tool paths (REQ-UI-011): a `PathPoints`
    /// parameter survives the project-file format unchanged.
    #[test]
    fn path_points_param_roundtrips_through_ron() {
        use crate::types::Vec2;
        let node = Node::new(NodeId::new(1), "shape.custom_path").with_param(
            "points",
            ParameterValue::PathPoints(vec![
                PathPoint {
                    p: Vec2(1.0, 2.0),
                    in_tan: Vec2(0.0, 0.0),
                    out_tan: Vec2(3.0, 4.0),
                },
                PathPoint {
                    p: Vec2(5.0, 6.0),
                    in_tan: Vec2(-1.0, -2.0),
                    out_tan: Vec2(0.0, 0.0),
                },
            ]),
        );
        let g = Graph::new().add_node(node).unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
    }

    /// RON persistence of curve parameters: a `Curve` survives the
    /// project-file format with its control points, tangents and
    /// interpolation modes intact.
    #[test]
    fn curve_param_roundtrips_through_ron() {
        use crate::animation::interpolation::Interpolation;
        use crate::param_curve::{CurveParam, CurvePoint};
        use crate::types::Vec2;
        let curve = CurveParam::from_points([
            CurvePoint::new(0.0, 0.0, Interpolation::Linear),
            CurvePoint::new(0.5, 0.8, Interpolation::Bezier)
                .with_tangents(Vec2(-0.1, 0.0), Vec2(0.1, 0.05)),
            CurvePoint::new(1.0, 1.0, Interpolation::Step),
        ]);
        let node = Node::new(NodeId::new(1), "field.curve_remap")
            .with_param("points", ParameterValue::Curve(curve.clone()));
        let g = Graph::new().add_node(node).unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
        assert_eq!(
            restored
                .node(NodeId::new(1))
                .unwrap()
                .parameters
                .iter()
                .find(|p| p.key == "points")
                .and_then(|p| p.value.as_curve()),
            Some(&curve)
        );
    }

    /// RON persistence of ramp parameters: a `Ramp` survives the project-file
    /// format with its stops, their colours and the interpolation mode intact.
    #[test]
    fn ramp_param_roundtrips_through_ron() {
        use crate::param_ramp::{RampInterpolation, RampParam};
        use crate::types::Color;
        let ramp = RampParam::linear([
            (0.0, Color::new(1.0, 0.0, 0.0, 1.0)),
            (0.5, Color::new(0.0, 1.0, 0.0, 0.5)),
            (1.0, Color::new(0.0, 0.0, 1.0, 1.0)),
        ])
        .with_interpolation(RampInterpolation::Smooth);
        let node = Node::new(NodeId::new(1), "field.ramp")
            .with_param("stops", ParameterValue::Ramp(ramp.clone()));
        let g = Graph::new().add_node(node).unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
        assert_eq!(
            restored
                .node(NodeId::new(1))
                .unwrap()
                .parameters
                .iter()
                .find(|p| p.key == "stops")
                .and_then(|p| p.value.as_ramp()),
            Some(&ramp)
        );
    }

    #[test]
    fn malformed_subnet_edges_are_rejected_on_deserialize() {
        // Serialize a valid graph, then corrupt an edge target id.
        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let text = ron::to_string(&g).unwrap();
        let corrupted = text.replace("target:(2)", "target:(99)");
        assert_ne!(text, corrupted, "corruption must apply");
        assert!(ron::from_str::<Graph>(&corrupted).is_err());
    }

    // ---- parameter ports ----------------------------------------------------

    /// A node with data inputs plus float / color / string parameters.
    fn param_node(id: u64) -> Node {
        use crate::animation::channel::AnimationChannel;
        Node::new(NodeId::new(id), "test")
            .with_input("in_a", &[DataTypeId::FRAME_BUFFER])
            .with_input("in_b", &[DataTypeId::FRAME_BUFFER])
            .with_output("out", DataTypeId::FRAME_BUFFER)
            .with_param("radius", ParameterValue::Float(5.0))
            .with_param(
                "tint",
                ParameterValue::Channel4([
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                ]),
            )
            .with_param("label", ParameterValue::String("x".into()))
    }

    #[test]
    fn expose_param_port_appends_a_typed_port() {
        let g = Graph::new()
            .add_node(param_node(1))
            .unwrap()
            .expose_param_port(NodeId::new(1), "radius")
            .unwrap()
            .expose_param_port(NodeId::new(1), "tint")
            .unwrap();
        let node = g.node(NodeId::new(1)).unwrap();
        assert_eq!(node.inputs.len(), 4, "appended after data ports");
        assert_eq!(node.inputs[2].name, "radius");
        assert!(node.inputs[2].is_param);
        assert_eq!(node.inputs[2].accepted_types, vec![DataTypeId::SCALAR]);
        assert_eq!(
            node.inputs[3].accepted_types,
            vec![DataTypeId::COLOR, DataTypeId::VEC4],
            "a 4-component parameter takes either reading of its four floats"
        );
        assert_eq!(
            node.param_port_index("radius"),
            Some(InputPortIndex(2)),
            "helper resolves the port"
        );
    }

    /// Changing a parameter's wire type re-types its exposed port and drops
    /// the edges that fed it: a Scalar source cannot drive a VEC3 port, so
    /// keeping the edge would make the port lie about what flows through it.
    #[test]
    fn set_params_retypes_a_port_and_drops_its_now_invalid_edges() {
        use crate::animation::channel::AnimationChannel;
        let source = Node::new(NodeId::new(1), "constant").with_output("out", DataTypeId::SCALAR);
        let target = param_node(2).with_param(
            "amount",
            ParameterValue::Channel(AnimationChannel::constant(1.0)),
        );
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "amount")
            .unwrap()
            .expose_param_port(NodeId::new(2), "radius")
            .unwrap();
        let node = g.node(NodeId::new(2)).unwrap();
        let amount = node.param_port_index("amount").unwrap();
        let radius_before = node.param_port_index("radius").unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                amount,
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                radius_before,
            )
            .unwrap();
        assert_eq!(g.edge_count(), 2);

        let g = g
            .set_params(
                NodeId::new(2),
                &[Parameter {
                    key: "amount".into(),
                    value: ParameterValue::vec3(1.0, 2.0, 3.0),
                }],
            )
            .unwrap();
        let node = g.node(NodeId::new(2)).unwrap();
        let port = node.param_port_index("amount").expect("port re-created");
        assert_eq!(
            node.inputs[port.0 as usize].accepted_types,
            vec![DataTypeId::VEC3]
        );
        assert!(
            !g.edges().any(|edge| edge.target_port == port),
            "the Scalar edge into the re-typed port is dropped"
        );
        // The untouched port keeps its edge, re-indexed by the removal.
        let radius = node.param_port_index("radius").unwrap();
        assert!(g.edges().any(|edge| edge.target_port == radius));
        assert_eq!(g.edge_count(), 1);
    }

    /// A value change that leaves the wire type alone keeps the port and its
    /// edges: promoting a `Float` to a constant `Channel` is still SCALAR.
    #[test]
    fn set_params_keeps_a_port_whose_wire_type_is_unchanged() {
        use crate::animation::channel::AnimationChannel;
        let source = Node::new(NodeId::new(1), "constant").with_output("out", DataTypeId::SCALAR);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(param_node(2))
            .unwrap()
            .expose_param_port(NodeId::new(2), "radius")
            .unwrap();
        let port = g
            .node(NodeId::new(2))
            .unwrap()
            .param_port_index("radius")
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                port,
            )
            .unwrap()
            .set_params(
                NodeId::new(2),
                &[Parameter {
                    key: "radius".into(),
                    value: ParameterValue::Channel(AnimationChannel::constant(9.0)),
                }],
            )
            .unwrap();
        assert_eq!(
            g.node(NodeId::new(2)).unwrap().param_port_index("radius"),
            Some(port),
            "the port did not move"
        );
        assert_eq!(g.edge_count(), 1, "its edge survived");
    }

    /// An output port a parameter retypes keeps its slot, loses the edges the
    /// new type cannot travel, and keeps the ones whose other end accepts it
    /// — the same trade `network::set_custom_port_type` makes, in the same
    /// call as the values, so the caller commits one state.
    #[test]
    fn set_params_and_output_types_retypes_an_output_and_drops_only_the_doomed_edges() {
        let source = Node::new(NodeId::new(1), "layer.ref")
            .with_param("port", ParameterValue::String("frame".into()))
            .with_output("output", DataTypeId::FRAME_BUFFER);
        let frames_only =
            Node::new(NodeId::new(2), "merge").with_input("A", &[DataTypeId::FRAME_BUFFER]);
        // Accepts both, so the retype does not move on the wire for it.
        let anything = Node::new(NodeId::new(3), "sink")
            .with_input("in", &[DataTypeId::FRAME_BUFFER, DataTypeId::GEOMETRY]);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(frames_only)
            .unwrap()
            .add_node(anything)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap();

        let g = g
            .set_params_and_output_types(
                NodeId::new(1),
                &[Parameter {
                    key: "port".into(),
                    value: ParameterValue::String("geo".into()),
                }],
                &[PortRetype {
                    port: "output".into(),
                    data_type: DataTypeId::GEOMETRY,
                }],
            )
            .unwrap();

        let node = g.node(NodeId::new(1)).unwrap();
        assert_eq!(node.outputs.len(), 1, "the port kept its slot");
        assert_eq!(node.outputs[0].data_type, DataTypeId::GEOMETRY);
        assert_eq!(
            node.parameters
                .iter()
                .find(|p| p.key == "port")
                .map(|p| p.value.clone()),
            Some(ParameterValue::String("geo".into())),
            "the value that decided the type landed in the same call"
        );
        assert!(
            g.edge(EdgeId::new(1)).is_none(),
            "the frame-only target cannot take geometry"
        );
        assert!(
            g.edge(EdgeId::new(2)).is_some(),
            "the target that accepts geometry keeps its edge"
        );
    }

    /// A retype to the type the port already declares, and one naming a port
    /// the node does not have, both cost nothing — no edge is dropped on the
    /// way to a graph that is identical in the ways that matter.
    #[test]
    fn set_params_and_output_types_ignores_a_no_op_retype() {
        let source = Node::new(NodeId::new(1), "layer.ref")
            .with_param("port", ParameterValue::String("frame".into()))
            .with_output("output", DataTypeId::FRAME_BUFFER);
        let target =
            Node::new(NodeId::new(2), "merge").with_input("A", &[DataTypeId::FRAME_BUFFER]);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .set_params_and_output_types(
                NodeId::new(1),
                &[],
                &[
                    PortRetype {
                        port: "output".into(),
                        data_type: DataTypeId::FRAME_BUFFER,
                    },
                    PortRetype {
                        port: "nonexistent".into(),
                        data_type: DataTypeId::GEOMETRY,
                    },
                ],
            )
            .unwrap();
        assert_eq!(g.edge_count(), 1, "nothing was dropped");
        assert_eq!(
            g.node(NodeId::new(1)).unwrap().outputs[0].data_type,
            DataTypeId::FRAME_BUFFER
        );
    }

    /// Several updates for one key resolve to a single decision about its
    /// port: repeated keys must not queue the same removal twice, and a value
    /// that returns to the original wire type keeps its port and its edge.
    #[test]
    fn set_params_folds_repeated_updates_for_one_key() {
        use crate::animation::channel::AnimationChannel;
        let source = Node::new(NodeId::new(1), "constant").with_output("out", DataTypeId::SCALAR);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(param_node(2))
            .unwrap()
            .expose_param_port(NodeId::new(2), "radius")
            .unwrap();
        let port = g
            .node(NodeId::new(2))
            .unwrap()
            .param_port_index("radius")
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                port,
            )
            .unwrap()
            .set_params(
                NodeId::new(2),
                &[
                    Parameter {
                        key: "radius".into(),
                        value: ParameterValue::vec2(1.0, 2.0),
                    },
                    Parameter {
                        key: "radius".into(),
                        value: ParameterValue::Channel(AnimationChannel::constant(9.0)),
                    },
                ],
            )
            .expect("repeated keys are not an error");
        assert_eq!(
            g.node(NodeId::new(2)).unwrap().param_port_index("radius"),
            Some(port),
            "the last update is SCALAR again, so the port stayed"
        );
        assert_eq!(g.edge_count(), 1, "its edge survived");
    }

    /// `vec4` ↔ `color` share an acceptance set, so switching between them
    /// costs neither the port nor the edge driving it — the decision is made
    /// on the accepted types, not on the principal one.
    #[test]
    fn set_params_keeps_a_port_when_only_the_principal_type_would_differ() {
        use crate::animation::channel::AnimationChannel;
        let ch = || AnimationChannel::constant(0.5);
        let source = Node::new(NodeId::new(1), "constant").with_output("out", DataTypeId::VEC4);
        let target = param_node(2);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "tint")
            .unwrap();
        let port = g
            .node(NodeId::new(2))
            .unwrap()
            .param_port_index("tint")
            .unwrap();
        let g = g
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                port,
            )
            .unwrap()
            // A different `Channel4` — what `attribute.set` stores when its
            // `type` moves between `vec4` and `color`.
            .set_params(
                NodeId::new(2),
                &[Parameter {
                    key: "tint".into(),
                    value: ParameterValue::Channel4([ch(), ch(), ch(), ch()]),
                }],
            )
            .unwrap();
        let node = g.node(NodeId::new(2)).unwrap();
        assert_eq!(
            node.param_port_index("tint"),
            Some(port),
            "the port did not move"
        );
        assert_eq!(
            node.inputs[port.0 as usize].accepted_types,
            vec![DataTypeId::COLOR, DataTypeId::VEC4]
        );
        assert_eq!(g.edge_count(), 1, "the VEC4 edge survived");
    }

    /// A value with no wire type loses its port instead of keeping a stale one.
    #[test]
    fn set_params_drops_a_port_the_new_value_cannot_have() {
        let g = Graph::new()
            .add_node(param_node(1))
            .unwrap()
            .expose_param_port(NodeId::new(1), "radius")
            .unwrap()
            .set_params(
                NodeId::new(1),
                &[Parameter {
                    key: "radius".into(),
                    value: ParameterValue::String("nope".into()),
                }],
            )
            .unwrap();
        assert!(
            g.node(NodeId::new(1))
                .unwrap()
                .param_port_index("radius")
                .is_none()
        );
    }

    /// A typo or unknown parameter key in `set_params` must fail explicitly
    /// with `GraphError::ParamNotFound` instead of silently becoming a no-op
    /// (`SWEEP-5-09`, `LOW-CORE-07`).
    #[test]
    fn set_params_rejects_unknown_parameter_key() {
        let g = Graph::new().add_node(param_node(1)).unwrap();
        let err = g
            .set_params(
                NodeId::new(1),
                &[Parameter {
                    key: "raiduus".into(),
                    value: ParameterValue::Float(5.0),
                }],
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                GraphError::ParamNotFound { node, ref key }
                    if node == NodeId::new(1) && key == "raiduus"
            ),
            "expected ParamNotFound for typo key, got {err:?}"
        );
    }

    /// Every animatable channel arity has a wire type; only the value kinds
    /// with no driving node (`String`, `PathPoints`) stay unexposable.
    #[test]
    fn channel_arities_map_to_wire_types() {
        use crate::animation::channel::AnimationChannel;
        let ch = || AnimationChannel::constant(0.0);
        assert_eq!(
            ParameterValue::Channel2([ch(), ch()]).port_data_type(),
            Some(DataTypeId::VEC2)
        );
        assert_eq!(
            ParameterValue::Channel3([ch(), ch(), ch()]).port_data_type(),
            Some(DataTypeId::VEC3)
        );
        assert_eq!(
            ParameterValue::Channel4([ch(), ch(), ch(), ch()]).port_data_type(),
            Some(DataTypeId::COLOR)
        );
        assert_eq!(ParameterValue::String("x".into()).port_data_type(), None);
        assert_eq!(
            ParameterValue::PathPoints(Vec::new()).port_data_type(),
            None
        );
        let ramp = ParameterValue::Ramp(crate::param_ramp::RampParam::default());
        assert_eq!(ramp.port_data_type(), None);
        assert!(ramp.port_accepted_types().is_empty());
        assert!(ramp.channels().is_none());
        let curve = ParameterValue::Curve(crate::param_curve::CurveParam::identity());
        assert_eq!(curve.port_data_type(), None);
        assert!(curve.port_accepted_types().is_empty());
        assert!(curve.channels().is_none());
    }

    /// The promotion path for discrete keyframes: an int that gains a channel
    /// stays an int. Getting this wrong turns a repeat count into a float the
    /// moment the keyframe toggle round-trips it, and `i32_or` then falls back
    /// to the node's default instead of the animated value.
    #[test]
    fn from_channels_keeps_an_int_an_int() {
        let ch = || AnimationChannel::constant(2.0);
        let one = || vec![ch()];
        let int = ParameterValue::Int(2);

        assert!(matches!(
            ParameterValue::from_channels(Some(&int), one()),
            Some(ParameterValue::IntChannel(_))
        ));
        // Already channel-backed: a keyframe edit rebuilds it as itself.
        let animated = ParameterValue::IntChannel(crate::animation::IntChannel::constant(2));
        assert!(matches!(
            ParameterValue::from_channels(Some(&animated), one()),
            Some(ParameterValue::IntChannel(_))
        ));
        // Every other kind still follows the component count, `Float`
        // included — `Float` and `Channel` are one value spelled twice.
        assert!(matches!(
            ParameterValue::from_channels(Some(&ParameterValue::Float(2.0)), one()),
            Some(ParameterValue::Channel(_))
        ));
        assert!(matches!(
            ParameterValue::from_channels(None, one()),
            Some(ParameterValue::Channel(_))
        ));
        // An int with more than one component has no int variant to become;
        // the count wins so the result is still a value the node can hold.
        assert!(matches!(
            ParameterValue::from_channels(Some(&int), vec![ch(), ch()]),
            Some(ParameterValue::Channel2(_))
        ));
        assert!(ParameterValue::from_channels(Some(&int), Vec::new()).is_none());
        assert!(
            ParameterValue::from_channels(Some(&int), vec![ch(), ch(), ch(), ch(), ch()]).is_none()
        );
    }

    /// `IntChannel` exposes the f32 curve underneath it — that is what the
    /// keyframe model and the curve editor edit — while a constant `Int` does
    /// not, so nothing walking channels mistakes a plain count for an
    /// animatable float. Its port type stays `SCALAR`, like `Int`'s.
    #[test]
    fn int_channel_reads_as_one_channel_and_a_scalar_port() {
        let value = ParameterValue::IntChannel(crate::animation::IntChannel::constant(3));
        let channels = value.channels().expect("one channel");
        assert_eq!(channels.len(), 1);
        assert!(matches!(
            channels[0].source,
            crate::animation::channel::ChannelSource::Constant(v) if v == 3.0
        ));
        assert_eq!(value.port_data_type(), Some(DataTypeId::SCALAR));
        assert!(ParameterValue::Int(3).channels().is_none());
    }

    #[test]
    fn expose_param_port_rejects_invalid_requests() {
        let g = Graph::new().add_node(param_node(1)).unwrap();
        // Unknown parameter.
        assert!(matches!(
            g.clone().expose_param_port(NodeId::new(1), "nope"),
            Err(GraphError::ParamNotFound { .. })
        ));
        // String parameters have no wire type.
        assert!(matches!(
            g.clone().expose_param_port(NodeId::new(1), "label"),
            Err(GraphError::UnsupportedParamType { .. })
        ));
        // Double exposure.
        let exposed = g
            .clone()
            .expose_param_port(NodeId::new(1), "radius")
            .unwrap();
        assert!(matches!(
            exposed.expose_param_port(NodeId::new(1), "radius"),
            Err(GraphError::ParamAlreadyExposed { .. })
        ));
        // A name collision with a built-in input port is also rejected.
        let g2 = Graph::new()
            .add_node(
                Node::new(NodeId::new(2), "test")
                    .with_input("radius", &[DataTypeId::SCALAR])
                    .with_param("radius", ParameterValue::Float(1.0)),
            )
            .unwrap();
        assert!(matches!(
            g2.expose_param_port(NodeId::new(2), "radius"),
            Err(GraphError::ParamAlreadyExposed { .. })
        ));
        // Synthetic and network-interface nodes are excluded.
        let mut synthetic = param_node(3);
        synthetic.metadata.synthetic = true;
        let g3 = Graph::new().add_node(synthetic).unwrap();
        assert!(matches!(
            g3.expose_param_port(NodeId::new(3), "radius"),
            Err(GraphError::ParamPortsUnsupported(_))
        ));
        let net_in = Node::new(NodeId::new(4), crate::network::NET_IN_TYPE_KEY)
            .with_param("radius", ParameterValue::Float(1.0));
        let g4 = Graph::new().add_node(net_in).unwrap();
        assert!(matches!(
            g4.expose_param_port(NodeId::new(4), "radius"),
            Err(GraphError::ParamPortsUnsupported(_))
        ));
    }

    #[test]
    fn remove_param_port_drops_edges_and_reindexes() {
        // node 1 (constant-like sources) → node 2 with two exposed params.
        let source = Node::new(NodeId::new(1), "test")
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::COLOR);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(param_node(2))
            .unwrap()
            .expose_param_port(NodeId::new(2), "radius")
            .unwrap()
            .expose_param_port(NodeId::new(2), "tint")
            .unwrap()
            // data edge into in_b (index 1) stays untouched throughout.
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(1),
            )
            .unwrap()
            // radius port (index 2) and tint port (index 3).
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(2),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(3),
            )
            .unwrap();

        let g = g.remove_param_port(NodeId::new(2), "radius").unwrap();
        let node = g.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs.len(), 3);
        assert_eq!(node.param_port_index("tint"), Some(InputPortIndex(2)));
        // The radius edge is gone; the tint edge re-indexed 3 → 2; the data
        // edge is untouched.
        assert!(g.edge(EdgeId::new(2)).is_none(), "radius edge removed");
        assert_eq!(
            g.edge(EdgeId::new(3)).unwrap().target_port,
            InputPortIndex(2),
            "tint edge re-indexed"
        );
        assert_eq!(
            g.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(1),
            "data edge untouched"
        );

        // Removing a port that is not exposed errors.
        assert!(matches!(
            g.remove_param_port(NodeId::new(2), "radius"),
            Err(GraphError::ParamNotExposed { .. })
        ));
    }

    // ---- port editing -----------------------------------------------------

    /// Every wire as the pair of endpoint *names* it connects, sorted. What a
    /// re-index must preserve: the port indices change, the connections do not.
    fn connections_by_name(graph: &Graph) -> Vec<(NodeId, String, NodeId, String)> {
        let mut wires: Vec<_> = graph
            .edges()
            .map(|edge| {
                let source = graph.node(edge.source).expect("edge source exists");
                let target = graph.node(edge.target).expect("edge target exists");
                (
                    edge.source,
                    source.outputs[edge.source_port.0 as usize].name.clone(),
                    edge.target,
                    target.inputs[edge.target_port.0 as usize].name.clone(),
                )
            })
            .collect();
        wires.sort();
        wires
    }

    /// A source node with outputs `a`, `b`, `c` wired to one sink whose three
    /// inputs mirror them, one wire per port pair.
    fn three_port_pair() -> Graph {
        let source = Node::new(NodeId::new(1), "source")
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::SCALAR)
            .with_output("c", DataTypeId::SCALAR);
        let sink = Node::new(NodeId::new(2), "sink")
            .with_input("in_a", &[DataTypeId::SCALAR])
            .with_input("in_b", &[DataTypeId::SCALAR])
            .with_input("in_c", &[DataTypeId::SCALAR]);
        let mut graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(sink)
            .unwrap();
        for index in 0..3u32 {
            graph = graph
                .add_edge(
                    EdgeId::new(u64::from(index) + 1),
                    NodeId::new(1),
                    OutputPortIndex(index),
                    NodeId::new(2),
                    InputPortIndex(index),
                )
                .unwrap();
        }
        graph
    }

    #[test]
    fn remove_output_port_drops_edges_and_reindexes() {
        let graph = three_port_pair()
            .remove_output_port(NodeId::new(1), OutputPortIndex(1))
            .unwrap();

        let source = graph.node(NodeId::new(1)).unwrap();
        assert_eq!(
            source
                .outputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "c"]
        );
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().source_port,
            OutputPortIndex(0),
            "the earlier port's edge is untouched"
        );
        assert!(
            graph.edge(EdgeId::new(2)).is_none(),
            "the removed port's edge is gone"
        );
        assert_eq!(
            graph.edge(EdgeId::new(3)).unwrap().source_port,
            OutputPortIndex(1),
            "the later port's edge shifts down by one"
        );
        assert_eq!(
            graph.edge(EdgeId::new(3)).unwrap().target_port,
            InputPortIndex(2),
            "the input side is untouched"
        );

        assert!(matches!(
            graph.remove_output_port(NodeId::new(1), OutputPortIndex(2)),
            Err(GraphError::PortIndexOutOfRange {
                side: PortSide::Output,
                ..
            })
        ));
    }

    #[test]
    fn insert_output_port_shifts_only_the_edges_behind_it() {
        let inserted = OutputPort {
            name: "front".into(),
            data_type: DataTypeId::SCALAR,
        };
        let graph = three_port_pair()
            .insert_output_port(NodeId::new(1), 0, inserted.clone())
            .unwrap();
        let source = graph.node(NodeId::new(1)).unwrap();
        assert_eq!(
            source
                .outputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["front", "a", "b", "c"]
        );
        for id in 1..=3u64 {
            assert_eq!(
                graph.edge(EdgeId::new(id)).unwrap().source_port,
                OutputPortIndex(id as u32),
                "every edge follows its port one slot back"
            );
        }

        let appended = three_port_pair()
            .insert_output_port(NodeId::new(1), 3, inserted)
            .unwrap();
        for id in 1..=3u64 {
            assert_eq!(
                appended.edge(EdgeId::new(id)).unwrap().source_port,
                OutputPortIndex(id as u32 - 1),
                "appending moves nothing"
            );
        }
        assert!(matches!(
            appended.insert_output_port(
                NodeId::new(1),
                9,
                OutputPort {
                    name: "past the end".into(),
                    data_type: DataTypeId::SCALAR,
                }
            ),
            Err(GraphError::PortIndexOutOfRange {
                side: PortSide::Output,
                ..
            })
        ));
    }

    #[test]
    fn remove_input_port_drops_its_edge_and_reindexes_the_rest() {
        let graph = three_port_pair()
            .remove_input_port(NodeId::new(2), InputPortIndex(1))
            .unwrap();

        let sink = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(
            sink.inputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["in_a", "in_c"]
        );
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(0),
            "the earlier port's edge is untouched"
        );
        assert!(
            graph.edge(EdgeId::new(2)).is_none(),
            "the removed port's edge is gone"
        );
        assert_eq!(
            graph.edge(EdgeId::new(3)).unwrap().target_port,
            InputPortIndex(1),
            "the later port's edge shifts down by one"
        );
        assert_eq!(
            graph.edge(EdgeId::new(3)).unwrap().source_port,
            OutputPortIndex(2),
            "the output side is untouched"
        );

        assert!(matches!(
            graph.remove_input_port(NodeId::new(2), InputPortIndex(2)),
            Err(GraphError::PortIndexOutOfRange {
                side: PortSide::Input,
                ..
            })
        ));
    }

    #[test]
    fn insert_input_port_shifts_only_the_edges_behind_it() {
        let inserted = InputPort {
            name: "front".into(),
            accepted_types: vec![DataTypeId::SCALAR],
            is_param: false,
            is_variadic: false,
        };
        let graph = three_port_pair()
            .insert_input_port(NodeId::new(2), 0, inserted.clone())
            .unwrap();
        let sink = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(
            sink.inputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["front", "in_a", "in_b", "in_c"]
        );
        for id in 1..=3u64 {
            assert_eq!(
                graph.edge(EdgeId::new(id)).unwrap().target_port,
                InputPortIndex(id as u32),
                "every edge follows its port one slot back"
            );
        }

        let appended = three_port_pair()
            .insert_input_port(NodeId::new(2), 3, inserted)
            .unwrap();
        for id in 1..=3u64 {
            assert_eq!(
                appended.edge(EdgeId::new(id)).unwrap().target_port,
                InputPortIndex(id as u32 - 1),
                "appending moves nothing"
            );
        }
        assert!(matches!(
            appended.insert_input_port(
                NodeId::new(2),
                9,
                InputPort {
                    name: "past the end".into(),
                    accepted_types: vec![DataTypeId::SCALAR],
                    is_param: false,
                    is_variadic: false,
                }
            ),
            Err(GraphError::PortIndexOutOfRange {
                side: PortSide::Input,
                ..
            })
        ));
    }

    #[test]
    fn output_port_removal_follows_node_output_parameter_bindings() {
        // Node 2's parameters bind to node 1's `b` and `c` outputs — pulls the
        // edge list does not carry (`parameter_sources`).
        let bound = |port: u32| {
            ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(1),
                OutputPortIndex(port),
            )))
        };
        let source = Node::new(NodeId::new(1), "source")
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::SCALAR)
            .with_output("c", DataTypeId::SCALAR);
        let sink = Node::new(NodeId::new(2), "sink")
            .with_param("on_removed", bound(1))
            .with_param("on_later", bound(2));
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(sink)
            .unwrap()
            .remove_output_port(NodeId::new(1), OutputPortIndex(1))
            .unwrap();

        let sink = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(
            sink.parameter_sources(),
            vec![(NodeId::new(1), OutputPortIndex(1))],
            "the surviving binding re-indexes 2 → 1 and the orphaned one is dropped"
        );
        let ParameterValue::Channel(channel) = &sink.parameters[0].value else {
            panic!("parameter kept its channel shape");
        };
        assert!(
            matches!(channel.source, ChannelSource::Constant(_)),
            "a binding to the removed port collapses instead of pointing at a stranger"
        );
    }

    #[test]
    fn reorder_ports_preserves_every_connection_on_both_sides() {
        let graph = three_port_pair();
        let before = connections_by_name(&graph);

        let reordered = graph
            .reorder_ports(
                NodeId::new(1),
                PortSide::Output,
                &["c".into(), "a".into(), "b".into()],
            )
            .unwrap()
            .reorder_ports(
                NodeId::new(2),
                PortSide::Input,
                &["in_b".into(), "in_c".into(), "in_a".into()],
            )
            .unwrap();

        assert_eq!(
            reordered
                .node(NodeId::new(1))
                .unwrap()
                .outputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["c", "a", "b"]
        );
        assert_eq!(
            reordered
                .node(NodeId::new(2))
                .unwrap()
                .inputs
                .iter()
                .map(|port| port.name.as_str())
                .collect::<Vec<_>>(),
            vec!["in_b", "in_c", "in_a"]
        );
        assert_eq!(
            connections_by_name(&reordered),
            before,
            "reordering moves indices, never connections"
        );
        assert_eq!(reordered.edge_count(), 3, "no edge is lost");

        // An order that is not a permutation of the current names is refused.
        assert!(matches!(
            reordered.clone().reorder_ports(
                NodeId::new(1),
                PortSide::Output,
                &["c".into(), "a".into(), "a".into()],
            ),
            Err(GraphError::PortOrderMismatch { .. })
        ));
        assert!(matches!(
            reordered.reorder_ports(NodeId::new(1), PortSide::Output, &["c".into(), "a".into()],),
            Err(GraphError::PortOrderMismatch { .. })
        ));
    }

    #[test]
    fn reorder_ports_follows_node_output_parameter_bindings() {
        let source = Node::new(NodeId::new(1), "source")
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::SCALAR);
        let sink = Node::new(NodeId::new(2), "sink").with_param(
            "gain",
            ParameterValue::Channel(AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(1),
                OutputPortIndex(1),
            ))),
        );
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(sink)
            .unwrap()
            .reorder_ports(NodeId::new(1), PortSide::Output, &["b".into(), "a".into()])
            .unwrap();

        assert_eq!(
            graph.node(NodeId::new(2)).unwrap().parameter_sources(),
            vec![(NodeId::new(1), OutputPortIndex(0))],
            "the binding follows `b` to its new index"
        );
    }

    #[test]
    fn rename_port_carries_the_paired_parameter() {
        // `net.in`-shaped: a custom output port whose fallback value is the
        // parameter of the same name (REQ-LAYER-002).
        let net_in = Node::new(NodeId::new(1), crate::network::NET_IN_TYPE_KEY)
            .with_output("t", DataTypeId::SCALAR)
            .with_output("width", DataTypeId::SCALAR)
            .with_param("width", ParameterValue::Float(4.0));
        let sink = Node::new(NodeId::new(2), "sink").with_input("in", &[DataTypeId::SCALAR]);
        let graph = Graph::new()
            .add_node(net_in)
            .unwrap()
            .add_node(sink)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .rename_port(NodeId::new(1), PortSide::Output, "width", "thickness")
            .unwrap();

        let node = graph.node(NodeId::new(1)).unwrap();
        assert_eq!(node.outputs[1].name, "thickness");
        assert_eq!(
            node.parameters
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>(),
            vec!["thickness"],
            "the same-named parameter follows the port"
        );
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().source_port,
            OutputPortIndex(1),
            "renaming moves no edge"
        );

        // Same rule on the input side: an exposed parameter port is named
        // after the parameter it drives.
        let exposed = Graph::new()
            .add_node(param_node(3))
            .unwrap()
            .expose_param_port(NodeId::new(3), "radius")
            .unwrap()
            .rename_port(NodeId::new(3), PortSide::Input, "radius", "extent")
            .unwrap();
        let node = exposed.node(NodeId::new(3)).unwrap();
        assert_eq!(node.param_port_index("extent"), Some(InputPortIndex(2)));
        assert!(node.parameters.iter().any(|p| p.key == "extent"));
        assert!(node.parameters.iter().all(|p| p.key != "radius"));
    }

    #[test]
    fn rename_port_leaves_coincidentally_named_parameters_alone() {
        // `constant` really is shaped like this (registry/builtin.rs): output
        // `value`, parameter `value`, and `ConstantProcessor` reads the
        // parameter by literal key. The names matching is a coincidence, not
        // the `net.in` fallback pairing, so the parameter must not move.
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "constant")
                    .with_output("value", DataTypeId::SCALAR)
                    .with_param("value", ParameterValue::Float(2.0)),
            )
            .unwrap()
            .rename_port(NodeId::new(1), PortSide::Output, "value", "x")
            .unwrap();

        let node = graph.node(NodeId::new(1)).unwrap();
        assert_eq!(node.outputs[0].name, "x");
        assert_eq!(
            node.parameters
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>(),
            vec!["value"],
            "the processor still finds its parameter by literal key"
        );

        // Same on the input side for a port that is not an exposed parameter
        // port: `is_param` is what makes the pairing, not the name.
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(2), "test")
                    .with_input("gain", &[DataTypeId::SCALAR])
                    .with_param("gain", ParameterValue::Float(1.0)),
            )
            .unwrap()
            .rename_port(NodeId::new(2), PortSide::Input, "gain", "amount")
            .unwrap();

        let node = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs[0].name, "amount");
        assert!(!node.inputs[0].is_param);
        assert_eq!(
            node.parameters
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>(),
            vec!["gain"],
            "an unpaired input port drags nothing with it"
        );
    }

    #[test]
    fn rename_port_rejects_collisions_and_missing_ports() {
        let node = Node::new(NodeId::new(1), crate::network::NET_IN_TYPE_KEY)
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::SCALAR)
            .with_param("a", ParameterValue::Float(0.0))
            .with_param("b", ParameterValue::Float(1.0));
        let graph = Graph::new().add_node(node).unwrap();

        assert!(matches!(
            graph
                .clone()
                .rename_port(NodeId::new(1), PortSide::Output, "a", "b"),
            Err(GraphError::DuplicatePortName {
                side: PortSide::Output,
                ..
            })
        ));
        assert!(matches!(
            graph
                .clone()
                .rename_port(NodeId::new(1), PortSide::Output, "missing", "c"),
            Err(GraphError::PortNotFound {
                side: PortSide::Output,
                ..
            })
        ));
        assert!(matches!(
            graph
                .clone()
                .rename_port(NodeId::new(1), PortSide::Input, "a", "c"),
            Err(GraphError::PortNotFound {
                side: PortSide::Input,
                ..
            })
        ));
        // The port name is free, but the paired rename would produce two
        // parameters keyed `b`.
        let shadowed = Node::new(NodeId::new(2), crate::network::NET_IN_TYPE_KEY)
            .with_output("a", DataTypeId::SCALAR)
            .with_param("a", ParameterValue::Float(0.0))
            .with_param("b", ParameterValue::Float(1.0));
        let graph = graph.add_node(shadowed).unwrap();
        assert!(matches!(
            graph
                .clone()
                .rename_port(NodeId::new(2), PortSide::Output, "a", "b"),
            Err(GraphError::DuplicateParamKey { .. })
        ));

        let unchanged = graph
            .clone()
            .rename_port(NodeId::new(2), PortSide::Output, "a", "a")
            .unwrap();
        assert_eq!(unchanged.node(NodeId::new(2)).unwrap().outputs[0].name, "a");

        // A pairable port with NO parameter of its own is refused just the
        // same: on a `net.in` output the name is the parameter key, so landing
        // on an occupied one would make the port read a value it never
        // declared (here: a GEOMETRY port reading a scalar).
        let unpaired = Node::new(NodeId::new(3), crate::network::NET_IN_TYPE_KEY)
            .with_output("shape", DataTypeId::GEOMETRY)
            .with_param("intensity", ParameterValue::Float(1.0));
        let graph = graph.add_node(unpaired).unwrap();
        assert!(matches!(
            graph
                .clone()
                .rename_port(NodeId::new(3), PortSide::Output, "shape", "intensity"),
            Err(GraphError::DuplicateParamKey { .. })
        ));
        // A free key is still fine, and still moves no parameter.
        let renamed = graph
            .rename_port(NodeId::new(3), PortSide::Output, "shape", "mask")
            .unwrap();
        let node = renamed.node(NodeId::new(3)).unwrap();
        assert_eq!(node.outputs[0].name, "mask");
        assert_eq!(node.parameters[0].key, "intensity");
    }

    #[test]
    fn grow_variadic_input_group_appends_an_index_stable_empty_slot() {
        let source = Node::new(NodeId::new(1), "source").with_output("out", DataTypeId::GEOMETRY);
        let mut target =
            Node::new(NodeId::new(2), "variadic").with_input("fixed", &[DataTypeId::GEOMETRY]);
        target.inputs.push(InputPort {
            name: "source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: true,
        });
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(1),
            )
            .unwrap()
            .grow_variadic_input_group(NodeId::new(2))
            .unwrap();

        let node = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs.len(), 3);
        assert_eq!(node.inputs[2].name, "source_2");
        assert!(node.inputs[2].is_variadic);
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(1),
            "append keeps the connected slot index stable"
        );

        let unchanged = graph
            .clone()
            .grow_variadic_input_group(NodeId::new(2))
            .unwrap();
        assert_eq!(unchanged.node(NodeId::new(2)).unwrap().inputs.len(), 3);

        let trailing_retained = graph
            .clone()
            .compact_variadic_input_group(NodeId::new(2), InputPortIndex(2))
            .unwrap();
        assert_eq!(
            trailing_retained.node(NodeId::new(2)).unwrap().inputs.len(),
            3,
            "compaction retains the empty trailing slot"
        );
    }

    #[test]
    fn compact_variadic_input_group_reindexes_edges_and_renumbers_names() {
        let source = Node::new(NodeId::new(1), "source")
            .with_output("a", DataTypeId::GEOMETRY)
            .with_output("b", DataTypeId::GEOMETRY);
        let mut target =
            Node::new(NodeId::new(2), "variadic").with_input("fixed", &[DataTypeId::GEOMETRY]);
        for name in ["source", "source_2", "source_3"] {
            target.inputs.push(InputPort {
                name: name.into(),
                accepted_types: vec![DataTypeId::GEOMETRY],
                is_param: false,
                is_variadic: true,
            });
        }
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(1),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(2),
            )
            .unwrap()
            .remove_edge(EdgeId::new(1))
            .unwrap()
            .compact_variadic_input_group(NodeId::new(2), InputPortIndex(1))
            .unwrap();

        let node = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs.len(), 3);
        assert_eq!(node.inputs[0].name, "fixed");
        assert_eq!(node.inputs[1].name, "source");
        assert_eq!(node.inputs[2].name, "source_2");
        assert!(node.inputs[1..].iter().all(|port| port.is_variadic));
        assert_eq!(
            graph.edge(EdgeId::new(2)).unwrap().target_port,
            InputPortIndex(1),
            "edge into the later group slot shifts down"
        );
        assert!(
            !graph.edges().any(|edge| {
                edge.target == NodeId::new(2) && edge.target_port == InputPortIndex(2)
            }),
            "one disconnected trailing slot remains"
        );
    }

    #[test]
    fn variadic_growth_and_compaction_reindex_following_param_ports() {
        let source = Node::new(NodeId::new(1), "source")
            .with_output("geometry", DataTypeId::GEOMETRY)
            .with_output("scalar", DataTypeId::SCALAR);
        let mut target =
            Node::new(NodeId::new(2), "variadic").with_param("count", ParameterValue::Int(1));
        target.inputs.push(InputPort {
            name: "source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: true,
        });
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(target)
            .unwrap()
            .expose_param_port(NodeId::new(2), "count")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(1),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .grow_variadic_input_group(NodeId::new(2))
            .unwrap();

        let node = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs.len(), 3);
        assert_eq!(node.inputs[0].name, "source");
        assert_eq!(node.inputs[1].name, "source_2");
        assert_eq!(node.inputs[2].name, "count");
        assert!(node.inputs[0..2].iter().all(|port| port.is_variadic));
        assert!(node.inputs[2].is_param);
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(2)
        );

        let compacted = graph
            .remove_edge(EdgeId::new(2))
            .unwrap()
            .compact_variadic_input_group(NodeId::new(2), InputPortIndex(0))
            .unwrap();
        let node = compacted.node(NodeId::new(2)).unwrap();
        assert_eq!(node.inputs.len(), 2);
        assert_eq!(node.inputs[0].name, "source");
        assert!(node.inputs[0].is_variadic);
        assert_eq!(node.inputs[1].name, "count");
        assert!(node.inputs[1].is_param);
        assert_eq!(
            compacted.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(1)
        );
    }

    #[test]
    fn variadic_load_normalization_repairs_split_and_absent_groups() {
        let base = InputPort {
            name: "source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        };
        let source = Node::new(NodeId::new(1), "source")
            .with_output("geometry_a", DataTypeId::GEOMETRY)
            .with_output("geometry_b", DataTypeId::GEOMETRY)
            .with_output("scalar", DataTypeId::SCALAR);
        let mut split = Node::new(NodeId::new(2), "variadic")
            .with_input("fixed", &[DataTypeId::GEOMETRY])
            .with_input("source", &[DataTypeId::GEOMETRY])
            .with_param("count", ParameterValue::Int(1));
        split.inputs.push(InputPort {
            name: "count".into(),
            accepted_types: vec![DataTypeId::SCALAR],
            is_param: true,
            is_variadic: false,
        });
        split.inputs.push(InputPort {
            name: "source_2".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: true,
        });
        let graph = Graph::new()
            .add_node(source.clone())
            .unwrap()
            .add_node(split)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                source.id,
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(1),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                source.id,
                OutputPortIndex(2),
                NodeId::new(2),
                InputPortIndex(2),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(3),
                source.id,
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(3),
            )
            .unwrap()
            .normalize_variadic_input_group(NodeId::new(2), 1, &base)
            .unwrap();
        let node = graph.node(NodeId::new(2)).unwrap();
        assert_eq!(
            node.inputs
                .iter()
                .map(|input| input.name.as_str())
                .collect::<Vec<_>>(),
            ["fixed", "source", "source_2", "source_3", "count"]
        );
        assert!(node.inputs[1..4].iter().all(|input| input.is_variadic));
        assert!(node.inputs[4].is_param);
        assert_eq!(
            graph.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(1)
        );
        assert_eq!(
            graph.edge(EdgeId::new(2)).unwrap().target_port,
            InputPortIndex(4)
        );
        assert_eq!(
            graph.edge(EdgeId::new(3)).unwrap().target_port,
            InputPortIndex(2)
        );

        let mut absent = Node::new(NodeId::new(3), "variadic")
            .with_input("fixed", &[DataTypeId::GEOMETRY])
            .with_param("count", ParameterValue::Int(1));
        absent.inputs.push(InputPort {
            name: "count".into(),
            accepted_types: vec![DataTypeId::SCALAR],
            is_param: true,
            is_variadic: false,
        });
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(absent)
            .unwrap()
            .add_edge(
                EdgeId::new(4),
                NodeId::new(1),
                OutputPortIndex(2),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap()
            .normalize_variadic_input_group(NodeId::new(3), 1, &base)
            .unwrap();
        let node = graph.node(NodeId::new(3)).unwrap();
        assert_eq!(
            node.inputs
                .iter()
                .map(|input| input.name.as_str())
                .collect::<Vec<_>>(),
            ["fixed", "source", "count"]
        );
        assert!(node.inputs[1].is_variadic);
        assert!(node.inputs[2].is_param);
        assert_eq!(
            graph.edge(EdgeId::new(4)).unwrap().target_port,
            InputPortIndex(2)
        );
    }

    #[test]
    fn exposed_param_port_participates_in_cycle_detection() {
        // a → b via a data edge, then b.out → a's exposed param must be
        // rejected as a cycle.
        let a = Node::new(NodeId::new(1), "test")
            .with_input("in", &[DataTypeId::FRAME_BUFFER])
            .with_output("out", DataTypeId::SCALAR)
            .with_param("radius", ParameterValue::Float(1.0));
        let b = Node::new(NodeId::new(2), "test")
            .with_input("in", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR);
        let g = Graph::new()
            .add_node(a)
            .unwrap()
            .add_node(b)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap()
            .expose_param_port(NodeId::new(1), "radius")
            .unwrap();
        assert!(matches!(
            g.add_edge(
                EdgeId::new(2),
                NodeId::new(2),
                OutputPortIndex(0),
                NodeId::new(1),
                InputPortIndex(1),
            ),
            Err(GraphError::CycleDetected { .. })
        ));
    }

    #[test]
    fn replace_node_prunes_orphaned_param_ports() {
        // Exposed radius port with an edge; the replacement node dropped
        // the radius parameter → port and edge are pruned, later edges
        // re-index.
        let source = Node::new(NodeId::new(1), "test")
            .with_output("a", DataTypeId::SCALAR)
            .with_output("b", DataTypeId::COLOR);
        let g = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(param_node(2))
            .unwrap()
            .expose_param_port(NodeId::new(2), "radius")
            .unwrap()
            .expose_param_port(NodeId::new(2), "tint")
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(2),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(2),
                NodeId::new(1),
                OutputPortIndex(1),
                NodeId::new(2),
                InputPortIndex(3),
            )
            .unwrap();

        let mut replacement = (**g.node(NodeId::new(2)).unwrap()).clone();
        replacement.parameters.retain(|p| p.key != "radius");
        let g = g.replace_node(Arc::new(replacement));

        let node = g.node(NodeId::new(2)).unwrap();
        assert!(node.param_port_index("radius").is_none(), "port pruned");
        assert_eq!(node.param_port_index("tint"), Some(InputPortIndex(2)));
        assert!(g.edge(EdgeId::new(1)).is_none(), "orphaned edge pruned");
        assert_eq!(
            g.edge(EdgeId::new(2)).unwrap().target_port,
            InputPortIndex(2),
            "tint edge re-indexed"
        );
    }

    #[test]
    fn param_port_survives_ron_roundtrip() {
        let g = Graph::new()
            .add_node(param_node(1))
            .unwrap()
            .expose_param_port(NodeId::new(1), "radius")
            .unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        let node = restored.node(NodeId::new(1)).unwrap();
        assert_eq!(node.param_port_index("radius"), Some(InputPortIndex(2)));
        assert!(node.inputs[2].is_param);
    }

    #[test]
    fn variadic_input_flag_is_serialized_and_defaults_for_legacy_ron() {
        let port = InputPort {
            name: "source".into(),
            accepted_types: vec![DataTypeId::GEOMETRY],
            is_param: false,
            is_variadic: false,
        };
        let current = ron::to_string(&port).unwrap();
        assert!(current.contains("is_variadic:false"));

        let legacy = current.replace(",is_variadic:false", "");
        let restored: InputPort = ron::from_str(&legacy).unwrap();
        assert!(!restored.is_variadic);
    }

    // ---- bypass -------------------------------------------------------------

    #[test]
    fn bypassable_requires_an_input_matching_an_output_type() {
        // 1-in/1-out with matching types.
        assert!(make_node(1).is_bypassable());

        // Pure generator: outputs but no inputs.
        let generator =
            Node::new(NodeId::new(2), "constant").with_output("out", DataTypeId::SCALAR);
        assert!(!generator.is_bypassable());

        // Inputs exist but none accepts the output type.
        let mismatched = Node::new(NodeId::new(3), "test")
            .with_input("in", &[DataTypeId::GEOMETRY])
            .with_output("out", DataTypeId::SCALAR);
        assert!(!mismatched.is_bypassable());

        // No outputs at all.
        let sink = Node::new(NodeId::new(4), "test").with_input("in", &[DataTypeId::SCALAR]);
        assert!(!sink.is_bypassable());
    }

    #[test]
    fn bypassable_requires_every_output_to_match() {
        // Both outputs have a type-matching non-parameter input.
        let both = Node::new(NodeId::new(1), "test")
            .with_input("s", &[DataTypeId::SCALAR])
            .with_input("v", &[DataTypeId::VEC2])
            .with_output("x", DataTypeId::SCALAR)
            .with_output("y", DataTypeId::VEC2);
        assert!(both.is_bypassable());

        // One matching input passes both same-type outputs through.
        let shared = Node::new(NodeId::new(2), "test")
            .with_input("s", &[DataTypeId::SCALAR])
            .with_output("x", DataTypeId::SCALAR)
            .with_output("y", DataTypeId::SCALAR);
        assert!(shared.is_bypassable());

        // Only the scalar output matches: the evaluator falls back to
        // normal processing (the Vec2 output has nothing to pass through),
        // so the node must not look bypassable in the UI.
        let partial = Node::new(NodeId::new(3), "test")
            .with_input("s", &[DataTypeId::SCALAR])
            .with_output("x", DataTypeId::SCALAR)
            .with_output("y", DataTypeId::VEC2);
        assert!(!partial.is_bypassable());
    }

    #[test]
    fn param_ports_do_not_make_a_node_bypassable() {
        // The only type-matching input is a parameter port: parameter drives
        // are stripped before processing and must not count as pass-through
        // sources.
        let node = Node::new(NodeId::new(1), "test")
            .with_output("out", DataTypeId::SCALAR)
            .with_param("value", ParameterValue::Float(1.0));
        let g = Graph::new()
            .add_node(node)
            .unwrap()
            .expose_param_port(NodeId::new(1), "value")
            .unwrap();
        let node = g.node(NodeId::new(1)).unwrap();
        assert!(node.inputs[0].is_param);
        assert_eq!(node.inputs[0].accepted_types, [DataTypeId::SCALAR]);
        assert!(!node.is_bypassable());
    }

    #[test]
    fn bypassed_flag_survives_ron_roundtrip() {
        let mut node = make_node(1);
        node.metadata.bypassed = true;
        let g = Graph::new().add_node(node).unwrap();
        let text = ron::to_string(&g).unwrap();
        let restored: Graph = ron::from_str(&text).unwrap();
        assert_eq!(g, restored);
        assert!(restored.node(NodeId::new(1)).unwrap().metadata.bypassed);
    }

    #[test]
    fn metadata_without_bypassed_field_deserializes_as_false() {
        // Documents saved before the bypassed field existed must load with
        // bypass off (additive serde(default) field).
        let text = ron::to_string(&Graph::new().add_node(make_node(1)).unwrap()).unwrap();
        let stripped = text.replace(",bypassed:false", "");
        assert_ne!(stripped, text, "test precondition: field was present");
        let restored: Graph = ron::from_str(&stripped).unwrap();
        assert!(!restored.node(NodeId::new(1)).unwrap().metadata.bypassed);
    }

    #[test]
    fn graph_adjacency_index_stays_consistent_across_all_mutations() {
        let n1 = NodeId::new(1);
        let n2 = NodeId::new(2);
        let n3 = NodeId::new(3);
        let e12 = EdgeId::new(10);
        let e23 = EdgeId::new(11);
        let e13 = EdgeId::new(12);

        let g = Graph::new()
            .add_node(make_node(1))
            .unwrap()
            .add_node(make_node(2))
            .unwrap()
            .add_node(make_node(3))
            .unwrap()
            .add_edge(e12, n1, OutputPortIndex(0), n2, InputPortIndex(0))
            .unwrap()
            .add_edge(e23, n2, OutputPortIndex(0), n3, InputPortIndex(0))
            .unwrap()
            .add_edge(e13, n1, OutputPortIndex(0), n3, InputPortIndex(0))
            .unwrap();

        let mut out1 = g.outputs_of(n1);
        out1.sort();
        assert_eq!(out1, vec![n2, n3]);
        let mut in3 = g.inputs_of(n3);
        in3.sort();
        assert_eq!(in3, vec![n1, n2]);

        // Removing an edge updates both indices while leaving the original
        // persistent snapshot untouched.
        let g_no_13 = g.clone().remove_edge(e13).unwrap();
        assert_eq!(g_no_13.outputs_of(n1), vec![n2]);
        assert_eq!(g_no_13.inputs_of(n3), vec![n2]);
        assert_eq!(g.outputs_of(n1).len(), 2, "original snapshot unchanged");

        // Removing a node removes all incident edges from neighbour indices.
        let g_no_2 = g.clone().remove_node(n2).unwrap();
        assert_eq!(g_no_2.outputs_of(n1), vec![n3]);
        assert_eq!(g_no_2.inputs_of(n3), vec![n1]);
        assert!(g_no_2.inputs_of(n2).is_empty());
        assert!(g_no_2.outputs_of(n2).is_empty());

        // Duplication with fresh ids populates the adjacency index on the copy.
        let (dup, id_map) = g.duplicate_with_fresh_ids();
        let mut dup_out1 = dup.outputs_of(id_map[&n1]);
        dup_out1.sort();
        let mut expected = vec![id_map[&n2], id_map[&n3]];
        expected.sort();
        assert_eq!(dup_out1, expected);

        // RON round-trip rebuilds the adjacency index via `from_parts`.
        let restored: Graph = ron::from_str(&ron::to_string(&g).unwrap()).unwrap();
        let mut r_in3 = restored.inputs_of(n3);
        r_in3.sort();
        assert_eq!(r_in3, vec![n1, n2]);
    }
}
