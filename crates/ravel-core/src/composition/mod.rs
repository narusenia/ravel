// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Layer-network Composition model (REQ-LAYER-001).
//!
//! Each timeline layer is a **shell** (generic properties: time placement,
//! built-in transform, opacity, blend mode, parenting, adjustment flag) plus
//! **one owned node network** (a [`Graph`]) that generates the layer's
//! appearance — the Houdini-style "one layer = one network" model. The old
//! `LayerSource` structural split is gone: layer "kinds" are merely creation
//! templates that stamp an initial network (REQ-LAYER-008).
//!
//! Compositions are stored in the document as
//! `imbl::HashMap<CompId, Arc<Composition>>`,
//! enabling structural sharing for undo.

pub mod asset;
pub mod compile;
pub mod graph_walk;
mod layer_ref_retype;
mod param_fold;
pub mod templates;
pub mod transform;
pub mod validate;

/// One shell-binding cycle [`Document::break_shell_bind_cycles`] found on
/// load: the layers it ran through, and how many bindings went with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellBindCycleNote {
    pub comp: CompId,
    /// The cycle, first layer repeated last.
    pub chain: Vec<LayerId>,
    /// How many shell bindings were dropped. **Zero when the cycle was left
    /// in place** — see [`exact`](Self::exact).
    pub cleared: usize,
    /// Whether every edge of the cycle is one the graph states exactly. A
    /// cycle that rests on an approximated edge is reported and **not**
    /// repaired: it may not be a cycle at all, and deleting a binding over a
    /// guess is the one failure this pass must not have.
    pub exact: bool,
}

pub use asset::{
    AssetKind, AssetMetadata, AssetPath, AudioStreamMetadata, ColorSpaceSource,
    MEDIA_ASSET_PARAM_KEY, MEDIA_TYPE_KEYS, MODEL_EXTENSIONS, MediaAssetEntry, expand_variables,
    is_model_path, name_from_path,
};

use crate::animation::channel::{AnimationChannel, ChannelSource};
use crate::eval::PathSegment;
use crate::exposed::ExposedParameters;
use crate::graph::{DynamicIdentifier, Graph, InputPort, Node, Parameter, PortSide};
use crate::id::{AssetId, CompId, DataTypeId, EdgeId, LayerId, NodeId, OutputPortIndex};
use crate::network;
use crate::registry::NodeRegistry;
use crate::types::{Color, FrameRate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

// ===========================================================================
// BlendMode (layer compositing)
// ===========================================================================

/// Compositing blend mode for a layer.
///
/// Distinct from [`crate::animation::blend::BlendMode`] which blends scalar
/// animation channel values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Overlay,
}

// ===========================================================================
// TrackMatte
// ===========================================================================

/// Track matte: the **target** layer carrying this field is cut out by
/// another layer's alpha or luminance. `layer` names the **source** (matte)
/// layer by id, so the link survives reordering.
///
/// A source that some composited layer uses as a matte does not composite
/// itself. A matte that cannot work — the source is missing, is the layer
/// itself, produces no frame, is an adjustment layer, or has a matte of its
/// own (which rules out cycles and chains) — is evaluated as **no matte**,
/// never as an error. The source's mute / solo state does not matter: a
/// hidden layer still works as a matte. See
/// [`Composition::track_matte_of`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMatte {
    /// Layer providing the matte.
    pub layer: LayerId,
    /// Matte channel interpretation.
    pub kind: TrackMatteKind,
}

/// How the matte layer's pixels are interpreted.
///
/// `Alpha` keeps the target where the source is opaque; `Luma` where it is
/// bright (Rec.709 luma of the straight colour times the source alpha). The
/// `*Inverted` kinds keep the complement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackMatteKind {
    Alpha,
    Luma,
    AlphaInverted,
    LumaInverted,
}

impl TrackMatteKind {
    /// Every kind, in the order a picker lists them.
    pub const ALL: [TrackMatteKind; 4] = [
        TrackMatteKind::Alpha,
        TrackMatteKind::AlphaInverted,
        TrackMatteKind::Luma,
        TrackMatteKind::LumaInverted,
    ];
}

// ===========================================================================
// LayerTransform
// ===========================================================================

/// Built-in transform properties on a layer, each an independently
/// animatable channel.
///
/// Vec2 properties are stored as `[AnimationChannel; 2]` (x, y components)
/// since [`AnimationChannel`] evaluates to `f32`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerTransform {
    pub anchor_point: [AnimationChannel; 2],
    pub position: [AnimationChannel; 2],
    pub scale: [AnimationChannel; 2],
    pub rotation: AnimationChannel,
}

impl Default for LayerTransform {
    fn default() -> Self {
        Self {
            anchor_point: [
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
            ],
            position: [
                AnimationChannel::constant(0.0),
                AnimationChannel::constant(0.0),
            ],
            scale: [
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ],
            rotation: AnimationChannel::constant(0.0),
        }
    }
}

// ===========================================================================
// AudioSource
// ===========================================================================

/// Audio source owned by a layer shell.
///
/// The same shell can describe an audio-only layer (a network without a
/// `frame` output) or the explicit audio stream paired with a video layer.
/// Timing comes exclusively from the owning [`Layer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioSource {
    /// The asset this source plays — a key of [`Document::media_assets`].
    ///
    /// [`AssetId::UNSET`] means the shell has an audio source but no asset
    /// behind it yet (the `audio` layer template's starting state), and so does
    /// an id the table no longer holds; both are silent rather than an error.
    ///
    /// `default` because the field arrived after format v4, and because
    /// [`AssetId`]'s deserializer also accepts the **pre-v9 display string** a
    /// v8 document stored here — that is what lets such a document load at all
    /// (see [`asset_legacy`]).
    #[serde(default)]
    pub asset_id: AssetId,
    /// Audio stream number inside the media container.
    #[serde(default)]
    pub stream_index: usize,
    /// Linear gain (0.0 and above), evaluated in layer-local frames.
    #[serde(default = "default_audio_gain")]
    pub gain: AnimationChannel,
    #[serde(default)]
    pub fade_in_frames: u64,
    #[serde(default)]
    pub fade_out_frames: u64,
    /// Mute only this audio source, independently of [`Layer::muted`].
    #[serde(default)]
    pub audio_muted: bool,
}

fn default_audio_gain() -> AnimationChannel {
    AnimationChannel::constant(1.0)
}

impl Default for AudioSource {
    fn default() -> Self {
        Self {
            asset_id: AssetId::UNSET,
            stream_index: 0,
            gain: default_audio_gain(),
            fade_in_frames: 0,
            fade_out_frames: 0,
            audio_muted: false,
        }
    }
}

impl AudioSource {
    pub fn new(asset_id: AssetId, stream_index: usize) -> Self {
        Self {
            asset_id,
            stream_index,
            ..Self::default()
        }
    }
}

// ===========================================================================
// Layer
// ===========================================================================

/// A channel-carrying property of the layer shell, as the Timeline and the
/// edit layer name it. Components are listed in order (`X`, `Y` for the
/// two-component ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellProperty {
    AnchorPoint,
    Position,
    Scale,
    Rotation,
    Opacity,
    AudioGain,
    TimeRemap,
}

impl ShellProperty {
    /// Every shell property that carries one or more [`AnimationChannel`]s, in
    /// canonical order.
    pub const ALL: [ShellProperty; 7] = [
        Self::AnchorPoint,
        Self::Position,
        Self::Scale,
        Self::Rotation,
        Self::Opacity,
        Self::AudioGain,
        Self::TimeRemap,
    ];

    /// Number of channel slots this property carries when present.
    pub const fn component_count(self) -> usize {
        match self {
            Self::AnchorPoint | Self::Position | Self::Scale => 2,
            Self::Rotation | Self::Opacity | Self::AudioGain | Self::TimeRemap => 1,
        }
    }
}

macro_rules! shell_channel_borrow_ref {
    ($expr:expr) => {
        &$expr
    };
}

macro_rules! shell_channel_borrow_mut {
    ($expr:expr) => {
        &mut $expr
    };
}

/// Single source of truth for every [`AnimationChannel`] on a [`Layer`] shell.
///
/// Destructures [`Layer`] and [`LayerTransform`] exhaustively so adding a field
/// to either struct fails compilation here until it is either wired into the
/// shell channel list or explicitly marked non-channel. Both `&self` and
/// `&mut self` enumeration and indexed lookup delegate through this macro.
macro_rules! for_each_shell_channel {
    ($layer:expr, $iter:ident, $as_ref:ident, $borrow:ident, $visit:expr) => {{
        let Layer {
            id: _,
            name: _,
            network: _,
            start_frame: _,
            in_frame: _,
            out_frame: _,
            audio,
            transform:
                LayerTransform {
                    anchor_point,
                    position,
                    scale,
                    rotation,
                },
            opacity,
            blend_mode: _,
            adjustment: _,
            solo: _,
            muted: _,
            locked: _,
            parent: _,
            time_remap,
            track_matte: _,
        } = $layer;
        let mut visit = $visit;
        for (i, ch) in anchor_point.$iter().enumerate() {
            visit(ShellProperty::AnchorPoint, i, ch);
        }
        for (i, ch) in position.$iter().enumerate() {
            visit(ShellProperty::Position, i, ch);
        }
        for (i, ch) in scale.$iter().enumerate() {
            visit(ShellProperty::Scale, i, ch);
        }
        visit(ShellProperty::Rotation, 0, rotation);
        visit(ShellProperty::Opacity, 0, opacity);
        if let Some(audio) = audio.$as_ref() {
            visit(ShellProperty::AudioGain, 0, $borrow!(audio.gain));
        }
        if let Some(time_remap) = time_remap.$as_ref() {
            visit(ShellProperty::TimeRemap, 0, time_remap);
        }
    }};
}

/// A single layer within a [`Composition`]: a shell plus one owned network.
///
/// Layers are ordered bottom-to-top in the composition's `layers` vector
/// (index 0 = bottommost, rendered first).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    /// The layer's owned node network (REQ-LAYER-009). Expected to contain
    /// one `net.in` and one `net.out` node (see [`crate::network`]).
    pub network: Graph,
    /// Position on the composition timeline (can be negative).
    pub start_frame: i64,
    /// Source-local display start frame.
    pub in_frame: u64,
    /// Source-local display end frame (half-open: `[in, out)`).
    pub out_frame: u64,
    /// Explicit audio carried by the shell. Missing in older format-v4 files.
    #[serde(default)]
    pub audio: Option<AudioSource>,
    pub transform: LayerTransform,
    pub opacity: AnimationChannel,
    pub blend_mode: BlendMode,
    /// Adjustment layer: the network receives the composited lower stack on
    /// its `net.in` `source` port and the result replaces the background
    /// (REQ-LAYER-010).
    pub adjustment: bool,
    pub solo: bool,
    pub muted: bool,
    pub locked: bool,
    /// Parent layer for transform inheritance (P/R/S only; not opacity/blend).
    pub parent: Option<LayerId>,
    /// Time remap: maps the layer's local output frame to the local source
    /// frame its network is evaluated at (continuous, in frames; clamped to
    /// `[in_frame, out_frame - 1]`). Only the network is retimed — transform,
    /// opacity and blend keys stay on the output timeline. Audio is not
    /// remapped (limitation).
    pub time_remap: Option<AnimationChannel>,
    /// Reserved for v2 track mattes (never evaluated yet).
    pub track_matte: Option<TrackMatte>,
}

impl Layer {
    /// Turn the adjustment flag on or off. Turning it on gives the network's
    /// In node the `source` port the lower stack arrives on; turning it off
    /// leaves the port, which then reads transparent. Turning it on also wires
    /// `source` into an Out `frame` that nothing feeds, so the layer passes
    /// the stack through instead of replacing it with a transparent frame.
    pub fn set_adjustment(&mut self, adjustment: bool) {
        self.adjustment = adjustment;
        self.network = append_missing_in_ports(&self.network, adjustment);
        if adjustment {
            self.network = wire_source_to_unfed_frame(&self.network);
        }
    }

    pub fn new(id: LayerId, name: impl Into<String>, network: Graph) -> Self {
        Self {
            id,
            name: name.into(),
            network,
            start_frame: 0,
            in_frame: 0,
            out_frame: 0,
            audio: None,
            transform: LayerTransform::default(),
            opacity: AnimationChannel::constant(1.0),
            blend_mode: BlendMode::default(),
            adjustment: false,
            solo: false,
            muted: false,
            locked: false,
            parent: None,
            time_remap: None,
            track_matte: None,
        }
    }

    /// Deep-copy this layer with a fresh layer id and fresh ids throughout
    /// its owned graph hierarchy. Shell node-output bindings are remapped to
    /// the duplicated network; every other shell field is preserved.
    pub fn duplicate_with_fresh_ids(&self, id: LayerId) -> Self {
        let (network, id_map) = self.network.duplicate_with_fresh_ids();
        let mut duplicate = self.clone();
        duplicate.id = id;
        duplicate.network = network;
        for channel in duplicate.shell_channels_mut() {
            remap_layer_channel_node_outputs(channel, &id_map);
        }
        duplicate
    }

    /// Every shell field that carries an [`AnimationChannel`] — the transform,
    /// the opacity, the audio gain, the time remap.
    ///
    /// The shell is the half of a layer that is *not* the network, so this is
    /// the complete list of places a `ChannelSource::NodeOutput` binding
    /// (REQ-LAYER-004) can sit. Three callers ask it: duplication remaps the
    /// bindings, [`validate::validate_shell_bind_cycles`] reads them as graph
    /// edges, and the load-time repair clears the ones that close a cycle. A
    /// shell field added to one list and not the others is a binding that
    /// duplicates but never validates — see
    /// `shell_channel_lists_cover_the_same_fields`, which is what keeps the
    /// `&self` and `&mut self` spellings below in step.
    pub fn shell_channels(&self) -> Vec<&AnimationChannel> {
        let mut out: Vec<&AnimationChannel> = Vec::with_capacity(10);
        for_each_shell_channel!(self, iter, as_ref, shell_channel_borrow_ref, |_, _, ch| {
            out.push(ch);
        });
        out
    }

    /// [`shell_channels`](Self::shell_channels) for a writer. Generated from
    /// the same single definition as [`Self::shell_channels`].
    pub fn shell_channels_mut(&mut self) -> Vec<&mut AnimationChannel> {
        let mut out: Vec<&mut AnimationChannel> = Vec::with_capacity(10);
        for_each_shell_channel!(
            self,
            iter_mut,
            as_mut,
            shell_channel_borrow_mut,
            |_, _, ch| {
                out.push(ch);
            }
        );
        out
    }

    /// The nodes of this layer's own network that drive a **shell** field
    /// (REQ-LAYER-004) — the layer-level twin of
    /// [`Node::parameter_sources`], read through the same collector so a
    /// binding nested in a [`ChannelSource::Blend`] counts for both.
    pub fn shell_parameter_sources(&self) -> Vec<(NodeId, OutputPortIndex)> {
        let mut sources = Vec::new();
        for channel in self.shell_channels() {
            crate::graph::collect_channel_sources(&channel.source, &mut sources);
        }
        sources
    }

    /// Replace every shell `ChannelSource::NodeOutput` with the constant the
    /// binding currently evaluates to, and answer how many were replaced.
    ///
    /// [`ChannelSource::DEFAULT_VALUE`] is not an arbitrary fallback: a shell
    /// channel is sampled by [`crate::composition::transform::world_matrix`]
    /// and by `layer.info` through the plain [`ChannelSource::evaluate`],
    /// which answers `NodeOutput` with exactly that. So dropping the binding
    /// changes no rendered pixel — which is what makes it safe for the
    /// load-time repair to do without asking.
    pub(crate) fn clear_shell_bindings(
        &mut self,
        drop: &std::collections::HashSet<(NodeId, OutputPortIndex)>,
    ) -> usize {
        fn clear(
            source: &mut ChannelSource,
            drop: &std::collections::HashSet<(NodeId, OutputPortIndex)>,
            cleared: &mut usize,
        ) {
            match source {
                ChannelSource::NodeOutput(node, port) if drop.contains(&(*node, *port)) => {
                    *source = ChannelSource::Constant(ChannelSource::DEFAULT_VALUE);
                    *cleared += 1;
                }
                ChannelSource::Blend(a, b, _, _) => {
                    clear(a, drop, cleared);
                    clear(b, drop, cleared);
                }
                ChannelSource::NodeOutput(_, _)
                | ChannelSource::Constant(_)
                | ChannelSource::Keyframes(_)
                | ChannelSource::Expression(_)
                | ChannelSource::AudioReactive(_) => {}
            }
        }
        let mut cleared = 0;
        for channel in self.shell_channels_mut() {
            clear(&mut channel.source, drop, &mut cleared);
        }
        cleared
    }

    /// The layer-local frame a composition frame maps to:
    /// `comp_frame - start_frame + in_frame`, clamped at zero
    /// (REQ-LAYER-006). Channel evaluation, keyframe display and keyframe
    /// writes all go through this one formula.
    pub fn local_frame(&self, comp_frame: u64) -> u64 {
        (comp_frame as i64 - self.start_frame + self.in_frame as i64).max(0) as u64
    }

    /// The layer-local frame of `comp_frame` **while the layer is on screen**,
    /// or `None` outside its display interval `[in_frame, out_frame)`.
    ///
    /// Use this, not [`local_frame`](Self::local_frame), to ask whether a
    /// composition frame falls inside the layer. `local_frame` clamps at zero
    /// because channel sampling wants a frame index whatever happens, and that
    /// clamp makes every frame before `start_frame` read back as `in_frame`
    /// itself — which passes an `>= in_frame` interval test for a layer that
    /// has not started. The compositing chain answers the question on the
    /// unclamped value, so anything deciding "is this layer showing" has to
    /// agree with it.
    pub fn displayed_local_frame(&self, comp_frame: u64) -> Option<u64> {
        self.displayed_local_frame_signed(comp_frame as i64)
            .map(|local| local as u64)
    }

    /// [`displayed_local_frame`](Self::displayed_local_frame) for a
    /// composition frame that may be **negative**.
    ///
    /// `start_frame` is signed, so a layer can begin before composition frame
    /// 0 and a cross-layer reference mapped back into composition time can
    /// land there while still falling inside the target's interval. Clamping
    /// the composition frame at zero first would answer "not showing" for a
    /// layer that is.
    pub fn displayed_local_frame_signed(&self, comp_frame: i64) -> Option<i64> {
        let local = comp_frame - self.start_frame + self.in_frame as i64;
        (local >= self.in_frame as i64 && local < self.out_frame as i64).then_some(local)
    }

    /// The local frame `target` is showing while **this** layer sits at its
    /// own local frame `local`: back out to composition time, then into the
    /// target's local time (REQ-LAYER-006). `None` when `target` is outside
    /// its display interval `[in_frame, out_frame)` at that moment.
    ///
    /// Every cross-layer node asks exactly this — `layer.ref` evaluates the
    /// target's network at it, `layer.info` reads the target's shell at it —
    /// and the round trip is here once because two copies of it drift: the
    /// two nodes would then disagree about which frame of the same layer they
    /// are looking at.
    pub fn retimed_local_frame(&self, target: &Layer, local: u64) -> Option<i64> {
        target.displayed_local_frame_signed(self.comp_frame(local as i64))
    }

    /// The composition frame this layer's local frame `local` sits at — the
    /// inverse of [`local_frame`](Self::local_frame), unclamped.
    ///
    /// Separate from [`retimed_local_frame`](Self::retimed_local_frame)
    /// because a caller sometimes wants the composition time itself rather
    /// than another layer's local time: `world_matrix` folds in a parent
    /// chain and derives **each** ancestor's own local frame from the
    /// composition frame, so a node reading it from inside a layer network
    /// has to convert back out first.
    pub fn comp_frame(&self, local: i64) -> i64 {
        local + self.start_frame - self.in_frame as i64
    }

    /// [`local_frame`](Self::local_frame) for a continuous composition frame.
    ///
    /// Channel evaluation samples between integer frames (motion blur, time
    /// remapping), so the shell's compositing chain maps a fractional
    /// composition frame onto a fractional layer-local one. Keyframe display
    /// and keyframe writes keep using the integer form: they address
    /// keyframes, which only ever sit on the frame grid.
    pub fn local_frame_continuous(&self, comp_frame: f64) -> f64 {
        (comp_frame - self.start_frame as f64 + self.in_frame as f64).max(0.0)
    }

    /// The composition frame a layer-local keyframe is displayed at
    /// (`local - in + start`; negative when the key sits before `in`).
    pub fn comp_frame_for_key(&self, local_frame: u64) -> i64 {
        local_frame as i64 - self.in_frame as i64 + self.start_frame
    }

    /// The inverse of [`comp_frame_for_key`](Self::comp_frame_for_key): the
    /// layer-local frame a key written at composition frame `comp_frame`
    /// lands on. `None` before `start_frame`, where the layer has not begun.
    ///
    /// Not [`local_frame`](Self::local_frame): that clamps at zero, so a frame
    /// before the layer would silently land on `in_frame`.
    pub fn key_frame_for_comp(&self, comp_frame: u64) -> Option<u64> {
        let comp_frame = i64::try_from(comp_frame).ok()?;
        let offset = u64::try_from(comp_frame.checked_sub(self.start_frame)?).ok()?;
        offset.checked_add(self.in_frame)
    }

    /// Read-only counterpart of [`Self::shell_channel_mut`], backed by the same
    /// single shell-channel definition.
    pub fn shell_channel(
        &self,
        property: ShellProperty,
        component: usize,
    ) -> Option<&AnimationChannel> {
        let mut found = None;
        for_each_shell_channel!(self, iter, as_ref, shell_channel_borrow_ref, |p, i, ch| {
            if p == property && i == component {
                found = Some(ch);
            }
        });
        found
    }

    /// The channel `property`'s `component` names, `None` when the layer has
    /// no such channel (no audio, no time remap) or the component is out of
    /// range. The one place a shell property resolves to a channel, shared by
    /// the Timeline's keyframe editing and the edit layer.
    pub fn shell_channel_mut(
        &mut self,
        property: ShellProperty,
        component: usize,
    ) -> Option<&mut AnimationChannel> {
        let mut found = None;
        for_each_shell_channel!(
            self,
            iter_mut,
            as_mut,
            shell_channel_borrow_mut,
            |p, i, ch| {
                if p == property && i == component {
                    found = Some(ch);
                }
            }
        );
        found
    }

    /// Duration of the visible portion in frames.
    pub fn duration(&self) -> u64 {
        self.out_frame.saturating_sub(self.in_frame)
    }

    /// End frame on the composition timeline.
    pub fn end_frame(&self) -> i64 {
        self.start_frame + self.duration() as i64
    }

    /// Whether the network exposes a `frame` output for the shell's
    /// compositing chain. Layers without one are "null" layers: they never
    /// join the merge chain and are consumed only via Layer Ref
    /// (REQ-LAYER-005).
    pub fn has_frame_output(&self) -> bool {
        crate::network::find_out_node(&self.network)
            .and_then(|out| crate::network::frame_port_index(out))
            .is_some()
    }

    pub fn with_time(mut self, start: i64, in_frame: u64, out_frame: u64) -> Self {
        self.start_frame = start;
        self.in_frame = in_frame;
        self.out_frame = out_frame;
        self
    }

    pub fn with_blend_mode(mut self, mode: BlendMode) -> Self {
        self.blend_mode = mode;
        self
    }

    pub fn with_parent(mut self, parent: LayerId) -> Self {
        self.parent = Some(parent);
        self
    }
}

fn remap_layer_channel_node_outputs(
    channel: &mut AnimationChannel,
    id_map: &HashMap<NodeId, NodeId>,
) {
    fn remap(source: &mut ChannelSource, id_map: &HashMap<NodeId, NodeId>) {
        match source {
            ChannelSource::NodeOutput(node, _) => {
                if let Some(duplicate) = id_map.get(node) {
                    *node = *duplicate;
                }
            }
            ChannelSource::Blend(a, b, _, _) => {
                remap(a, id_map);
                remap(b, id_map);
            }
            ChannelSource::Constant(_)
            | ChannelSource::Keyframes(_)
            | ChannelSource::Expression(_)
            | ChannelSource::AudioReactive(_) => {}
        }
    }
    remap(&mut channel.source, id_map);
}

