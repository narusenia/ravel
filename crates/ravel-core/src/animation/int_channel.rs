// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact 32-bit integer animation channels (`OVERHAUL-1-02` / `SWEEP-3-05`).
//!
//! Prior to `.ravprj` v14, [`crate::graph::ParameterValue::IntChannel`] reused
//! the `f32`-backed [`AnimationChannel`], silently losing precision for integers
//! past `2^24` (`16_777_216`). [`IntChannel`] stores exact `i32` constants and
//! keyframe values while keeping full interpolation (Step / Linear / Bézier in
//! `f64`), expressions (via [`ParameterExpression::evaluate_f64`]), blends, and
//! node-output bindings.
//!
//! Legacy v10–v13 RON archives wrote floats (`Constant(3.0)`, `value: 3.0`,
//! `default_value: 3.0`); the custom deserializer on those fields accepts both
//! v14 integers and legacy floats so older projects load transparently.

use crate::animation::blend::BlendMode;
use crate::animation::channel::{
    AnimationChannel, AudioReactivePlaceholder, ChannelSource, ParameterExpression,
};
use crate::animation::curve::{Keyframe, KeyframeCurve};
use crate::animation::interpolation::{self, Interpolation};
use crate::eval::EvalContext;
use crate::id::{NodeId, OutputPortIndex};
use crate::types::Vec2;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use std::fmt;

/// Round a finite `f64` to the nearest `i32`, clamping out-of-range values and
/// turning non-finite inputs into `0`.
pub fn round_clamp_i32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// Deserialize an `i32` that may also appear as a float in pre-v14 `.ravprj`
/// archives (where `IntChannel` serialized `f32` values).
fn deserialize_i32_or_legacy_float<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: Deserializer<'de>,
{
    struct IntOrFloatVisitor;

    impl Visitor<'_> for IntOrFloatVisitor {
        type Value = i32;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a 32-bit integer or legacy float")
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            i32::try_from(v).map_err(|_| E::custom(format!("i32 out of range: {v}")))
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            i32::try_from(v).map_err(|_| E::custom(format!("i32 out of range: {v}")))
        }

        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
            if !v.is_finite() {
                return Err(E::custom(format!(
                    "non-finite legacy int channel value: {v}"
                )));
            }
            Ok(round_clamp_i32(v))
        }
    }

    deserializer.deserialize_any(IntOrFloatVisitor)
}

/// Deserialize an exact [`IntChannel`] from v14 named RON (`IntChannel(...)`),
/// legacy v10–v13 named RON (`AnimationChannel(...)`), or unnamed map/struct
/// RON/JSON (`(source: ...)`). Using `deserialize_any` makes RON ignore the
/// outer struct name while still decoding fields directly without buffering.
impl<'de> serde::Deserialize<'de> for IntChannel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IntChannelVisitor;
        impl<'de> Visitor<'de> for IntChannelVisitor {
            type Value = IntChannel;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an IntChannel or legacy AnimationChannel")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut source: Option<IntChannelSource> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "source" {
                        source = Some(map.next_value()?);
                    } else {
                        let _: de::IgnoredAny = map.next_value()?;
                    }
                }
                Ok(IntChannel {
                    source: source.ok_or_else(|| de::Error::missing_field("source"))?,
                })
            }
        }
        deserializer.deserialize_any(IntChannelVisitor)
    }
}

/// Wrapper so `deserialize_i32_or_legacy_float` can be used inside `visit_map`.
struct CompatI32(i32);

impl<'de> serde::Deserialize<'de> for CompatI32 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_i32_or_legacy_float(deserializer).map(CompatI32)
    }
}

