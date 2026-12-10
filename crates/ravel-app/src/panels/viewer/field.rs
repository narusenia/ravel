// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Viewer's field overlay.
//!
//! A [`FieldValue`] has no shape of its own — it is a function, and the only
//! way to see one is to sample it. This overlay samples the selected node's
//! `FIELD` output on a grid over the composition rectangle and draws the
//! result as a heatmap, as bands separated by isolines, or as arrows for a
//! vector field.
//!
//! Two properties the sampling has to keep:
//!
//! - **Bounded work.** The grid comes from the on-screen size, so a small
//!   viewer costs less than a large one, but it is clamped by
//!   [`MAX_FIELD_SAMPLES`]: zooming in must not make the sample count diverge.
//!   `GradientField` samples its source four times *per point* and chains
//!   multiply, so an uncapped grid is not a slow frame, it is a hung one.
//! - **Layer-local coordinates.** A field is defined in the coordinates of the
//!   network it lives in. The grid is laid out in composition space and each
//!   point is mapped back through the inverse of the layer's compositing
//!   transform before sampling, so the picture follows the layer.

use std::sync::Arc;

use gpui::Hsla;
use ravel_core::composition::transform::Affine;
use ravel_core::eval::EvalContext;
use ravel_core::geometry::{AttributeArray, AttributeType};
use ravel_core::id::{DataTypeId, NodeId, OutputPortIndex};
use ravel_core::types::{NodeData, Vec2, magnitude};
use ravel_geometry::{FieldSample, FieldValue};
use ravel_ui::document::NetworkPath;

use super::CompRect;
use super::overlay::{
    EvalTarget, OverlayContext, OverlayId, OverlayPainter, ViewerOverlay, priority,
};
use super::overlay_colors::{field_grayscale, field_heat};

/// Hard ceiling on grid points sampled per frame, whatever the zoom.
pub const MAX_FIELD_SAMPLES: usize = 4096;

/// Alpha the field is drawn at until the user changes it: enough to read the
/// field, transparent enough to keep the composition under it visible.
pub const DEFAULT_FIELD_OPACITY: f32 = 0.55;

/// The opacity steps the toolbar offers. A short list rather than a slider:
/// the value is a viewing preference with no need for fine control.
pub const FIELD_OPACITY_STEPS: [f32; 4] = [0.25, 0.55, 0.8, 1.0];

/// Target on-screen size of one grid cell, before the cap applies.
const FIELD_CELL_PX: f32 = 16.0;

/// Longest arrow drawn, in composition units per cell, as a fraction of the
/// cell size. Keeps a large vector from reaching across the whole picture.
const ARROW_CELL_FRACTION: f32 = 0.45;

/// What the field overlay draws, or that it draws nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldDisplay {
    #[default]
    Off,
    /// One filled cell per sample.
    Heatmap,
    /// Only the cells where the quantised value changes, which reads as the
    /// isolines between bands.
    ///
    /// Cell-resolution, not marching squares: the line is one cell wide and
    /// steps rather than interpolating. That is enough to see the shape of a
    /// field at a glance, which is what this overlay is for; a smooth contour
    /// would need edge interpolation and a segment list.
    Contours,
    /// One arrow per cell, for a field that samples to a vector.
    Arrows,
}

impl FieldDisplay {
    pub const ALL: [Self; 4] = [Self::Off, Self::Heatmap, Self::Contours, Self::Arrows];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Off => "viewer.field_off",
            Self::Heatmap => "viewer.field_heatmap",
            Self::Contours => "viewer.field_contours",
            Self::Arrows => "viewer.field_arrows",
        }
    }
}

/// How a normalised scalar becomes a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldColorMap {
    /// Cold to hot through the hue wheel: the default because it separates
    /// nearby values better than lightness alone.
    #[default]
    Heat,
    /// Lightness only, for reading a field over colourful footage.
    Grayscale,
}

impl FieldColorMap {
    pub const ALL: [Self; 2] = [Self::Heat, Self::Grayscale];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Heat => "viewer.field_map_heat",
            Self::Grayscale => "viewer.field_map_gray",
        }
    }

    /// `value` is already normalised to `0..=1`.
    pub fn color(self, value: f32, alpha: f32) -> Hsla {
        let value = value.clamp(0.0, 1.0);
        match self {
            Self::Heat => field_heat(value, alpha),
            Self::Grayscale => field_grayscale(value, alpha),
        }
    }
}

/// The number of grid columns and rows for a frame of `width` x `height`
/// screen pixels, capped so the total never exceeds [`MAX_FIELD_SAMPLES`].
///
/// The cap scales both axes by the same factor, so a wide viewer keeps a wide
/// grid instead of being squared off.
pub fn grid_dimensions(width_px: f32, height_px: f32) -> (usize, usize) {
    let cols = ((width_px / FIELD_CELL_PX).floor() as usize).max(1);
    let rows = ((height_px / FIELD_CELL_PX).floor() as usize).max(1);
    let total = cols.saturating_mul(rows);
    if total <= MAX_FIELD_SAMPLES {
        return (cols, rows);
    }
    let shrink = (MAX_FIELD_SAMPLES as f32 / total as f32).sqrt();
    (
        ((cols as f32 * shrink).floor() as usize).max(1),
        ((rows as f32 * shrink).floor() as usize).max(1),
    )
}

/// One sampled grid: cell centres in composition space and the values there.
pub struct FieldGrid {
    pub cols: usize,
    pub rows: usize,
    /// Composition-space size of one cell.
    pub cell: (f32, f32),
    /// Cell centres in composition space, row-major.
    pub centers: Vec<(f32, f32)>,
    pub values: AttributeArray,
}

impl FieldGrid {
    /// Number of samples in the grid. Never zero — [`grid_dimensions`]
    /// floors at one cell per axis — so there is no `is_empty` to ask.
    pub fn sample_count(&self) -> usize {
        self.centers.len()
    }

    /// How many cells a column of `values` can actually draw.
    ///
    /// A [`Field`](ravel_core::geometry::Field) is contracted to return one
    /// value per sampled position, and this is the one place that does not take
    /// that on trust: every draw loop takes its length from here, so a shorter
    /// column cannot index past the cell centres and a longer one cannot draw
    /// cells that have none.
    fn drawable(&self, values: usize) -> usize {
        self.centers.len().min(values)
    }