// ===========================================================================
// Guides
// ===========================================================================

/// Which way a [`Guide`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GuideAxis {
    /// A vertical line, positioned along composition x.
    Vertical,
    /// A horizontal line, positioned along composition y.
    Horizontal,
}

/// A user-placed alignment line, in composition coordinates.
///
/// Owned by the [`Composition`] rather than by a layer or a network: a guide is
/// a working mark on the frame, and every layer in the composition is aligned
/// against the same one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub axis: GuideAxis,
    /// Composition x for a [`GuideAxis::Vertical`] guide, y for a horizontal
    /// one.
    pub position: f32,
}

impl Guide {
    pub fn vertical(position: f32) -> Self {
        Self {
            axis: GuideAxis::Vertical,
            position,
        }
    }

    pub fn horizontal(position: f32) -> Self {
        Self {
            axis: GuideAxis::Horizontal,
            position,
        }
    }
}

// ===========================================================================
// Composition
// ===========================================================================

/// The Timeline row number of the layer at `index` of a `layers` vector of
/// length `total`: **row 1 is the topmost layer**.
///
/// `layers` is bottom-most first (the compositing order) while the Timeline
/// draws the last element in its first row, so the two run opposite ways.
/// Everything that shows a layer *number* — the reference pickers' labels,
/// `layer.info`'s `index` port — converts here, once: a caller doing its own
/// arithmetic is a caller that can get the direction wrong, and then the
/// number a node emits disagrees with the number the Timeline draws.
pub fn timeline_row(index: usize, total: usize) -> usize {
    total.saturating_sub(index)
}

/// Ordered, structurally shared stack of [`Arc<Layer>`] with an O(1)
/// [`LayerId`] index and a cached count of soloed layers.
///
/// Serializes and deserializes identically to a plain sequence of [`Layer`]s so
/// `.ravprj` files stay wire-compatible while every lookup (`get_by_id`,
/// `position_of`, `has_solo`) stays O(1) without linearly scanning the stack.
#[derive(Clone, Debug, Default)]
pub struct LayerStack {
    items: imbl::Vector<Arc<Layer>>,
    index: imbl::HashMap<LayerId, usize>,
    solo_count: usize,
}

#[cfg(test)]
thread_local! {
    static LAYER_STACK_ITER_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl LayerStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Layer> {
        self.items.get(index).map(Arc::as_ref)
    }

    pub fn get_arc(&self, index: usize) -> Option<&Arc<Layer>> {
        self.items.get(index)
    }

    pub fn first(&self) -> Option<&Layer> {
        self.items.front().map(Arc::as_ref)
    }

    pub fn front(&self) -> Option<&Layer> {
        self.first()
    }

    pub fn head(&self) -> Option<&Layer> {
        self.first()
    }

    pub fn last(&self) -> Option<&Layer> {
        self.items.back().map(Arc::as_ref)
    }

    pub fn back(&self) -> Option<&Layer> {
        self.last()
    }

    /// O(1) lookup by [`LayerId`].
    pub fn get_by_id(&self, id: LayerId) -> Option<&Arc<Layer>> {
        let &pos = self.index.get(&id)?;
        self.items.get(pos)
    }

    /// O(1) index lookup by [`LayerId`].
    pub fn position_of(&self, id: LayerId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    /// O(1) membership check by [`LayerId`].
    pub fn contains_id(&self, id: LayerId) -> bool {
        self.index.contains_key(&id)
    }

    /// O(1) check whether any layer in the stack is soloed.
    pub fn has_solo(&self) -> bool {
        self.solo_count > 0
    }

    /// Number of soloed layers in the stack.
    pub fn solo_count(&self) -> usize {
        self.solo_count
    }

    /// O(1) structural-sharing identity check against another stack.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        self.items.ptr_eq(&other.items)
    }

    /// Iterate layers bottom-to-top as `&Layer`.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Layer> + ExactSizeIterator + '_ {
        #[cfg(test)]
        {
            self.items.iter().map(|arc| {
                LAYER_STACK_ITER_STEPS.with(|c| c.set(c.get() + 1));
                arc.as_ref()
            })
        }
        #[cfg(not(test))]
        {
            self.items.iter().map(Arc::as_ref)
        }
    }

    /// Iterate shared [`Arc<Layer>`] handles bottom-to-top.
    pub fn iter_arcs(
        &self,
    ) -> impl DoubleEndedIterator<Item = &Arc<Layer>> + ExactSizeIterator + '_ {
        self.items.iter()
    }

    pub fn push_back(&mut self, layer: impl Into<Arc<Layer>>) {
        let layer: Arc<Layer> = layer.into();
        let pos = self.items.len();
        if layer.solo {
            self.solo_count += 1;
        }
        self.index.entry(layer.id).or_insert(pos);
        self.items.push_back(layer);
    }

    pub fn insert(&mut self, index: usize, layer: impl Into<Arc<Layer>>) {
        let layer: Arc<Layer> = layer.into();
        if layer.solo {
            self.solo_count += 1;
        }
        self.items.insert(index, layer);
        self.rebuild_index();
    }

    pub fn set(&mut self, index: usize, layer: impl Into<Arc<Layer>>) -> Arc<Layer> {
        let layer: Arc<Layer> = layer.into();
        let new_id = layer.id;
        let new_solo = layer.solo;
        let old = self.items.set(index, layer);
        if old.solo {
            self.solo_count -= 1;
        }
        if new_solo {
            self.solo_count += 1;
        }
        if old.id != new_id {
            self.rebuild_index();
        }
        old
    }

    pub fn remove(&mut self, index: usize) -> Arc<Layer> {
        let removed = self.items.remove(index);
        if removed.solo {
            self.solo_count -= 1;
        }
        self.rebuild_index();
        removed
    }

    pub fn retain(&mut self, mut f: impl FnMut(&Layer) -> bool) {
        self.items.retain(|l| f(l));
        self.rebuild_index_and_solo();
    }

    /// Update the layer at `index` in place via copy-on-write (`Arc::make_mut`),
    /// keeping the id index and solo count consistent.
    pub fn update_at(&mut self, index: usize, f: impl FnOnce(&mut Layer)) {
        let arc = &mut self.items[index];
        let old_id = arc.id;
        let old_solo = arc.solo;
        let layer = Arc::make_mut(arc);
        f(layer);
        let new_id = layer.id;
        let new_solo = layer.solo;
        if old_solo != new_solo {
            if old_solo {
                self.solo_count -= 1;
            } else {
                self.solo_count += 1;
            }
        }
        if old_id != new_id {
            self.rebuild_index();
        }
    }

    /// Update every layer in place via copy-on-write (`Arc::make_mut`), keeping
    /// the id index and solo count consistent.
    pub fn update_all(&mut self, mut f: impl FnMut(&mut Layer)) {
        let mut ids_changed = false;
        let mut solo_count = 0usize;
        for arc in self.items.iter_mut() {
            let old_id = arc.id;
            let layer = Arc::make_mut(arc);
            f(layer);
            if layer.id != old_id {
                ids_changed = true;
            }
            if layer.solo {
                solo_count += 1;
            }
        }
        self.solo_count = solo_count;
        if ids_changed {
            self.rebuild_index();
        }
    }

    fn rebuild_index(&mut self) {
        let mut index = imbl::HashMap::new();
        for (pos, layer) in self.items.iter().enumerate() {
            index.entry(layer.id).or_insert(pos);
        }
        self.index = index;
    }

    fn rebuild_index_and_solo(&mut self) {
        let mut index = imbl::HashMap::new();
        let mut solo_count = 0usize;
        for (pos, layer) in self.items.iter().enumerate() {
            index.entry(layer.id).or_insert(pos);
            if layer.solo {
                solo_count += 1;
            }
        }
        self.index = index;
        self.solo_count = solo_count;
    }
}

impl PartialEq for LayerStack {
    fn eq(&self, other: &Self) -> bool {
        if self.items.ptr_eq(&other.items) {
            return true;
        }
        self.items.len() == other.items.len()
            && self
                .items
                .iter()
                .zip(other.items.iter())
                .all(|(a, b)| Arc::ptr_eq(a, b) || a.as_ref() == b.as_ref())
    }
}

impl std::ops::Index<usize> for LayerStack {
    type Output = Layer;

    fn index(&self, index: usize) -> &Self::Output {
        self.items[index].as_ref()
    }
}

impl From<Vec<Layer>> for LayerStack {
    fn from(layers: Vec<Layer>) -> Self {
        layers.into_iter().collect()
    }
}

impl FromIterator<Layer> for LayerStack {
    fn from_iter<T: IntoIterator<Item = Layer>>(iter: T) -> Self {
        let mut stack = Self::new();
        for layer in iter {
            stack.push_back(layer);
        }
        stack
    }
}

impl FromIterator<Arc<Layer>> for LayerStack {
    fn from_iter<T: IntoIterator<Item = Arc<Layer>>>(iter: T) -> Self {
        let mut stack = Self::new();
        for layer in iter {
            stack.push_back(layer);
        }
        stack
    }
}

impl<'a> IntoIterator for &'a LayerStack {
    type Item = &'a Layer;
    type IntoIter = std::iter::Map<
        imbl::vector::Iter<'a, Arc<Layer>, imbl::shared_ptr::DefaultSharedPtr>,
        fn(&'a Arc<Layer>) -> &'a Layer,
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn deref_arc(arc: &Arc<Layer>) -> &Layer {
            arc.as_ref()
        }
        self.items.iter().map(deref_arc)
    }
}

impl IntoIterator for LayerStack {
    type Item = Arc<Layer>;
    type IntoIter = imbl::vector::ConsumingIter<Arc<Layer>, imbl::shared_ptr::DefaultSharedPtr>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl Serialize for LayerStack {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.items.len()))?;
        for layer in self.items.iter() {
            seq.serialize_element(layer.as_ref())?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for LayerStack {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Vec::<Layer>::deserialize(deserializer)?;
        Ok(raw.into_iter().collect())
    }
}

/// An AE-style composition: an ordered stack of layers with shared
/// resolution, frame rate, and duration.
///
/// Layers are ordered bottom-to-top: index 0 is composited first (bottom).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Composition {
    pub id: CompId,
    pub name: String,
    pub resolution: (u32, u32),
    pub frame_rate: FrameRate,
    pub duration_frames: u64,
    pub layers: LayerStack,
    pub background_color: Color,
    /// User-placed alignment lines, in the order they were created.
    ///
    /// An additive field with a `serde` default, so an archive written before
    /// guides existed still loads and the `.ravprj` format version stays where
    /// it is — the same treatment `Layer.audio` had.
    #[serde(default)]
    pub guides: Vec<Guide>,
}

impl Composition {
    pub fn new(
        id: CompId,
        name: impl Into<String>,
        resolution: (u32, u32),
        frame_rate: FrameRate,
        duration_frames: u64,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            resolution,
            frame_rate,
            duration_frames,
            layers: LayerStack::new(),
            background_color: Color::BLACK,
            guides: Vec::new(),
        }
    }

    pub fn add_layer(mut self, layer: Layer) -> Self {
        self.layers.push_back(layer);
        self
    }

    pub fn insert_layer(mut self, index: usize, layer: Layer) -> Self {
        self.layers.insert(index, layer);
        self
    }

    /// Remove the layer and unparent everything that pointed at it.
    ///
    /// A child left holding the removed id would name a layer the composition
    /// no longer has — exactly the dangling reference [`Document::validate`]
    /// reports, and a chain [`Self::ancestors`] would silently cut short.
    /// Deleting a parent therefore promotes its children to the composition
    /// root, which is the same state the Parent picker's "no parent" option
    /// produces. Grandchildren keep their own parent: only the link to the
    /// removed layer is gone.
    pub fn remove_layer(mut self, id: LayerId) -> Self {
        self.layers.retain(|l| l.id != id);
        for index in 0..self.layers.len() {
            if self.layers[index].parent != Some(id) {
                continue;
            }
            let mut orphan = self.layers[index].clone();
            orphan.parent = None;
            self.layers.set(index, orphan);
        }
        self
    }

    pub fn get_layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get_by_id(id).map(Arc::as_ref)
    }

    /// O(1) lookup returning the shared [`Arc<Layer>`].
    pub fn get_layer_arc(&self, id: LayerId) -> Option<&Arc<Layer>> {
        self.layers.get_by_id(id)
    }

    /// O(1) index of `id` in `self.layers`.
    pub fn layer_index(&self, id: LayerId) -> Option<usize> {
        self.layers.position_of(id)
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Whether `layer` takes part in the composite: a muted layer does not,
    /// and once **any** layer is soloed the ones that are not drop out.
    ///
    /// The one authority on that rule. The compositor's solo/mute pre-pass
    /// (`compile::compile_composition`) asks this, and so does anything that
    /// has to agree with what is on screen — the Viewer's hit test picks
    /// shapes out of layers, and picking one the composite left out would
    /// select something invisible. Two copies of this rule would mean a
    /// future where only one of them is fixed.
    ///
    /// Time placement is deliberately **not** part of it, exactly as it is
    /// not part of the pre-pass: a layer outside the playhead's range still
    /// composites, and the shell decides what that contributes.
    pub fn composites(&self, layer: &Layer) -> bool {
        !layer.muted && (layer.solo || !self.layers.has_solo())
    }

    /// The matte that really applies to `layer`: the source layer and the
    /// kind, or `None` when the layer has no matte or the one it has cannot
    /// work (see [`TrackMatte`]). The one authority on that rule: the
    /// compiler wires the matte stage from it and the UI offers candidates by
    /// it, so what is drawn and what is offered cannot disagree.
    pub fn track_matte_of(&self, layer: &Layer) -> Option<(&Layer, TrackMatteKind)> {
        let matte = layer.track_matte?;
        let source = self.get_layer(matte.layer)?;
        let usable = source.id != layer.id
            && layer.has_frame_output()
            && source.has_frame_output()
            && !layer.adjustment
            && !source.adjustment
            // The target must composite; the source need not (a hidden layer
            // still works as a matte, as in After Effects).
            && self.composites(layer)
            // A layer with a matte of its own cannot be a source. One rule
            // removes every cycle (A↔B, A→B→C→A) and every chain (A→B→C:
            // A's matte is unusable, B composites normally).
            && source.track_matte.is_none();
        usable.then_some((source, matte.kind))
    }

    /// The ids of the layers some layer really uses as its matte; these
    /// take no part in the composite themselves.
    pub fn matte_sources(&self) -> std::collections::HashSet<LayerId> {
        self.layers
            .iter()
            .filter_map(|l| self.track_matte_of(l))
            .map(|(source, _)| source.id)
            .collect()
    }

    /// Whether choosing `source` as `layer`'s matte would work, i.e. whether
    /// a picker should list it: another layer of this composition that
    /// produces a frame, is not an adjustment layer, and has no matte of its
    /// own (the rule [`track_matte_of`](Self::track_matte_of) applies).
    pub fn can_be_matte_of(&self, layer: LayerId, source: LayerId) -> bool {
        source != layer
            // The target side of `track_matte_of`: a frameless or adjustment
            // layer cannot be matted, so it is offered no source at all.
            && self
                .get_layer(layer)
                .is_some_and(|l| l.has_frame_output() && !l.adjustment)
            && self
                .get_layer(source)
                .is_some_and(|s| s.has_frame_output() && !s.adjustment && s.track_matte.is_none())
    }

    /// The Timeline row number of the layer with `id`, or `None` when the
    /// composition does not hold it. See [`timeline_row`].
    pub fn timeline_row_of(&self, id: LayerId) -> Option<usize> {
        let index = self.layers.position_of(id)?;
        Some(timeline_row(index, self.layers.len()))
    }

    /// The layer's parent chain, nearest ancestor first.
    ///
    /// Solo / mute state is irrelevant here: parenting is a transform
    /// relationship, not a visibility one (REQ-LAYER-001). Parent cycles are
    /// rejected by validation; a visited guard terminates the walk anyway so
    /// unvalidated documents cannot hang a caller.
    pub fn ancestors(&self, layer: &Layer) -> Vec<&Layer> {
        let mut chain = Vec::new();
        let mut seen = vec![layer.id];
        let mut current = layer.parent;
        while let Some(parent_id) = current {
            if seen.contains(&parent_id) {
                break;
            }
            let Some(parent) = self.get_layer(parent_id) else {
                break;
            };
            seen.push(parent_id);
            chain.push(parent);
            current = parent.parent;
        }
        chain
    }

    /// Whether `layer` inherits a transform from `ancestor` (any depth).
    pub fn descends_from(&self, layer: &Layer, ancestor: LayerId) -> bool {
        self.ancestors(layer).iter().any(|l| l.id == ancestor)
    }

    /// Move a layer from `from_index` to `to_index` in the compositing order.
    pub fn reorder_layer(mut self, from_index: usize, to_index: usize) -> Self {
        if from_index < self.layers.len() && to_index < self.layers.len() {
            let layer = self.layers.remove(from_index);
            self.layers.insert(to_index, layer);
        }
        self
    }
}

// ===========================================================================
// Document
// ===========================================================================

/// The document's media assets, by id.
///
/// Named because it is a persistent map and callers hold it on its own to
/// answer "did the asset list change?" with [`imbl::HashMap::ptr_eq`] — keeping
/// the whole [`Document`] for that would pin a snapshot's compositions and
/// layer graphs alive. Crates outside `ravel-core` cannot spell `imbl::HashMap`
/// (it is not their dependency), so the alias is what makes that possible.
///
/// Keyed by [`AssetId`] since `.ravprj` v9. The display string that used to be
/// the key lives on [`MediaAssetEntry::name`], so renaming an asset breaks no
/// reference and a re-imported file is a different asset rather than the same
/// one (`docs/implementation/M2-format/asset-identity.md`).
pub type MediaAssets = imbl::HashMap<AssetId, MediaAssetEntry>;

/// Unified document snapshot containing all compositions, media assets, and
/// exposed parameters.
///
/// This is the unit of undo: `UndoStack<Document>` captures the composition
/// map and its layer networks in a single structurally-shared snapshot.
///
/// The whole document serializes deterministically (id-sorted maps) so RON
/// persistence stays diff-friendly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    #[serde(with = "compositions_serde")]
    pub compositions: imbl::HashMap<CompId, std::sync::Arc<Composition>>,
    pub root_comp: Option<CompId>,
    /// Media assets by id, resolved for evaluation (REQ-LAYER-008).
    #[serde(with = "media_assets_serde")]
    pub media_assets: MediaAssets,
    /// The project's external parameter contract (REQ-PROJ-006): the values a
    /// CLI render or a template instantiation may set, by name, without
    /// knowing the network behind them.
    ///
    /// Added in `.ravprj` v7. `default` — not `skip_serializing_if` — so a v6
    /// document, which has no such field, reads as zero declarations and
    /// round-trips; the version bump exists so an older build refuses the file
    /// instead of silently rewriting the contract away
    /// (`docs/dev/persistence.md`).
    #[serde(default)]
    pub exposed_parameters: ExposedParameters,
}