/// Accepts both v14 `IntKeyframe(...)` and legacy v10–v13 `Keyframe(...)`.
impl<'de> serde::Deserialize<'de> for IntKeyframe {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IntKeyframeVisitor;
        impl<'de> Visitor<'de> for IntKeyframeVisitor {
            type Value = IntKeyframe;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an IntKeyframe or legacy Keyframe")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut frame: Option<u64> = None;
                let mut value: Option<i32> = None;
                let mut interpolation: Option<Interpolation> = None;
                let mut tangent_in: Option<Vec2> = None;
                let mut tangent_out: Option<Vec2> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "frame" => frame = Some(map.next_value()?),
                        "value" => value = Some(map.next_value::<CompatI32>()?.0),
                        "interpolation" => interpolation = Some(map.next_value()?),
                        "tangent_in" => tangent_in = Some(map.next_value()?),
                        "tangent_out" => tangent_out = Some(map.next_value()?),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(IntKeyframe {
                    frame: frame.ok_or_else(|| de::Error::missing_field("frame"))?,
                    value: value.ok_or_else(|| de::Error::missing_field("value"))?,
                    interpolation: interpolation
                        .ok_or_else(|| de::Error::missing_field("interpolation"))?,
                    tangent_in: tangent_in.ok_or_else(|| de::Error::missing_field("tangent_in"))?,
                    tangent_out: tangent_out
                        .ok_or_else(|| de::Error::missing_field("tangent_out"))?,
                })
            }
        }
        deserializer.deserialize_any(IntKeyframeVisitor)
    }
}

/// Accepts both v14 `IntKeyframeCurve(...)` and legacy v10–v13 `KeyframeCurve(...)`.
impl<'de> serde::Deserialize<'de> for IntKeyframeCurve {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IntKeyframeCurveVisitor;
        impl<'de> Visitor<'de> for IntKeyframeCurveVisitor {
            type Value = IntKeyframeCurve;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an IntKeyframeCurve or legacy KeyframeCurve")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut keyframes: Option<Vec<IntKeyframe>> = None;
                let mut default_value: Option<i32> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "keyframes" => keyframes = Some(map.next_value()?),
                        "default_value" => default_value = Some(map.next_value::<CompatI32>()?.0),
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(IntKeyframeCurve {
                    keyframes: keyframes.ok_or_else(|| de::Error::missing_field("keyframes"))?,
                    default_value: default_value
                        .ok_or_else(|| de::Error::missing_field("default_value"))?,
                })
            }
        }
        deserializer.deserialize_any(IntKeyframeCurveVisitor)
    }
}

/// A single integer keyframe anchored at an integer frame with tangent handles.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct IntKeyframe {
    pub frame: u64,
    pub value: i32,
    pub interpolation: Interpolation,
    pub tangent_in: Vec2,
    pub tangent_out: Vec2,
}

impl IntKeyframe {
    /// Create a keyframe with zero tangent handles.
    pub fn new(frame: u64, value: i32, interpolation: Interpolation) -> Self {
        Self {
            frame,
            value,
            interpolation,
            tangent_in: Vec2(0.0, 0.0),
            tangent_out: Vec2(0.0, 0.0),
        }
    }

    /// Builder: set both tangent handles.
    pub fn with_tangents(mut self, tangent_in: Vec2, tangent_out: Vec2) -> Self {
        self.tangent_in = tangent_in;
        self.tangent_out = tangent_out;
        self
    }

    /// Lossy projection to a float [`Keyframe`] for curve-editor visualization.
    pub fn to_float_keyframe(self) -> Keyframe {
        Keyframe {
            frame: self.frame,
            value: self.value as f32,
            interpolation: self.interpolation,
            tangent_in: self.tangent_in,
            tangent_out: self.tangent_out,
        }
    }
}

/// An ordered keyframe curve holding exact `i32` values.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct IntKeyframeCurve {
    /// Keyframes, always sorted ascending by `frame` with unique frames.
    keyframes: Vec<IntKeyframe>,
    /// Value returned when the curve has no keyframes.
    default_value: i32,
}

/// Write `value` at `frame`, keeping an existing key's interpolation mode and
/// tangents (a fresh key is Linear with zero tangents).
pub fn set_int_curve_value(curve: &mut IntKeyframeCurve, frame: u64, value: i32) {
    if !curve.modify(frame, value, None) {
        curve.insert(frame, value, Interpolation::Linear);
    }
}