    /// Scalar readings: the magnitude of a vector, the value of a scalar, the
    /// luminance-free lightness of a colour. `None` for a field that samples
    /// to something with no magnitude (a string, a bool).
    pub fn scalars(&self) -> Option<Vec<f32>> {
        match &self.values {
            AttributeArray::F32(values) => Some(values.clone()),
            AttributeArray::I32(values) => Some(values.iter().map(|v| *v as f32).collect()),
            // `types::magnitude` rather than a local `sqrt` of squares: it
            // scales by the largest component, so a field whose values sit near
            // `f32::MAX` reports a length instead of overflowing to infinity,
            // and it keeps the IEEE answers for zero, infinity and NaN — which
            // `normalize` is then the one place to turn into a drawable value.
            AttributeArray::Vec2(values) => Some(
                values
                    .iter()
                    .map(|v| magnitude(2, [v.0, v.1, 0.0, 0.0]))
                    .collect(),
            ),
            AttributeArray::Vec3(values) => Some(
                values
                    .iter()
                    .map(|v| magnitude(3, [v.0, v.1, v.2, 0.0]))
                    .collect(),
            ),
            AttributeArray::Vec4(values) => Some(
                values
                    .iter()
                    .map(|v| magnitude(4, [v.0, v.1, v.2, v.3]))
                    .collect(),
            ),
            AttributeArray::Color(values) => {
                Some(values.iter().map(|c| (c.r + c.g + c.b) / 3.0).collect())
            }
            AttributeArray::Bool(_) | AttributeArray::Str(_) => None,
        }
    }

    /// Planar readings, for the arrow mode. `None` for a field that does not
    /// sample to a vector — an arrow needs a direction, and a scalar has none.
    pub fn vectors(&self) -> Option<Vec<(f32, f32)>> {
        planar_values(&self.values)
    }
}

/// Whether a column holds planar vectors at all.
///
/// The type question on its own, so a caller that only wants to know *whether*
/// an attribute is drawable does not pay for reading it. The toolbar's arrow
/// picker asks it once per render for every column of the drawn geometry:
/// answering by copying the columns cost 758 µs and ~16 MB of allocation per
/// render on a million-point geometry, against ~1 µs for the type check.
pub fn is_planar(values: &AttributeArray) -> bool {
    matches!(
        values.attr_type(),
        AttributeType::Vec2 | AttributeType::Vec3 | AttributeType::Vec4
    )
}

/// The planar reading of one element of a vector column, or `None` when the
/// column has no direction in it or does not reach `index`.
///
/// Element-wise rather than whole-column, because every caller that draws is
/// bounded by a cap far below the column length. Shared with the geometry
/// attribute arrows: both draw the same arrow from the same three cases, and a
/// second copy of this match is how a `Vec4` column ends up drawable in one
/// overlay and not the other.
pub fn planar_at(values: &AttributeArray, index: usize) -> Option<(f32, f32)> {
    match values {
        AttributeArray::Vec2(values) => values.get(index).map(|v| (v.0, v.1)),
        AttributeArray::Vec3(values) => values.get(index).map(|v| (v.0, v.1)),
        AttributeArray::Vec4(values) => values.get(index).map(|v| (v.0, v.1)),
        _ => None,
    }
}

/// The whole column as planar readings. For a sampled field grid, where the
/// values *are* the drawn set and the grid is already capped by
/// [`MAX_FIELD_SAMPLES`].
pub fn planar_values(values: &AttributeArray) -> Option<Vec<(f32, f32)>> {
    is_planar(values).then(|| {
        (0..values.len())
            .filter_map(|i| planar_at(values, i))
            .collect()
    })
}

/// Normalise `values` to `0..=1` over their own range.
///
/// Auto-ranged rather than fixed: a noise field lands in `-1..=1`, a falloff
/// in `0..=1`, an expression anywhere at all, and a fixed range would show
/// most of them as flat. A constant field normalises to the middle of the map
/// instead of dividing by zero.
///
/// **Every output is finite and inside `0..=1`.** This is the display boundary,
/// and it is the place a non-finite reading becomes a drawable one — the same
/// division of labour the expression language draws, where `res.aspect` of a
/// zero-sized target yields `inf` and the channel boundary substitutes. A
/// colour built from `NaN` is not a wrong colour, it is an undefined one, so
/// the substitution belongs here rather than inside the colour map:
///
/// - `NaN` has no place on a ramp and reads as the bottom of it.
/// - `+inf` / `-inf` fall on the ends through the clamp.
/// - values that are *all* non-finite leave no range to normalise over and read
///   as the middle, the same answer a constant field gets.
pub fn normalize(values: &[f32]) -> Vec<f32> {
    let (mut min, mut max) = (f32::INFINITY, f32::NEG_INFINITY);
    for value in values.iter().filter(|v| v.is_finite()) {
        min = min.min(*value);
        max = max.max(*value);
    }
    let span = max - min;
    if !span.is_finite() || span <= f32::EPSILON {
        return vec![0.5; values.len()];
    }
    values
        .iter()
        .map(|value| {
            if value.is_nan() {
                return 0.0;
            }
            ((value - min) / span).clamp(0.0, 1.0)
        })
        .collect()
}

/// Sample `field` over `rect` in composition space.
///
/// `to_local` maps a composition point into the coordinates the field is
/// defined in — the inverse of the layer's compositing transform.
pub fn sample_grid(
    field: &FieldValue,
    rect: CompRect,
    cols: usize,
    rows: usize,
    to_local: &Affine,
    ctx: &EvalContext,
) -> FieldGrid {
    let cell = (rect.w / cols as f32, rect.h / rows as f32);
    let mut centers = Vec::with_capacity(cols * rows);
    let mut local = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let center = (
                rect.x + (col as f32 + 0.5) * cell.0,
                rect.y + (row as f32 + 0.5) * cell.1,
            );
            centers.push(center);
            let (x, y) = to_local.apply(center.0, center.1);
            local.push(Vec2(x, y));
        }
    }
    // One call for the whole grid: `Field::sample` is column-shaped, and a
    // call per point would pay the dispatch and any per-call setup N times.
    let values = field.sample(&FieldSample::positions_only(&local, ctx));
    FieldGrid {
        cols,
        rows,
        cell,
        centers,
        values,
    }
}

/// The output port of `node` that carries a field, if it has one.
pub fn field_output_port(node: &ravel_core::graph::Node) -> Option<OutputPortIndex> {
    node.outputs
        .iter()
        .position(|port| port.data_type == DataTypeId::FIELD)
        .map(|index| OutputPortIndex(index as u32))
}