/// Serde adapter for `imbl::HashMap<CompId, Arc<Composition>>` (same pattern as
/// `graph::subnet_serde`: serde's `Arc` support needs the `rc` feature).
/// Serialized as a `CompId`-sorted `Vec<(CompId, Composition)>` so the output
/// is deterministic and diff-friendly.
mod compositions_serde {
    use super::Composition;
    use crate::id::CompId;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(
        value: &imbl::HashMap<CompId, Arc<Composition>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut entries: Vec<(CompId, &Composition)> = value
            .iter()
            .map(|(id, comp)| (*id, comp.as_ref()))
            .collect();
        entries.sort_by_key(|(id, _)| *id);
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<imbl::HashMap<CompId, Arc<Composition>>, D::Error> {
        let entries = Vec::<(CompId, Composition)>::deserialize(deserializer)?;
        Ok(entries
            .into_iter()
            .map(|(id, comp)| (id, Arc::new(comp)))
            .collect())
    }
}

/// Serde adapter for [`MediaAssets`]: serialized as an [`AssetId`]-sorted
/// `Vec<(AssetId, MediaAssetEntry)>` so the output is deterministic and
/// diff-friendly.
///
/// Reading a pre-v9 document — whose keys are the display strings — needs
/// nothing here: [`AssetId`]'s own deserializer accepts a string and mints an
/// id for it (see [`asset_legacy`]). Sorting by id rather than by that string
/// changes the *order* entries are written in for an upgraded project, not
/// their content.
mod media_assets_serde {
    use super::{AssetId, MediaAssetEntry};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &imbl::HashMap<AssetId, MediaAssetEntry>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut entries: Vec<(AssetId, &MediaAssetEntry)> =
            value.iter().map(|(id, entry)| (*id, entry)).collect();
        entries.sort_by_key(|(id, _)| *id);
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<imbl::HashMap<AssetId, MediaAssetEntry>, D::Error> {
        let entries = Vec::<(AssetId, MediaAssetEntry)>::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

/// The [`AssetId`] a `media` node's parameter references, or `None` when the
/// node is not a media node, has no reference parameter, or holds something
/// that is not an id (the template default `""`, or a pre-v9 name in a
/// document the v8 → v9 upgrade has not run over yet).
///
/// An id this returns need **not** be in the document's asset table: an
/// offline reference is a real, persisted state, and every caller — the
/// processor, the watermark scan, the "which layers use this asset?" query —
/// has to see it.
///
/// A value that does not stand still — a step curve with keys of its own —
/// names no asset here, and does not name one at evaluation time either:
/// both go through [`ParameterValue::identifier`](crate::graph::ParameterValue::identifier),
/// which is what keeps the
/// watermark scan and the render agreeing about which assets exist.
pub fn node_asset_reference(node: &Node) -> Option<AssetId> {
    if !MEDIA_TYPE_KEYS.contains(&node.type_key.as_str()) {
        return None;
    }
    node.parameters
        .iter()
        .find(|param| param.key == MEDIA_ASSET_PARAM_KEY)
        .and_then(|param| param.value.static_text_identifier())
        .map(AssetId::new)
}

/// The largest raw id of each kind used in a [`Document`], as reported by
/// [`Document::id_watermarks`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdWatermarks {
    pub node: u64,
    pub edge: u64,
    pub comp: u64,
    pub layer: u64,
    pub asset: u64,
}

/// One identifier parameter that references nothing because its value does
/// not stand still, as reported by [`Document::dynamic_identifiers`].
///
/// `comp` and `layer` are `None` for the legacy flat graph, which belongs to
/// no layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynamicIdentifierRef {
    pub comp: Option<CompId>,
    pub layer: Option<LayerId>,
    pub node: NodeId,
    pub param: String,
    pub reason: DynamicIdentifier,
}

/// A structural invariant violation found by [`Document::validate`]
/// (deserialized documents are rejected with this before use).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocumentValidationError {
    #[error("root composition {0} is missing from the compositions map")]
    MissingRoot(CompId),
    #[error("composition map key {key} does not match its embedded id {embedded}")]
    CompIdMismatch { key: CompId, embedded: CompId },
    #[error("composition {0} has a zero frame-rate component")]
    InvalidFrameRate(CompId),
    #[error("composition {comp} contains duplicate layer id {layer}")]
    DuplicateLayerId { comp: CompId, layer: LayerId },
    /// Layer id 0 is reserved: no layer may carry it.
    ///
    /// `eval::identifier_overlay` assigns [`AssetId::UNSET`] — raw 0 — to an
    /// identifier parameter that does not stand still, so evaluation has to
    /// read 0 as "names nothing". A layer that carried 0 would therefore be
    /// offered by the `layer.ref` candidate list and still be unreferenceable,
    /// which is UX invariant 6 (a control that does nothing must look
    /// disabled). `LayerId::next` starts at 1, so only a hand-edited file can
    /// hold one; 0 stays free for "unset", as it is for
    /// [`AssetId`](crate::id::AssetId).
    #[error("composition {comp} contains a layer with the reserved id {layer}")]
    ReservedLayerId { comp: CompId, layer: LayerId },
    #[error("layer {layer} references a missing {kind} layer {target}")]
    DanglingLayerRef {
        comp: CompId,
        layer: LayerId,
        kind: &'static str,
        target: LayerId,
    },
    #[error("node id {0} appears in more than one graph of the document")]
    DuplicateNodeId(NodeId),
    #[error("a persisted {kind} id equals u64::MAX and cannot have a successor")]
    IdExhausted { kind: &'static str },
    #[error("node {node} has a parameter port {key:?} without a matching parameter")]
    ParamPortWithoutParameter { node: NodeId, key: String },
    #[error("subnet nesting exceeds the supported depth of {limit}")]
    SubnetDepthExceeded { limit: usize },
    #[error("the media asset table is keyed by the unset asset id")]
    UnsetAssetKey,
}

/// Maximum number of nested subnet ownership boundaries in a document.
///
/// **This is the only limit on nesting the persistence layer has.** It is set
/// from what the RON parser can read back, because a document that saves and
/// then refuses to open is data loss with no warning: the invariant is *what
/// this crate accepts, `ravel-project` can write and read again*, and it is
/// pinned by tests on both sides of the file.
///
/// The number comes from measurement. One subnet level costs the RON
/// deserializer about 8 recursion levels, and a layer network reaches deeper
/// into the file than the legacy flat graph does, so the deepest path is a
/// subnet chain inside `Composition.layers[..].network`:
///
/// | subnet depth | RON recursion levels needed (layer network) |
/// | --- | --- |
/// | 8 | 80 |
/// | 14 | 128 |
/// | 16 | 136 |
/// | 32 | 248 |
/// | 64 | 464 — **overflows a 2 MiB thread stack while parsing** |
///
/// So raising the parser's budget to cover the former limit of 64 would have
/// traded "refuses to open" for a crash. The document limit came down to 16
/// instead, and [`RON_RECURSION_LIMIT`] is set above what 16 needs.
pub const MAX_SUBNET_DEPTH: usize = 16;

/// Recursion budget for every RON reader in the project (`.ravprj`,
/// `.ravtpl`).
///
/// RON's own default is 128, which is *below* what a document nested to
/// [`MAX_SUBNET_DEPTH`] costs (136 for the layer-network path), and that
/// mismatch is what let a saved document be unreadable. Stating the budget
/// here keeps the two numbers in one place: the margin is about 7 further
/// subnet levels, so a format change that adds a level or two of RON nesting
/// per subnet does not silently cross the line, and the round-trip test at
/// exactly [`MAX_SUBNET_DEPTH`] fails if it ever does.
///
/// It stays a bounded budget rather than `without_recursion_limit`, because
/// the parser also reads untrusted files: the limit is the only thing between
/// a hostile nesting depth and a stack overflow.
pub const RON_RECURSION_LIMIT: usize = 192;

fn check_subnet_depth(graph: &Graph) -> Result<(), DocumentValidationError> {
    if subnet_depth_exceeds(graph, MAX_SUBNET_DEPTH) {
        return Err(DocumentValidationError::SubnetDepthExceeded {
            limit: MAX_SUBNET_DEPTH,
        });
    }
    Ok(())
}

/// Whether `graph` nests subnet ownership boundaries more than `limit` deep.
///
/// Public because the document is not the only thing that has to hold this
/// line: a `.ravtpl` carries a graph that will *become* part of a document
/// ([`crate::subgraph_template`]), and checking it there with a second walk
/// would be a second place for the two to disagree.
///
/// The walk keeps its own stack rather than recursing, so measuring a graph
/// too deep to recurse over cannot itself overflow.
pub fn subnet_depth_exceeds(graph: &Graph, limit: usize) -> bool {
    let mut pending = vec![(graph, 0usize)];
    while let Some((graph, depth)) = pending.pop() {
        for node in graph.nodes() {
            if let Some(subnet) = node.subnet.as_deref() {
                let nested_depth = depth + 1;
                if nested_depth > limit {
                    return true;
                }
                pending.push((subnet, nested_depth));
            }
        }
    }
    false
}

/// Node ids must be document-globally unique (REQ-LAYER-009): processors
/// are registered by bare `NodeId`, so duplicates across graphs would alias
/// one registration.
fn check_unique_node_ids(
    graph: &Graph,
    seen: &mut std::collections::HashSet<NodeId>,
) -> Result<(), DocumentValidationError> {
    for node in graph.nodes() {
        if !seen.insert(node.id) {
            return Err(DocumentValidationError::DuplicateNodeId(node.id));
        }
        if let Some(subnet) = &node.subnet {
            check_unique_node_ids(subnet, seen)?;
        }
    }
    Ok(())
}

/// The wire types a parameter port named `key` should accept, given the
/// node's `parameters`. `None` when no such parameter exists or it cannot be
/// exposed at all (an empty accepted list would read as "accepts anything").
fn accepted_types_for_param(parameters: &[Parameter], key: &str) -> Option<Vec<DataTypeId>> {
    let accepted = parameters
        .iter()
        .find(|p| p.key == key)?
        .value
        .port_accepted_types();
    (!accepted.is_empty()).then_some(accepted)
}

/// Whether `port` is a legacy pre-exposed pin: not yet flagged `is_param`,
/// but declared with exactly the principal wire type of a same-named
/// parameter — how such a pin was written before parameter ports existed.
fn is_legacy_param_pin(parameters: &[Parameter], port: &InputPort) -> bool {
    !port.is_param
        && parameters
            .iter()
            .find(|p| p.key == port.name)
            .and_then(|p| p.value.port_data_type())
            .is_some_and(|t| port.accepted_types == vec![t])
}

/// Upgrade legacy pre-exposed parameter pins to `is_param` ports, and bring
/// every parameter port's accepted wire types up to what its parameter takes
/// today.
///
/// Documents persisted before parameter ports existed (`.ravprj` v3 with
/// `InputPort.is_param` defaulting to false) carry input ports that shadow
/// a same-named parameter — the rasterize `color` pin pattern. The
/// evaluator only overlays `is_param` ports, so without this upgrade a
/// connected legacy pin would be silently ignored.
///
/// The accepted set is re-derived rather than trusted because it widens over
/// time: a 4-component parameter port was stored with `[COLOR]` and now takes
/// `[COLOR, VEC4]`. Leaving the stored list alone would make an old project
/// refuse a connection an identical new one accepts. Nodes that cannot carry
/// parameter ports (synthetic, `net.in`/`net.out`, subnets — whose same-named
/// pin/parameter pairs are the promotion mechanism with the *opposite*
/// fallback direction) are left untouched; subnet inner graphs are normalized
/// recursively.
fn normalize_param_ports(graph: &Graph) -> Graph {
    let mut normalized = graph.clone();
    let ids: Vec<crate::id::NodeId> = normalized.node_ids().collect();
    for id in ids {
        let Some(node) = normalized.node(id) else {
            continue;
        };
        let subnet_normalized = node
            .subnet
            .as_ref()
            .map(|inner| normalize_param_ports(inner));
        let needs_port_upgrade = node.supports_param_ports()
            && node.inputs.iter().any(|port| {
                is_legacy_param_pin(&node.parameters, port)
                    || (port.is_param
                        && accepted_types_for_param(&node.parameters, &port.name)
                            .is_some_and(|accepted| accepted != port.accepted_types))
            });
        if !needs_port_upgrade && subnet_normalized.is_none() {
            continue;
        }
        let mut updated = (**node).clone();
        if needs_port_upgrade {
            let parameters = updated.parameters.clone();
            for port in &mut updated.inputs {
                if is_legacy_param_pin(&parameters, port) {
                    port.is_param = true;
                }
                if port.is_param
                    && let Some(accepted) = accepted_types_for_param(&parameters, &port.name)
                {
                    port.accepted_types = accepted;
                }
            }
        }
        if let Some(inner) = subnet_normalized {
            updated.subnet = Some(std::sync::Arc::new(inner));
        }
        normalized = normalized.replace_node(std::sync::Arc::new(updated));
    }
    normalized
}

/// Append builtin In-node output ports a layer's network is missing: the
/// layer-local frame index `f` (REQ-LAYER-002, introduced after networks
/// were first persisted) and, on an adjustment layer, the composited lower
/// stack `source` — no template carries it and `add_custom_port` refuses the
/// reserved name, so without this an adjustment network cannot read what it
/// adjusts. Appending at the end keeps existing index-addressed edges valid.
/// Subnet inner In nodes are left untouched — their ports define the
/// enclosing subnet node's pin interface, which must not change shape on
/// load. A user-defined custom port that already claims the builtin name is
/// kept as-is.
fn append_missing_in_ports(graph: &Graph, adjustment: bool) -> Graph {
    use crate::id::DataTypeId;
    use crate::network::{PORT_FRAME_INDEX, PORT_SOURCE};
    let Some(in_node) = crate::network::find_in_node(graph) else {
        return graph.clone();
    };
    let mut updated = (**in_node).clone();
    let wanted = [
        (PORT_FRAME_INDEX, DataTypeId::SCALAR, true),
        (PORT_SOURCE, DataTypeId::FRAME_BUFFER, adjustment),
    ];
    for (name, data_type, needed) in wanted {
        if needed && !updated.outputs.iter().any(|p| p.name == name) {
            updated.outputs.push(crate::graph::OutputPort {
                name: name.to_string(),
                data_type,
            });
        }
    }
    if updated.outputs.len() == in_node.outputs.len() {
        return graph.clone();
    }
    graph.clone().replace_node(std::sync::Arc::new(updated))
}

/// Connect In `source` to Out `frame` when the Out node has a `frame` input
/// with no edge into it. A fed `frame` is the user's network and is left alone;
/// an Out without `frame` (a Null) is frameless by design and stays that way.
fn wire_source_to_unfed_frame(graph: &Graph) -> Graph {
    use crate::id::{EdgeId, InputPortIndex};
    use crate::network as net;
    let (Some(in_node), Some(out_node)) = (net::find_in_node(graph), net::find_out_node(graph))
    else {
        return graph.clone();
    };
    let (Some(source), Some(frame)) = (
        net::output_port_index(in_node, net::PORT_SOURCE),
        net::frame_port_index(out_node).map(|i| InputPortIndex(i as u32)),
    ) else {
        return graph.clone();
    };
    if graph
        .edges()
        .any(|e| e.target == out_node.id && e.target_port == frame)
    {
        return graph.clone();
    }
    graph
        .clone()
        .add_edge(EdgeId::next(), in_node.id, source, out_node.id, frame)
        .unwrap_or_else(|_| graph.clone())
}

/// Upgrade nodes whose templates declare a variadic input group. Existing
/// non-parameter ports after the fixed template inputs are flagged and renamed
/// in place. Exposed parameter ports remain outside the group; when a connected
/// group needs an empty slot, graph growth inserts it before those parameter
/// ports and reindexes their edges. Nested subnets are normalized recursively.
fn normalize_variadic_input_ports(graph: &Graph, registry: &NodeRegistry) -> Graph {
    let mut normalized = graph.clone();
    let ids: Vec<NodeId> = normalized.node_ids().collect();
    for id in ids {
        let Some(node) = normalized.node(id) else {
            continue;
        };
        let subnet_normalized = node
            .subnet
            .as_ref()
            .map(|inner| normalize_variadic_input_ports(inner, registry));
        let group = registry.get(&node.type_key).and_then(|template| {
            template
                .variadic_input_group
                .as_ref()
                .map(|base| (template.inputs.len(), base))
        });
        if group.is_none() && subnet_normalized.is_none() {
            continue;
        }

        let mut updated = (**node).clone();
        if let Some(inner) = subnet_normalized {
            updated.subnet = Some(std::sync::Arc::new(inner));
        }
        normalized = normalized.replace_node(std::sync::Arc::new(updated));
        if let Some((fixed_input_count, base)) = group {
            normalized = normalized
                .clone()
                .normalize_variadic_input_group(id, fixed_input_count, base)
                .unwrap_or(normalized);
        }
    }
    normalized
}

/// Give every node the parameters its registry template declares but the
/// stored node does not carry (`MED-APP-46`).
///
/// A node is written with the parameters its template declared **when it was
/// created**. Adding one to a template later therefore reaches new nodes
/// only: evaluation still behaves, because the processor's own `_or` fallback
/// answers for the absent key, but the Properties panel builds its rows from
/// `node.parameters` and [`Graph::set_params`] refuses a key the node does
/// not hold — so the row is missing and nothing can write it. The
/// declaration-driven UI beside it (manipulator roles, option sets, colour
/// detection) reads the *template*, which is how "the handle is grabbable but
/// there is no row" happens.
///
/// Backfilling on load makes the template the single answer to *which*
/// parameters a node has, so every reader agrees without any of them learning
/// to consult the registry. The value inserted is the template's default,
/// which is what those `_or` fallbacks resolve to, so the backfill changes no
/// output — **as long as the two agree**. Where they did not, the processor
/// was the one that had drifted: `scatter.*` declared `center_input: true`
/// from #124 on while the processor still answered `false` for a node without
/// the key, so the same node type rendered differently by save date. That
/// fallback now names the declared value
/// (`ravel_nodes::scatter::CENTER_INPUT_DEFAULT`). A new parameter owes the
/// same check: the declaration is the answer, and a fallback that disagrees
/// with it is the bug.
///
/// Each missing parameter lands at its **template position relative to the
/// parameters the node already has** rather than at the end: `shape.rect`
/// declares `sizing` first, and a row order that depends on when the project
/// was saved is half of what this repairs. A type that declares no parameters
/// — `net.in` and `subnet`, whose parameters are the user's rather than the
/// type's — can gain nothing, so it is untouched by construction.
///
/// Idempotent: a node already holding every declared key is left alone.
fn backfill_template_params(graph: &Graph, registry: &NodeRegistry) -> Graph {
    let mut normalized = graph.clone();
    for id in normalized.node_ids().collect::<Vec<_>>() {
        let Some(node) = normalized.node(id) else {
            continue;
        };
        let Some(template) = registry.get(&node.type_key) else {
            continue;
        };
        let missing: Vec<(usize, Parameter)> = template
            .default_params
            .iter()
            .enumerate()
            .filter(|(_, declared)| !node.parameters.iter().any(|p| p.key == declared.key))
            .map(|(rank, declared)| (rank, declared.clone()))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let rank_of = |key: &str| template.default_params.iter().position(|d| d.key == key);
        let mut updated = (**node).clone();
        for (rank, param) in missing {
            // Before the first parameter the node already has that the
            // template declares *after* this one; at the end when there is
            // none, which also covers the keys no template declares (an
            // exposed custom parameter) — they stay where the node put them.
            let at = updated
                .parameters
                .iter()
                .position(|p| rank_of(&p.key).is_some_and(|other| other > rank))
                .unwrap_or(updated.parameters.len());
            updated.parameters.insert(at, param);
        }
        normalized = normalized.replace_node(std::sync::Arc::new(updated));
    }
    normalized
}

/// Map a legacy built-in node `type_key` to its canonical `<domain>.<name>`
/// form (`OVERHAUL-2-01` / ADR-0003).
///
/// Single source of truth for loading pre-v15 `.ravprj` archives so built-in
/// templates and processors in `ravel-nodes` never carry legacy aliases.
pub fn canonical_node_type_key(type_key: &str) -> Option<&'static str> {
    match type_key {
        "video" | "media" => Some("image.media"),
        "constant" | "constant.vec2" | "constant.vec3" | "constant.vec4" | "value.vec2"
        | "value.vec3" | "value.vec4" => Some("value.constant"),
        "constant.color" => Some("color.constant"),
        "vector.construct.vec2" | "vector.construct.vec3" | "vector.construct.vec4" => {
            Some("vector.construct")
        }
        "vector.split.vec2" | "vector.split.vec3" | "vector.split.vec4" => Some("vector.split"),
        "vector.swizzle.vec2" | "vector.swizzle.vec3" | "vector.swizzle.vec4" => {
            Some("vector.swizzle")
        }
        "vector.normalize.vec2" | "vector.normalize.vec3" | "vector.normalize.vec4" => {
            Some("vector.normalize")
        }
        "vector.cross.vec2" | "vector.cross.vec3" => Some("vector.cross"),
        "field.compose.vec2" | "field.compose.vec3" | "field.compose.vec4" => Some("field.compose"),
        "field.add" | "field.multiply" | "field.max" => Some("field.math"),
        "subnet" => Some("graph.subnet"),
        "merge" => Some("image.merge"),
        "blur" => Some("image.blur"),
        "transform" => Some("image.transform"),
        "rasterize" => Some("image.rasterize"),
        "color_correct" => Some("color.grade"),
        "comp.solid" => Some("generate.solid"),
        "comp.gradient" => Some("generate.gradient"),
        "comp.noise" => Some("generate.noise"),
        "comp.fractal" => Some("generate.mandelbrot"),
        "comp.checkerboard" => Some("generate.checkerboard"),
        "comp.fill" => Some("color.fill"),
        "comp.tint" => Some("color.tint"),
        "comp.brightness_contrast" => Some("color.brightness_contrast"),
        "comp.hue_saturation" => Some("color.hue_saturation"),
        "comp.levels" => Some("color.levels"),
        "comp.curves" => Some("color.curves"),
        "comp.lift_gamma_gain" => Some("color.lift_gamma_gain"),
        "comp.hsl_curves" => Some("color.hsl_curves"),
        "comp.alpha" => Some("image.alpha"),
        "comp.directional_blur" => Some("image.directional_blur"),
        "comp.radial_blur" => Some("image.radial_blur"),
        "comp.sharpen" => Some("image.sharpen"),
        "comp.warp" => Some("image.warp"),
        "comp.lens_distortion" => Some("image.lens_distortion"),
        "comp.ripple" => Some("image.ripple"),
        "comp.mirror" => Some("image.mirror"),
        "comp.tile" => Some("image.tile"),
        "comp.mask" => Some("image.mask"),
        "comp.key" => Some("image.key"),
        "comp.glow" => Some("image.glow"),
        "comp.drop_shadow" => Some("image.drop_shadow"),
        "comp.stroke" => Some("image.stroke"),
        "comp.emboss" => Some("image.emboss"),
        "comp.time_remap" => Some("time.remap"),
        "comp.freeze_frame" => Some("time.freeze"),
        "comp.frame_blend" => Some("time.frame_blend"),
        "scatter.scatter" => Some("scatter.random"),
        "scatter.path_array" => Some("scatter.path"),
        _ => None,
    }
}

/// Parameters that were declared as `Float` in pre-v15 archives and are now
/// exact `Int` / `IntChannel` (`OVERHAUL-2-01`).
fn is_upgraded_int_param(canonical_type_key: &str, param_key: &str) -> bool {
    matches!(
        (canonical_type_key, param_key),
        ("generate.noise", "octaves" | "seed")
            | ("generate.mandelbrot", "iterations")
            | ("image.tile", "columns" | "rows")
    )
}

/// Rewrite renamed node type keys to their canonical form and coerce legacy
/// float-typed integer parameters (`octaves`, `seed`, `iterations`, `columns`,
/// `rows`) to exact `Int` / `IntChannel` in one graph.
///
/// Aliases are resolved on load rather than registered twice so every later
/// lookup — registry templates, processor dispatch, param ranges — sees only
/// the canonical key. Subnet inner graphs are normalized recursively.
fn normalize_node_type_aliases(graph: &Graph) -> Graph {
    use crate::animation::int_channel::{IntChannel, round_clamp_i32};
    use crate::graph::ParameterValue;

    let mut normalized = graph.clone();
    let ids: Vec<NodeId> = normalized.node_ids().collect();
    for id in ids {
        let Some(node) = normalized.node(id) else {
            continue;
        };
        let subnet_normalized = node
            .subnet
            .as_ref()
            .map(|inner| normalize_node_type_aliases(inner));
        let old_key = node.type_key.clone();
        let canonical = canonical_node_type_key(&old_key);
        let effective_key = canonical.unwrap_or(&old_key);
        let needs_int_upgrade = node.parameters.iter().any(|p| {
            is_upgraded_int_param(effective_key, &p.key)
                && matches!(
                    p.value,
                    ParameterValue::Float(_) | ParameterValue::Channel(_)
                )
        });
        let needs_noise_scale_upgrade = matches!(effective_key, "field.noise" | "field.curl_noise")
            && node.parameters.iter().any(|p| p.key == "frequency")
            && !node.parameters.iter().any(|p| p.key == "scale");
        if canonical.is_none()
            && subnet_normalized.is_none()
            && !needs_int_upgrade
            && !needs_noise_scale_upgrade
        {
            continue;
        }
        let mut updated = (**node).clone();
        if let Some(key) = canonical {
            updated.type_key = key.to_string();
        }
        // Populate mode/dimension parameters and upgrade ports for legacy
        // typed nodes collapsed into polymorphic equivalents (`OVERHAUL-2-04`).
        let ensure_str_param = |node: &mut crate::graph::Node, key: &str, value: &str| {
            if !node.parameters.iter().any(|p| p.key == key) {
                node.parameters.insert(
                    0,
                    Parameter {
                        key: key.into(),
                        value: ParameterValue::String(value.into()),
                    },
                );
            }
        };
        match old_key.as_str() {
            "constant" => ensure_str_param(&mut updated, "type", "scalar"),
            "constant.vec2" | "value.vec2" => ensure_str_param(&mut updated, "type", "vec2"),
            "constant.vec3" | "value.vec3" => ensure_str_param(&mut updated, "type", "vec3"),
            "constant.vec4" | "value.vec4" => ensure_str_param(&mut updated, "type", "vec4"),
            "vector.construct.vec2" => ensure_str_param(&mut updated, "dim", "vec2"),
            "vector.construct.vec3" => ensure_str_param(&mut updated, "dim", "vec3"),
            "vector.construct.vec4" => ensure_str_param(&mut updated, "dim", "vec4"),
            "vector.normalize.vec2" => {
                ensure_str_param(&mut updated, "dim", "vec2");
                if let Some(input) = updated.inputs.first_mut() {
                    input.accepted_types =
                        vec![DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4];
                }
            }
            "vector.normalize.vec3" => {
                ensure_str_param(&mut updated, "dim", "vec3");
                if let Some(input) = updated.inputs.first_mut() {
                    input.accepted_types =
                        vec![DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4];
                }
            }
            "vector.normalize.vec4" => {
                ensure_str_param(&mut updated, "dim", "vec4");
                if let Some(input) = updated.inputs.first_mut() {
                    input.accepted_types =
                        vec![DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4];
                }
            }
            "vector.split.vec2" | "vector.split.vec3" | "vector.split.vec4" => {
                if let Some(input) = updated.inputs.first_mut() {
                    input.accepted_types =
                        vec![DataTypeId::VEC2, DataTypeId::VEC3, DataTypeId::VEC4];
                }
                for key in crate::registry::builtin::VECTOR_COMPONENT_KEYS {
                    if !updated.outputs.iter().any(|o| o.name == key) {
                        updated.outputs.push(crate::graph::OutputPort {
                            name: key.into(),
                            data_type: DataTypeId::SCALAR,
                        });
                    }
                }
            }
            "vector.cross.vec2" => {
                ensure_str_param(&mut updated, "dim", "vec2");
                for input in &mut updated.inputs {
                    input.accepted_types = vec![DataTypeId::VEC2, DataTypeId::VEC3];
                }
                if let Some(out) = updated.outputs.first_mut() {
                    out.name = "result".into();
                    out.data_type = DataTypeId::SCALAR;
                }
            }
            "vector.cross.vec3" => {
                ensure_str_param(&mut updated, "dim", "vec3");
                for input in &mut updated.inputs {
                    input.accepted_types = vec![DataTypeId::VEC2, DataTypeId::VEC3];
                }
                if let Some(out) = updated.outputs.first_mut() {
                    out.name = "result".into();
                    out.data_type = DataTypeId::VEC3;
                }
            }
            "field.compose.vec2" | "field.compose.vec3" | "field.compose.vec4" => {
                let dim = old_key.rsplit('.').next().unwrap_or("vec2");
                ensure_str_param(&mut updated, "dim", dim);
                for key in crate::registry::builtin::VECTOR_COMPONENT_KEYS {
                    if !updated.inputs.iter().any(|i| i.name == key) {
                        updated.inputs.push(crate::graph::InputPort {
                            name: key.into(),
                            accepted_types: vec![DataTypeId::FIELD],
                            is_param: false,
                            is_variadic: false,
                        });
                    }
                }
            }
            "field.add" => ensure_str_param(&mut updated, "op", "add"),
            "field.multiply" => ensure_str_param(&mut updated, "op", "multiply"),
            "field.max" => ensure_str_param(&mut updated, "op", "max"),
            _ => {}
        }
        if needs_int_upgrade {
            let key = updated.type_key.clone();
            for param in &mut updated.parameters {
                if !is_upgraded_int_param(&key, &param.key) {
                    continue;
                }
                match &param.value {
                    ParameterValue::Float(v) => {
                        param.value = ParameterValue::Int(round_clamp_i32(f64::from(*v)));
                    }
                    ParameterValue::Channel(ch) => {
                        param.value =
                            ParameterValue::IntChannel(IntChannel::from_float_channel(ch));
                    }
                    _ => {}
                }
            }
        }
        if needs_noise_scale_upgrade {
            for param in &mut updated.parameters {
                if param.key == "frequency" {
                    param.key = "scale".into();
                    if let ParameterValue::Float(freq) = param.value {
                        let scale = if freq.is_finite() && freq > 1e-6 {
                            (1.0 / freq).clamp(1e-3, 100_000.0)
                        } else {
                            100.0
                        };
                        param.value = ParameterValue::Float(scale);
                    }
                }
            }
        }
        if let Some(inner) = subnet_normalized {
            updated.subnet = Some(std::sync::Arc::new(inner));
        }
        normalized = normalized.replace_node(std::sync::Arc::new(updated));
    }
    normalized
}