/// Set a keyframe's interpolation mode without changing its value or tangent
/// values, seeding one-third Bézier handles when switching into Bézier.
pub fn set_int_curve_interpolation(
    curve: &mut IntKeyframeCurve,
    frame: u64,
    interpolation: Interpolation,
) -> bool {
    let Some(index) = curve
        .keyframes()
        .iter()
        .position(|keyframe| keyframe.frame == frame)
    else {
        return false;
    };
    let mut keyframe = curve.keyframes()[index];
    let mut next = curve.keyframes().get(index + 1).copied();

    if interpolation == Interpolation::Bezier
        && keyframe.interpolation != Interpolation::Bezier
        && let Some(next_keyframe) = &mut next
    {
        let third = 1.0_f64 / 3.0;
        let frame_delta = ((next_keyframe.frame - keyframe.frame) as f64 * third) as f32;
        let value_delta =
            ((f64::from(next_keyframe.value) - f64::from(keyframe.value)) * third) as f32;
        if keyframe.tangent_out == Vec2(0.0, 0.0) {
            keyframe.tangent_out = Vec2(frame_delta, value_delta);
        }
        if next_keyframe.tangent_in == Vec2(0.0, 0.0) {
            next_keyframe.tangent_in = Vec2(-frame_delta, -value_delta);
        }
    }
    keyframe.interpolation = interpolation;
    curve.insert_keyframe(keyframe);
    if let Some(next) = next {
        curve.insert_keyframe(next);
    }
    true
}

impl Default for IntKeyframeCurve {
    fn default() -> Self {
        Self::new()
    }
}

impl IntKeyframeCurve {
    /// Create an empty curve whose default value is `0`.
    pub fn new() -> Self {
        Self {
            keyframes: Vec::new(),
            default_value: 0,
        }
    }

    /// Create an empty curve with a custom default value (used when empty).
    pub fn with_default(default_value: i32) -> Self {
        Self {
            keyframes: Vec::new(),
            default_value,
        }
    }

    /// Number of keyframes.
    pub fn len(&self) -> usize {
        self.keyframes.len()
    }

    /// Whether the curve has no keyframes.
    pub fn is_empty(&self) -> bool {
        self.keyframes.is_empty()
    }

    /// Read-only view of the keyframes (sorted by frame).
    pub fn keyframes(&self) -> &[IntKeyframe] {
        &self.keyframes
    }

    /// The value the curve returns while it has no keyframes.
    pub fn default_value(&self) -> i32 {
        self.default_value
    }

    fn index_of(&self, frame: u64) -> Option<usize> {
        self.keyframes
            .binary_search_by_key(&frame, |k| k.frame)
            .ok()
    }

    /// Insert (or overwrite) a keyframe at `frame` with zero tangents.
    pub fn insert(&mut self, frame: u64, value: i32, interpolation: Interpolation) {
        self.insert_keyframe(IntKeyframe::new(frame, value, interpolation));
    }

    /// Insert (or overwrite) a fully-specified keyframe, keeping sorted order.
    pub fn insert_keyframe(&mut self, kf: IntKeyframe) {
        match self.keyframes.binary_search_by_key(&kf.frame, |k| k.frame) {
            Ok(i) => self.keyframes[i] = kf,
            Err(i) => self.keyframes.insert(i, kf),
        }
    }

    /// Remove the keyframe at `frame`, returning it if it existed.
    pub fn remove(&mut self, frame: u64) -> Option<IntKeyframe> {
        self.index_of(frame).map(|i| self.keyframes.remove(i))
    }

    /// Modify the value and (optionally) the tangents of the keyframe at `frame`.
    pub fn modify(
        &mut self,
        frame: u64,
        new_value: i32,
        new_tangents: Option<(Vec2, Vec2)>,
    ) -> bool {
        match self.index_of(frame) {
            Some(i) => {
                let kf = &mut self.keyframes[i];
                kf.value = new_value;
                if let Some((tin, tout)) = new_tangents {
                    kf.tangent_in = tin;
                    kf.tangent_out = tout;
                }
                true
            }
            None => false,
        }
    }

    /// Move the keyframe at `old_frame` to `new_frame`, preserving value and tangents.
    pub fn move_keyframe(&mut self, old_frame: u64, new_frame: u64) -> bool {
        if old_frame == new_frame {
            return self.index_of(old_frame).is_some();
        }
        let Some(i) = self.index_of(old_frame) else {
            return false;
        };
        let mut kf = self.keyframes.remove(i);
        kf.frame = new_frame;
        self.insert_keyframe(kf);
        true
    }