/// The single selected node with a `FIELD` output, and the network it lives
/// in.
///
/// **One** node: two heatmaps drawn over each other say nothing about either.
/// A selection that is not exactly one field node draws nothing.
pub fn selected_field_node(ctx: &OverlayContext) -> Option<(NetworkPath, NodeId, OutputPortIndex)> {
    let selection = ctx.selection.as_ref()?;
    let network = selection.path.clone()?;
    let [node_id] = selection.nodes.iter().copied().collect::<Vec<_>>()[..] else {
        return None;
    };
    let graph = ravel_ui::document::resolve_network(ctx.document.as_ref()?, &network)?;
    let port = field_output_port(graph.node(node_id)?)?;
    Some((network, node_id, port))
}

/// Premise key identifying one sampled [`FieldGrid`].
///
/// Captures the selected field target, the evaluated `FieldValue` `Arc`
/// identity (held alive to prevent ABA pointer reuse), the layer-local frame,
/// fps, evaluation/composition resolutions, inverse layer shell, and the
/// screen-derived grid dimensions `(cols, rows)`. Panning and hovering keep
/// every field of this key identical, so neither triggers resampling.
#[derive(Clone)]
pub(super) struct FieldSampleKey {
    network: NetworkPath,
    node: NodeId,
    output: OutputPortIndex,
    field_ref: Arc<dyn NodeData>,
    local_frame: u64,
    fps: (u32, u32),
    eval_resolution: (u32, u32),
    comp_resolution: (u32, u32),
    to_local_bits: [u32; 6],
    grid_dims: (usize, usize),
}

impl PartialEq for FieldSampleKey {
    fn eq(&self, other: &Self) -> bool {
        self.network == other.network
            && self.node == other.node
            && self.output == other.output
            && Arc::ptr_eq(&self.field_ref, &other.field_ref)
            && self.local_frame == other.local_frame
            && self.fps == other.fps
            && self.eval_resolution == other.eval_resolution
            && self.comp_resolution == other.comp_resolution
            && self.to_local_bits == other.to_local_bits
            && self.grid_dims == other.grid_dims
    }
}

impl Eq for FieldSampleKey {}

/// Self-contained background sampling job built from an [`OverlayContext`] and
/// the on-screen frame dimensions.
pub(super) struct FieldSampleJob {
    pub(super) key: FieldSampleKey,
    rect: CompRect,
    to_local: Affine,
    eval: EvalContext,
}

impl FieldSampleJob {
    /// Sample the field on a background thread.
    pub(super) fn run(self) -> Option<FieldGrid> {
        let field = self.key.field_ref.downcast_ref::<FieldValue>()?;
        let (cols, rows) = self.key.grid_dims;
        Some(sample_grid(
            field,
            self.rect,
            cols,
            rows,
            &self.to_local,
            &self.eval,
        ))
    }
}

/// Panel-owned cache for the active field overlay's sampled [`FieldGrid`].
///
/// Accepts background results only when their [`FieldSampleKey`] still matches
/// the currently requested premise (stale results from superseded frames,
/// fields, or zooms are dropped at acceptance).
#[derive(Default)]
pub(super) struct FieldGridCache {
    cached: Option<(FieldSampleKey, Arc<FieldGrid>)>,
    inflight: Option<FieldSampleKey>,
    #[cfg(test)]
    sample_launches: usize,
}

/// Decision returned by [`FieldGridCache::request`] for a target premise key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldSampleAction {
    /// The cached grid already matches `key` (any stale in-flight request for
    /// another key has been invalidated).
    Hit,
    /// An in-flight background job already matches `key`; wait for it.
    Inflight,
    /// Neither cache nor in-flight matches `key`; launch a new background job.
    Sample,
}

impl FieldGridCache {
    pub(super) fn clear(&mut self) {
        self.cached = None;
        self.inflight = None;
    }

    pub(super) fn clear_inflight(&mut self) {
        self.inflight = None;
    }

    pub(super) fn cached_grid_for(&self, key: &FieldSampleKey) -> Option<Arc<FieldGrid>> {
        let (cached_key, grid) = self.cached.as_ref()?;
        (cached_key == key).then(|| Arc::clone(grid))
    }

    /// Reconcile `key` against the cached grid and any in-flight request.
    ///
    /// On a cache hit, any in-flight request for a *different* key is cleared so
    /// its late completion cannot overwrite the valid cached grid (e.g. zooming
    /// 100% → 200% → 100% before the 200% job completes).
    pub(super) fn request(&mut self, key: &FieldSampleKey) -> FieldSampleAction {
        if self
            .cached
            .as_ref()
            .is_some_and(|(cached_key, _)| cached_key == key)
        {
            if self
                .inflight
                .as_ref()
                .is_some_and(|inflight_key| inflight_key != key)
            {
                self.inflight = None;
            }
            return FieldSampleAction::Hit;
        }
        if self
            .inflight
            .as_ref()
            .is_some_and(|inflight_key| inflight_key == key)
        {
            return FieldSampleAction::Inflight;
        }
        FieldSampleAction::Sample
    }

    #[cfg(test)]
    pub(super) fn needs_sample(&self, key: &FieldSampleKey) -> bool {
        if self
            .cached
            .as_ref()
            .is_some_and(|(cached_key, _)| cached_key == key)
        {
            return false;
        }
        if self
            .inflight
            .as_ref()
            .is_some_and(|inflight_key| inflight_key == key)
        {
            return false;
        }
        true
    }

    pub(super) fn mark_inflight(&mut self, key: FieldSampleKey) {
        self.inflight = Some(key);
        #[cfg(test)]
        {
            self.sample_launches += 1;
        }
    }

    /// Accept a completed background grid only if its premise key still matches
    /// the latest in-flight request.
    pub(super) fn accept(&mut self, key: FieldSampleKey, grid: FieldGrid) -> bool {
        if self.inflight.as_ref() != Some(&key) {
            return false;
        }
        self.inflight = None;
        self.cached = Some((key, Arc::new(grid)));
        true
    }

    #[cfg(test)]
    pub(super) fn sample_launches(&self) -> usize {
        self.sample_launches
    }
}

/// Build the premise key and sampling inputs for the currently selected field
/// node, or `None` when the field overlay has nothing to sample.
pub(super) fn prepare_field_sample(
    ctx: &OverlayContext,
    frame_size: (f32, f32),
) -> Option<FieldSampleJob> {
    if ctx.field_display == FieldDisplay::Off {
        return None;
    }
    let (network, node, output) = selected_field_node(ctx)?;
    let (document, resolution, _) = ctx.resolved()?;
    let value = ctx.eval_result(&EvalTarget {
        network: network.clone(),
        node,
        output,
    })?;
    value.downcast_ref::<FieldValue>()?;
    let shell = super::layer_shell(ctx, document, network.comp, network.layer)?;
    let to_local = shell.inverse()?;
    let eval = field_eval_context(ctx, document, &network, resolution)?;
    let grid_dims = grid_dimensions(frame_size.0, frame_size.1);
    let key = FieldSampleKey {
        network,
        node,
        output,
        field_ref: value,
        local_frame: eval.frame,
        fps: (eval.fps.num, eval.fps.den),
        eval_resolution: eval.resolution,
        comp_resolution: resolution,
        to_local_bits: to_local.0.map(f32::to_bits),
        grid_dims,
    };
    let rect = CompRect {
        x: 0.0,
        y: 0.0,
        w: resolution.0 as f32,
        h: resolution.1 as f32,
    };
    Some(FieldSampleJob {
        key,
        rect,
        to_local,
        eval,
    })
}