/// Every `is_param` input port must be backed by a same-named parameter on
/// its node (the evaluator resolves the port value into that parameter).
/// Warn about every subnet pin a load-time repair deleted, and the outer edges
/// that went with it.
///
/// `before` and `after` are one graph across one call of
/// [`crate::network::sync_subnet_pins_in`], so a pin present in the first and
/// missing from the second was dropped by the repair — with no user action to
/// attribute it to, which is the whole reason this is worth a warning. Edges
/// are counted in `before`, where the pin still has its slot.
fn warn_pins_lost_on_load(before: &Graph, after: &Graph) {
    for node in before.nodes().filter(|node| network::is_subnet_node(node)) {
        let Some(repaired) = after.node(node.id) else {
            continue;
        };
        let lost = |side: PortSide, name: &str, index: usize| {
            let dropped = before
                .edges()
                .filter(|edge| match side {
                    PortSide::Input => {
                        edge.target == node.id && edge.target_port.0 as usize == index
                    }
                    PortSide::Output => {
                        edge.source == node.id && edge.source_port.0 as usize == index
                    }
                })
                .count();
            tracing::warn!(
                node = ?node.id,
                ?side,
                pin = %name,
                dropped_edges = dropped,
                "subnet pin removed on load; the stored pins disagreed with the inner network"
            );
        };
        for (index, port) in node.inputs.iter().enumerate() {
            if !repaired.inputs.iter().any(|p| p.name == port.name) {
                lost(PortSide::Input, &port.name, index);
            }
        }
        for (index, port) in node.outputs.iter().enumerate() {
            if !repaired.outputs.iter().any(|p| p.name == port.name) {
                lost(PortSide::Output, &port.name, index);
            }
        }
    }
}

fn check_param_ports(graph: &Graph) -> Result<(), DocumentValidationError> {
    for node in graph.nodes() {
        for port in &node.inputs {
            if port.is_param && !node.parameters.iter().any(|p| p.key == port.name) {
                return Err(DocumentValidationError::ParamPortWithoutParameter {
                    node: node.id,
                    key: port.name.clone(),
                });
            }
        }
        if let Some(subnet) = &node.subnet {
            check_param_ports(subnet)?;
        }
    }
    Ok(())
}

impl Document {
    pub fn new() -> Self {
        Self {
            compositions: imbl::HashMap::new(),
            root_comp: None,
            media_assets: imbl::HashMap::new(),
            exposed_parameters: ExposedParameters::new(),
        }
    }

    /// Validate only the subnet nesting budget. Persistence calls this before
    /// recursive compatibility normalization; full [`Self::validate`] calls
    /// it again as its first invariant.
    pub fn validate_subnet_depth(&self) -> Result<(), DocumentValidationError> {
        for composition in self.compositions.values() {
            for layer in &composition.layers {
                check_subnet_depth(&layer.network)?;
            }
        }
        Ok(())
    }

    /// Upgrade legacy pre-exposed parameter pins (an input port shadowing a
    /// same-named, type-matching parameter) to `is_param` ports in every
    /// layer network and nested subnet of the document. Run on load: documents
    /// persisted before parameter ports existed deserialize with
    /// `is_param: false`, and the evaluator only overlays `is_param` ports.
    pub fn normalize_param_ports(mut self) -> Self {
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for id in comp_ids {
            let Some(comp) = self.compositions.get(&id) else {
                continue;
            };
            let mut updated = (**comp).clone();
            updated.layers.update_all(|layer| {
                layer.network = normalize_param_ports(&layer.network);
            });
            self.compositions.insert(id, std::sync::Arc::new(updated));
        }
        self
    }

    /// Append builtin In-node output ports (the frame index `f`, and
    /// `source` on adjustment layers) to every layer network that lacks
    /// them. Run on load; idempotent.
    pub fn normalize_net_in_ports(mut self) -> Self {
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for id in comp_ids {
            let Some(comp) = self.compositions.get(&id) else {
                continue;
            };
            let mut updated = (**comp).clone();
            updated.layers.update_all(|layer| {
                layer.network = append_missing_in_ports(&layer.network, layer.adjustment);
            });
            self.compositions.insert(id, std::sync::Arc::new(updated));
        }
        self
    }

    /// Upgrade template-declared variadic input groups in every layer network
    /// of the document. Existing slots are flagged in place and an empty
    /// trailing slot is appended when needed; nested subnets are included.
    /// Run on load.
    pub fn normalize_variadic_input_ports(mut self, registry: &NodeRegistry) -> Self {
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for id in comp_ids {
            let Some(comp) = self.compositions.get(&id) else {
                continue;
            };
            let mut updated = (**comp).clone();
            updated.layers.update_all(|layer| {
                layer.network = normalize_variadic_input_ports(&layer.network, registry);
            });
            self.compositions.insert(id, std::sync::Arc::new(updated));
        }
        self
    }

    /// Backfill the template-declared parameters a stored node is missing in
    /// every graph of the document — the flat graph, each layer network, and
    /// nested subnets ([`backfill_template_params`]).
    ///
    /// Run on load, after [`Self::normalize_param_ports`]: that pass decides
    /// which *existing* ports shadow a parameter, and it must judge the
    /// parameter set the archive actually wrote rather than the one this pass
    /// completes. Idempotent, and ungated by format version — a template
    /// gains a parameter without the container format changing, so "does this
    /// node hold what its type declares" is drift repair like
    /// [`Self::sync_subnet_pins`], not a migration step.
    pub fn normalize_template_params(self, registry: &NodeRegistry) -> Self {
        self.map_graphs(|graph| {
            graph_walk::map_subnets(graph, &|graph: &Graph| {
                backfill_template_params(graph, registry)
            })
        })
    }

    /// Re-derive every subnet node's pins from the inner graph it owns
    /// ([`crate::network::sync_subnet_pins`]) in every graph of the document —
    /// the flat graph, each layer network, and nested subnets, inner-most
    /// first.
    ///
    /// This is drift repair, not a format upgrade. Pins and inner declaration
    /// are kept in step by the editing path, but an archive written before
    /// that path existed — or by a version whose derivation differed — can
    /// hold a subnet whose pins say something its inner In / Out does not, and
    /// a pin index that no longer means what an edge thinks it means fails
    /// silently at evaluation. A document already in step is returned
    /// unchanged, so this is idempotent and costs one traversal.
    ///
    /// **Mints no ids**, which is why a subnet with no inner graph at all is
    /// left broken here rather than repaired: it runs before
    /// [`Self::advance_id_counters`], where a fresh id can still collide with
    /// a stored one.
    ///
    /// A repair that **loses a pin** is warned about
    /// ([`warn_pins_lost_on_load`]). The same removal after a deliberate
    /// `remove_custom_port` is what the user asked for and stays quiet, so the
    /// warning lives here — the one caller that knows the removal is nobody's
    /// doing — rather than in the shared branch inside
    /// [`crate::network::sync_subnet_pins`].
    pub fn sync_subnet_pins(self) -> Self {
        self.map_graphs(|graph| {
            graph_walk::map_subnets(graph, &|graph: &Graph| {
                let synced = crate::network::sync_subnet_pins_in(graph);
                warn_pins_lost_on_load(graph, &synced);
                synced
            })
        })
    }

    /// Fold `.ravprj` v4 component parameters (`center_x` / `center_y`, the
    /// scalar `geometry.transform` `rotation`, …) into the `Channel2` /
    /// `Channel3` vector parameters the templates now declare, in every graph
    /// of the document — the flat graph, each layer network, and nested
    /// subnets. Two separately driven component ports are preserved by an
    /// inserted `vector.construct` node, so this **mints node and edge ids**
    /// and must run after `advance_id_counters`. Idempotent.
    pub fn fold_component_params(self) -> Self {
        // Every inserted `vector.construct` must get an id no graph in the
        // document uses, including the ones folded later in this pass.
        self.advance_id_counters();
        self.map_graphs(param_fold::fold_graph)
    }

    /// Make every `layer.ref` output declare the type of the port its `port`
    /// parameter names — the second half of the `.ravprj` v12 → v13 upgrade,
    /// because before v13 `port` was a free string and no mechanism made the
    /// declared type follow it.
    ///
    /// Runs after `ravel_project`'s v12 → v13 target upgrade: the target is
    /// read through the text spelling, so a `layer` still held as an `Int`
    /// resolves to nothing and nothing would be retyped.
    ///
    /// Only the compositions are walked, because the type comes from a
    /// sibling layer's `net.out` and the legacy flat graph has no siblings.
    /// The edges out of a retyped output that its targets cannot accept are
    /// dropped and logged — they were already broken. Mints no ids.
    /// Idempotent. See [`layer_ref_retype`](self) for all of it.
    pub fn retype_layer_ref_outputs(self) -> Self {
        layer_ref_retype::retype(self)
    }

    /// Drop the shell bindings that close a cycle through `layer.info`
    /// ([`validate::validate_shell_bind_cycles`]), and report each cycle
    /// broken.
    ///
    /// **A cycle must not keep a project from opening.** The document is
    /// otherwise intact, and refusing it would be data loss over a structure
    /// the editing path is supposed to have prevented — the same judgement
    /// [`is_identifier_parameter`](validate::is_identifier_parameter) makes
    /// about a keyframed reference. So the binding goes and the project
    /// opens.
    ///
    /// **Dropping it changes no rendered pixel**: a shell
    /// `ChannelSource::NodeOutput` is sampled through the plain
    /// [`ChannelSource::evaluate`], which answers it with
    /// `ChannelSource::DEFAULT_VALUE`, and that is exactly the constant
    /// [`Layer::clear_shell_bindings`] leaves behind.
    ///
    /// Every layer of a cycle loses its bindings, not one picked as the
    /// culprit: which of them "caused" it is not a question the document
    /// answers, and clearing the whole chain is what makes the repair
    /// independent of the order the layers happen to sit in. Each round
    /// clears at least one binding — a layer with no shell binding has no
    /// outgoing edge and so cannot be in a cycle — so the loop terminates.
    ///
    /// Ungated by format version: this is drift repair like
    /// [`Self::sync_subnet_pins`], not a migration step. Idempotent, and a
    /// document with no shell binding at all pays one walk of each shell.
    ///
    /// [`ChannelSource::evaluate`]: crate::animation::channel::ChannelSource::evaluate
    pub fn break_shell_bind_cycles(mut self) -> (Self, Vec<ShellBindCycleNote>) {
        let mut notes = Vec::new();
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for comp in comp_ids {
            // Only the cycles every edge of which the graph states exactly.
            // Each round drops at least the bindings of one edge, so the
            // loop shrinks the edge set and terminates.
            while let Some(cycle) = self
                .compositions
                .get(&comp)
                .and_then(|c| validate::first_exact_shell_bind_cycle(c))
            {
                let mut updated = (**self
                    .compositions
                    .get(&comp)
                    .expect("the composition the cycle was just found in"))
                .clone();
                let mut cleared = 0;
                updated.layers.update_all(|layer| {
                    let drop: std::collections::HashSet<(NodeId, OutputPortIndex)> = cycle
                        .bindings
                        .iter()
                        .filter(|(owner, _, _)| *owner == layer.id)
                        .map(|(_, node, port)| (*node, *port))
                        .collect();
                    if !drop.is_empty() {
                        cleared += layer.clear_shell_bindings(&drop);
                    }
                });
                self.compositions.insert(comp, std::sync::Arc::new(updated));
                notes.push(ShellBindCycleNote {
                    comp,
                    chain: cycle.chain,
                    cleared,
                    exact: true,
                });
                // Unreachable while every edge names the binding that carries
                // it. It is checked anyway because the cost of being wrong is
                // not a bad repair but a **load that never returns** — an
                // edge whose binding the walk failed to name would spin this
                // loop forever on the user's machine, with no window up to
                // say why.
                if cleared == 0 {
                    break;
                }
            }
            // What is left rests on an edge the walk had to approximate.
            // Reported once — looping would not converge, because nothing is
            // dropped — so the user learns the shell is reading zero and can
            // fix it, while the binding they wrote stays where they put it.
            if let Some(cycle) = self
                .compositions
                .get(&comp)
                .and_then(|c| validate::first_shell_bind_cycle(c))
            {
                notes.push(ShellBindCycleNote {
                    comp,
                    chain: cycle.chain,
                    cleared: 0,
                    exact: false,
                });
            }
        }
        // `compositions` is an unordered map, so the notes come out in
        // whatever order it iterated. A warning log the same project produces
        // differently on each open is one nobody can diff.
        notes.sort_by(|a, b| (a.comp.raw(), &a.chain).cmp(&(b.comp.raw(), &b.chain)));
        (self, notes)
    }

    /// Apply a graph rewrite to every layer network of each composition in
    /// the document. Rewrites that must also reach nested subnets compose this
    /// with [`graph_walk::map_subnets`].
    pub fn map_graphs(mut self, upgrade: impl Fn(&Graph) -> Graph) -> Self {
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for id in comp_ids {
            let Some(comp) = self.compositions.get(&id) else {
                continue;
            };
            let mut updated = (**comp).clone();
            updated.layers.update_all(|layer| {
                layer.network = upgrade(&layer.network);
            });
            self.compositions.insert(id, std::sync::Arc::new(updated));
        }
        self
    }

    /// Rewrite renamed node type keys (`video` → `media`) in every layer
    /// network and nested subnet of the document. Run on load, before the
    /// registry-dependent normalizations, so persisted documents that predate
    /// the rename behave exactly like freshly written ones. Idempotent.
    pub fn normalize_node_type_aliases(mut self) -> Self {
        let comp_ids: Vec<CompId> = self.compositions.keys().copied().collect();
        for id in comp_ids {
            let Some(comp) = self.compositions.get(&id) else {
                continue;
            };
            let mut updated = (**comp).clone();
            updated.layers.update_all(|layer| {
                layer.network = normalize_node_type_aliases(&layer.network);
            });
            self.compositions.insert(id, std::sync::Arc::new(updated));
        }
        self
    }

    pub fn with_composition(mut self, comp: Composition) -> Self {
        let id = comp.id;
        self.compositions.insert(id, std::sync::Arc::new(comp));
        if self.root_comp.is_none() {
            self.root_comp = Some(id);
        }
        self
    }

    /// Register a media asset that already has a known absolute location
    /// (import, `Relink`, and every test fixture). The persisted form starts
    /// out absolute and narrows to project-relative at save time.
    pub fn with_media_asset(self, id: AssetId, path: impl Into<std::path::PathBuf>) -> Self {
        self.with_media_asset_entry(id, MediaAssetEntry::from_absolute(path))
    }

    /// Register a fully-described media asset.
    pub fn with_media_asset_entry(mut self, id: AssetId, entry: MediaAssetEntry) -> Self {
        self.media_assets.insert(id, entry);
        self
    }

    /// Replace the document's exposed parameter declarations (REQ-PROJ-006).
    ///
    /// Takes a whole [`ExposedParameters`] rather than one declaration because
    /// that type owns the uniqueness invariant: a builder that could fail
    /// half-way would leave the caller holding a document with an ambiguous
    /// contract.
    pub fn with_exposed_parameters(mut self, exposed_parameters: ExposedParameters) -> Self {
        self.exposed_parameters = exposed_parameters;
        self
    }

    /// A copy whose assets have `resolved` recomputed from their persisted
    /// paths against `project_root` (`None` for a project that has never
    /// been saved). Called after a load, after `Save As`, and after an
    /// import — never during evaluation.
    ///
    /// The result is a plain `Document` rather than a mutation so it stays
    /// one undo-visible snapshot; callers install it wholesale.
    pub fn with_resolved_assets(
        mut self,
        project_root: Option<&std::path::Path>,
        vars: &HashMap<String, String>,
    ) -> Self {
        self.media_assets = self
            .media_assets
            .iter()
            .map(|(id, entry)| (*id, entry.resolved_against(project_root, vars)))
            .collect();
        self
    }

    /// A copy whose assets' persisted paths describe a project stored at
    /// `project_root`. Applied to the snapshot being written, so saving does
    /// not itself dirty the in-memory document.
    pub fn with_relativized_assets(mut self, project_root: Option<&std::path::Path>) -> Self {
        self.media_assets = self
            .media_assets
            .iter()
            .map(|(id, entry)| (*id, entry.relativized(project_root)))
            .collect();
        self
    }

    pub fn get_composition(&self, id: CompId) -> Option<&std::sync::Arc<Composition>> {
        self.compositions.get(&id)
    }

    pub fn get_media_asset(&self, id: AssetId) -> Option<&MediaAssetEntry> {
        self.media_assets.get(&id)
    }

    /// The id of the asset called `name`, or `None` when no asset is.
    ///
    /// A linear scan, and deliberately not an index: names are **not unique**
    /// — two imports of the same file stem are two assets with one name — so
    /// there is nothing to index by. `Some` means exactly one entry carries
    /// the name; two or more is reported as `None` rather than picking one,
    /// because picking one is how a lookup silently touches the wrong asset.
    /// Callers that hold an id use [`Self::get_media_asset`]; this exists for
    /// the paths that only ever had a name (the v8 → v9 upgrade, and the
    /// exposed-parameter contract, whose declarations name assets rather than
    /// numbering them).
    pub fn media_asset_id_by_name(&self, name: &str) -> Option<AssetId> {
        let mut found = None;
        for (id, entry) in &self.media_assets {
            if entry.name == name {
                if found.is_some() {
                    return None;
                }
                found = Some(*id);
            }
        }
        found
    }

    /// Network ownership paths whose contents changed between `old` and
    /// `self` (REQ-LAYER-007/009).
    ///
    /// Used to invalidate scoped evaluation caches after an edit: each
    /// returned prefix is `[PathSegment::Layer(comp, layer)]` of a layer
    /// whose network differs (added layers and layers in added compositions
    /// are included). Comparisons use `Arc` pointer equality first, so
    /// untouched compositions cost nothing.
    pub fn changed_network_paths(&self, old: &Document) -> Vec<Vec<PathSegment>> {
        let mut changed = Vec::new();
        for (comp_id, comp) in &self.compositions {
            match old.compositions.get(comp_id) {
                Some(old_comp) if std::sync::Arc::ptr_eq(comp, old_comp) => {}
                Some(old_comp) => {
                    for layer in &comp.layers {
                        let layer_changed = old_comp
                            .layers
                            .iter()
                            .find(|l| l.id == layer.id)
                            // `ptr_eq` first: an edit to one layer leaves
                            // every other layer's network sharing the same
                            // map root, and proving that is O(1) where the
                            // deep compare that follows is proportional to
                            // the whole network's nodes and keyframes.
                            .map(|old_layer| {
                                !old_layer.network.ptr_eq(&layer.network)
                                    && old_layer.network != layer.network
                            })
                            .unwrap_or(true);
                        if layer_changed {
                            changed.push(vec![PathSegment::Layer(*comp_id, layer.id)]);
                        }
                    }
                }
                None => {
                    for layer in &comp.layers {
                        changed.push(vec![PathSegment::Layer(*comp_id, layer.id)]);
                    }
                }
            }
        }
        changed
    }

    /// The largest id of each kind used anywhere in the document
    /// (compositions — map keys, embedded ids and `precomp` / `comp.info`
    /// targets alike — layers, every network recursively including subnets,
    /// `layer.ref` parameter targets, and the legacy flat graph). Reference ids are
    /// included so a fresh allocation can never retarget a persisted
    /// reference (REQ-LAYER-009).
    ///
    /// Asset references are scanned for the same reason, and it matters more
    /// than for layers: a `media` node or an `AudioSource` may name an
    /// [`AssetId`] the asset table no longer holds — that is what an offline
    /// reference *is* after v9 — and a fresh id landing on that number would
    /// reconnect the reference to an unrelated import, the exact silent
    /// mis-link v9 exists to prevent.
    pub fn id_watermarks(&self) -> IdWatermarks {
        fn scan_graph(graph: &Graph, watermarks: &mut IdWatermarks) {
            for node in graph.nodes() {
                watermarks.node = watermarks.node.max(node.id.raw());
                if let Some(subnet) = &node.subnet {
                    scan_graph(subnet, watermarks);
                }
            }
            for edge in graph.edges() {
                watermarks.edge = watermarks.edge.max(edge.id.raw());
            }
            // `layer.ref` / `layer.info` parameters reference layers by raw
            // id, in any graph (layer networks, subnets, and the legacy flat
            // graph).
            let mut targets = Vec::new();
            validate::layer_target_ids(graph, &mut targets);
            for target in targets {
                watermarks.layer = watermarks.layer.max(target.raw());
            }
            // `media` node parameters reference assets by id, in any graph.
            for node in graph.nodes() {
                if let Some(asset) = node_asset_reference(node) {
                    watermarks.asset = watermarks.asset.max(asset.raw());
                }
            }
            // `precomp` / `comp.info` parameters reference compositions by
            // raw id, in any graph. A reference the table no longer holds is
            // the case that needs the reservation: allocating its id would
            // point the stored reference at an unrelated composition.
            let mut comps = Vec::new();
            validate::comp_target_ids(graph, &mut comps);
            for target in comps {
                watermarks.comp = watermarks.comp.max(target.raw());
            }
        }

        let mut watermarks = IdWatermarks::default();
        if let Some(root) = self.root_comp {
            watermarks.comp = watermarks.comp.max(root.raw());
        }
        for (id, _) in &self.media_assets {
            watermarks.asset = watermarks.asset.max(id.raw());
        }
        for (comp_id, comp) in &self.compositions {
            watermarks.comp = watermarks.comp.max(comp_id.raw()).max(comp.id.raw());
            for layer in &comp.layers {
                watermarks.layer = watermarks.layer.max(layer.id.raw());
                if let Some(audio) = &layer.audio {
                    watermarks.asset = watermarks.asset.max(audio.asset_id.raw());
                }
                if let Some(parent) = layer.parent {
                    watermarks.layer = watermarks.layer.max(parent.raw());
                }
                if let Some(matte) = &layer.track_matte {
                    watermarks.layer = watermarks.layer.max(matte.layer.raw());
                }
                scan_graph(&layer.network, &mut watermarks);
            }
        }
        watermarks
    }