    /// Sample the curve as an unrounded `f64` (exact at keyframes and on Step
    /// segments; `f64` Linear / Bézier interpolation between keys).
    pub fn sample_f64(&self, frame: f64) -> f64 {
        if self.keyframes.is_empty() {
            return f64::from(self.default_value);
        }
        let first = &self.keyframes[0];
        let last = self.keyframes.last().unwrap();
        if frame <= first.frame as f64 {
            return f64::from(first.value);
        }
        if frame >= last.frame as f64 {
            return f64::from(last.value);
        }

        let idx = self.keyframes.partition_point(|k| (k.frame as f64) < frame);
        if self.keyframes[idx].frame as f64 == frame {
            return f64::from(self.keyframes[idx].value);
        }
        let left = &self.keyframes[idx - 1];
        let right = &self.keyframes[idx];

        match left.interpolation {
            Interpolation::Step => f64::from(left.value),
            Interpolation::Linear => interpolation::linear_f64(
                left.frame,
                f64::from(left.value),
                right.frame,
                f64::from(right.value),
                frame,
            ),
            Interpolation::Bezier => interpolation::bezier_f64(
                left.frame,
                f64::from(left.value),
                left.tangent_out,
                right.frame,
                f64::from(right.value),
                right.tangent_in,
                frame,
            ),
        }
    }

    /// Sample the curve at `frame` and return an exact `i32`.
    pub fn sample(&self, frame: f64) -> i32 {
        if self.keyframes.is_empty() {
            return self.default_value;
        }
        let first = &self.keyframes[0];
        let last = self.keyframes.last().unwrap();
        if frame <= first.frame as f64 {
            return first.value;
        }
        if frame >= last.frame as f64 {
            return last.value;
        }

        let idx = self.keyframes.partition_point(|k| (k.frame as f64) < frame);
        if self.keyframes[idx].frame as f64 == frame {
            return self.keyframes[idx].value;
        }
        let left = &self.keyframes[idx - 1];
        if left.interpolation == Interpolation::Step {
            return left.value;
        }
        round_clamp_i32(self.sample_f64(frame))
    }

    /// Lossy projection to a float [`KeyframeCurve`] for UI curve-editor rendering.
    pub fn to_float_curve(&self) -> KeyframeCurve {
        let mut curve = KeyframeCurve::with_default(self.default_value as f32);
        for kf in &self.keyframes {
            curve.insert_keyframe(kf.to_float_keyframe());
        }
        curve
    }

    /// Construct from a float [`KeyframeCurve`] by rounding each keyframe value.
    pub fn from_float_curve(curve: &KeyframeCurve) -> Self {
        let mut out = Self::with_default(round_clamp_i32(f64::from(curve.default_value())));
        for kf in curve.keyframes() {
            out.insert_keyframe(IntKeyframe {
                frame: kf.frame,
                value: round_clamp_i32(f64::from(kf.value)),
                interpolation: kf.interpolation,
                tangent_in: kf.tangent_in,
                tangent_out: kf.tangent_out,
            });
        }
        out
    }
}

/// The value source backing an [`IntChannel`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum IntChannelSource {
    /// A fixed exact 32-bit integer value.
    Constant(#[serde(deserialize_with = "deserialize_i32_or_legacy_float")] i32),
    /// An exact-integer keyframe curve sampled by frame.
    Keyframes(IntKeyframeCurve),
    /// A scalar expression evaluated in `f64` and rounded to `i32`.
    Expression(ParameterExpression),
    /// Another node's output port value.
    NodeOutput(NodeId, OutputPortIndex),
    /// An audio-reactive source (placeholder — evaluates to `0`).
    AudioReactive(AudioReactivePlaceholder),
    /// A blend of two integer sources combined in `f64` by `mode` at `factor`.
    Blend(Box<IntChannelSource>, Box<IntChannelSource>, BlendMode, f32),
}

impl IntChannelSource {
    /// Value returned by placeholder and not-yet-resolvable sources.
    pub const DEFAULT_VALUE: i32 = 0;