/// Draws the selected node's `FIELD` output over the composition.
pub struct FieldOverlay;

impl FieldOverlay {
    pub const ID: OverlayId = OverlayId("viewer.field");
}

impl ViewerOverlay for FieldOverlay {
    fn id(&self) -> OverlayId {
        Self::ID
    }

    fn priority(&self) -> i32 {
        priority::FIELD
    }

    /// Active on the *selection*, not on the toggle and not on the result.
    ///
    /// The panel's display mode is not visible while evaluation targets are
    /// collected (that context has no window and no panel state), and an
    /// inactive overlay is never asked for its targets — so gating here would
    /// stop the field from ever being requested. `paint` reads the mode.
    fn is_active(&self, ctx: &OverlayContext) -> bool {
        ctx.resolution.is_some() && selected_field_node(ctx).is_some()
    }

    fn eval_targets(&self, ctx: &OverlayContext) -> Vec<EvalTarget> {
        selected_field_node(ctx)
            .map(|(network, node, output)| {
                vec![EvalTarget {
                    network,
                    node,
                    output,
                }]
            })
            .unwrap_or_default()
    }

    fn paint(&self, ctx: &OverlayContext, painter: &mut OverlayPainter) {
        if ctx.field_display == FieldDisplay::Off {
            return;
        }
        if let Some(grid) = ctx.cached_field_grid.as_ref() {
            paint_grid(
                grid,
                ctx.field_display,
                ctx.field_map,
                ctx.field_opacity,
                painter,
            );
            return;
        }
        if ctx.async_field_sampling {
            // The live Viewer samples the grid on a background thread and
            // repaints when it lands; never stall the UI thread here.
            return;
        }
        let frame = painter.frame();
        let Some(job) = prepare_field_sample(
            ctx,
            (f32::from(frame.size.width), f32::from(frame.size.height)),
        ) else {
            return;
        };
        let Some(grid) = job.run() else {
            return;
        };
        paint_grid(
            &grid,
            ctx.field_display,
            ctx.field_map,
            ctx.field_opacity,
            painter,
        );
    }
}

/// The context the field is sampled at: the layer-local frame the field itself
/// was evaluated at, so a time-varying field is drawn at the frame on screen.
///
/// `None` when the layer is not on screen at all. `Layer::displayed_local_frame`
/// rather than `local_frame` on purpose: the clamped form reports `in_frame`
/// for every composition frame before the layer starts, and the two frames have
/// to agree with the interval check that decided to request this field
/// (`ProjectState::scoped_eval_targets`) or the overlay samples one frame and
/// draws the value of another.
fn field_eval_context(
    ctx: &OverlayContext,
    document: &ravel_core::composition::Document,
    network: &NetworkPath,
    resolution: (u32, u32),
) -> Option<EvalContext> {
    let playback = ctx.playback?;
    let frame = document
        .get_composition(network.comp)?
        .get_layer(network.layer)?
        .displayed_local_frame(playback.frame)?;
    // Two different resolutions on purpose, matching the request the field was
    // evaluated by: `resolution` is what the evaluation targets (the preview
    // factor applies, `VRES-1`) and drives the `res.*` an expression field
    // reads; `comp_resolution` is the geometry coordinate basis the grid is
    // laid out in and never scales.
    Some(
        EvalContext::new(
            frame,
            playback.fps,
            ctx.eval_resolution.unwrap_or(resolution),
        )
        .with_comp_resolution(resolution),
    )
}

/// Draw a sampled grid. Split from `paint` so the drawing is testable without
/// a document, a selection, or an evaluator.
pub fn paint_grid(
    grid: &FieldGrid,
    display: FieldDisplay,
    map: FieldColorMap,
    opacity: f32,
    painter: &mut OverlayPainter,
) {
    match display {
        FieldDisplay::Off => {}
        FieldDisplay::Heatmap => {
            let Some(scalars) = grid.scalars() else {
                return;
            };
            let normalized = normalize(&scalars);
            let count = grid.drawable(normalized.len());
            for (index, value) in normalized.iter().enumerate().take(count) {
                painter.fill_comp_rect(cell_rect(grid, index), map.color(*value, opacity));
            }
        }
        FieldDisplay::Contours => {
            let Some(scalars) = grid.scalars() else {
                return;
            };
            let normalized = normalize(&scalars);
            // Eight bands: enough to read the shape, few enough that the lines
            // stay apart at overlay sizes.
            let band = |value: f32| (value * 8.0).min(7.0) as u8;
            let count = grid.drawable(normalized.len());
            for index in 0..count {
                let (col, row) = (index % grid.cols, index / grid.cols);
                let here = band(normalized[index]);
                let right =
                    (col + 1 < grid.cols && index + 1 < count).then(|| band(normalized[index + 1]));
                let below = (row + 1 < grid.rows && index + grid.cols < count)
                    .then(|| band(normalized[index + grid.cols]));
                if right.is_some_and(|other| other != here)
                    || below.is_some_and(|other| other != here)
                {
                    painter.fill_comp_rect(
                        cell_rect(grid, index),
                        map.color(normalized[index], opacity),
                    );
                }
            }
        }
        FieldDisplay::Arrows => {
            let Some(vectors) = grid.vectors() else {
                // A scalar field has no direction; nothing is drawn rather
                // than an arrow pointing at an arbitrary axis.
                return;
            };
            let count = grid.drawable(vectors.len());
            // Non-finite readings are skipped rather than scaled: an arrow at a
            // `NaN` coordinate is not a short arrow, it is an unpaintable one,
            // and letting one reach `longest` would shrink every other arrow.
            let finite = |v: &(f32, f32)| v.0.is_finite() && v.1.is_finite();
            let longest = vectors[..count]
                .iter()
                .filter(|v| finite(v))
                .map(|v| magnitude(2, [v.0, v.1, 0.0, 0.0]))
                .fold(0.0f32, f32::max);
            if !longest.is_finite() || longest <= f32::EPSILON {
                return;
            }
            let reach = grid.cell.0.min(grid.cell.1) * ARROW_CELL_FRACTION;
            let scale = reach / longest;
            let color = map.color(1.0, opacity);
            for (index, vector) in vectors.iter().enumerate().take(count) {
                if !finite(vector) {
                    continue;
                }
                let from = grid.centers[index];
                let to = (from.0 + vector.0 * scale, from.1 + vector.1 * scale);
                painter.stroke_comp_polyline(&[from, to], false, 1.0, color);
            }
        }
    }
}

