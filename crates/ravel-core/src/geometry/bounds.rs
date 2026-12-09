// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Drawn-extent measurement over [`Geometry`], shared by `GeometricData::bounds`,
//! the Viewer bounding-box overlay, `rasterize`, and `geometry.distribute`.

use super::{
    Domain, Geometry, InstanceColumns, InstanceSource, InstanceTransform, MAX_INSTANCE_DEPTH, names,
};
use crate::types::{Rect, Vec2};

/// Everything the geometry draws, including path Bézier control hulls, stroked
/// ink reach, and nested instance placements.
pub fn drawn_bounds(geometry: &Geometry) -> Option<Rect> {
    let miter = root_miter(geometry);
    drawn_bounds_at(geometry, 0, InstanceTransform::IDENTITY, 0.0, miter)
}

fn drawn_bounds_at(
    geometry: &Geometry,
    depth: u32,
    placement: InstanceTransform,
    inherited_width: f32,
    miter: bool,
) -> Option<Rect> {
    let (local, own_width, outside) = local_extent(geometry);
    let width = own_width.max(inherited_width);
    let width = if outside { width * 2.0 } else { width };
    union(
        placed_ink(local, placement, width, miter),
        instance_bounds(geometry, depth, placement, width, miter),
    )
}

fn local_extent(geometry: &Geometry) -> (Option<Rect>, f32, bool) {
    let widest = [Domain::Detail, Domain::Primitive, Domain::Point]
        .into_iter()
        .filter_map(|domain| {
            geometry
                .attribute_set(domain)
                .get(names::STROKE_WIDTH)?
                .as_f32(names::STROKE_WIDTH)
                .ok()
                .map(|widths| widths.iter().copied().fold(0.0_f32, f32::max))
        })
        .fold(0.0_f32, f32::max);
    let outside = geometry
        .primitive_attrs()
        .get(names::STROKE_ALIGN)
        .and_then(|column| column.as_i32(names::STROKE_ALIGN).ok())
        .is_some_and(|aligns| aligns.contains(&names::STROKE_ALIGN_OUTSIDE));
    (
        union(geometry.positions_bounds(), control_hull_bounds(geometry)),
        widest,
        outside,
    )
}

fn control_hull_bounds(geometry: &Geometry) -> Option<Rect> {
    let points = geometry.points();
    let positions = points.get(names::P)?.as_vec2(names::P).ok()?;
    let tangents: Vec<&[Vec2]> = [names::IN_TAN, names::OUT_TAN]
        .into_iter()
        .filter_map(|name| points.get(name)?.as_vec2(name).ok())
        .collect();
    if tangents.is_empty() {
        return None;
    }
    placed_bounds(positions.iter().enumerate().flat_map(|(index, p)| {
        std::iter::once(*p).chain(
            tangents
                .iter()
                .filter_map(move |column| column.get(index))
                .map(move |t| Vec2(p.0 + t.0, p.1 + t.1)),
        )
    }))
}

fn root_miter(geometry: &Geometry) -> bool {
    geometry
        .detail()
        .get(names::JOIN)
        .and_then(|column| column.as_i32(names::JOIN).ok())
        .is_some_and(|joins| joins.first() == Some(&names::JOIN_MITER))
}

fn placed_ink(
    local: Option<Rect>,
    placement: InstanceTransform,
    width: f32,
    miter: bool,
) -> Option<Rect> {
    let rect = placed_rect(local?, placement)?;
    if width <= 0.0 {
        return Some(rect);
    }
    Some(grown(
        rect,
        stroke_reach(width * placement.uniform_scale(), miter),
    ))
}

fn source_slot(source_count: usize, source_indices: Option<&[i32]>, index: usize) -> usize {
    let selected = source_indices.map_or(0, |indices| indices[index].max(0) as usize);
    selected.min(source_count - 1)
}