    /// Evaluate in `f64` without premature rounding.
    pub fn evaluate_f64(&self, frame: f64, ctx: &EvalContext) -> f64 {
        match self {
            IntChannelSource::Constant(v) => f64::from(*v),
            IntChannelSource::Keyframes(curve) => curve.sample_f64(frame),
            IntChannelSource::Expression(expr) => expr.evaluate_f64(frame, ctx),
            IntChannelSource::NodeOutput(_, _) | IntChannelSource::AudioReactive(_) => {
                f64::from(Self::DEFAULT_VALUE)
            }
            IntChannelSource::Blend(a, b, mode, factor) => mode.blend_f64(
                a.evaluate_f64(frame, ctx),
                b.evaluate_f64(frame, ctx),
                *factor,
            ),
        }
    }

    /// Evaluate at `frame` within `ctx`, returning an exact `i32`.
    pub fn evaluate(&self, frame: f64, ctx: &EvalContext) -> i32 {
        match self {
            IntChannelSource::Constant(v) => *v,
            IntChannelSource::Keyframes(curve) => curve.sample(frame),
            IntChannelSource::Expression(expr) => round_clamp_i32(expr.evaluate_f64(frame, ctx)),
            IntChannelSource::NodeOutput(_, _) | IntChannelSource::AudioReactive(_) => {
                Self::DEFAULT_VALUE
            }
            IntChannelSource::Blend(..) => round_clamp_i32(self.evaluate_f64(frame, ctx)),
        }
    }

    /// Lossy projection to a float [`ChannelSource`] for UI curve-editor display.
    pub fn to_float_source(&self) -> ChannelSource {
        match self {
            IntChannelSource::Constant(v) => ChannelSource::Constant(*v as f32),
            IntChannelSource::Keyframes(curve) => ChannelSource::Keyframes(curve.to_float_curve()),
            IntChannelSource::Expression(expr) => ChannelSource::Expression(expr.clone()),
            IntChannelSource::NodeOutput(node, port) => ChannelSource::NodeOutput(*node, *port),
            IntChannelSource::AudioReactive(ph) => ChannelSource::AudioReactive(ph.clone()),
            IntChannelSource::Blend(a, b, mode, factor) => ChannelSource::Blend(
                Box::new(a.to_float_source()),
                Box::new(b.to_float_source()),
                *mode,
                *factor,
            ),
        }
    }

    /// Convert a float [`ChannelSource`] into an [`IntChannelSource`] by rounding.
    pub fn from_float_source(source: &ChannelSource) -> Self {
        match source {
            ChannelSource::Constant(v) => {
                IntChannelSource::Constant(round_clamp_i32(f64::from(*v)))
            }
            ChannelSource::Keyframes(curve) => {
                IntChannelSource::Keyframes(IntKeyframeCurve::from_float_curve(curve))
            }
            ChannelSource::Expression(expr) => IntChannelSource::Expression(expr.clone()),
            ChannelSource::NodeOutput(node, port) => IntChannelSource::NodeOutput(*node, *port),
            ChannelSource::AudioReactive(ph) => IntChannelSource::AudioReactive(ph.clone()),
            ChannelSource::Blend(a, b, mode, factor) => IntChannelSource::Blend(
                Box::new(Self::from_float_source(a)),
                Box::new(Self::from_float_source(b)),
                *mode,
                *factor,
            ),
        }
    }
}

/// An animatable exact-integer channel.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct IntChannel {
    pub source: IntChannelSource,
}

impl IntChannel {
    /// Wrap an arbitrary [`IntChannelSource`].
    pub fn new(source: IntChannelSource) -> Self {
        Self { source }
    }

    /// Convenience constructor for a constant integer channel.
    pub fn constant(value: i32) -> Self {
        Self::new(IntChannelSource::Constant(value))
    }

    /// Convenience constructor for a keyframed integer channel.
    pub fn keyframes(curve: IntKeyframeCurve) -> Self {
        Self::new(IntChannelSource::Keyframes(curve))
    }

    /// Evaluate the channel at `frame`, returning an exact `i32`.
    pub fn evaluate(&self, frame: f64, ctx: &EvalContext) -> i32 {
        self.source.evaluate(frame, ctx)
    }

    /// Evaluate the channel at `frame` in `f64` precision.
    pub fn evaluate_f64(&self, frame: f64, ctx: &EvalContext) -> f64 {
        self.source.evaluate_f64(frame, ctx)
    }