fn cell_rect(grid: &FieldGrid, index: usize) -> CompRect {
    let center = grid.centers[index];
    CompRect {
        x: center.0 - grid.cell.0 * 0.5,
        y: center.1 - grid.cell.1 * 0.5,
        w: grid.cell.0,
        h: grid.cell.1,
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlay::EvalResults;
    use super::*;

    /// A field whose value is the x coordinate, so a sampled grid has a value
    /// this test can predict at any point.
    struct RampField;

    impl ravel_geometry::Field for RampField {
        fn sample(&self, input: &FieldSample<'_>) -> AttributeArray {
            AttributeArray::F32(input.positions.iter().map(|p| p.0).collect())
        }

        fn byte_size(&self) -> u64 {
            0
        }
    }

    static WIDTH_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Records the `resolution` width its sampling context carried, the way an
    /// `ExpressionField` reading `res.width` would see it.
    struct WidthField;

    impl ravel_geometry::Field for WidthField {
        fn sample(&self, input: &FieldSample<'_>) -> AttributeArray {
            WIDTH_SEEN.store(input.ctx.resolution.0, std::sync::atomic::Ordering::SeqCst);
            AttributeArray::F32(input.positions.iter().map(|p| p.0).collect())
        }

        fn byte_size(&self) -> u64 {
            0
        }
    }

    /// A constant planar field, for the arrow mode.
    struct EastField;

    impl ravel_geometry::Field for EastField {
        fn sample(&self, input: &FieldSample<'_>) -> AttributeArray {
            AttributeArray::Vec2(input.positions.iter().map(|_| Vec2(2.0, 0.0)).collect())
        }

        fn byte_size(&self) -> u64 {
            0
        }
    }

    /// A colour's hue back in the 0..1 fraction [`FieldColorMap`] is written
    /// in. `Hsla` stores it as degrees, so an assertion about a map's hue has
    /// to divide before it compares.
    fn hue_fraction(color: Hsla) -> f32 {
        color.color.hue.into_positive_degrees() / 360.0
    }

    fn ctx() -> EvalContext {
        EvalContext::new(0, ravel_core::types::FrameRate::new(30, 1), (100, 100))
    }

    fn ramp_grid(cols: usize, rows: usize) -> FieldGrid {
        sample_grid(
            &FieldValue::new(RampField),
            CompRect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            cols,
            rows,
            &Affine::IDENTITY,
            &ctx(),
        )
    }

    /// Completion criterion: a known analytic field lands on the colour the
    /// map says it should at a known coordinate.
    #[test]
    fn a_scalar_field_becomes_the_heatmap_colour_its_value_maps_to() {
        let grid = ramp_grid(4, 1);
        // Cell centres at x = 12.5, 37.5, 62.5, 87.5 — a straight ramp, so the
        // normalised values are 0, 1/3, 2/3, 1.
        let scalars = grid.scalars().expect("a scalar field");
        assert_eq!(scalars, vec![12.5, 37.5, 62.5, 87.5]);
        let normalized = normalize(&scalars);
        assert!((normalized[0] - 0.0).abs() < 1e-6);
        assert!((normalized[3] - 1.0).abs() < 1e-6);

        // The lowest sample is the cold end of the map, the highest the hot
        // end — the property a reader relies on to read the picture.
        let cold = FieldColorMap::Heat.color(normalized[0], 1.0);
        let hot = FieldColorMap::Heat.color(normalized[3], 1.0);
        assert!((hue_fraction(cold) - 0.66).abs() < 1e-6, "{cold:?}");
        assert!((hue_fraction(hot) - 0.0).abs() < 1e-6, "{hot:?}");

        // And the drawing agrees: one filled cell per sample, the first in the
        // cold colour and the last in the hot one.
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        paint_grid(
            &grid,
            FieldDisplay::Heatmap,
            FieldColorMap::Heat,
            0.5,
            &mut painter,
        );
        let quads: Vec<_> = painter
            .finish()
            .into_iter()
            .filter_map(|primitive| match primitive {
                super::super::overlay::OverlayPrimitive::Quad { bounds, color } => {
                    Some((bounds, color))
                }
                _ => None,
            })
            .collect();
        assert_eq!(quads.len(), 4);
        assert!((hue_fraction(quads[0].1) - 0.66).abs() < 1e-6);
        assert!((hue_fraction(quads[3].1) - 0.0).abs() < 1e-6);
        assert!((quads[0].1.alpha - 0.5).abs() < 1e-6, "opacity was ignored");
    }

    /// A field that samples to `NaN` or `inf` still produces a drawable
    /// picture: a colour built from `NaN` is undefined, not merely wrong, so
    /// the display boundary maps every non-finite reading onto the ramp.
    #[test]
    fn a_non_finite_sample_still_maps_onto_the_colour_ramp() {
        let values = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, 10.0];
        let normalized = normalize(&values);

        assert!(
            normalized
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "a non-finite reading escaped the display boundary: {normalized:?}"
        );
        assert_eq!(normalized[0], 0.0, "NaN reads as the bottom of the ramp");
        assert_eq!(normalized[1], 1.0, "+inf reads as the top");
        assert_eq!(normalized[2], 0.0, "-inf reads as the bottom");
        // The finite readings keep their own range: 0 and 10 are the ends.
        assert_eq!(normalized[3], 0.0);
        assert_eq!(normalized[4], 1.0);

        // Every colour the map builds from them is a defined colour.
        for value in normalized {
            let color = FieldColorMap::Heat.color(value, 1.0);
            assert!(
                hue_fraction(color).is_finite()
                    && color.color.saturation.is_finite()
                    && color.color.lightness.is_finite(),
                "undefined colour from {value}"
            );
        }

        // Nothing to range over at all: the middle of the map, not a division
        // by zero.
        assert_eq!(normalize(&[f32::NAN, f32::INFINITY]), vec![0.5, 0.5]);
    }

    /// `types::magnitude` scales by the largest component, so a large vector
    /// field reports a length where squaring the components first would
    /// overflow to infinity and flatten the whole heatmap onto one value.
    ///
    /// `1e30` is chosen for exactly that gap: `(1e30)^2` is past `f32::MAX`
    /// while `1e30 * sqrt(2)` is well inside it. A field whose *true* length
    /// exceeds `f32::MAX` still reports `inf`, which is the correct IEEE
    /// answer and is what `normalize` then turns into a drawable value.
    #[test]
    fn a_large_vector_field_reports_a_length_instead_of_infinity() {
        let grid = FieldGrid {
            cols: 2,
            rows: 1,
            cell: (1.0, 1.0),
            centers: vec![(0.0, 0.0), (1.0, 0.0)],
            values: AttributeArray::Vec2(vec![Vec2(1e30, 1e30), Vec2(5e29, 0.0)]),
        };
        assert!(
            (1e30f32 * 1e30f32).is_infinite(),
            "this test needs the naive overflow it is written against"
        );
        let scalars = grid.scalars().expect("a vector field has a magnitude");
        assert!(
            scalars.iter().all(|v| v.is_finite()),
            "the magnitude overflowed: {scalars:?}"
        );
        assert!(scalars[0] > scalars[1], "{scalars:?}");
    }

    /// Arrows skip a non-finite reading rather than painting at a `NaN`
    /// coordinate, and one such reading does not shrink the rest.
    #[test]
    fn arrows_skip_a_non_finite_vector() {
        let grid = FieldGrid {
            cols: 2,
            rows: 1,
            cell: (10.0, 10.0),
            centers: vec![(0.0, 0.0), (10.0, 0.0)],
            values: AttributeArray::Vec2(vec![Vec2(f32::NAN, 0.0), Vec2(1.0, 0.0)]),
        };
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        paint_grid(
            &grid,
            FieldDisplay::Arrows,
            FieldColorMap::Heat,
            1.0,
            &mut painter,
        );
        let primitives = painter.finish();
        assert_eq!(primitives.len(), 1, "the NaN vector was drawn");
        let super::super::overlay::OverlayPrimitive::Stroke { points, .. } = &primitives[0] else {
            panic!("an arrow is a stroke");
        };
        assert!(
            points
                .iter()
                .all(|p| f32::from(p.x).is_finite() && f32::from(p.y).is_finite()),
            "a stroke landed at a non-finite point: {points:?}"
        );
    }

    /// A field that breaks its contract and returns a column of the wrong
    /// length must not index past the cell centres.
    #[test]
    fn a_short_value_column_draws_only_the_cells_it_covers() {
        let grid = FieldGrid {
            cols: 4,
            rows: 1,
            cell: (1.0, 1.0),
            centers: vec![(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (3.0, 0.0)],
            values: AttributeArray::F32(vec![0.0, 1.0]),
        };
        assert_eq!(grid.drawable(2), 2);
        for display in [FieldDisplay::Heatmap, FieldDisplay::Contours] {
            let mut painter = OverlayPainter::new(
                gpui::Bounds {
                    origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                    size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
                },
                (100, 100),
            );
            // The point is that this does not panic.
            paint_grid(&grid, display, FieldColorMap::Heat, 1.0, &mut painter);
            assert!(painter.finish().len() <= 2, "{display:?}");
        }
    }

    /// Completion criterion: the sample count is bounded however far the
    /// viewer is zoomed in.
    #[test]
    fn the_sample_count_never_exceeds_the_cap() {
        for (width, height) in [
            (320.0, 180.0),
            (1920.0, 1080.0),
            (19_200.0, 10_800.0),
            (1_000_000.0, 1_000_000.0),
        ] {
            let (cols, rows) = grid_dimensions(width, height);
            assert!(
                cols * rows <= MAX_FIELD_SAMPLES,
                "{width}x{height} asked for {cols}x{rows}"
            );
            assert!(cols >= 1 && rows >= 1);
            let grid = ramp_grid(cols, rows);
            assert_eq!(grid.sample_count(), cols * rows);
        }
        // A viewer small enough to stay under the cap keeps its natural grid,
        // so the cap is a ceiling rather than a fixed resolution.
        assert_eq!(grid_dimensions(160.0, 160.0), (10, 10));
    }

    /// A degenerate viewport still asks for a grid, and one cell is the
    /// smallest answer that is not a division by zero.
    #[test]
    fn a_collapsed_viewport_still_samples_one_cell() {
        assert_eq!(grid_dimensions(0.0, 0.0), (1, 1));
    }

    /// Contours draw only where the band changes, so they are strictly fewer
    /// marks than the heatmap of the same grid.
    #[test]
    fn contours_draw_only_the_cells_where_the_band_changes() {
        let grid = ramp_grid(32, 1);
        let count = |display: FieldDisplay| {
            let mut painter = OverlayPainter::new(
                gpui::Bounds {
                    origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                    size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
                },
                (100, 100),
            );
            paint_grid(&grid, display, FieldColorMap::Heat, 1.0, &mut painter);
            painter.finish().len()
        };
        let contours = count(FieldDisplay::Contours);
        assert!(contours > 0, "a ramp crosses every band");
        assert!(
            contours < count(FieldDisplay::Heatmap),
            "contours drew as much as the heatmap"
        );
    }

    /// Arrows need a direction: a vector field draws one segment per cell, a
    /// scalar field draws nothing rather than an arbitrary heading.
    #[test]
    fn arrows_need_a_vector_field() {
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        paint_grid(
            &ramp_grid(4, 4),
            FieldDisplay::Arrows,
            FieldColorMap::Heat,
            1.0,
            &mut painter,
        );
        assert!(painter.finish().is_empty(), "a scalar field grew arrows");

        let vectors = sample_grid(
            &FieldValue::new(EastField),
            CompRect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            4,
            4,
            &Affine::IDENTITY,
            &ctx(),
        );
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        paint_grid(
            &vectors,
            FieldDisplay::Arrows,
            FieldColorMap::Heat,
            1.0,
            &mut painter,
        );
        assert_eq!(painter.finish().len(), 16, "one arrow per cell");
    }

    /// A one-layer document whose network holds `nodes`, with `selected`
    /// selected inside it.
    fn context(nodes: Vec<ravel_core::graph::Node>, selected: Vec<NodeId>) -> OverlayContext {
        context_starting_at(nodes, selected, 0)
    }

    /// `start` places the layer on the composition timeline, so a test can put
    /// the playhead before the layer begins.
    fn context_starting_at(
        nodes: Vec<ravel_core::graph::Node>,
        selected: Vec<NodeId>,
        start: i64,
    ) -> OverlayContext {
        use ravel_core::composition::{Composition, Document, Layer};
        use ravel_core::graph::Graph;
        use ravel_core::id::{CompId, LayerId};
        use ravel_core::types::FrameRate;

        let mut graph = Graph::new();
        for node in nodes {
            graph = graph.add_node(node).unwrap();
        }
        let (comp_id, layer_id) = (CompId::next(), LayerId::next());
        let comp = Composition::new(comp_id, "Comp", (100, 100), FrameRate::new(30, 1), 300)
            .add_layer(Layer::new(layer_id, "Layer", graph).with_time(start, 0, 300));
        OverlayContext {
            resolution: Some((100, 100)),
            playback: Some(crate::panels::PlaybackPosition {
                frame: 0,
                fps: FrameRate::new(30, 1),
            }),
            document: Some(Document::default().with_composition(comp)),
            selection: Some(crate::panels::CanvasSelection {
                path: Some(NetworkPath::layer(comp_id, layer_id)),
                nodes: selected.into_iter().collect(),
            }),
            field_display: FieldDisplay::Heatmap,
            field_opacity: DEFAULT_FIELD_OPACITY,
            ..OverlayContext::default()
        }
    }

    fn node_with_output(type_key: &str, data_type: DataTypeId) -> ravel_core::graph::Node {
        ravel_core::graph::Node::new(NodeId::next(), type_key).with_output("out", data_type)
    }

    /// Completion criterion: selecting a node with no `FIELD` output leaves
    /// the overlay inactive, so it neither requests an evaluation nor draws.
    #[test]
    fn a_node_without_a_field_output_activates_nothing() {
        let node = node_with_output("shape.rect", DataTypeId::GEOMETRY);
        let ctx = context(vec![node.clone()], vec![node.id]);

        assert!(selected_field_node(&ctx).is_none());
        assert!(!FieldOverlay.is_active(&ctx));
        assert!(FieldOverlay.eval_targets(&ctx).is_empty());

        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        FieldOverlay.paint(&ctx, &mut painter);
        assert!(painter.finish().is_empty());
    }

    /// A field node **does** activate it, and the target it declares names the
    /// port the field comes out of.
    #[test]
    fn a_field_node_declares_its_own_output_as_the_target() {
        let node = node_with_output("field.noise", DataTypeId::FIELD);
        let ctx = context(vec![node.clone()], vec![node.id]);

        assert!(FieldOverlay.is_active(&ctx));
        let targets = FieldOverlay.eval_targets(&ctx);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].node, node.id);
        assert_eq!(targets[0].output, OutputPortIndex(0));

        // The result has not arrived, so nothing is drawn — no field of
        // zeroes standing in for one that has not been evaluated.
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        FieldOverlay.paint(&ctx, &mut painter);
        assert!(painter.finish().is_empty());
    }

    /// Two selected field nodes have no single picture to draw: two heatmaps
    /// over each other say nothing about either.
    #[test]
    fn two_selected_field_nodes_draw_nothing() {
        let a = node_with_output("field.noise", DataTypeId::FIELD);
        let b = node_with_output("field.radial", DataTypeId::FIELD);
        let ctx = context(vec![a.clone(), b.clone()], vec![a.id, b.id]);

        assert!(selected_field_node(&ctx).is_none());
        assert!(!FieldOverlay.is_active(&ctx));
    }

    /// The grid is sampled at the resolution the *request* evaluates at, not
    /// the composition's, because an `ExpressionField` reads `res.width` and
    /// friends: at the default `Half` preview factor the two differ by 2x, and
    /// sampling at the composition resolution would draw numbers the frame
    /// underneath never rendered.
    #[test]
    fn the_grid_is_sampled_at_the_resolution_the_request_evaluates_at() {
        let node = node_with_output("field.expression", DataTypeId::FIELD);
        let mut ctx = context(vec![node.clone()], vec![node.id]);
        let network = ctx.selection.as_ref().unwrap().path.clone().unwrap();
        // A half-resolution preview of a 100x100 composition.
        ctx.eval_resolution = Some((50, 50));
        ctx.results = EvalResults::new(std::collections::HashMap::from([(
            (network.segments(), node.id),
            std::sync::Arc::new(FieldValue::new(WidthField))
                as std::sync::Arc<dyn ravel_core::types::NodeData>,
        )]));

        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        FieldOverlay.paint(&ctx, &mut painter);
        assert_eq!(
            WIDTH_SEEN.load(std::sync::atomic::Ordering::SeqCst),
            50,
            "the field was sampled at the composition resolution, not the \
             resolution the request evaluates at"
        );
        assert!(!painter.finish().is_empty(), "the grid was drawn");
    }

    /// A layer that has not started composites as transparent, so the field
    /// overlay must not draw over it — even handed a result, which is a state
    /// only a stale snapshot could produce, because
    /// `ProjectState::scoped_eval_targets` refuses to request one.
    ///
    /// Defence in depth on purpose: the sampling frame and the interval check
    /// that decided to request the field have to agree, and the clamped
    /// `Layer::local_frame` disagrees with it for exactly these frames.
    #[test]
    fn a_layer_that_has_not_started_draws_no_field() {
        let node = node_with_output("field.noise", DataTypeId::FIELD);
        // Playhead at composition frame 0, layer starting at 5.
        let mut ctx = context_starting_at(vec![node.clone()], vec![node.id], 5);
        let network = ctx.selection.as_ref().unwrap().path.clone().unwrap();
        ctx.results = EvalResults::new(std::collections::HashMap::from([(
            (network.segments(), node.id),
            std::sync::Arc::new(FieldValue::new(RampField))
                as std::sync::Arc<dyn ravel_core::types::NodeData>,
        )]));

        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        FieldOverlay.paint(&ctx, &mut painter);
        assert!(
            painter.finish().is_empty(),
            "the field was drawn over a layer that is not on screen"
        );

        // The same snapshot on the first frame the layer *is* on screen draws.
        let mut shown = ctx.clone();
        shown.playback = Some(crate::panels::PlaybackPosition {
            frame: 5,
            fps: ravel_core::types::FrameRate::new(30, 1),
        });
        let mut painter = OverlayPainter::new(
            gpui::Bounds {
                origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                size: gpui::size(gpui::px(100.0), gpui::px(100.0)),
            },
            (100, 100),
        );
        FieldOverlay.paint(&shown, &mut painter);
        assert!(
            !painter.finish().is_empty(),
            "this test needs the drawing path it is written against"
        );
    }

    /// The grid is laid out in composition space but sampled in the field's
    /// own: a translated layer moves the picture, it does not resample the
    /// same coordinates.
    #[test]
    fn the_grid_is_sampled_in_the_networks_own_coordinates() {
        let shell = Affine([1.0, 0.0, 40.0, 0.0, 1.0, 0.0]);
        let grid = sample_grid(
            &FieldValue::new(RampField),
            CompRect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            4,
            1,
            &shell.inverse().expect("a translation inverts"),
            &ctx(),
        );
        // Cell centre 12.5 in composition space is 12.5 - 40 in the layer's.
        assert_eq!(grid.scalars().unwrap()[0], -27.5);
    }

    #[test]
    fn field_cache_reuses_grid_on_hover_and_pan_without_resampling() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingField(Arc<AtomicUsize>);
        impl ravel_geometry::Field for CountingField {
            fn sample(&self, sample: &FieldSample) -> AttributeArray {
                self.0.fetch_add(1, Ordering::Relaxed);
                AttributeArray::F32(sample.positions.iter().map(|p| p.0).collect())
            }
            fn byte_size(&self) -> u64 {
                0
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let node = node_with_output("field.noise", DataTypeId::FIELD);
        let node_id = node.id;
        let mut ctx = context(vec![node], vec![node_id]);
        let path = ctx.selection.as_ref().unwrap().path.clone().unwrap();
        let field_arc: Arc<dyn NodeData> = Arc::new(FieldValue::new(CountingField(calls.clone())));
        ctx.results = EvalResults::new(std::collections::HashMap::from([(
            (path.segments(), node_id),
            Arc::clone(&field_arc),
        )]));

        let mut cache = FieldGridCache::default();
        let frame_size = (640.0, 360.0);

        // Initial sample populates the cache.
        let job = prepare_field_sample(&ctx, frame_size).expect("field job");
        assert!(cache.needs_sample(&job.key));
        let key = job.key.clone();
        cache.mark_inflight(key.clone());
        let grid = job.run().expect("sampled grid");
        assert!(cache.accept(key.clone(), grid));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Simulated hover and pan redraws: frame origin moves, size/field/frame stay the same.
        ctx.async_field_sampling = true;
        ctx.cached_field_grid = cache.cached_grid_for(&key);
        for pan_x in [0.0f32, 42.0, -120.0, 250.0] {
            let job = prepare_field_sample(&ctx, frame_size).expect("field job");
            assert!(
                !cache.needs_sample(&job.key),
                "pan/hover must hit the cached field grid"
            );
            let mut painter = OverlayPainter::new(
                gpui::Bounds {
                    origin: gpui::point(gpui::px(pan_x), gpui::px(18.0)),
                    size: gpui::size(gpui::px(frame_size.0), gpui::px(frame_size.1)),
                },
                (1920, 1080),
            );
            FieldOverlay.paint(&ctx, &mut painter);
            assert!(!painter.finish().is_empty());
        }
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "sample_grid must not run again on hover or pan redraws"
        );
        assert_eq!(cache.sample_launches(), 1);
    }

    #[test]
    fn field_cache_drops_stale_background_result_on_premise_mismatch() {
        let node = node_with_output("field.noise", DataTypeId::FIELD);
        let node_id = node.id;
        let mut ctx = context(vec![node], vec![node_id]);
        let path = ctx.selection.as_ref().unwrap().path.clone().unwrap();
        ctx.results = EvalResults::new(std::collections::HashMap::from([(
            (path.segments(), node_id),
            Arc::new(FieldValue::new(RampField)) as Arc<dyn NodeData>,
        )]));

        let mut cache = FieldGridCache::default();
        let job_frame_0 = prepare_field_sample(&ctx, (320.0, 180.0)).expect("job 0");
        let key_0 = job_frame_0.key.clone();
        cache.mark_inflight(key_0.clone());

        // Advance to frame 5 before frame 0's background job completes.
        ctx.playback = Some(crate::panels::PlaybackPosition {
            frame: 5,
            fps: ravel_core::types::FrameRate::new(30, 1),
        });
        let job_frame_5 = prepare_field_sample(&ctx, (320.0, 180.0)).expect("job 5");
        let key_5 = job_frame_5.key.clone();
        assert!(cache.needs_sample(&key_5));
        cache.mark_inflight(key_5.clone());

        // Late completion from frame 0 must be dropped.
        let stale_grid = job_frame_0.run().expect("grid 0");
        assert!(!cache.accept(key_0, stale_grid));
        assert!(cache.cached_grid_for(&key_5).is_none());

        // Frame 5's completion is accepted.
        let fresh_grid = job_frame_5.run().expect("grid 5");
        assert!(cache.accept(key_5.clone(), fresh_grid));
        assert!(cache.cached_grid_for(&key_5).is_some());
    }

    /// Caching at 100%, zooming to 200% (in-flight), and returning to 100%
    /// before the 200% job completes must cancel the 200% in-flight premise so
    /// its late completion cannot overwrite the valid 100% grid.
    #[test]
    fn field_cache_hit_invalidates_different_inflight_request() {
        let node = node_with_output("field.noise", DataTypeId::FIELD);
        let node_id = node.id;
        let mut ctx = context(vec![node], vec![node_id]);
        let path = ctx.selection.as_ref().unwrap().path.clone().unwrap();
        ctx.results = EvalResults::new(std::collections::HashMap::from([(
            (path.segments(), node_id),
            Arc::new(FieldValue::new(RampField)) as Arc<dyn NodeData>,
        )]));

        let mut cache = FieldGridCache::default();

        // Populate cache at 100% (640x360).
        let job_100 = prepare_field_sample(&ctx, (640.0, 360.0)).expect("job 100");
        let key_100 = job_100.key.clone();
        assert_eq!(cache.request(&key_100), FieldSampleAction::Sample);
        cache.mark_inflight(key_100.clone());
        let grid_100 = job_100.run().expect("grid 100");
        assert!(cache.accept(key_100.clone(), grid_100));
        let cached_100 = cache.cached_grid_for(&key_100).expect("cached 100%");

        // Zoom to 200% (1280x720): launches a new in-flight request.
        let job_200 = prepare_field_sample(&ctx, (1280.0, 720.0)).expect("job 200");
        let key_200 = job_200.key.clone();
        assert_eq!(cache.request(&key_200), FieldSampleAction::Sample);
        cache.mark_inflight(key_200.clone());
        // Duplicate request for 200% while in-flight is deduplicated.
        assert_eq!(cache.request(&key_200), FieldSampleAction::Inflight);

        // Return to 100% before 200% finishes: hits the 100% cache and clears
        // the superseded 200% in-flight key.
        assert_eq!(cache.request(&key_100), FieldSampleAction::Hit);

        // Late completion from 200% must be rejected and leave 100% intact.
        let grid_200 = job_200.run().expect("grid 200");
        assert!(!cache.accept(key_200, grid_200));
        let still_100 = cache.cached_grid_for(&key_100).expect("100% still cached");
        assert!(Arc::ptr_eq(&cached_100, &still_100));
    }
}