    /// Every identifier parameter in the document whose value does not stand
    /// still, and therefore references **nothing** — the complement of what
    /// [`id_watermarks`](Self::id_watermarks) reserves, over the same
    /// traversal.
    ///
    /// The two are one question asked from both sides: an identifier is read
    /// through [`ParameterValue::identifier`](crate::graph::ParameterValue::identifier)
    /// wherever it is read, so a
    /// reference evaluation can see is a reference the watermark scan
    /// reserved, and everything else is in this list. That is what makes a
    /// static scan enough to warn about: a render never discovers a
    /// reference this did not already know was dead
    /// (`docs/implementation/M1-correctness/render-warning-channel.md`).
    ///
    /// A connected parameter port counts too, and is reported as
    /// [`DynamicIdentifier::ParameterPort`] in preference to whatever the
    /// stored value is: the wire is the part the user has to disconnect.
    pub fn dynamic_identifiers(&self) -> Vec<DynamicIdentifierRef> {
        fn scan_graph(
            graph: &Graph,
            comp: Option<CompId>,
            layer: Option<LayerId>,
            found: &mut Vec<DynamicIdentifierRef>,
        ) {
            for node in graph.nodes() {
                if let Some(subnet) = &node.subnet {
                    scan_graph(subnet, comp, layer, found);
                }
                for param in &node.parameters {
                    if !validate::is_identifier_parameter(&node.type_key, &param.key) {
                        continue;
                    }
                    let wired = node
                        .inputs
                        .iter()
                        .position(|port| port.is_param && port.name == param.key)
                        .is_some_and(|slot| {
                            graph.edges().any(|edge| {
                                edge.target == node.id && edge.target_port.0 as usize == slot
                            })
                        });
                    let reason = if wired {
                        Some(DynamicIdentifier::ParameterPort)
                    } else {
                        param.value.identifier().dynamic()
                    };
                    if let Some(reason) = reason {
                        found.push(DynamicIdentifierRef {
                            comp,
                            layer,
                            node: node.id,
                            param: param.key.clone(),
                            reason,
                        });
                    }
                }
            }
        }

        let mut found = Vec::new();
        for (comp_id, comp) in &self.compositions {
            for layer in &comp.layers {
                scan_graph(&layer.network, Some(*comp_id), Some(layer.id), &mut found);
            }
        }
        // The document's maps are unordered, so a caller that prints these
        // needs the order fixed somewhere; here is the only place that sees
        // all of them.
        found.sort_by(|a, b| (a.node.raw(), &a.param).cmp(&(b.node.raw(), &b.param)));
        found
    }

    /// Advance all four global id counters past the document's watermarks
    /// (call after loading a persisted document, REQ-LAYER-009).
    pub fn advance_id_counters(&self) {
        let watermarks = self.id_watermarks();
        NodeId::advance_counter_past(watermarks.node);
        EdgeId::advance_counter_past(watermarks.edge);
        CompId::advance_counter_past(watermarks.comp);
        LayerId::advance_counter_past(watermarks.layer);
        AssetId::advance_counter_past(watermarks.asset);
    }

    /// Structural validation of a deserialized document: the invariants
    /// serde cannot express (REQ-LAYER-009). Returns the first violation
    /// found; a valid document yields `Ok(())`.
    ///
    /// Checked: the root comp exists, composition map keys match the
    /// embedded ids, frame rates have no zero component (playback divides
    /// by them), layer ids are unique per composition and none is the
    /// reserved 0 ([`DocumentValidationError::ReservedLayerId`]),
    /// parent/track-matte references resolve, and no id equals `u64::MAX` (it
    /// could not have a successor). `layer.ref` network parameters are
    /// intentionally NOT
    /// checked — a reference may legitimately dangle after its target is
    /// deleted and errors at evaluation time instead.
    pub fn validate(&self) -> Result<(), DocumentValidationError> {
        self.validate_subnet_depth()?;
        if let Some(root) = self.root_comp
            && !self.compositions.contains_key(&root)
        {
            return Err(DocumentValidationError::MissingRoot(root));
        }
        for (comp_id, comp) in &self.compositions {
            if *comp_id != comp.id {
                return Err(DocumentValidationError::CompIdMismatch {
                    key: *comp_id,
                    embedded: comp.id,
                });
            }
            if comp.frame_rate.num == 0 || comp.frame_rate.den == 0 {
                return Err(DocumentValidationError::InvalidFrameRate(*comp_id));
            }
            let mut seen = std::collections::HashSet::new();
            for layer in &comp.layers {
                // Layer id 0 is reserved for "no layer", so a layer that
                // carries it is not a layer the document can talk about:
                // `eval::identifier_overlay` writes `AssetId::UNSET` (raw 0)
                // over an identifier parameter that does not stand still, so
                // evaluation must read 0 as unset, and a `layer.ref` naming 0
                // can never resolve. The reference row would offer the layer
                // and then do nothing. `LayerId::next` starts at 1, so this
                // rejects only a hand-edited file — and `compile.rs` feeds
                // `LayerId::new(0)` to the background node's deterministic id
                // precisely because no layer owns it.
                if layer.id.raw() == 0 {
                    return Err(DocumentValidationError::ReservedLayerId {
                        comp: *comp_id,
                        layer: layer.id,
                    });
                }
                if !seen.insert(layer.id) {
                    return Err(DocumentValidationError::DuplicateLayerId {
                        comp: *comp_id,
                        layer: layer.id,
                    });
                }
            }
            for layer in &comp.layers {
                if let Some(parent) = layer.parent
                    && !seen.contains(&parent)
                {
                    return Err(DocumentValidationError::DanglingLayerRef {
                        comp: *comp_id,
                        layer: layer.id,
                        kind: "parent",
                        target: parent,
                    });
                }
                if let Some(matte) = &layer.track_matte
                    && !seen.contains(&matte.layer)
                {
                    return Err(DocumentValidationError::DanglingLayerRef {
                        comp: *comp_id,
                        layer: layer.id,
                        kind: "track matte",
                        target: matte.layer,
                    });
                }
            }
        }
        // Node ids are document-globally unique (REQ-LAYER-009), across every
        // layer network (subnets included).
        let mut node_ids = std::collections::HashSet::new();
        for comp in self.compositions.values() {
            for layer in &comp.layers {
                check_unique_node_ids(&layer.network, &mut node_ids)?;
                check_param_ports(&layer.network)?;
            }
        }
        // `AssetId::UNSET` is what a reference that resolves to nothing holds
        // — an `AudioSource` naming no asset, a `media` node whose asset was
        // deleted. An entry keyed by it would give every one of those a real
        // asset to resolve to, which is the silent mis-link v9 removed. The
        // allocator never mints it, so only a hand-edited or crafted file can
        // carry one.
        if self.media_assets.contains_key(&AssetId::UNSET) {
            return Err(DocumentValidationError::UnsetAssetKey);
        }
        let watermarks = self.id_watermarks();
        for (kind, raw) in [
            ("node", watermarks.node),
            ("edge", watermarks.edge),
            ("comp", watermarks.comp),
            ("layer", watermarks.layer),
            ("asset", watermarks.asset),
        ] {
            if raw == u64::MAX {
                return Err(DocumentValidationError::IdExhausted { kind });
            }
        }
        Ok(())
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Node;
    use crate::id::{CompId, LayerId};
    use crate::types::FrameRate;

    fn test_comp() -> Composition {
        Composition::new(
            CompId::new(1),
            "Test Comp",
            (1920, 1080),
            FrameRate::new(30, 1),
            300,
        )
    }

    fn empty_layer(id: u64) -> Layer {
        Layer::new(LayerId::new(id), format!("Layer {id}"), Graph::new()).with_time(0, 0, 300)
    }

    /// The one authority on what composites: muted out, and once anything is
    /// soloed the rest are out too. The compositor's pre-pass and the Viewer's
    /// hit test both read this, so the truth table is pinned here.
    #[test]
    fn composites_follows_mute_and_solo() {
        let plain = empty_layer(1);
        let mut muted = empty_layer(2);
        muted.muted = true;
        let mut soloed = empty_layer(3);
        soloed.solo = true;
        let mut muted_solo = empty_layer(4);
        muted_solo.muted = true;
        muted_solo.solo = true;

        let comp = test_comp()
            .add_layer(plain.clone())
            .add_layer(muted.clone());
        assert!(comp.composites(&plain));
        assert!(!comp.composites(&muted));

        let soloing = comp.clone().add_layer(soloed.clone());
        assert!(
            !soloing.composites(&plain),
            "one soloed layer drops every layer that is not"
        );
        assert!(soloing.composites(&soloed));
        assert!(!soloing.composites(&muted));

        let both = test_comp()
            .add_layer(plain.clone())
            .add_layer(muted_solo.clone());
        assert!(
            !both.composites(&muted_solo),
            "mute wins over the layer's own solo"
        );
        assert!(
            !both.composites(&plain),
            "and the solo still drops the others"
        );
    }

    fn keyframed_channel(keys: &[(u64, f32)]) -> AnimationChannel {
        let mut curve = crate::animation::curve::KeyframeCurve::new();
        for &(frame, value) in keys {
            curve.insert(
                frame,
                value,
                crate::animation::interpolation::Interpolation::Linear,
            );
        }
        AnimationChannel::keyframes(curve)
    }

    #[test]
    fn composition_add_remove_layers() {
        let comp = test_comp()
            .add_layer(empty_layer(1))
            .add_layer(empty_layer(2))
            .add_layer(empty_layer(3));
        assert_eq!(comp.layer_count(), 3);

        let comp = comp.remove_layer(LayerId::new(2));
        assert_eq!(comp.layer_count(), 2);
        assert!(comp.get_layer(LayerId::new(2)).is_none());
        assert!(comp.get_layer(LayerId::new(1)).is_some());
        assert!(comp.get_layer(LayerId::new(3)).is_some());
    }

    /// Removing a parent leaves no layer pointing at an id the composition no
    /// longer has: its children fall back to the composition root, while a
    /// grandchild keeps the parent it still has.
    #[test]
    fn removing_a_parent_unparents_its_children() {
        let comp = test_comp()
            .add_layer(empty_layer(1))
            .add_layer(empty_layer(2).with_parent(LayerId::new(1)))
            .add_layer(empty_layer(3).with_parent(LayerId::new(2)));

        let comp = comp.remove_layer(LayerId::new(1));
        assert_eq!(comp.get_layer(LayerId::new(2)).unwrap().parent, None);
        assert_eq!(
            comp.get_layer(LayerId::new(3)).unwrap().parent,
            Some(LayerId::new(2)),
            "a grandchild keeps the parent that is still there"
        );
        assert!(
            comp.layers
                .iter()
                .all(|l| l.parent != Some(LayerId::new(1)))
        );
    }

    #[test]
    fn layer_duration_and_end_frame() {
        let layer = empty_layer(1).with_time(10, 5, 100);
        assert_eq!(layer.duration(), 95);
        assert_eq!(layer.end_frame(), 105);
    }

    /// The interval question and the sampling question have different
    /// answers before the layer starts, and conflating them is a real bug
    /// class: `local_frame` clamps at zero, so a layer starting at
    /// composition frame 5 reports its own `in_frame` at composition frame 0
    /// and passes a naive `>= in_frame` test while showing nothing.
    #[test]
    fn a_layer_is_not_displayed_before_it_starts() {
        let layer = empty_layer(1).with_time(5, 0, 100);

        assert_eq!(
            layer.local_frame(0),
            0,
            "the sampling formula still clamps, which is what it is for"
        );
        assert_eq!(
            layer.displayed_local_frame(0),
            None,
            "a layer that has not started is not on screen"
        );
        assert_eq!(layer.displayed_local_frame(4), None);
        assert_eq!(layer.displayed_local_frame(5), Some(0));
        assert_eq!(layer.displayed_local_frame(6), Some(1));
        // `[in, out)`: the out frame itself is past the end.
        assert_eq!(layer.displayed_local_frame(104), Some(99));
        assert_eq!(layer.displayed_local_frame(105), None);
    }

    /// A trimmed layer starts at its `in_frame`, and the frames before its
    /// start are still off screen however large the trim is.
    #[test]
    fn a_trimmed_layer_maps_its_start_onto_its_in_frame() {
        let layer = empty_layer(1).with_time(10, 20, 50);

        assert_eq!(layer.displayed_local_frame(0), None);
        assert_eq!(layer.displayed_local_frame(9), None);
        assert_eq!(layer.displayed_local_frame(10), Some(20));
        assert_eq!(layer.displayed_local_frame(39), Some(49));
        assert_eq!(layer.displayed_local_frame(40), None);
    }

    #[test]
    fn layer_negative_start_frame() {
        let layer = empty_layer(1).with_time(-30, 0, 60);
        assert_eq!(layer.start_frame, -30);
        assert_eq!(layer.end_frame(), 30);
    }

    #[test]
    fn layer_duplication_remaps_shell_bindings_and_preserves_keyframes() {
        use crate::animation::channel::ChannelSource;
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId, OutputPortIndex};

        let node = NodeId::next();
        let network = Graph::new()
            .add_node(Node::new(node, "constant").with_output("v", DataTypeId::SCALAR))
            .unwrap();
        let mut layer = Layer::new(LayerId::next(), "Source", network).with_time(12, 3, 90);
        layer.transform.position[0] =
            AnimationChannel::new(ChannelSource::NodeOutput(node, OutputPortIndex(0)));
        layer.opacity = keyframed_channel(&[(0, 0.25), (10, 0.75)]);
        let audio_asset = AssetId::next();
        layer.audio = Some(AudioSource {
            gain: AnimationChannel::new(ChannelSource::NodeOutput(node, OutputPortIndex(0))),
            ..AudioSource::new(audio_asset, 1)
        });
        layer.locked = true;
        let duplicate_id = LayerId::next();

        let duplicate = layer.duplicate_with_fresh_ids(duplicate_id);
        let duplicate_node = duplicate.network.node_ids().next().unwrap();
        assert_eq!(duplicate.id, duplicate_id);
        assert_ne!(duplicate_node, node);
        assert!(matches!(
            duplicate.transform.position[0].source,
            ChannelSource::NodeOutput(bound, OutputPortIndex(0)) if bound == duplicate_node
        ));
        assert_eq!(duplicate.opacity, layer.opacity);
        assert!(matches!(
            duplicate.audio.as_ref().unwrap().gain.source,
            ChannelSource::NodeOutput(bound, OutputPortIndex(0)) if bound == duplicate_node
        ));
        assert_eq!(duplicate.audio.as_ref().unwrap().asset_id, audio_asset);
        assert_eq!(duplicate.audio.as_ref().unwrap().stream_index, 1);
        assert_eq!(duplicate.start_frame, 12);
        assert_eq!((duplicate.in_frame, duplicate.out_frame), (3, 90));
        assert!(duplicate.locked);
    }

    /// The `&self` and `&mut self` spellings of the shell's channel list have
    /// to name the same fields: a field in one and not the other is a binding
    /// that duplicates but never validates, or validates but never clears.
    #[test]
    fn shell_channel_lists_cover_the_same_fields() {
        let mut layer = empty_layer(1);
        layer.audio = Some(AudioSource::new(AssetId::next(), 0));
        layer.time_remap = Some(AnimationChannel::constant(0.0));
        assert_eq!(layer.shell_channels().len(), 10, "every optional field set");
        assert_eq!(
            layer.shell_channels().len(),
            layer.shell_channels_mut().len()
        );

        let bare = empty_layer(2);
        assert_eq!(bare.shell_channels().len(), 8, "neither optional field");
    }

    /// A document whose layers drive each other's shells through `layer.info`
    /// **opens**: the bindings that close the cycle are dropped, the rest of
    /// the document is untouched, and the caller is handed what to warn
    /// about.
    #[test]
    fn loading_breaks_a_shell_binding_cycle_instead_of_refusing_the_document() {
        use crate::animation::channel::ChannelSource;
        use crate::composition::validate::{LAYER_INFO_LAYER_PARAM, LAYER_INFO_TYPE_KEY};
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId, OutputPortIndex};