    /// Lossy projection to a float [`AnimationChannel`] for curve-editor display.
    pub fn to_float_channel(&self) -> AnimationChannel {
        AnimationChannel::new(self.source.to_float_source())
    }

    /// Convert a float [`AnimationChannel`] into an [`IntChannel`].
    pub fn from_float_channel(channel: &AnimationChannel) -> Self {
        Self::new(IntChannelSource::from_float_source(&channel.source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FrameRate;

    fn ctx() -> EvalContext {
        EvalContext::new(0, FrameRate::new(30, 1), (1920, 1080))
    }

    #[test]
    fn preserves_integers_past_f32_exact_limit() {
        // 2^24 + 1 loses its low bit in f32 (`16_777_217.0_f32 as i32 == 16_777_216`).
        let big = (1_i32 << 24) + 1;
        let max = i32::MAX;
        let min = i32::MIN;

        assert_eq!(IntChannel::constant(big).evaluate(0.0, &ctx()), big);
        assert_eq!(IntChannel::constant(max).evaluate(0.0, &ctx()), max);
        assert_eq!(IntChannel::constant(min).evaluate(0.0, &ctx()), min);

        let mut curve = IntKeyframeCurve::with_default(big);
        curve.insert(0, big, Interpolation::Linear);
        curve.insert(10, big + 10, Interpolation::Linear);
        curve.insert(20, max, Interpolation::Step);
        curve.insert(30, min, Interpolation::Step);

        let ch = IntChannel::keyframes(curve);
        assert_eq!(ch.evaluate(0.0, &ctx()), big);
        assert_eq!(ch.evaluate(5.0, &ctx()), big + 5);
        assert_eq!(ch.evaluate(10.0, &ctx()), big + 10);
        assert_eq!(ch.evaluate(20.0, &ctx()), max);
        assert_eq!(ch.evaluate(25.0, &ctx()), max);
        assert_eq!(ch.evaluate(30.0, &ctx()), min);
    }

    #[test]
    fn expression_evaluates_in_f64_without_f32_truncation() {
        let ch = IntChannel::new(IntChannelSource::Expression(ParameterExpression::new(
            "16777217 + frame",
        )));
        assert_eq!(ch.evaluate(0.0, &ctx()), 16_777_217);
        assert_eq!(ch.evaluate(2.0, &ctx()), 16_777_219);
    }

    #[test]
    fn ron_roundtrips_exact_integers_and_reads_legacy_v13_floats() {
        let big = (1_i32 << 24) + 1;
        let mut curve = IntKeyframeCurve::with_default(big);
        curve.insert(0, big, Interpolation::Linear);
        curve.insert(12, i32::MAX, Interpolation::Step);
        let channel = IntChannel::keyframes(curve);

        let ron = ron::ser::to_string(&channel).unwrap();
        let back: IntChannel = ron::from_str(&ron).unwrap();
        assert_eq!(back, channel);

        // Legacy v10-v13 RON wrote `AnimationChannel` / `KeyframeCurve` with float values.
        let legacy_const = "AnimationChannel(source: Constant(7.0))";
        let parsed_const: IntChannel = ron::from_str(legacy_const).unwrap();
        assert_eq!(parsed_const, IntChannel::constant(7));

        let legacy_kf = r#"AnimationChannel(
            source: Keyframes(KeyframeCurve(
                keyframes: [
                    Keyframe(
                        frame: 0,
                        value: 3.0,
                        interpolation: Linear,
                        tangent_in: Vec2(0.0, 0.0),
                        tangent_out: Vec2(0.0, 0.0),
                    ),
                    Keyframe(
                        frame: 10,
                        value: 8.0,
                        interpolation: Step,
                        tangent_in: Vec2(0.0, 0.0),
                        tangent_out: Vec2(0.0, 0.0),
                    ),
                ],
                default_value: 3.0,
            )),
        )"#;
        let parsed_kf: IntChannel = ron::from_str(legacy_kf).unwrap();
        assert_eq!(parsed_kf.evaluate(0.0, &ctx()), 3);
        assert_eq!(parsed_kf.evaluate(5.0, &ctx()), 6);
        assert_eq!(parsed_kf.evaluate(10.0, &ctx()), 8);
    }
}