fn instance_bounds(
    geometry: &Geometry,
    depth: u32,
    placement: InstanceTransform,
    inherited_width: f32,
    miter: bool,
) -> Option<Rect> {
    if depth >= MAX_INSTANCE_DEPTH {
        return None;
    }
    let offsets = geometry.positions(Domain::Instance)?.ok()?;
    let sources = geometry.sources();
    if sources.is_empty() {
        return placed_bounds(offsets.iter3().map(|p| placement.apply(Vec2(p.0, p.1))));
    }
    let offsets = offsets.planar()?;
    let instances = geometry.instances();
    let columns = InstanceColumns::lenient(instances);
    let source_indices = instances
        .get(names::SOURCE_INDEX)
        .and_then(|column| column.as_i32(names::SOURCE_INDEX).ok());
    let widths = instances
        .get(names::STROKE_WIDTH)
        .and_then(|column| column.as_f32(names::STROKE_WIDTH).ok());

    let mut leaf: Vec<Option<(Option<Rect>, f32, bool)>> = vec![None; sources.len()];

    let mut bounds = None;
    for (index, offset) in offsets.iter().enumerate() {
        let local = columns.placement(index, *offset);
        let next = InstanceTransform::compose(placement, local);
        let width = inherited_width.max(
            widths
                .and_then(|values| values.get(index).copied())
                .unwrap_or(0.0),
        );
        let slot = source_slot(sources.len(), source_indices, index);
        let placed = match &sources[slot] {
            InstanceSource::Image(image) => placed_rect(image.rect(), next),
            InstanceSource::Geometry(source) if source.instance_count() == 0 => {
                let (extent, own_width, outside) =
                    *leaf[slot].get_or_insert_with(|| local_extent(source));
                let width = width.max(own_width);
                placed_ink(
                    extent,
                    next,
                    if outside { width * 2.0 } else { width },
                    miter,
                )
            }
            InstanceSource::Geometry(source) => {
                drawn_bounds_at(source, depth + 1, next, width, miter)
            }
        };
        bounds = union(bounds, placed);
    }
    bounds
}

/// The rectangle each instance occupies once its source is stamped.
pub fn instance_extents(geometry: &Geometry) -> Option<Vec<Rect>> {
    let offsets = geometry.positions(Domain::Instance)?.ok()?.planar()?;
    let sources = geometry.sources();
    let instances = geometry.instances();
    let columns = InstanceColumns::lenient(instances);
    let source_indices = instances
        .get(names::SOURCE_INDEX)
        .and_then(|column| column.as_i32(names::SOURCE_INDEX).ok());
    let widths = instances
        .get(names::STROKE_WIDTH)
        .and_then(|column| column.as_f32(names::STROKE_WIDTH).ok());
    let miter = root_miter(geometry);
    Some(
        offsets
            .iter()
            .enumerate()
            .map(|(index, offset)| {
                let placement = columns.placement(index, *offset);
                let width = widths
                    .and_then(|values| values.get(index).copied())
                    .unwrap_or(0.0);
                let rect = if sources.is_empty() {
                    None
                } else {
                    match &sources[source_slot(sources.len(), source_indices, index)] {
                        InstanceSource::Image(image) => placed_rect(image.rect(), placement),
                        InstanceSource::Geometry(source) => {
                            drawn_bounds_at(source, 1, placement, width, miter)
                        }
                    }
                };
                rect.unwrap_or(Rect {
                    x: placement.offset.0,
                    y: placement.offset.1,
                    width: 0.0,
                    height: 0.0,
                })
            })
            .collect(),
    )
}

fn placed_rect(rect: Rect, placement: InstanceTransform) -> Option<Rect> {
    placed_bounds(
        [
            Vec2(rect.x, rect.y),
            Vec2(rect.x + rect.width, rect.y),
            Vec2(rect.x + rect.width, rect.y + rect.height),
            Vec2(rect.x, rect.y + rect.height),
        ]
        .into_iter()
        .map(|corner| placement.apply(corner)),
    )
}

fn placed_bounds(points: impl IntoIterator<Item = Vec2>) -> Option<Rect> {
    let mut points = points.into_iter();
    let first = points.next()?;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.0, first.1, first.0, first.1);
    for point in points {
        min_x = min_x.min(point.0);
        min_y = min_y.min(point.1);
        max_x = max_x.max(point.0);
        max_y = max_y.max(point.1);
    }
    Some(Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    })
}

/// How far past the path a stroke of `width` can reach, joins included: a
/// miter spike runs out to `miter_limit` half-widths plus 1 px of antialiasing.
pub fn stroke_reach(width: f32, miter: bool) -> f32 {
    let half_widths = if miter { ZENO_MITER_LIMIT } else { 1.0 };
    width * 0.5 * half_widths + 1.0
}

const ZENO_MITER_LIMIT: f32 = 4.0;

fn grown(rect: Rect, reach: f32) -> Rect {
    Rect {
        x: rect.x - reach,
        y: rect.y - reach,
        width: rect.width + reach * 2.0,
        height: rect.height + reach * 2.0,
    }
}

fn union(left: Option<Rect>, right: Option<Rect>) -> Option<Rect> {
    match (left, right) {
        (Some(left), Some(right)) => {
            let (x, y) = (left.x.min(right.x), left.y.min(right.y));
            Some(Rect {
                x,
                y,
                width: (left.x + left.width).max(right.x + right.width) - x,
                height: (left.y + left.height).max(right.y + right.height) - y,
            })
        }
        (some, None) | (None, some) => some,
    }
}