        // Two layers, each with a `layer.info` reading the other, each with
        // its shell x position bound to that reader's output.
        let reader = |id: u64, node: u64, target: u64| {
            let network = Graph::new()
                .add_node(
                    Node::new(NodeId::new(node), LAYER_INFO_TYPE_KEY)
                        .with_param(
                            LAYER_INFO_LAYER_PARAM,
                            crate::graph::ParameterValue::String(target.to_string()),
                        )
                        .with_output("position", DataTypeId::VEC2),
                )
                .unwrap();
            let mut layer = Layer::new(LayerId::new(id), format!("Shell {id}"), network);
            layer.transform.position[0] = AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(node),
                OutputPortIndex(0),
            ));
            layer.opacity = keyframed_channel(&[(0, 0.25), (10, 0.75)]);
            layer
        };
        let comp = Composition::new(
            CompId::new(1),
            "Cyclic",
            (16, 16),
            FrameRate::new(30, 1),
            300,
        )
        .add_layer({
            // Layer 1 holds a **second** shell binding, to a node whose
            // upstream reaches no reader at all. It is not on the cycle, so
            // the repair must not take it: clearing every binding of a
            // layer that appears in the chain would delete work the user did
            // for an unrelated parameter.
            let mut layer = reader(1, 100, 2);
            layer.network = layer
                .network
                .add_node(
                    Node::new(NodeId::new(150), "math.scalar")
                        .with_output("out", DataTypeId::SCALAR),
                )
                .unwrap();
            layer.transform.scale[0] = AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(150),
                OutputPortIndex(0),
            ));
            layer
        })
        .add_layer(reader(2, 200, 1))
        // A bystander: bound to a reader of layer 1, which is in the cycle,
        // but nothing reads layer 3 back. Its binding is not part of any
        // cycle and must survive — clearing the whole composition instead of
        // the chain would take it too.
        .add_layer(reader(3, 300, 1));
        let keyed_opacity = comp.layers[0].opacity.clone();
        let document = Document::default().with_composition(comp);

        let (repaired, notes) = document.break_shell_bind_cycles();

        assert_eq!(notes.len(), 1, "one cycle, reported once");
        assert_eq!(notes[0].comp, CompId::new(1));
        assert_eq!(
            notes[0].chain,
            vec![LayerId::new(1), LayerId::new(2), LayerId::new(1)]
        );
        assert_eq!(
            notes[0].cleared, 2,
            "one binding per edge of the cycle, not every binding its layers hold"
        );
        assert!(notes[0].exact, "the walk followed every edge of it exactly");

        let comp = repaired.get_composition(CompId::new(1)).unwrap();
        for layer in comp.layers.iter() {
            let expected = if layer.id == LayerId::new(3) {
                ChannelSource::NodeOutput(NodeId::new(300), OutputPortIndex(0))
            } else {
                ChannelSource::Constant(ChannelSource::DEFAULT_VALUE)
            };
            assert_eq!(
                layer.transform.position[0].source, expected,
                "layer {:?}: only the chain's bindings are replaced, by what they evaluated to",
                layer.id
            );
            assert_eq!(
                layer.opacity, keyed_opacity,
                "an unbound shell channel is left alone"
            );
            assert!(
                layer
                    .network
                    .node(NodeId::new(layer.id.raw() * 100))
                    .is_some(),
                "the network is untouched"
            );
        }
        let first = &comp.layers[0];
        assert_eq!(
            first.transform.scale[0].source,
            ChannelSource::NodeOutput(NodeId::new(150), OutputPortIndex(0)),
            "the binding that carries no cycle edge survives on a layer that is on the cycle"
        );
        assert!(validate::validate_shell_bind_cycles(comp).is_ok());
        assert_eq!(repaired.validate(), Ok(()));

        let (again, notes) = repaired.break_shell_bind_cycles();
        assert!(notes.is_empty(), "idempotent");
        assert_eq!(
            again.get_composition(CompId::new(1)).unwrap().layers[0]
                .transform
                .position[0]
                .source,
            ChannelSource::Constant(ChannelSource::DEFAULT_VALUE)
        );
    }

    /// A cycle the walk could only approximate is **warned about and left
    /// alone**. The shell reads zero from those bindings either way, so
    /// dropping them buys nothing — and if the approximation was wrong, it
    /// would delete a binding over a loop that never existed.
    #[test]
    fn loading_reports_an_inexact_cycle_without_touching_its_bindings() {
        use crate::animation::channel::ChannelSource;
        use crate::composition::validate::{LAYER_INFO_LAYER_PARAM, LAYER_INFO_TYPE_KEY};
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};

        // Each layer drives its shell from a node with two outputs, fed by a
        // reader of the other layer. Which of the two outputs the reader
        // reaches is not something the graph says.
        let reader = |id: u64, info: u64, split: u64, target: u64| {
            let network = Graph::new()
                .add_node(
                    Node::new(NodeId::new(info), LAYER_INFO_TYPE_KEY)
                        .with_param(
                            LAYER_INFO_LAYER_PARAM,
                            crate::graph::ParameterValue::String(target.to_string()),
                        )
                        .with_output("position", DataTypeId::VEC2),
                )
                .unwrap()
                .add_node(
                    Node::new(NodeId::new(split), "math.scalar")
                        .with_input("value", &[DataTypeId::VEC2])
                        .with_output("a", DataTypeId::SCALAR)
                        .with_output("b", DataTypeId::SCALAR),
                )
                .unwrap()
                .add_edge(
                    EdgeId::new(split + 1),
                    NodeId::new(info),
                    OutputPortIndex(0),
                    NodeId::new(split),
                    InputPortIndex(0),
                )
                .unwrap();
            let mut layer = Layer::new(LayerId::new(id), format!("Split {id}"), network);
            layer.transform.position[0] = AnimationChannel::new(ChannelSource::NodeOutput(
                NodeId::new(split),
                OutputPortIndex(0),
            ));
            layer
        };
        let comp = Composition::new(
            CompId::new(1),
            "Approximate",
            (16, 16),
            FrameRate::new(30, 1),
            300,
        )
        .add_layer(reader(1, 100, 110, 2))
        .add_layer(reader(2, 200, 210, 1));
        let document = Document::default().with_composition(comp);

        let (repaired, notes) = document.break_shell_bind_cycles();

        assert_eq!(notes.len(), 1, "reported once, not looped over");
        assert!(!notes[0].exact);
        assert_eq!(notes[0].cleared, 0, "nothing was dropped");

        let comp = repaired.get_composition(CompId::new(1)).unwrap();
        assert_eq!(
            comp.layers[0].transform.position[0].source,
            ChannelSource::NodeOutput(NodeId::new(110), OutputPortIndex(0)),
            "the user's binding is still there"
        );
        assert_eq!(
            comp.layers[1].transform.position[0].source,
            ChannelSource::NodeOutput(NodeId::new(210), OutputPortIndex(0))
        );
    }

    /// A one-way binding is the ordinary use of the feature: the repair must
    /// not touch it.
    #[test]
    fn loading_leaves_an_acyclic_shell_binding_alone() {
        use crate::animation::channel::ChannelSource;
        use crate::composition::validate::{LAYER_INFO_LAYER_PARAM, LAYER_INFO_TYPE_KEY};
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId, OutputPortIndex};

        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(100), LAYER_INFO_TYPE_KEY)
                    .with_param(
                        LAYER_INFO_LAYER_PARAM,
                        crate::graph::ParameterValue::String("2".into()),
                    )
                    .with_output("position", DataTypeId::VEC2),
            )
            .unwrap();
        let mut reader = Layer::new(LayerId::new(1), "Reader", network);
        reader.transform.position[0] = AnimationChannel::new(ChannelSource::NodeOutput(
            NodeId::new(100),
            OutputPortIndex(0),
        ));
        let comp = Composition::new(CompId::new(1), "Fine", (16, 16), FrameRate::new(30, 1), 300)
            .add_layer(reader)
            .add_layer(empty_layer(2));
        let document = Document::default().with_composition(comp);

        let (repaired, notes) = document.clone().break_shell_bind_cycles();
        assert!(notes.is_empty());
        assert_eq!(
            repaired.get_composition(CompId::new(1)).unwrap().layers[0]
                .transform
                .position[0]
                .source,
            ChannelSource::NodeOutput(NodeId::new(100), OutputPortIndex(0)),
            "the binding survives"
        );
    }

    #[test]
    fn composition_reorder() {
        let comp = test_comp()
            .add_layer(empty_layer(1))
            .add_layer(empty_layer(2))
            .add_layer(empty_layer(3));

        let comp = comp.reorder_layer(0, 2);
        assert_eq!(comp.layers[0].id, LayerId::new(2));
        assert_eq!(comp.layers[1].id, LayerId::new(3));
        assert_eq!(comp.layers[2].id, LayerId::new(1));
    }

    #[test]
    fn composition_insert_layer() {
        let comp = test_comp()
            .add_layer(empty_layer(1))
            .add_layer(empty_layer(3));

        let comp = comp.insert_layer(1, empty_layer(2));
        assert_eq!(comp.layers[0].id, LayerId::new(1));
        assert_eq!(comp.layers[1].id, LayerId::new(2));
        assert_eq!(comp.layers[2].id, LayerId::new(3));
    }

    #[test]
    fn blend_mode_default() {
        assert_eq!(BlendMode::default(), BlendMode::Normal);
    }

    #[test]
    fn layer_reserved_fields_default_to_none() {
        let layer = empty_layer(1);
        assert!(layer.time_remap.is_none());
        assert!(layer.track_matte.is_none());
        assert!(!layer.adjustment);
    }

    #[test]
    fn layer_has_frame_output_detection() {
        use crate::id::{DataTypeId, NodeId};
        // Empty network: no Out node → no frame output (null layer).
        assert!(!empty_layer(1).has_frame_output());

        // Network with an Out node carrying a `frame` input.
        let out = crate::graph::Node::new(NodeId::new(2), crate::network::NET_OUT_TYPE_KEY)
            .with_input(crate::network::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]);
        let network = Graph::new().add_node(out).unwrap();
        let layer = Layer::new(LayerId::new(3), "Solid", network);
        assert!(layer.has_frame_output());
    }

    #[test]
    fn layer_parenting() {
        let parent = empty_layer(1);
        let child = empty_layer(2).with_parent(parent.id);
        assert_eq!(child.parent, Some(LayerId::new(1)));
    }

    /// `fold_component_params` reaches every graph of the document: the flat
    /// graph, each layer network, and a subnet inside a layer network.
    #[test]
    fn fold_component_params_reaches_every_graph_of_the_document() {
        use crate::graph::{Node, ParameterValue};
        use crate::id::{DataTypeId, NodeId};

        let v4_rect = |id: u64, cx: f32, cy: f32| {
            Node::new(NodeId::new(id), "shape.rect")
                .with_output("output", DataTypeId::GEOMETRY)
                .with_param("center_x", ParameterValue::Float(cx))
                .with_param("center_y", ParameterValue::Float(cy))
        };
        let center = |graph: &Graph, id: u64| {
            let value = &graph
                .node(NodeId::new(id))
                .unwrap_or_else(|| panic!("node {id}"))
                .parameters
                .iter()
                .find(|p| p.key == "center")
                .unwrap_or_else(|| panic!("node {id} center"))
                .value;
            match value {
                ParameterValue::Channel2(chs) => chs
                    .iter()
                    .map(|ch| match ch.source {
                        ChannelSource::Constant(v) => v,
                        ref other => panic!("{other:?}"),
                    })
                    .collect::<Vec<_>>(),
                other => panic!("{other:?}"),
            }
        };

        let inner = Graph::new().add_node(v4_rect(30, 5.0, 6.0)).unwrap();
        let network = Graph::new()
            .add_node(v4_rect(20, 3.0, 4.0))
            .unwrap()
            .add_node(
                Node::new(NodeId::new(21), "subnet")
                    .with_subnet(inner)
                    .with_output("out", DataTypeId::GEOMETRY),
            )
            .unwrap();
        let comp = Composition::new(
            CompId::new(100),
            "Comp",
            (64, 64),
            FrameRate::new(30, 1),
            100,
        )
        .add_layer(Layer::new(LayerId::new(200), "L", network));
        let document = Document::new().with_composition(comp);

        let folded = document.fold_component_params();
        let network = &folded.get_composition(CompId::new(100)).unwrap().layers[0].network;
        assert_eq!(center(network, 20), vec![3.0, 4.0]);
        let subnet = network
            .node(NodeId::new(21))
            .unwrap()
            .subnet
            .clone()
            .expect("subnet preserved");
        assert_eq!(center(&subnet, 30), vec![5.0, 6.0]);
        assert_eq!(folded.validate(), Ok(()));
    }

    /// Loading upgrades parameter ports in two ways: a legacy pin that
    /// predates `is_param` is flagged, and a port whose stored accepted set
    /// is narrower than what its parameter takes today is widened. Without
    /// the second, an old project would refuse a `VEC4` connection into a
    /// 4-component parameter that an identical new project accepts.
    #[test]
    fn normalize_param_ports_flags_legacy_pins_and_widens_accepted_types() {
        use crate::animation::channel::AnimationChannel;
        use crate::graph::{InputPort, Node, ParameterValue};
        use crate::id::{DataTypeId, NodeId};

        let colour = || {
            ParameterValue::Channel4([
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
                AnimationChannel::constant(1.0),
            ])
        };
        let narrow_port = |name: &str, is_param: bool| InputPort {
            name: name.into(),
            accepted_types: vec![DataTypeId::COLOR],
            is_param,
            is_variadic: false,
        };
        let mut node = Node::new(NodeId::new(1), "rasterize")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param("color", colour())
            .with_param("tint", colour());
        // A v3 pin (never flagged) and a port that was exposed before
        // 4-component parameters accepted VEC4.
        node.inputs.push(narrow_port("color", false));
        node.inputs.push(narrow_port("tint", true));

        let normalized = normalize_param_ports(&Graph::new().add_node(node).unwrap());
        let node = normalized.node(NodeId::new(1)).unwrap();
        for name in ["color", "tint"] {
            let port = node.inputs.iter().find(|p| p.name == name).unwrap();
            assert!(port.is_param, "{name} is a parameter port");
            assert_eq!(
                port.accepted_types,
                vec![DataTypeId::COLOR, DataTypeId::VEC4],
                "{name} takes either reading of its four floats"
            );
        }
        // The data input is untouched, and a second pass changes nothing.
        assert_eq!(
            node.inputs[0].accepted_types,
            vec![DataTypeId::GEOMETRY],
            "an ordinary input is left alone"
        );
        assert!(!node.inputs[0].is_param);
        assert_eq!(normalize_param_ports(&normalized), normalized);
    }

    #[test]
    fn normalize_net_in_ports_appends_the_frame_index_port() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId};
        use crate::network as net;

        // Pre-`f` layer In node, plus a subnet whose inner In node defines
        // the subnet's pin interface and must keep its shape.
        let inner = Graph::new()
            .add_node(
                Node::new(NodeId::new(20), net::NET_IN_TYPE_KEY)
                    .with_output("gain", DataTypeId::SCALAR),
            )
            .unwrap();
        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10), net::NET_IN_TYPE_KEY)
                    .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
                    .with_output(net::PORT_TIME, DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(11), "subnet").with_subnet(inner))
            .unwrap();
        let doc = Document::default().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "L1",
            network,
        )));

        let doc = doc.normalize_net_in_ports();
        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let in_node = net::find_in_node(&comp.layers[0].network).unwrap();
        // Appended at the end so index-addressed edges stay valid.
        assert_eq!(in_node.outputs.len(), 3);
        let appended = in_node.outputs.last().unwrap();
        assert_eq!(appended.name, net::PORT_FRAME_INDEX);
        assert_eq!(appended.data_type, DataTypeId::SCALAR);
        // The subnet's inner In node keeps its pin interface.
        let subnet = comp.layers[0].network.node(NodeId::new(11)).unwrap();
        let inner_in = net::find_in_node(subnet.subnet.as_deref().unwrap()).unwrap();
        assert_eq!(inner_in.outputs.len(), 1);

        // Idempotent.
        let again = doc.clone().normalize_net_in_ports();
        let comp = again.get_composition(CompId::new(1)).unwrap();
        let in_again = net::find_in_node(&comp.layers[0].network).unwrap();
        assert_eq!(in_again.outputs.len(), 3);
    }

    #[test]
    fn excessive_subnet_nesting_is_rejected_iteratively() {
        let mut graph = Graph::new();
        for raw in 1..=(MAX_SUBNET_DEPTH as u64 + 1) {
            graph = Graph::new()
                .add_node(Node::new(NodeId::new(raw), "subnet").with_subnet(graph))
                .unwrap();
        }
        let document = Document::new().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "Deep",
            graph,
        )));
        assert_eq!(
            document.validate(),
            Err(DocumentValidationError::SubnetDepthExceeded {
                limit: MAX_SUBNET_DEPTH
            })
        );
    }

    #[test]
    fn normalize_net_in_ports_keeps_an_existing_f_port() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId};
        use crate::network as net;

        // A user-defined custom port already claiming the builtin name.
        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10), net::NET_IN_TYPE_KEY)
                    .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR),
            )
            .unwrap();
        let doc = Document::default().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "L1",
            network,
        )));
        let doc = doc.normalize_net_in_ports();
        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let in_node = net::find_in_node(&comp.layers[0].network).unwrap();
        assert_eq!(in_node.outputs.len(), 1);
    }

    /// The layer templates' In nodes carry no `source` and `add_custom_port`
    /// refuses the reserved name, so turning a layer into an adjustment layer
    /// is the only way its network can read the lower stack.
    #[test]
    fn set_adjustment_gives_the_in_node_a_source_port() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId};
        use crate::network as net;

        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10), net::NET_IN_TYPE_KEY)
                    .with_output(net::PORT_BASE_GEOMETRY, DataTypeId::GEOMETRY)
                    .with_output(net::PORT_TIME, DataTypeId::SCALAR)
                    .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR),
            )
            .unwrap();
        let mut layer = Layer::new(LayerId::new(1), "L1", network);
        let names = |layer: &Layer| -> Vec<String> {
            net::find_in_node(&layer.network)
                .unwrap()
                .outputs
                .iter()
                .map(|p| p.name.clone())
                .collect()
        };

        layer.set_adjustment(true);
        assert!(layer.adjustment);
        assert_eq!(names(&layer), ["base_geometry", "t", "f", "source"]);
        let source = net::find_in_node(&layer.network).unwrap().outputs[3].clone();
        assert_eq!(source.data_type, DataTypeId::FRAME_BUFFER);

        // Idempotent, and turning it off keeps the port (it reads transparent).
        layer.set_adjustment(true);
        layer.set_adjustment(false);
        assert!(!layer.adjustment);
        assert_eq!(names(&layer), ["base_geometry", "t", "f", "source"]);
    }

    /// Turning a layer into an adjustment layer feeds an unfed Out `frame`
    /// from `source` (pass-through), and leaves a fed one alone.
    #[test]
    fn set_adjustment_wires_source_only_into_an_unfed_frame() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
        use crate::network as net;

        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10), net::NET_IN_TYPE_KEY)
                    .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(11), net::NET_OUT_TYPE_KEY)
                    .with_input(net::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap();
        let into_frame = |graph: &Graph| -> Vec<(NodeId, OutputPortIndex)> {
            graph
                .edges()
                .filter(|e| e.target == NodeId::new(11))
                .map(|e| (e.source, e.source_port))
                .collect()
        };

        let mut unfed = Layer::new(LayerId::new(1), "Unfed", network.clone());
        unfed.set_adjustment(true);
        // `source` is appended after `f`.
        assert_eq!(
            into_frame(&unfed.network),
            [(NodeId::new(10), OutputPortIndex(1))]
        );
        // Idempotent: the frame is fed now.
        unfed.set_adjustment(true);
        assert_eq!(into_frame(&unfed.network).len(), 1);

        let content =
            Node::new(NodeId::new(12), "test").with_output("out", DataTypeId::FRAME_BUFFER);
        let fed = network
            .add_node(content)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(12),
                OutputPortIndex(0),
                NodeId::new(11),
                InputPortIndex(0),
            )
            .unwrap();
        let mut fed = Layer::new(LayerId::new(2), "Fed", fed);
        fed.set_adjustment(true);
        assert_eq!(
            into_frame(&fed.network),
            [(NodeId::new(12), OutputPortIndex(0))]
        );
    }

    /// A project saved with an adjustment layer whose In node lacks `source`
    /// is repaired on load; a plain layer is not given one.
    #[test]
    fn normalize_net_in_ports_adds_source_to_adjustment_layers_only() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId};
        use crate::network as net;

        let network = || {
            Graph::new()
                .add_node(
                    Node::new(NodeId::new(10), net::NET_IN_TYPE_KEY)
                        .with_output(net::PORT_FRAME_INDEX, DataTypeId::SCALAR),
                )
                .unwrap()
        };
        let mut adjustment = Layer::new(LayerId::new(1), "Adj", network());
        adjustment.adjustment = true;
        let plain = Layer::new(LayerId::new(2), "Plain", network());
        let doc = Document::default()
            .with_composition(test_comp().add_layer(adjustment).add_layer(plain))
            .normalize_net_in_ports();
        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let has_source = |id| {
            net::find_in_node(&comp.get_layer(LayerId::new(id)).unwrap().network)
                .unwrap()
                .outputs
                .iter()
                .any(|p| p.name == net::PORT_SOURCE)
        };
        assert!(has_source(1));
        assert!(!has_source(2));
    }

    /// A document whose innermost subnet declares a pin (`stale`, wired from a
    /// constant) that its inner In does not: the drift load-time repair has to
    /// resolve, at the cost of that one edge.
    fn document_with_drifted_subnet_pins() -> Document {
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
        use crate::network as net;

        // Innermost subnet: its inner In declares `amount`, its pins say
        // `stale` — the shape a project written before pin derivation holds.
        let innermost = net::new_subnet_inner_graph(NodeId::new(30), NodeId::new(31));
        let innermost = net::add_custom_port(
            innermost,
            NodeId::new(30),
            "amount",
            net::CustomPortType::Float,
            net::NetworkContext::Subnet,
        )
        .unwrap();
        let mut inner_subnet = Node::new(NodeId::new(20), net::SUBNET_TYPE_KEY);
        inner_subnet.inputs = vec![crate::graph::InputPort {
            name: "stale".into(),
            accepted_types: vec![DataTypeId::SCALAR],
            is_param: false,
            is_variadic: false,
        }];
        inner_subnet.subnet = Some(std::sync::Arc::new(innermost));

        // The enclosing subnet holds it beside a constant wired to the stale
        // pin; the edge must survive as the pin it was drawn to disappears.
        let middle = net::new_subnet_inner_graph(NodeId::new(21), NodeId::new(22))
            .add_node(inner_subnet)
            .unwrap()
            .add_node(
                Node::new(NodeId::new(23), "constant").with_output("value", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(200),
                NodeId::new(23),
                OutputPortIndex(0),
                NodeId::new(20),
                InputPortIndex(0),
            )
            .unwrap();
        let mut outer_subnet = Node::new(NodeId::new(10), net::SUBNET_TYPE_KEY);
        outer_subnet.subnet = Some(std::sync::Arc::new(middle));
        let network = Graph::new().add_node(outer_subnet).unwrap();

        Document::default().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "L1",
            network,
        )))
    }

    /// Load-time drift repair reaches every subnet the document owns, at any
    /// depth: pins that disagree with the inner In / Out are rebuilt from it,
    /// the outer edges follow by name, and a second pass changes nothing.
    #[test]
    fn sync_subnet_pins_repairs_nested_drift_on_load() {
        use crate::id::NodeId;
        use crate::network as net;

        let doc = document_with_drifted_subnet_pins().sync_subnet_pins();

        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let outer = comp.layers[0].network.node(NodeId::new(10)).unwrap();
        assert_eq!(
            outer
                .outputs
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            vec![net::PORT_FRAME],
            "the enclosing subnet's own pins are derived too"
        );
        let middle = outer.subnet.as_deref().unwrap();
        let inner = middle.node(NodeId::new(20)).unwrap();
        assert_eq!(
            inner
                .inputs
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            vec!["amount"],
            "the nested subnet is repaired from its own inner In"
        );
        assert_eq!(
            inner.parameters.len(),
            1,
            "the promotion parameter comes with the pin"
        );
        assert_eq!(
            middle.edges().count(),
            0,
            "the edge into the vanished pin is gone rather than left on a stale index"
        );

        let again = doc.clone().sync_subnet_pins();
        assert_eq!(again, doc, "the repair is idempotent");
    }

    /// Diagnostics collected around a `WARN`-level capture (`LOW-CORE-04` / `SWEEP-5-10`).
    struct WarningCapture {
        output: String,
        max_level_before: tracing::metadata::LevelFilter,
        max_level_inside: tracing::metadata::LevelFilter,
        warn_enabled_inside: bool,
        thread_id: std::thread::ThreadId,
    }

    impl std::fmt::Display for WarningCapture {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "output={:?}, max_level_before={:?}, max_level_inside={:?}, \
                 warn_enabled_inside={}, thread_id={:?}",
                self.output,
                self.max_level_before,
                self.max_level_inside,
                self.warn_enabled_inside,
                self.thread_id
            )
        }
    }

    /// The `WARN`-level output of `f`, plus subscriber diagnostics to pinpoint
    /// flaky failures if capture ever comes back empty.
    fn capture_warnings(f: impl FnOnce()) -> WarningCapture {
        #[derive(Clone, Default)]
        struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
            type Writer = Self;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let max_level_before = tracing::metadata::LevelFilter::current();
        let mut max_level_inside = tracing::metadata::LevelFilter::OFF;
        let mut warn_enabled_inside = false;
        let sink = Sink::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(sink.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            max_level_inside = tracing::metadata::LevelFilter::current();
            warn_enabled_inside = tracing::enabled!(tracing::Level::WARN);
            f();
        });
        WarningCapture {
            output: String::from_utf8(sink.0.lock().unwrap().clone()).unwrap(),
            max_level_before,
            max_level_inside,
            warn_enabled_inside,
            thread_id: std::thread::current().id(),
        }
    }

    /// The `WARN`-level output of `f`, as text.
    fn warnings_from(f: impl FnOnce()) -> String {
        capture_warnings(f).output
    }

    /// A repair that deletes a pin deletes the outer edges drawn to it, and it
    /// runs on load — so a stored document whose pins drifted loses wiring with
    /// no user action to attribute it to. That has to leave a trace.
    #[test]
    fn a_load_time_pin_removal_is_logged() {
        let mut repaired_doc = None;
        let capture = capture_warnings(|| {
            repaired_doc = Some(document_with_drifted_subnet_pins().sync_subnet_pins());
        });
        let repaired = repaired_doc.expect("sync_subnet_pins ran");
        let middle = repaired.get_composition(CompId::new(1)).unwrap().layers[0]
            .network
            .node(crate::id::NodeId::new(10))
            .unwrap()
            .subnet
            .as_deref()
            .unwrap();
        let remaining_stale_pins = middle
            .node(crate::id::NodeId::new(20))
            .unwrap()
            .inputs
            .iter()
            .filter(|p| p.name == "stale")
            .count();
        let remaining_edges = middle.edges().count();
        assert!(
            capture.output.contains("subnet pin removed on load"),
            "the removal was silent; {capture}, \
             remaining_stale_pins={remaining_stale_pins}, remaining_edges={remaining_edges}"
        );
        assert!(
            capture.output.contains("dropped_edges=1"),
            "the removal did not report dropped_edges=1; {capture}, \
             remaining_stale_pins={remaining_stale_pins}, remaining_edges={remaining_edges}"
        );
    }

    /// The same removal reached through an ordinary edit is what the user
    /// asked for, so it stays out of the warning stream: the shared branch in
    /// `network::sync_subnet_pins` logs at debug and only the load-time caller
    /// escalates.
    #[test]
    fn an_edit_time_pin_removal_is_not_warned_about() {
        use crate::id::NodeId;

        let doc = document_with_drifted_subnet_pins();
        let middle = doc.get_composition(CompId::new(1)).unwrap().layers[0]
            .network
            .node(NodeId::new(10))
            .unwrap()
            .subnet
            .as_deref()
            .unwrap()
            .clone();

        let logged = warnings_from(|| {
            let repaired = crate::network::sync_subnet_pins(middle, NodeId::new(20)).unwrap();
            assert!(
                repaired
                    .node(NodeId::new(20))
                    .unwrap()
                    .inputs
                    .iter()
                    .all(|p| p.name != "stale"),
                "the pin really was removed, so the silence is about the log"
            );
        });
        assert_eq!(logged, "", "an edit-path removal warned: {logged:?}");
    }

    #[test]
    fn normalize_node_type_aliases_rewrites_video_to_media() {
        use crate::graph::Node;
        use crate::id::NodeId;

        // `video` nodes in the flat graph, a layer network, and a nested
        // subnet — every place a persisted document can carry one.
        let inner = Graph::new()
            .add_node(Node::new(NodeId::new(20), "video"))
            .unwrap();
        let network = Graph::new()
            .add_node(Node::new(NodeId::new(10), "video"))
            .unwrap()
            .add_node(Node::new(NodeId::new(11), "subnet").with_subnet(inner))
            .unwrap();
        let doc = Document::new().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "L1",
            network,
        )));

        // A persisted document arrives as RON text; parse it directly and
        // normalize, exactly as the archive loader does.
        let text = ron::to_string(&doc).unwrap();
        let parsed: Document = ron::from_str(&text).unwrap();
        let doc = parsed.normalize_node_type_aliases();

        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let network = &comp.layers[0].network;
        assert_eq!(
            network.node(NodeId::new(10)).unwrap().type_key,
            "image.media"
        );
        let subnet = network.node(NodeId::new(11)).unwrap();
        assert_eq!(subnet.type_key, crate::network::SUBNET_TYPE_KEY);
        assert_eq!(
            subnet
                .subnet
                .as_deref()
                .unwrap()
                .node(NodeId::new(20))
                .unwrap()
                .type_key,
            "image.media"
        );

        // Idempotent, and already-canonical keys are untouched.
        let again = doc.clone().normalize_node_type_aliases();
        assert_eq!(again, doc);
    }

    #[test]
    fn normalize_node_type_aliases_upgrades_arity_split_nodes_to_polymorphic() {
        use crate::graph::{Node, ParameterValue};
        use crate::id::{DataTypeId, NodeId};

        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "value.vec3")
                    .with_output("value", DataTypeId::VEC3)
                    .with_param("value", ParameterValue::vec3(1.0, 2.0, 3.0)),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(2), "vector.construct.vec4")
                    .with_output("vector", DataTypeId::VEC4),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(3), "vector.split.vec2")
                    .with_input("vector", &[DataTypeId::VEC2])
                    .with_output("x", DataTypeId::SCALAR)
                    .with_output("y", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(4), "vector.cross.vec2")
                    .with_input("a", &[DataTypeId::VEC2])
                    .with_input("b", &[DataTypeId::VEC2])
                    .with_output("cross", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(5), "field.compose.vec3")
                    .with_input("x", &[DataTypeId::FIELD])
                    .with_input("y", &[DataTypeId::FIELD])
                    .with_input("z", &[DataTypeId::FIELD])
                    .with_output("field", DataTypeId::FIELD),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(6), "field.multiply")
                    .with_input("left", &[DataTypeId::FIELD])
                    .with_input("right", &[DataTypeId::FIELD])
                    .with_output("field", DataTypeId::FIELD),
            )
            .unwrap();

        let doc = Document::new()
            .with_composition(test_comp().add_layer(Layer::new(LayerId::new(1), "L", network)))
            .normalize_node_type_aliases();
        let net = &doc.get_composition(CompId::new(1)).unwrap().layers[0].network;

        let param_str = |id: u64, key: &str| {
            net.node(NodeId::new(id))
                .unwrap()
                .parameters
                .iter()
                .find(|p| p.key == key)
                .and_then(|p| p.value.as_str())
                .map(str::to_string)
        };

        assert_eq!(net.node(NodeId::new(1)).unwrap().type_key, "value.constant");
        assert_eq!(param_str(1, "type").as_deref(), Some("vec3"));

        assert_eq!(
            net.node(NodeId::new(2)).unwrap().type_key,
            "vector.construct"
        );
        assert_eq!(param_str(2, "dim").as_deref(), Some("vec4"));

        let split = net.node(NodeId::new(3)).unwrap();
        assert_eq!(split.type_key, "vector.split");
        assert_eq!(split.outputs.len(), 4);
        assert_eq!(split.inputs[0].accepted_types.len(), 3);

        let cross = net.node(NodeId::new(4)).unwrap();
        assert_eq!(cross.type_key, "vector.cross");
        assert_eq!(param_str(4, "dim").as_deref(), Some("vec2"));
        assert_eq!(cross.outputs[0].name, "result");
        assert_eq!(cross.outputs[0].data_type, DataTypeId::SCALAR);

        let compose = net.node(NodeId::new(5)).unwrap();
        assert_eq!(compose.type_key, "field.compose");
        assert_eq!(param_str(5, "dim").as_deref(), Some("vec3"));
        assert_eq!(compose.inputs.len(), 4);

        assert_eq!(net.node(NodeId::new(6)).unwrap().type_key, "field.math");
        assert_eq!(param_str(6, "op").as_deref(), Some("multiply"));
    }

    #[test]
    fn normalize_variadic_input_ports_flags_legacy_slots_and_appends_when_connected() {
        use crate::graph::{InputPort, Node};
        use crate::id::{DataTypeId, InputPortIndex, NodeId, OutputPortIndex};
        use crate::registry::{NodeCategory, NodeRegistry, NodeTemplate};

        let mut registry = NodeRegistry::new();
        registry.register(
            NodeTemplate::new("path_array", "Path Array", NodeCategory::Geometry)
                .with_input(InputPort {
                    name: "path".into(),
                    accepted_types: vec![DataTypeId::GEOMETRY],
                    is_param: false,
                    is_variadic: false,
                })
                .with_variadic_input_group(InputPort {
                    name: "instance_source".into(),
                    accepted_types: vec![DataTypeId::GEOMETRY],
                    is_param: false,
                    is_variadic: false,
                }),
        );

        let source = Node::new(NodeId::new(1), "source")
            .with_output("geometry", DataTypeId::GEOMETRY)
            .with_output("scalar", DataTypeId::SCALAR);
        let legacy = Node::new(NodeId::new(2), "path_array")
            .with_input("path", &[DataTypeId::GEOMETRY])
            .with_input("instance_source", &[DataTypeId::GEOMETRY])
            .with_param("count", crate::graph::ParameterValue::Int(10));
        let inner_legacy = Node::new(NodeId::new(4), "path_array")
            .with_input("path", &[DataTypeId::GEOMETRY])
            .with_input("instance_source", &[DataTypeId::GEOMETRY]);
        let subnet = Node::new(NodeId::new(3), "subnet")
            .with_subnet(Graph::new().add_node(inner_legacy).unwrap());
        let network = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(legacy)
            .unwrap()
            .expose_param_port(NodeId::new(2), "count")
            .unwrap()
            .add_node(subnet)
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
            .unwrap();
        let doc = Document::default()
            .with_composition(test_comp().add_layer(Layer::new(LayerId::new(1), "Legacy", network)))
            .normalize_variadic_input_ports(&registry);

        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let network = &comp.layers[0].network;
        let migrated = network.node(NodeId::new(2)).unwrap();
        assert_eq!(migrated.inputs.len(), 4);
        assert_eq!(migrated.inputs[0].name, "path");
        assert!(!migrated.inputs[0].is_variadic);
        assert_eq!(migrated.inputs[1].name, "instance_source");
        assert!(migrated.inputs[1].is_variadic);
        assert_eq!(migrated.inputs[2].name, "instance_source_2");
        assert!(migrated.inputs[2].is_variadic);
        assert_eq!(migrated.inputs[3].name, "count");
        assert!(migrated.inputs[3].is_param);
        assert_eq!(
            network.edge(EdgeId::new(1)).unwrap().target_port,
            InputPortIndex(1),
            "append-only migration preserves the legacy edge index"
        );
        assert_eq!(
            network.edge(EdgeId::new(2)).unwrap().target_port,
            InputPortIndex(3),
            "inserting the empty source slot reindexes the parameter edge"
        );

        let nested = network
            .node(NodeId::new(3))
            .unwrap()
            .subnet
            .as_ref()
            .unwrap()
            .node(NodeId::new(4))
            .unwrap()
            .clone();
        assert_eq!(nested.inputs.len(), 2, "empty legacy slot is reused");
        assert!(nested.inputs[1].is_variadic, "nested subnet is migrated");
    }

    /// `MED-APP-46`: a node stored before its type declared a parameter gains
    /// it on load, at the position the template declares it in, everywhere in
    /// the document.
    #[test]
    fn normalize_template_params_backfills_missing_params_at_the_template_position() {
        use crate::graph::{Node, ParameterValue};
        use crate::id::NodeId;
        use crate::registry::{NodeCategory, NodeRegistry, NodeTemplate};

        let mut registry = NodeRegistry::new();
        registry.register(
            NodeTemplate::new("shape.rect", "Rectangle", NodeCategory::Geometry)
                // Declared *first*, which is the half of this repair that
                // appending would get wrong.
                .with_param(Parameter {
                    key: "sizing".into(),
                    value: ParameterValue::String("fixed".into()),
                })
                .with_param(Parameter {
                    key: "width".into(),
                    value: ParameterValue::Float(100.0),
                })
                .with_param(Parameter {
                    key: "height".into(),
                    value: ParameterValue::Float(100.0),
                }),
        );

        // A pre-`sizing` rectangle, carrying an edited width and a custom
        // parameter no template declares.
        let legacy = || {
            Node::new(NodeId::new(1), "shape.rect")
                .with_param("width", ParameterValue::Float(640.0))
                .with_param("height", ParameterValue::Float(360.0))
                .with_param("custom", ParameterValue::Float(1.0))
        };
        let nested = Node::new(NodeId::new(2), "subnet")
            .with_subnet(Graph::new().add_node(legacy()).unwrap());
        let network = Graph::new()
            .add_node(legacy())
            .unwrap()
            .add_node(nested)
            .unwrap();
        let doc = Document::new()
            .with_composition(test_comp().add_layer(Layer::new(LayerId::new(1), "Legacy", network)))
            .normalize_template_params(&registry);

        fn keys(node: &Node) -> Vec<&str> {
            node.parameters.iter().map(|p| p.key.as_str()).collect()
        }
        let comp = doc.get_composition(CompId::new(1)).unwrap();
        let layer_network = &comp.layers[0].network;
        let repaired = layer_network.node(NodeId::new(1)).unwrap();
        assert_eq!(
            keys(repaired),
            ["sizing", "width", "height", "custom"],
            "the missing key lands where the template declares it; the key no \
             template declares keeps its place"
        );
        assert_eq!(
            repaired
                .parameters
                .iter()
                .find(|p| p.key == "sizing")
                .map(|p| &p.value),
            Some(&ParameterValue::String("fixed".into())),
            "the value is the template default, which is what the processor's \
             own fallback already resolved to"
        );
        assert_eq!(
            repaired
                .parameters
                .iter()
                .find(|p| p.key == "width")
                .map(|p| &p.value),
            Some(&ParameterValue::Float(640.0)),
            "a parameter the node already carries keeps its stored value"
        );
        assert_eq!(
            keys(
                layer_network
                    .node(NodeId::new(2))
                    .unwrap()
                    .subnet
                    .as_deref()
                    .unwrap()
                    .node(NodeId::new(1))
                    .unwrap()
            ),
            ["sizing", "width", "height", "custom"],
            "nested subnets are repaired too"
        );

        assert_eq!(
            doc.clone().normalize_template_params(&registry),
            doc,
            "idempotent: a node already holding every declared key is untouched"
        );
    }

    /// A type the registry does not know — and a type whose parameters are the
    /// user's rather than its own (`net.in`, `subnet`) — can gain nothing.
    #[test]
    fn normalize_template_params_leaves_a_type_with_no_declaration_alone() {
        use crate::graph::{Node, ParameterValue};
        use crate::id::NodeId;
        use crate::registry::NodeRegistry;

        let in_node = Node::new(NodeId::new(1), crate::network::NET_IN_TYPE_KEY)
            .with_param("user_added", ParameterValue::Float(3.0));
        let doc = Document::new().with_composition(test_comp().add_layer(Layer::new(
            LayerId::new(1),
            "L",
            Graph::new().add_node(in_node).unwrap(),
        )));
        assert_eq!(
            doc.clone().normalize_template_params(&NodeRegistry::new()),
            doc
        );
    }

    #[test]
    fn document_composition_management() {
        let comp = test_comp();
        let doc = Document::default().with_composition(comp);
        assert!(doc.get_composition(CompId::new(1)).is_some());
        assert_eq!(doc.root_comp, Some(CompId::new(1)));
    }

    #[test]
    fn composition_structural_sharing() {
        let comp = test_comp().add_layer(empty_layer(1));
        let comp_clone = comp.clone();
        assert_eq!(comp.layers.len(), comp_clone.layers.len());
    }

    #[test]
    fn layer_default_transform() {
        let layer = empty_layer(1);
        let ctx = crate::eval::EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080));
        assert!((layer.transform.position[0].evaluate(0.0, &ctx) - 0.0).abs() < f32::EPSILON);
        assert!((layer.transform.scale[0].evaluate(0.0, &ctx) - 1.0).abs() < f32::EPSILON);
        assert!((layer.transform.rotation.evaluate(0.0, &ctx) - 0.0).abs() < f32::EPSILON);
        assert!((layer.opacity.evaluate(0.0, &ctx) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn changed_network_paths_detects_edits() {
        use crate::id::{DataTypeId, NodeId};

        let doc1 = Document::default().with_composition(
            test_comp()
                .add_layer(empty_layer(1))
                .add_layer(empty_layer(2)),
        );

        // No change (same Arc) → no paths.
        let doc2 = doc1.clone();
        assert!(doc2.changed_network_paths(&doc1).is_empty());

        // Edit layer 2's network → exactly one path.
        let comp = doc1
            .get_composition(CompId::new(1))
            .unwrap()
            .as_ref()
            .clone();
        let node = crate::graph::Node::new(NodeId::new(10), "constant")
            .with_output("value", DataTypeId::SCALAR);
        let new_layers: LayerStack = comp
            .layers
            .iter_arcs()
            .map(|l| {
                if l.id == LayerId::new(2) {
                    let mut l = (**l).clone();
                    l.network = Graph::new().add_node(node.clone()).unwrap();
                    Arc::new(l)
                } else {
                    Arc::clone(l)
                }
            })
            .collect();
        let comp = Composition {
            layers: new_layers,
            ..comp
        };
        let doc3 = Document::default().with_composition(comp);

        let paths = doc3.changed_network_paths(&doc1);
        assert_eq!(
            paths,
            vec![vec![PathSegment::Layer(CompId::new(1), LayerId::new(2))]]
        );
    }

    /// A structural-sharing edit must report the edited layer and nothing
    /// else — and "nothing else" has to survive both ways of getting it
    /// wrong: reporting untouched layers whose networks are pointer-shared,
    /// and reporting a layer whose network was rebuilt into fresh
    /// allocations but holds identical content.
    #[test]
    fn changed_network_paths_reports_only_the_edited_layer() {
        use crate::id::{DataTypeId, NodeId};

        let populated = |seed: u64| {
            Graph::new()
                .add_node(
                    crate::graph::Node::new(NodeId::new(seed), "constant")
                        .with_output("value", DataTypeId::SCALAR),
                )
                .unwrap()
        };

        // Eight layers, each with its own non-empty network.
        let base_layers: Vec<Layer> = (1..=8)
            .map(|i| {
                let mut layer = empty_layer(i);
                layer.network = populated(100 + i);
                layer
            })
            .collect();
        let comp = base_layers
            .iter()
            .cloned()
            .fold(test_comp(), |c, l| c.add_layer(l));
        let doc1 = Document::default().with_composition(comp.clone());

        // Edit layer 5 only, sharing the rest — every other layer keeps the
        // very same `Arc<Layer>` allocation.
        let edited: LayerStack = comp
            .layers
            .iter_arcs()
            .map(|l| {
                if l.id == LayerId::new(5) {
                    let mut l = (**l).clone();
                    l.network = populated(999);
                    Arc::new(l)
                } else {
                    Arc::clone(l)
                }
            })
            .collect();
        let doc2 = Document::default().with_composition(Composition {
            layers: edited,
            ..comp.clone()
        });
        assert_eq!(
            doc2.changed_network_paths(&doc1),
            vec![vec![PathSegment::Layer(CompId::new(1), LayerId::new(5))]],
            "only the edited layer's network changed"
        );

        // Rebuild layer 3's network from scratch with identical content: a
        // different allocation, so `ptr_eq` says nothing, and the deep
        // compare behind it has to say "equal".
        let rebuilt: LayerStack = comp
            .layers
            .iter_arcs()
            .map(|l| {
                if l.id == LayerId::new(3) {
                    let mut l = (**l).clone();
                    l.network = populated(103);
                    Arc::new(l)
                } else {
                    Arc::clone(l)
                }
            })
            .collect();
        let doc3 = Document::default().with_composition(Composition {
            layers: rebuilt,
            ..comp
        });
        assert!(
            doc3.changed_network_paths(&doc1).is_empty(),
            "an equal network rebuilt into a fresh allocation is not a change"
        );
    }

    #[test]
    fn document_ron_roundtrip_is_deterministic() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};

        // Layer network containing a subnet node with its own nested graph.
        let inner = Graph::new()
            .add_node(
                Node::new(NodeId::new(101), "constant").with_output("value", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(102), "passthrough")
                    .with_input("in", &[DataTypeId::SCALAR])
                    .with_output("out", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(103),
                NodeId::new(101),
                OutputPortIndex(0),
                NodeId::new(102),
                InputPortIndex(0),
            )
            .unwrap();
        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(100), crate::network::NET_OUT_TYPE_KEY)
                    .with_input(crate::network::PORT_FRAME, &[DataTypeId::FRAME_BUFFER]),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(104), "subnet").with_subnet(inner))
            .unwrap();

        // A fully-dressed layer: keyframed transform/opacity/audio channels,
        // reserved fields set (time_remap, track_matte), adjustment + parent.
        let hero = Layer::new(LayerId::new(11), "Hero", network)
            .with_time(-10, 5, 120)
            .with_blend_mode(BlendMode::Multiply)
            .with_parent(LayerId::new(12));
        let hero = Layer {
            transform: LayerTransform {
                position: [
                    keyframed_channel(&[(0, 0.0), (24, 100.0)]),
                    AnimationChannel::constant(-4.0),
                ],
                scale: [
                    keyframed_channel(&[(0, 1.0), (12, 2.0)]),
                    AnimationChannel::constant(1.0),
                ],
                ..LayerTransform::default()
            },
            opacity: keyframed_channel(&[(0, 0.0), (30, 1.0)]),
            audio: Some(AudioSource {
                asset_id: AssetId::new(9),
                stream_index: 2,
                gain: keyframed_channel(&[(0, 1.0), (30, 0.5)]),
                fade_in_frames: 3,
                fade_out_frames: 7,
                audio_muted: true,
            }),
            adjustment: true,
            solo: true,
            time_remap: Some(keyframed_channel(&[(0, 0.0), (60, 60.0)])),
            track_matte: Some(TrackMatte {
                layer: LayerId::new(12),
                kind: TrackMatteKind::Luma,
            }),
            ..hero
        };
        let matte_layer = empty_layer(12).with_time(0, 0, 300);

        let comp = test_comp().add_layer(hero).add_layer(matte_layer);

        // Legacy flat graph (still serialized as-is).
        let flat = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "constant").with_output("value", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(2), "grade")
                    .with_input("in", &[DataTypeId::SCALAR])
                    .with_output("out", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();

        let graph_layer = Layer::new(LayerId::new(13), "Graph", flat).with_time(0, 0, 300);
        let comp = comp.add_layer(graph_layer);

        let doc = Document::new()
            .with_composition(comp)
            .with_media_asset_entry(
                AssetId::new(1),
                MediaAssetEntry {
                    exposed_owner: None,
                    resolved: None,
                    ..MediaAssetEntry::from_absolute("/tmp/media/plate.mov")
                },
            )
            .with_media_asset_entry(
                AssetId::new(2),
                MediaAssetEntry {
                    resolved: None,
                    ..MediaAssetEntry::from_absolute("/tmp/media/mix.wav")
                },
            )
            // The external contract persists with the document it describes
            // (REQ-PROJ-006, `.ravprj` v7).
            .with_exposed_parameters(sample_declarations());

        let text = ron::to_string(&doc).unwrap();
        let restored: Document = ron::from_str(&text).unwrap();
        // `MediaAssetEntry::resolved` is runtime-only, so the restored
        // document is offline until the host re-resolves it. Everything
        // else must match exactly.
        assert!(
            restored
                .media_assets
                .values()
                .all(|entry| entry.resolved.is_none())
        );
        assert_eq!(
            doc.clone().with_resolved_assets(None, &HashMap::new()),
            restored.clone().with_resolved_assets(None, &HashMap::new()),
        );

        assert_eq!(restored.exposed_parameters, sample_declarations());

        // Diff-friendly persistence: serializing twice is byte-identical.
        assert_eq!(text, ron::to_string(&doc).unwrap());
    }

    /// Three declarations covering a scalar, a colour and a media reference —
    /// the three shapes an [`ExposedValue`](crate::exposed::ExposedValue) takes
    /// (a plain constant, a component value, an asset path).
    fn sample_declarations() -> ExposedParameters {
        use crate::exposed::{ExposedBinding, ExposedParameter, ExposedType, ExposedValue};

        ExposedParameters::from_declarations([
            ExposedParameter::new(
                "headline",
                ExposedType::String,
                ExposedValue::String("Ravel".into()),
                ExposedBinding::new(NodeId::new(2), "text"),
            )
            .unwrap()
            .with_description("The title card's text"),
            ExposedParameter::inferred(
                "tint",
                ExposedValue::Color(Color::new(1.0, 0.5, 0.25, 1.0)),
                ExposedBinding::new(NodeId::new(2), "color"),
            )
            .unwrap(),
            ExposedParameter::inferred(
                "plate",
                ExposedValue::Media(AssetPath::Relative("./footage/plate.mov".into())),
                ExposedBinding::new(NodeId::new(1), "asset_id"),
            )
            .unwrap(),
        ])
        .expect("the names differ")
    }

    /// A `.ravprj` v6 document has no `exposed_parameters` field at all. It
    /// must read as a project with no external contract, not fail the load.
    #[test]
    fn a_document_without_declarations_reads_as_zero_declarations() {
        let doc = Document::new().with_composition(test_comp());
        let text = ron::to_string(&doc).unwrap();

        // The v6 shape is this document minus the field v7 added. The field is
        // written last, so cutting from its name to the closing paren leaves a
        // v6 document rather than a truncated one.
        let (head, _) = text
            .rsplit_once("exposed_parameters:")
            .expect("the field is written");
        let v6_text = format!("{})", head.trim_end().trim_end_matches(','));
        assert!(
            !v6_text.contains("exposed_parameters"),
            "the v6 shape has no such field: {v6_text}"
        );

        let restored: Document = ron::from_str(&v6_text)
            .unwrap_or_else(|err| panic!("a v6 document still parses: {err} in {v6_text}"));
        assert!(restored.exposed_parameters.is_empty());
        assert_eq!(restored, doc, "everything else reads unchanged");
    }

    #[test]
    fn audio_source_missing_fields_use_forward_compatible_defaults() {
        let source: AudioSource = ron::from_str(r#"AudioSource(asset_id: 4)"#).unwrap();
        assert_eq!(source.asset_id, AssetId::new(4));
        assert_eq!(source.stream_index, 0);
        assert_eq!(source.fade_in_frames, 0);
        assert_eq!(source.fade_out_frames, 0);
        assert!(!source.audio_muted);
        let ctx = crate::eval::EvalContext::new(0, FrameRate::new(30, 1), (16, 16));
        assert!((source.gain.evaluate(0.0, &ctx) - 1.0).abs() < f32::EPSILON);
    }

    /// An audio source with no asset behind it — the `audio` layer template's
    /// starting state.
    #[test]
    fn an_audio_source_without_an_asset_is_unset() {
        assert_eq!(AudioSource::default().asset_id, AssetId::UNSET);
    }

    #[test]
    fn layer_audio_ron_uses_the_struct_named_option_shape() {
        let mut layer = empty_layer(1);
        layer.audio = Some(AudioSource::new(AssetId::new(3), 3));
        let text =
            ron::ser::to_string_pretty(&layer, ron::ser::PrettyConfig::new().struct_names(true))
                .unwrap();
        assert!(text.contains("audio: Some(AudioSource("), "{text}");
        let restored: Layer = ron::from_str(&text).unwrap();
        assert_eq!(restored, layer);
    }

    #[test]
    fn id_watermarks_scan_networks_subnets_and_flat_graph() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};

        // The largest node id lives inside the subnet's inner graph.
        let inner = Graph::new()
            .add_node(
                Node::new(NodeId::new(10_002), "constant").with_output("value", DataTypeId::SCALAR),
            )
            .unwrap();
        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(10_000), "subnet")
                    .with_subnet(inner)
                    .with_output("out", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(10_001), "sink").with_input("in", &[DataTypeId::SCALAR]),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(20_000),
                NodeId::new(10_000),
                OutputPortIndex(0),
                NodeId::new(10_001),
                InputPortIndex(0),
            )
            .unwrap();

        let layer =
            Layer::new(LayerId::new(40_000), "big", network).with_parent(LayerId::new(30_001));
        let comp = Composition::new(
            CompId::new(30_000),
            "big comp",
            (640, 480),
            FrameRate::new(24, 1),
            100,
        )
        .add_layer(layer);

        let doc = Document::new().with_composition(comp);

        let watermarks = doc.id_watermarks();
        assert_eq!(watermarks.node, 10_002, "subnet contents must be scanned");
        assert_eq!(watermarks.edge, 20_000);
        assert_eq!(watermarks.comp, 30_000);
        assert_eq!(watermarks.layer, 40_000);
    }

    #[test]
    fn advance_id_counters_moves_all_counters_past_watermarks() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};

        // The largest node id lives inside a subnet (REQ-LAYER-009: loaded
        // ids must never collide with fresh ones).
        let inner = Graph::new()
            .add_node(
                Node::new(NodeId::new(10_000), "constant").with_output("value", DataTypeId::SCALAR),
            )
            .unwrap();
        let network = Graph::new()
            .add_node(
                Node::new(NodeId::new(9_999), "subnet")
                    .with_subnet(inner)
                    .with_output("out", DataTypeId::SCALAR),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(9_998), "sink").with_input("in", &[DataTypeId::SCALAR]))
            .unwrap()
            .add_edge(
                EdgeId::new(11_000),
                NodeId::new(9_999),
                OutputPortIndex(0),
                NodeId::new(9_998),
                InputPortIndex(0),
            )
            .unwrap();
        let layer = Layer::new(LayerId::new(12_000), "big", network);
        let comp = Composition::new(
            CompId::new(13_000),
            "big comp",
            (640, 480),
            FrameRate::new(24, 1),
            100,
        )
        .add_layer(layer);
        let doc = Document::default().with_composition(comp);

        doc.advance_id_counters();
        assert!(NodeId::next().raw() > 10_000);
        assert!(EdgeId::next().raw() > 11_000);
        assert!(CompId::next().raw() > 13_000);
        assert!(LayerId::next().raw() > 12_000);
    }

    /// A pre-v13 `layer.ref` target — still an `Int` — is **invisible** to the
    /// watermark scan, and visible the moment the v13 pass rewrites it.
    ///
    /// This is the fact the load order depends on. `layer_ref_targets` reads
    /// the text spelling only, deliberately: an `Int` on `layer.ref` reaches
    /// the processor as a number it does not read, so the reference does not
    /// resolve and reserving its id would make the scan claim an id nothing
    /// points at ([`crate::graph::ParameterValue::static_identifier`]).
    ///
    /// The consequence is that `ProjectFile::from_archive` **must** run the
    /// v12 → v13 rewrite before `advance_id_counters`, and
    /// `a_pre_v13_dangling_reference_still_reserves_its_layer_id` in
    /// `ravel-project` is what holds that order in place.
    #[test]
    fn a_pre_v13_layer_ref_target_is_invisible_to_the_watermark_scan() {
        use crate::composition::validate::{LAYER_REF_LAYER_PARAM, LAYER_REF_TYPE_KEY};
        use crate::graph::ParameterValue;

        let referrer = |value: ParameterValue| {
            let node = Node::new(NodeId::new(500), LAYER_REF_TYPE_KEY)
                .with_param(LAYER_REF_LAYER_PARAM, value);
            Layer::new(
                LayerId::new(4),
                "Referrer",
                Graph::new().add_node(node).unwrap(),
            )
        };
        let doc = |layer: Layer| {
            Document::new().with_composition(
                Composition::new(
                    CompId::new(1),
                    "Comp",
                    (16, 16),
                    crate::types::FrameRate::new(30, 1),
                    10,
                )
                .add_layer(layer),
            )
        };

        let before = doc(referrer(ParameterValue::Int(31_000)));
        assert_eq!(
            before.id_watermarks().layer,
            4,
            "the int spelling names no layer, so only the layer's own id counts"
        );

        let after = doc(referrer(ParameterValue::String("31000".into())));
        assert_eq!(
            after.id_watermarks().layer,
            31_000,
            "the text spelling is what the scan reads"
        );
    }

    #[test]
    fn id_watermarks_include_embedded_comp_id_and_layer_ref_targets() {
        use crate::graph::{Node, ParameterValue};
        use crate::id::{CompId, DataTypeId, NodeId};

        // A layer.ref parameter targets LayerId(99_000) by raw id — spelled as
        // text, which is how `.ravprj` v13 stores it; counters must move past
        // it so a fresh layer never inherits the reference. A watermark scan
        // reading the *numeric* spelling would see no target at all and hand
        // 99_000 straight back out, which is what this assertion catches.
        let ref_node = Node::new(NodeId::new(1), "layer.ref")
            .with_param("layer", ParameterValue::String("99000".into()))
            .with_output("out", DataTypeId::SCALAR);
        let network = Graph::new().add_node(ref_node).unwrap();
        let comp = Composition::new(CompId::new(7), "c", (16, 16), FrameRate::new(30, 1), 10)
            .add_layer(Layer::new(LayerId::new(2), "L", network));
        let mut doc = Document::default().with_composition(comp);

        let watermarks = doc.id_watermarks();
        assert_eq!(watermarks.layer, 99_000);

        // A `precomp` target counts too, and it is the case that matters:
        // composition 77_000 is not in the table, so nothing but this scan
        // keeps a fresh CompId off the id the stored reference names.
        let precomp = Node::new(NodeId::new(2), "precomp")
            .with_param("comp_id", ParameterValue::Int(77_000))
            .with_output("out", DataTypeId::FRAME_BUFFER);
        let network = Graph::new().add_node(precomp).unwrap();
        let comp = Composition::new(CompId::new(8), "e", (16, 16), FrameRate::new(30, 1), 10)
            .add_layer(Layer::new(LayerId::new(3), "P", network));
        doc = doc.with_composition(comp);
        assert_eq!(
            doc.id_watermarks().comp,
            77_000,
            "a dangling precomp reference is still a reservation"
        );

        // An embedded composition id larger than its map key counts too.
        let mut comp = Composition::new(
            CompId::new(88_000),
            "d",
            (16, 16),
            FrameRate::new(30, 1),
            10,
        );
        comp.id = CompId::new(88_000);
        doc.compositions
            .insert(CompId::new(3), std::sync::Arc::new(comp));
        assert_eq!(doc.id_watermarks().comp, 88_000);
    }

    /// An identifier parameter that has been retyped to its animatable
    /// spelling still reserves its target as long as it stands still. Reading
    /// it through [`ParameterValue::static_text_identifier`] is what keeps
    /// that true: a scanner that only accepted `String` would stop seeing the
    /// reference, and a fresh `LayerId` could then land on the layer it names
    /// (REQ-LAYER-009).
    ///
    /// An **animated** identifier is deliberately not a reference: a curve
    /// names no single id, so there is nothing to reserve. `DISK-3` owns
    /// keeping the keyframe toggle off these parameters.
    #[test]
    fn id_watermarks_see_a_standing_still_step_curve_identifier() {
        use crate::animation::step::StepCurve;
        use crate::graph::{Node, ParameterValue};
        use crate::id::{CompId, DataTypeId, NodeId};

        let document = |value: ParameterValue| {
            let node = Node::new(NodeId::new(1), "layer.ref")
                .with_param("layer", value)
                .with_output("out", DataTypeId::SCALAR);
            let network = Graph::new().add_node(node).unwrap();
            let comp = Composition::new(CompId::new(7), "c", (16, 16), FrameRate::new(30, 1), 10)
                .add_layer(Layer::new(LayerId::new(2), "L", network));
            Document::default().with_composition(comp)
        };

        // The shape the keyframe toggle produces: one key agreeing with the
        // default, so the curve samples to one value forever.
        assert_eq!(
            document(ParameterValue::StringSteps(StepCurve::keyed(
                0,
                "99000".to_string()
            )))
            .id_watermarks()
            .layer,
            99_000,
            "a step curve that cannot move names the same layer a String does"
        );

        let mut steps = StepCurve::new("99000".to_string());
        steps.insert(0, "99000".to_string());
        steps.insert(24, "1".to_string());
        assert_eq!(
            document(ParameterValue::StringSteps(steps))
                .id_watermarks()
                .layer,
            2,
            "an animated identifier reserves nothing but the layer that holds it"
        );
    }

    /// Every shape that makes an identifier stop standing still is listed,
    /// once per parameter, with the shape named — including a wire, which no
    /// stored value can show. This is the list `ravel-cli render` turns into
    /// warnings, so a reference silently dropped by evaluation is a reference
    /// the report names.
    #[test]
    fn dynamic_identifiers_list_every_shape_including_a_wire() {
        use crate::animation::int_channel::{IntChannel, IntKeyframeCurve};
        use crate::animation::interpolation::Interpolation;
        use crate::animation::step::StepCurve;
        use crate::graph::{DynamicIdentifier, Node, ParameterValue};
        use crate::id::{CompId, DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};

        let mut curve = IntKeyframeCurve::new();
        curve.insert(0, 5, Interpolation::Linear);
        curve.insert(24, 6, Interpolation::Linear);
        let mut steps = StepCurve::new("7".to_string());
        steps.insert(0, "7".to_string());
        steps.insert(12, "8".to_string());

        // Node 1: a wire into `layer`. Node 2: keyframes on `layer`.
        // Node 3: a step curve on `asset_id`. Node 4: a plain static id.
        let network = Graph::new()
            .add_node(Node::new(NodeId::new(1), "test").with_output("out", DataTypeId::SCALAR))
            .unwrap()
            .add_node(
                Node::new(NodeId::new(2), validate::LAYER_REF_TYPE_KEY)
                    .with_param(validate::LAYER_REF_LAYER_PARAM, ParameterValue::Int(3)),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(3), validate::LAYER_REF_TYPE_KEY).with_param(
                    validate::LAYER_REF_LAYER_PARAM,
                    ParameterValue::IntChannel(IntChannel::keyframes(curve)),
                ),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(4), MEDIA_TYPE_KEYS[0])
                    .with_param(MEDIA_ASSET_PARAM_KEY, ParameterValue::StringSteps(steps)),
            )
            .unwrap()
            .add_node(Node::new(NodeId::new(5), MEDIA_TYPE_KEYS[0]).with_param(
                MEDIA_ASSET_PARAM_KEY,
                ParameterValue::String("9".to_string()),
            ))
            .unwrap()
            .expose_param_port(NodeId::new(2), validate::LAYER_REF_LAYER_PARAM)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let comp = Composition::new(CompId::new(7), "c", (16, 16), FrameRate::new(30, 1), 10)
            .add_layer(Layer::new(LayerId::new(2), "L", network));
        let document = Document::default().with_composition(comp);
        assert_eq!(document.validate(), Ok(()), "the document still opens");

        let found = document.dynamic_identifiers();
        assert_eq!(
            found
                .iter()
                .map(|entry| (entry.node.raw(), entry.param.as_str(), entry.reason))
                .collect::<Vec<_>>(),
            vec![
                (2, "layer", DynamicIdentifier::ParameterPort),
                (3, "layer", DynamicIdentifier::Keyframes),
                (4, "asset_id", DynamicIdentifier::StringSteps),
            ],
            "one row per parameter, the wire named ahead of its stored value"
        );
        assert!(
            found
                .iter()
                .all(|entry| entry.comp == Some(CompId::new(7))
                    && entry.layer == Some(LayerId::new(2))),
            "each row says which layer's network holds it"
        );
        // The static reference is reserved instead of listed — the two sets
        // partition the identifier parameters of the document.
        assert_eq!(document.id_watermarks().asset, 9);
    }

    #[test]
    fn validate_rejects_structural_violations() {
        use crate::graph::Node;
        use crate::id::{CompId, DataTypeId, NodeId};

        let valid = Document::default().with_composition(test_comp().add_layer(empty_layer(1)));
        assert_eq!(valid.validate(), Ok(()));

        // Root comp missing from the map.
        let mut doc = valid.clone();
        doc.root_comp = Some(CompId::new(999));
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::MissingRoot(CompId::new(999)))
        );

        // Map key disagrees with the embedded composition id.
        let mut doc = valid.clone();
        let comp = doc
            .get_composition(CompId::new(1))
            .unwrap()
            .as_ref()
            .clone();
        doc.compositions
            .insert(CompId::new(55), std::sync::Arc::new(comp));
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::CompIdMismatch {
                key: CompId::new(55),
                embedded: CompId::new(1),
            })
        );

        // Zero frame-rate component (playback divides by it).
        let mut comp = test_comp();
        comp.frame_rate = FrameRate { num: 30, den: 0 };
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::InvalidFrameRate(CompId::new(1)))
        );

        // Duplicate layer id inside one composition.
        let comp = test_comp()
            .add_layer(empty_layer(1))
            .add_layer(empty_layer(1));
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::DuplicateLayerId {
                comp: CompId::new(1),
                layer: LayerId::new(1),
            })
        );

        // Parent reference into the void.
        let comp = test_comp().add_layer(empty_layer(1).with_parent(LayerId::new(77)));
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::DanglingLayerRef {
                comp: CompId::new(1),
                layer: LayerId::new(1),
                kind: "parent",
                target: LayerId::new(77),
            })
        );

        // An id that cannot have a successor.
        let node =
            Node::new(NodeId::new(u64::MAX), "constant").with_output("value", DataTypeId::SCALAR);
        let network = Graph::new().add_node(node).unwrap();
        let comp = test_comp().add_layer(Layer::new(LayerId::new(1), "L", network));
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::IdExhausted { kind: "node" })
        );
    }

    /// Layer id 0 is the "no layer" spelling, so no layer may carry it: a
    /// `layer.ref` naming 0 can never resolve, because evaluation reads 0 as
    /// unset (`eval::identifier_overlay` writes it over an identifier that
    /// does not stand still). `LayerId::next` starts at 1, so only a
    /// hand-edited file gets here — including one where the reserved id sits
    /// on a later layer than the first.
    #[test]
    fn validate_rejects_the_reserved_layer_id() {
        let doc = Document::default().with_composition(test_comp().add_layer(empty_layer(0)));
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::ReservedLayerId {
                comp: CompId::new(1),
                layer: LayerId::new(0),
            })
        );

        // The scan must not stop at the first layer.
        let doc = Document::default().with_composition(
            test_comp()
                .add_layer(empty_layer(1))
                .add_layer(empty_layer(2))
                .add_layer(empty_layer(0)),
        );
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::ReservedLayerId {
                comp: CompId::new(1),
                layer: LayerId::new(0),
            })
        );
    }

    /// The asset table may not be keyed by [`AssetId::UNSET`]. That id is what
    /// a reference resolving to nothing holds, so an entry under it would hand
    /// every unset reference in the document a real asset — the silent
    /// mis-link the minted id exists to remove. Only a hand-edited file can
    /// contain one, which is why the load path is where it is refused.
    #[test]
    fn validate_rejects_the_unset_id_as_an_asset_key() {
        use crate::composition::{AssetKind, AssetMetadata, AssetPath};

        let doc = Document::default().with_media_asset_entry(
            AssetId::UNSET,
            MediaAssetEntry {
                path: AssetPath::Absolute("/media/plate.mov".into()),
                name: "plate".into(),
                kind: AssetKind::Container,
                metadata: AssetMetadata::default(),
                color_space: None,
                exposed_owner: None,
                resolved: None,
                content_revision: 0,
            },
        );
        assert_eq!(doc.validate(), Err(DocumentValidationError::UnsetAssetKey));
    }

    /// Node ids are document-globally unique (REQ-LAYER-009): the same id
    /// in two different layer networks is rejected even though each network
    /// is internally consistent.
    #[test]
    fn validate_rejects_globally_duplicate_node_ids() {
        use crate::graph::Node;
        use crate::id::{DataTypeId, NodeId};

        let make_network = || {
            Graph::new()
                .add_node(
                    Node::new(NodeId::new(42), "constant").with_output("v", DataTypeId::SCALAR),
                )
                .unwrap()
        };
        let comp = test_comp()
            .add_layer(Layer::new(LayerId::new(1), "A", make_network()))
            .add_layer(Layer::new(LayerId::new(2), "B", make_network()));
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::DuplicateNodeId(NodeId::new(42)))
        );
    }

    #[test]
    fn normalize_upgrades_legacy_param_pins() {
        use crate::animation::channel::AnimationChannel;
        use crate::graph::{Node, ParameterValue};
        use crate::id::{DataTypeId, NodeId};

        // Legacy rasterize shape: a non-param `color` COLOR pin shadowing
        // the `color` Channel4 parameter (as old .ravprj files carry it).
        let legacy = Node::new(NodeId::new(1), "rasterize")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_input("color", &[DataTypeId::COLOR])
            .with_output("output", DataTypeId::FRAME_BUFFER)
            .with_param(
                "color",
                ParameterValue::Channel4([
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                    AnimationChannel::constant(1.0),
                ]),
            );
        // A subnet whose pin/parameter pair is the promotion mechanism —
        // must NOT be upgraded — wrapping an inner legacy node that must.
        let mut inner_legacy = legacy.clone();
        inner_legacy.id = NodeId::new(3);
        let inner = Graph::new().add_node(inner_legacy).unwrap();
        let subnet_node = Node::new(NodeId::new(2), "subnet")
            .with_input("amount", &[DataTypeId::SCALAR])
            .with_param("amount", ParameterValue::Float(1.0))
            .with_subnet(inner);
        let network = Graph::new()
            .add_node(legacy)
            .unwrap()
            .add_node(subnet_node)
            .unwrap();
        let comp = test_comp().add_layer(Layer::new(LayerId::new(1), "A", network));
        let doc = Document::default()
            .with_composition(comp)
            .normalize_param_ports();

        let comp = doc.compositions.values().next().unwrap();
        let layer = comp.layers.front().unwrap();
        let node = layer.network.node(NodeId::new(1)).unwrap();
        assert!(!node.inputs[0].is_param, "data port untouched");
        assert!(node.inputs[1].is_param, "legacy color pin upgraded");
        let subnet = layer.network.node(NodeId::new(2)).unwrap();
        assert!(
            !subnet.inputs[0].is_param,
            "subnet promotion pins stay plain"
        );
        let nested = subnet
            .subnet
            .as_ref()
            .unwrap()
            .node(NodeId::new(3))
            .unwrap();
        assert!(nested.inputs[1].is_param, "nested legacy pin upgraded");
        assert!(doc.validate().is_ok());
    }

    #[test]
    fn validate_rejects_param_ports_without_parameters() {
        use crate::graph::{InputPort, Node};
        use crate::id::{DataTypeId, NodeId};

        let mut node = Node::new(NodeId::new(7), "blur").with_output("out", DataTypeId::SCALAR);
        node.inputs.push(InputPort {
            name: "radius".into(),
            accepted_types: vec![DataTypeId::SCALAR],
            is_param: true,
            is_variadic: false,
        });
        let network = Graph::new().add_node(node).unwrap();
        let comp = test_comp().add_layer(Layer::new(LayerId::new(1), "A", network));
        let doc = Document::default().with_composition(comp);
        assert_eq!(
            doc.validate(),
            Err(DocumentValidationError::ParamPortWithoutParameter {
                node: NodeId::new(7),
                key: "radius".into(),
            })
        );
    }

    /// A key written at a composition frame lands on the layer-local frame
    /// the Timeline displays it at, and a frame before the layer is refused
    /// rather than clamped onto `in_frame`.
    #[test]
    fn key_frame_for_comp_inverts_comp_frame_for_key() {
        let mut layer = Layer::new(LayerId::new(1), "A", Graph::new());
        layer.start_frame = 10;
        layer.in_frame = 4;
        assert_eq!(layer.key_frame_for_comp(10), Some(4));
        assert_eq!(layer.key_frame_for_comp(25), Some(19));
        assert_eq!(layer.key_frame_for_comp(9), None);
        assert_eq!(layer.comp_frame_for_key(19), 25);
        assert_eq!(layer.local_frame(9), 3, "the clamping form still answers");
        layer.start_frame = i64::MIN;
        assert_eq!(layer.key_frame_for_comp(0), None, "overflow is refused");
    }

    #[test]
    fn shell_channel_mut_resolves_present_channels_only() {
        let mut layer = Layer::new(LayerId::new(1), "A", Graph::new());
        assert!(
            layer
                .shell_channel_mut(ShellProperty::Position, 1)
                .is_some()
        );
        assert!(
            layer
                .shell_channel_mut(ShellProperty::Position, 2)
                .is_none()
        );
        assert!(layer.shell_channel_mut(ShellProperty::Opacity, 0).is_some());
        assert!(layer.shell_channel_mut(ShellProperty::Opacity, 1).is_none());
        assert!(
            layer
                .shell_channel_mut(ShellProperty::AudioGain, 0)
                .is_none()
        );
        assert!(
            layer
                .shell_channel_mut(ShellProperty::TimeRemap, 0)
                .is_none()
        );
        layer.time_remap = Some(AnimationChannel::constant(0.0));
        assert!(
            layer
                .shell_channel_mut(ShellProperty::TimeRemap, 0)
                .is_some()
        );
    }

    #[test]
    fn get_layer_and_composites_do_not_linearly_scan_layers() {
        let mut comp = test_comp();
        for i in 1..=1_000u64 {
            comp = comp.add_layer(empty_layer(i));
        }
        let target_id = LayerId::new(999);
        let first_id = LayerId::new(1);

        LAYER_STACK_ITER_STEPS.with(|c| c.set(0));
        for _ in 0..100 {
            let layer = comp.get_layer(target_id).expect("last layer indexed");
            assert_eq!(layer.id, target_id);
            assert!(comp.composites(layer));
            assert_eq!(comp.timeline_row_of(target_id), Some(2));
        }
        let steps_without_solo = LAYER_STACK_ITER_STEPS.with(|c| c.get());
        assert_eq!(
            steps_without_solo, 0,
            "get_layer, composites, and timeline_row_of must not scan the layer stack"
        );

        // Toggle solo on one layer via `set` and confirm `composites` stays O(1)
        // and reflects the solo state accurately.
        let mut solo_layer = comp.get_layer(first_id).unwrap().clone();
        solo_layer.solo = true;
        comp.layers.set(0, solo_layer);

        LAYER_STACK_ITER_STEPS.with(|c| c.set(0));
        let first = comp.get_layer(first_id).unwrap();
        let last = comp.get_layer(target_id).unwrap();
        assert!(comp.composites(first));
        assert!(!comp.composites(last));
        assert_eq!(
            LAYER_STACK_ITER_STEPS.with(|c| c.get()),
            0,
            "composites must use the cached solo count rather than scanning"
        );

        // Removing the soloed layer clears the cached solo count and keeps
        // indices in sync for remaining layers.
        let comp = comp.remove_layer(first_id);
        assert!(comp.get_layer(first_id).is_none());
        let last_after = comp.get_layer(target_id).unwrap();
        assert!(comp.composites(last_after));
        assert_eq!(comp.layer_index(target_id), Some(997));

        // Round-tripping through RON rebuilds the id index and solo count.
        let mut with_solo = comp;
        let mut s = with_solo.get_layer(target_id).unwrap().clone();
        s.solo = true;
        let idx = with_solo.layer_index(target_id).unwrap();
        with_solo.layers.set(idx, s);
        let ron_text = ron::to_string(&with_solo).unwrap();
        let decoded: Composition = ron::from_str(&ron_text).unwrap();
        assert_eq!(decoded.layers.solo_count(), 1);
        assert!(decoded.composites(decoded.get_layer(target_id).unwrap()));
        assert!(!decoded.composites(decoded.get_layer(LayerId::new(2)).unwrap()));
    }

    #[test]
    fn layer_stack_shares_untouched_layers_across_single_layer_edits() {
        let mut comp = test_comp();
        for i in 1..=8u64 {
            comp = comp.add_layer(empty_layer(i));
        }
        let mut edited = comp.clone();
        let mut l3 = edited.layers[2].clone();
        l3.name = "Edited".into();
        edited.layers.set(2, l3);

        for i in 0..8 {
            let a = comp.layers.get_arc(i).unwrap();
            let b = edited.layers.get_arc(i).unwrap();
            if i == 2 {
                assert!(!Arc::ptr_eq(a, b));
            } else {
                assert!(
                    Arc::ptr_eq(a, b),
                    "untouched layer {i} must stay structurally shared via Arc"
                );
            }
        }
    }

    #[test]
    fn shell_channel_single_definition_covers_every_shell_property_and_accessor() {
        let mut layer = Layer::new(LayerId::new(1), "Full", Graph::new());
        layer.audio = Some(AudioSource::new(AssetId::new(7), 0));
        layer.time_remap = Some(AnimationChannel::constant(0.0));

        // Collect pointers from the single-definition enumerators and verify
        // they match `ShellProperty::ALL` component-by-component.
        let ref_ptrs: Vec<*const AnimationChannel> = layer
            .shell_channels()
            .into_iter()
            .map(std::ptr::from_ref)
            .collect();
        let mut prop_ptrs: Vec<*const AnimationChannel> = Vec::new();
        for prop in ShellProperty::ALL {
            for component in 0..prop.component_count() {
                let ch = layer
                    .shell_channel(prop, component)
                    .expect("every slot of ShellProperty::ALL must resolve when present");
                prop_ptrs.push(std::ptr::from_ref(ch));
            }
            assert!(
                layer.shell_channel(prop, prop.component_count()).is_none(),
                "out-of-range component must return None for {prop:?}"
            );
        }
        assert_eq!(
            ref_ptrs, prop_ptrs,
            "shell_channels() must stay 1-to-1 with ShellProperty::ALL"
        );

        let mut_ptrs: Vec<*const AnimationChannel> = layer
            .shell_channels_mut()
            .into_iter()
            .map(|ch| std::ptr::from_ref(&*ch))
            .collect();
        assert_eq!(
            ref_ptrs, mut_ptrs,
            "shell_channels_mut() must expose the exact same channels in the same order"
        );

        let mut prop_mut_ptrs: Vec<*const AnimationChannel> = Vec::new();
        for prop in ShellProperty::ALL {
            for component in 0..prop.component_count() {
                let ch = layer
                    .shell_channel_mut(prop, component)
                    .expect("shell_channel_mut must resolve every slot");
                prop_mut_ptrs.push(std::ptr::from_ref(&*ch));
            }
        }
        assert_eq!(ref_ptrs, prop_mut_ptrs);
    }
}
