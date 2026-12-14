// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Geometry-level operations (CPU-only): `geometry.transform`,
//! `geometry.merge`, `geometry.connect`, `geometry.sort`,
//! `geometry.blast`, `geometry.measure`, `geometry.resample`, `geometry.switch`, `geometry.null`, and `geometry.from_image`.
//!
//! Operate on whole [`Geometry`] values with copy-on-write attribute
//! columns — untouched columns keep sharing their `Arc` with the input.

use anyhow::Context as _;
use ravel_core::eval::{EvalContext, EvalScope, NodeProcessor, ResolvedParams};
use ravel_core::graph::Node;
use ravel_core::types::{NodeData, Vec2, Vec3};
use ravel_geometry::absent::absent_column;
use ravel_geometry::rotation::Quat;
use ravel_geometry::{
    AttributeArray, AttributeSet, ConnectInterpolation, ConnectMode, Domain, Geometry,
    GeometryOpError, InstanceColumns, InstanceColumns3, InstanceImage, InstancePlacement3,
    InstanceSource, InstanceTransform, Measure, Primitive, SortMode, bounds_center, connect,
    group_selection, measure, names, resample, sort,
};
use std::borrow::Cow;
use std::sync::Arc;

fn geometry_input<'a>(
    inputs: &'a [Option<Arc<dyn NodeData>>],
    index: usize,
    processor: &str,
) -> anyhow::Result<&'a Geometry> {
    inputs
        .get(index)
        .and_then(|input| input.as_ref())
        .and_then(|input| input.downcast_ref::<Geometry>())
        .with_context(|| format!("{processor}: input {index} is not Geometry"))
}

/// `geometry.transform`: scale → rotate → translate around a pivot,
/// applied to the point-domain `P` column and, when instances exist, to
/// the instance placement (`P` transformed, `rot` offset by the rotation,
/// `scale` multiplied component-wise in the instance's local axes).
///
/// `use_centroid` (default on) pivots on the bounding-box center of the
/// point positions (instance positions when there are no points);
/// otherwise `pivot` is used.
///
/// The number of components follows the `P` column of each domain
/// (REQ-3D-003). A `Vec2` column is transformed exactly as it always was —
/// `translate.z` / `rotation.x` / `rotation.y` / `scale.z` have nothing to act
/// on and are ignored. A `Vec3` column uses all three components, rotating by
/// the Euler angles in the fixed ZYX order of the procedural geometry spec.
///
/// Instances with a `Vec2` `P` compose the Z rotation and xy scale into `rot` /
/// `scale` / `shear`. Instances with a `Vec3` `P` compose the whole rotation into
/// `orient` and the scale into `scale3` (exact for a uniform scale or an
/// unturned instance; otherwise an error, see `compose_spatial_instances`).
/// A point `N` column is turned by the inverse-transpose of the linear part and
/// renormalised, and a mirror reverses the winding of the meshes it reaches.
pub struct GeometryTransformProcessor;

impl GeometryTransformProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GeometryTransformProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.transform")?;
        // `group` is this node's own parameter. It is read here and passed in
        // rather than inside `apply_transform`, because the other nodes that
        // carry a transform section may use `group` for something else.
        let group = params.str_or("group", "");
        Ok(match apply_transform_in_group(geometry, params, group)? {
            // Identity: share the input wholesale.
            Cow::Borrowed(_) => inputs[0].as_ref().expect("checked above").clone(),
            Cow::Owned(out) => Arc::new(out),
        })
    }
}

/// The body of `geometry.transform`, shared with the **transform section** a
/// template declares with `NodeTemplate::with_transform_section`
/// (`docs/implementation/M5-ux/node-transform-section.md`). A node that
/// declares the section reads the same parameter spellings, so one function
/// serves both and the two can never drift apart.
///
/// [`Cow::Borrowed`] is the identity answer: the caller then shares its input
/// wholesale instead of cloning a geometry that would come back unchanged.
pub fn apply_transform<'a>(
    geometry: &'a Geometry,
    params: &ResolvedParams,
) -> anyhow::Result<Cow<'a, Geometry>> {
    apply_transform_in_group(geometry, params, "")
}

/// [`apply_transform`] restricted to the elements `group` flags (element-scope
/// convention, REQ-CORE-013).
///
/// The point domain and the instance domain each resolve `group` against
/// their own `Bool` column. Elements outside keep their position, tangents and
/// placement exactly; the `use_centroid` pivot is taken over the flagged
/// elements. The Detail `anchor` belongs to no element, so it stays put while a
/// group is in effect.
pub fn apply_transform_in_group<'a>(
    geometry: &'a Geometry,
    params: &ResolvedParams,
    group: &str,
) -> anyhow::Result<Cow<'a, Geometry>> {
    let [tx, ty, tz] = params.vec3_or("translate", [0.0, 0.0, 0.0]);
    let translate = Vec2(tx, ty);
    let euler = params.vec3_or("rotation", [0.0, 0.0, 0.0]);
    let rotation = euler[2].to_radians();
    let [sx, sy, sz] = params.vec3_or("scale", [1.0, 1.0, 1.0]);
    let scale = Vec2(sx, sy);
    // Only the components a domain actually carries can do anything, so
    // "identity" is a wider condition for a 3D geometry than a 2D one.
    let spatial = has_spatial_positions(geometry)?;

    let planar_identity = translate == Vec2(0.0, 0.0) && rotation == 0.0 && scale == Vec2(1.0, 1.0);
    let identity = planar_identity
        && (!spatial || (tz == 0.0 && euler[0] == 0.0 && euler[1] == 0.0 && sz == 1.0));
    if identity {
        return Ok(Cow::Borrowed(geometry));
    }

    let resolve = |domain: Domain, count: usize| {
        if count == 0 {
            None
        } else {
            group_selection(geometry.attribute_set(domain), group, count)
        }
    };
    let point_sel = resolve(Domain::Point, geometry.point_count());
    let instance_sel = resolve(Domain::Instance, geometry.instance_count());
    let in_point = |index: usize| point_sel.as_ref().is_none_or(|flags| flags[index]);
    let in_instance = |index: usize| instance_sel.as_ref().is_none_or(|flags| flags[index]);
    let scoped = point_sel.is_some() || instance_sel.is_some();

    let pivot3 = if params.bool_or("use_centroid", true) {
        if scoped {
            selected_bounds_center(geometry, &in_point, &in_instance)
        } else {
            bounds_center(geometry)
        }
        .unwrap_or(Vec3(0.0, 0.0, 0.0))
    } else {
        let [px, py, pz] = params.vec3_or("pivot", [0.0, 0.0, 0.0]);
        Vec3(px, py, pz)
    };
    let pivot = Vec2(pivot3.0, pivot3.1);

    let (sin_r, cos_r) = rotation.sin_cos();
    let apply = |p: Vec2| -> Vec2 {
        let local = Vec2((p.0 - pivot.0) * scale.0, (p.1 - pivot.1) * scale.1);
        Vec2(
            pivot.0 + translate.0 + cos_r * local.0 - sin_r * local.1,
            pivot.1 + translate.1 + sin_r * local.0 + cos_r * local.1,
        )
    };
    let (sin_x, cos_x) = euler[0].to_radians().sin_cos();
    let (sin_y, cos_y) = euler[1].to_radians().sin_cos();
    let apply3 = |p: Vec3| -> Vec3 {
        let local = Vec3(
            (p.0 - pivot3.0) * scale.0,
            (p.1 - pivot3.1) * scale.1,
            (p.2 - pivot3.2) * sz,
        );
        // ZYX intrinsic: Z first, then Y, then X.
        let z = Vec3(
            cos_r * local.0 - sin_r * local.1,
            sin_r * local.0 + cos_r * local.1,
            local.2,
        );
        let y = Vec3(cos_y * z.0 + sin_y * z.2, z.1, -sin_y * z.0 + cos_y * z.2);
        Vec3(
            pivot3.0 + tx + y.0,
            pivot3.1 + ty + cos_x * y.1 - sin_x * y.2,
            pivot3.2 + tz + sin_x * y.1 + cos_x * y.2,
        )
    };

    // The linear part (rotation and scale, no translation) as a 3D placement,
    // which is what carries a surface normal: the inverse-transpose, not the
    // rotation of the vector. A planar `P` has no x / y rotation and no z
    // scale to act on, so its normals see only what its points see.
    let euler_radians = Vec3(
        euler[0].to_radians(),
        euler[1].to_radians(),
        euler[2].to_radians(),
    );
    let spatial_linear = InstancePlacement3 {
        offset: Vec3(0.0, 0.0, 0.0),
        rotation: Quat::from_euler_zyx(euler_radians),
        scale: Vec3(sx, sy, sz),
    };
    let points_spatial = matches!(
        geometry.positions(Domain::Point),
        Some(Ok(ravel_geometry::Positions::D3(_)))
    );
    let point_linear = if points_spatial {
        spatial_linear
    } else {
        InstancePlacement3 {
            rotation: Quat::from_euler_zyx(Vec3(0.0, 0.0, rotation)),
            scale: Vec3(sx, sy, 1.0),
            ..spatial_linear
        }
    };

    // Bezier tangents are `Vec2`, so they can only follow a transform that
    // keeps the XY plane (a turn about Z, any xy scale, any z scale or move).
    // Turning a 3D geometry's curves out of that plane would leave the
    // tangents behind in XY while the points moved, so it is refused, as an
    // expansion refuses a curved source under a 3D placement. Only selected
    // points count: an unselected point does not move, so its tangents stay valid.
    if points_spatial
        && (euler[0] != 0.0 || euler[1] != 0.0)
        && [names::IN_TAN, names::OUT_TAN].iter().any(|name| {
            geometry
                .points()
                .get(name)
                .is_some_and(|column| (0..column.len()).any(&in_point))
        })
    {
        return Err(GeometryOpError::TangentsIn3D {
            operation: "geometry.transform",
        }
        .into());
    }

    let mut out = geometry.clone();
    if out.points().get(names::P).is_some() {
        transform_positions(out.points_mut(), &apply, &apply3, &in_point)?;
        rotate_normals(&mut out, &point_linear, &in_point)?;
    }
    // Bezier tangents are **offsets from their point**, so they take the
    // linear part of the transform and none of the translation — the same
    // distinction `InstanceTransform::apply_vector` draws for an expanded
    // instance, which is why the placement type states it once instead of
    // this node spelling a second rotation matrix. Leaving them behind is
    // what turned a rotated circle into an egg (`MED-GPU-10`): the points
    // moved and their control offsets did not.
    //
    // The pivot does not enter a difference. A 3D rotation would take a
    // planar tangent out of its plane and the column cannot hold that, so
    // only the planar part is applied; paths are planar by construction
    // (`require_planar`), and a Vec3 geometry carrying tangents is not a
    // shape this node can honour either way.
    let linear = InstanceTransform {
        offset: Vec2(0.0, 0.0),
        rot: rotation,
        scale,
        shear: 0.0,
    };
    if !planar_identity {
        for name in [names::IN_TAN, names::OUT_TAN] {
            if out.points().get(name).is_none() {
                continue;
            }
            for (index, tangent) in out
                .points_mut()
                .make_mut(name)?
                .as_vec2_mut(name)?
                .iter_mut()
                .enumerate()
            {
                if in_point(index) {
                    *tangent = linear.apply_vector(*tangent);
                }
            }
        }
    }
    if !scoped && out.detail().get(names::ANCHOR).is_some() {
        for anchor in out
            .detail_mut()
            .make_mut(names::ANCHOR)?
            .as_vec2_mut(names::ANCHOR)?
        {
            *anchor = apply(*anchor);
        }
    }
    if out.instance_count() > 0 {
        if out.instances().get(names::P).is_some() {
            transform_positions(out.instances_mut(), &apply, &apply3, &in_instance)?;
        }
        let instances_spatial = matches!(
            geometry.positions(Domain::Instance),
            Some(Ok(ravel_geometry::Positions::D3(_)))
        );
        if instances_spatial {
            compose_spatial_instances(&mut out, &spatial_linear, &in_instance)?;
        } else
        // The node's transform is the outer placement of every instance:
        // its position went through `transform_positions` above, and the
        // linear part is composed exactly with the instance's own, so a
        // non-uniform scale over a turned instance shears instead of
        // multiplying the two columns separately. `P` is not part of that
        // linear placement, hence the zero offset.
        if rotation != 0.0 || scale != Vec2(1.0, 1.0) {
            let instances = out.instances();
            let columns = InstanceColumns::of(instances)?;
            let placements: Vec<InstanceTransform> = (0..out.instance_count())
                .map(|index| {
                    let own = columns.placement(index, Vec2(0.0, 0.0));
                    if in_instance(index) {
                        InstanceTransform::compose(linear, own)
                    } else {
                        own
                    }
                })
                .collect();
            // A column is written when it is already there or something now
            // differs from its default: valid instance geometry may omit
            // rot / scale / shear (consumers read them as 0 / (1,1) / 0), and
            // a geometry that never shears must not grow a column of zeros.
            let has = |name: &str| instances.get(name).is_some();
            let write_rot = has(names::ROT) || rotation != 0.0;
            let write_scale = has(names::SCALE) || scale != Vec2(1.0, 1.0);
            let write_shear = has(names::SHEAR) || placements.iter().any(|t| t.shear != 0.0);
            let instances = out.instances_mut();
            if write_rot {
                instances.insert(
                    names::ROT,
                    AttributeArray::F32(placements.iter().map(|t| t.rot).collect()),
                )?;
            }
            if write_scale {
                instances.insert(
                    names::SCALE,
                    AttributeArray::Vec2(placements.iter().map(|t| t.scale).collect()),
                )?;
            }
            if write_shear {
                instances.insert(
                    names::SHEAR,
                    AttributeArray::F32(placements.iter().map(|t| t.shear).collect()),
                )?;
            }
        }
    }
    Ok(Cow::Owned(out))
}

/// Turns the point `N` column by the linear part of a transform, for the
/// flagged points, and — when the linear part mirrors — reverses the winding of
/// every mesh whose points are all flagged, so the corners keep agreeing with
/// the outward normals.
fn rotate_normals(
    geometry: &mut Geometry,
    linear: &InstancePlacement3,
    selected: &impl Fn(usize) -> bool,
) -> anyhow::Result<()> {
    if matches!(
        geometry
            .points()
            .get(names::N)
            .map(|column| column.as_ref()),
        Some(AttributeArray::Vec3(_))
    ) {
        let values = geometry
            .points_mut()
            .make_mut(names::N)?
            .as_vec3_mut(names::N)?;
        for (index, normal) in values.iter_mut().enumerate() {
            if selected(index) {
                *normal = linear.apply_normal(*normal);
            }
        }
    }
    if linear.mirrors() {
        let flipped: Vec<usize> = geometry
            .primitives()
            .iter()
            .enumerate()
            .filter_map(|(index, primitive)| match primitive {
                Primitive::Mesh { verts, .. } if verts.clone().all(selected) => Some(index),
                _ => None,
            })
            .collect();
        for index in flipped {
            geometry.flip_mesh_winding(index);
        }
    }
    Ok(())
}

/// The node's transform as the outer placement of `Vec3` instances: it turns
/// each instance by composing the rotation into `orient` (`R · orient`, which
/// leaves `rot` — applied to the source before `orient` — alone) and scales it
/// by multiplying `scale3` (`S ⊙ scale3`), the same decomposition
/// [`InstanceColumns3`] reads.
///
/// That decomposition is exact when the outer scale is uniform, or when the
/// instance is not turned (the scale then acts along the same axes). A
/// non-uniform scale over a turned instance would need a shear, which a 3D
/// placement has no column for, so it is an error rather than a quiet
/// approximation.
fn compose_spatial_instances(
    geometry: &mut Geometry,
    outer: &InstancePlacement3,
    selected: &impl Fn(usize) -> bool,
) -> anyhow::Result<()> {
    let turns = outer.rotation != Quat::IDENTITY;
    let scales = outer.scale != Vec3(1.0, 1.0, 1.0);
    if !turns && !scales {
        return Ok(());
    }
    let uniform = outer.scale.0 == outer.scale.1 && outer.scale.1 == outer.scale.2;
    let instances = geometry.instances();
    let columns = InstanceColumns3::of(instances)?;
    let count = geometry.instance_count();
    let own: Vec<InstancePlacement3> = (0..count)
        .map(|index| columns.placement(index, Vec3(0.0, 0.0, 0.0)))
        .collect();
    if !uniform {
        for (index, placement) in own.iter().enumerate() {
            let q = placement.rotation;
            let turned = q.0.abs() > 1e-6 || q.1.abs() > 1e-6 || q.2.abs() > 1e-6;
            if selected(index) && turned {
                anyhow::bail!(
                    "geometry.transform: a non-uniform scale cannot be composed with a turned 3D instance (instance {index}); it would shear it"
                );
            }
        }
    }
    let had_orient = instances.get(names::ORIENT).is_some();
    let had_scale3 = instances.get(names::SCALE3).is_some();
    let orient_of = |index: usize| -> Quat {
        instances
            .get(names::ORIENT)
            .and_then(|column| column.as_vec4(names::ORIENT).ok())
            .and_then(|values| values.get(index).copied())
            .map_or(Quat::IDENTITY, |q| Quat::from_vec4(q).normalized())
    };
    let scale3_of = |index: usize| -> Vec3 {
        instances
            .get(names::SCALE3)
            .and_then(|column| column.as_vec3(names::SCALE3).ok())
            .and_then(|values| values.get(index).copied())
            .unwrap_or(Vec3(1.0, 1.0, 1.0))
    };
    let orients: Vec<_> = (0..count)
        .map(|index| {
            if selected(index) {
                (outer.rotation * orient_of(index)).to_vec4()
            } else {
                orient_of(index).to_vec4()
            }
        })
        .collect();
    let scale3s: Vec<_> = (0..count)
        .map(|index| {
            let own = scale3_of(index);
            if selected(index) {
                Vec3(
                    outer.scale.0 * own.0,
                    outer.scale.1 * own.1,
                    outer.scale.2 * own.2,
                )
            } else {
                own
            }
        })
        .collect();
    let instances = geometry.instances_mut();
    if had_orient || turns {
        instances.insert(names::ORIENT, AttributeArray::Vec4(orients))?;
    }
    if had_scale3 || scales {
        instances.insert(names::SCALE3, AttributeArray::Vec3(scale3s))?;
    }
    Ok(())
}

/// Whether any positional domain of `geometry` carries three-dimensional `P`.
fn has_spatial_positions(geometry: &Geometry) -> anyhow::Result<bool> {
    for domain in [Domain::Point, Domain::Instance] {
        if let Some(positions) = geometry.positions(domain)
            && positions
                .context("geometry.transform: P is not a position column")?
                .dimension()
                == 3
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// [`bounds_center`] over the flagged elements: the first domain (points, then
/// instances) with at least one flagged element, `None` when there is none.
fn selected_bounds_center(
    geometry: &Geometry,
    in_point: &impl Fn(usize) -> bool,
    in_instance: &impl Fn(usize) -> bool,
) -> Option<Vec3> {
    for (domain, selected) in [
        (Domain::Point, in_point as &dyn Fn(usize) -> bool),
        (Domain::Instance, in_instance as &dyn Fn(usize) -> bool),
    ] {
        let Some(Ok(positions)) = geometry.positions(domain) else {
            continue;
        };
        let mut bounds: Option<(Vec3, Vec3)> = None;
        for (_, p) in positions.iter3().enumerate().filter(|(i, _)| selected(*i)) {
            let (min, max) = bounds.get_or_insert((p, p));
            *min = Vec3(min.0.min(p.0), min.1.min(p.1), min.2.min(p.2));
            *max = Vec3(max.0.max(p.0), max.1.max(p.1), max.2.max(p.2));
        }
        if let Some((min, max)) = bounds {
            return Some(Vec3(
                (min.0 + max.0) * 0.5,
                (min.1 + max.1) * 0.5,
                (min.2 + max.2) * 0.5,
            ));
        }
    }
    None
}

/// Rewrites a domain's `P` with the transform of its own dimension.
fn transform_positions(
    attributes: &mut AttributeSet,
    apply: &impl Fn(Vec2) -> Vec2,
    apply3: &impl Fn(Vec3) -> Vec3,
    selected: &impl Fn(usize) -> bool,
) -> anyhow::Result<()> {
    match attributes.make_mut(names::P)? {
        AttributeArray::Vec2(values) => values
            .iter_mut()
            .enumerate()
            .filter(|(index, _)| selected(*index))
            .for_each(|(_, p)| *p = apply(*p)),
        AttributeArray::Vec3(values) => values
            .iter_mut()
            .enumerate()
            .filter(|(index, _)| selected(*index))
            .for_each(|(_, p)| *p = apply3(*p)),
        other => anyhow::bail!(
            "geometry.transform: P is {}, expected Vec2 or Vec3",
            other.attr_type()
        ),
    }
    Ok(())
}

/// `geometry.merge`: concatenates two geometries.
///
/// Points, primitives (vertex ranges re-based onto the combined point
/// list), and instances are appended A-then-B. Attribute columns are the
/// **union** of both sides; a column missing on one side is filled with
/// what a reader sees without that column for that side's rows
/// (`ravel_geometry::absent`: `alpha` 1, an instance's `scale`
/// (1, 1), a point's `pscale` 2, ...), and the typed zero for a name that is
/// not reserved (Houdini semantics). A same-name
/// type conflict is an error. Detail attributes take A wholesale (B's
/// detail only when A has none), and merging two distinct instance
/// sources is unsupported. An unconnected or empty input passes the
/// other side through.
pub struct GeometryMergeProcessor;

impl GeometryMergeProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GeometryMergeProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        merge_pair(
            inputs.first().and_then(Option::as_ref),
            inputs.get(1).and_then(Option::as_ref),
        )
    }
}

/// The merge `geometry.merge` performs on its two inputs, shared with
/// `geometry.iterate` so both combine geometries by one rule.
pub(crate) fn merge_pair(
    input_a: Option<&Arc<dyn NodeData>>,
    input_b: Option<&Arc<dyn NodeData>>,
) -> anyhow::Result<Arc<dyn NodeData>> {
    let a = input_a.and_then(|input| input.downcast_ref::<Geometry>());
    let b = input_b.and_then(|input| input.downcast_ref::<Geometry>());
    let is_empty = |g: &Geometry| {
        g.point_count() == 0
                && g.primitive_count() == 0
                && g.instance_count() == 0
                // A detail-only side still contributes to the merge.
                && g.detail().element_count() == 0
    };
    match (a, b) {
        (None, None) => return Ok(Arc::new(Geometry::new())),
        // One side missing or empty: share the other input wholesale.
        (Some(_), None) | (Some(_), Some(_)) if b.is_none_or(is_empty) => {
            return Ok(input_a.expect("a present").clone());
        }
        (None, Some(_)) | (Some(_), Some(_)) if a.is_none_or(is_empty) => {
            return Ok(input_b.expect("b present").clone());
        }
        _ => {}
    }
    let (a, b) = (a.expect("checked"), b.expect("checked"));

    let mut out = Geometry::new();
    // Fill lengths come from the domain's element count, not the
    // attribute set's column length — a side may have primitives (or
    // points/instances) without any attribute columns on that domain.
    *out.points_mut() = concat_attribute_sets(a, b, Domain::Point)?;
    *out.primitive_attrs_mut() = concat_attribute_sets(a, b, Domain::Primitive)?;
    *out.instances_mut() = concat_attribute_sets(a, b, Domain::Instance)?;
    // Detail is not a concatenable domain: A wins wholesale.
    *out.detail_mut() = if a.detail().element_count() > 0 {
        a.detail().clone()
    } else {
        b.detail().clone()
    };

    // Primitives are kind-agnostic here: both variants relocate by the
    // same two offsets. A's index blob has to land first so its ranges
    // stay correct unshifted, and B's shifts by however long A's was.
    let point_offset = a.point_count();
    let a_indices = out.extend_indices(a.indices());
    for prim in a.primitives() {
        out.push_primitive(prim.shifted(0, a_indices));
    }
    let b_indices = out.extend_indices(b.indices());
    for prim in b.primitives() {
        out.push_primitive(prim.shifted(point_offset, b_indices));
    }

    // Sources are moved, never inspected: an image source merges by the
    // same rule a geometry one does.
    match (a.sources(), b.sources()) {
        (sources_a, sources_b)
            if !sources_a.is_empty()
                && !sources_b.is_empty()
                && (sources_a.len() != sources_b.len()
                    || sources_a
                        .iter()
                        .zip(sources_b)
                        .any(|(source_a, source_b)| !source_a.ptr_eq(source_b))) =>
        {
            return Err(anyhow::Error::new(
                ravel_core::eval::ProcessorError::InvalidParameter {
                    param: "geometry".into(),
                    detail: "geometry.merge: merging two distinct instance sources is unsupported"
                        .into(),
                },
            ));
        }
        (sources_a, sources_b) => {
            out.set_sources(if sources_a.is_empty() {
                sources_b.to_vec()
            } else {
                sources_a.to_vec()
            });
        }
    }
    Ok(Arc::new(out))
}

/// Concatenates the union of both sides' columns; rows missing on one side
/// are filled with what a reader sees without the column
/// ([`absent_column`], read off that side), the typed zero for a name that is
/// not reserved.
fn concat_attribute_sets(
    a: &Geometry,
    b: &Geometry,
    domain: Domain,
) -> anyhow::Result<AttributeSet> {
    let (set_a, set_b) = (a.attribute_set(domain), b.attribute_set(domain));
    let count = |geometry: &Geometry| match domain {
        Domain::Point => geometry.point_count(),
        Domain::Primitive => geometry.primitive_count(),
        Domain::Instance => geometry.instance_count(),
        Domain::Detail => geometry.detail().element_count(),
    };
    // Fill lengths come from the domain's element count, not the attribute
    // set's column length — a side may have primitives (or points/instances)
    // without any attribute columns on that domain.
    let (len_a, len_b) = (count(a), count(b));
    let mut out = AttributeSet::new();
    let names: Vec<&str> = set_a
        .iter()
        .map(|(name, _)| name.as_str())
        .chain(
            set_b
                .iter()
                .filter(|(name, _)| set_a.get(name).is_none())
                .map(|(name, _)| name.as_str()),
        )
        .collect();
    for name in names {
        let attr_type = match (set_a.get(name), set_b.get(name)) {
            (Some(ca), Some(cb)) if ca.attr_type() != cb.attr_type() => anyhow::bail!(
                "geometry.merge: {domain:?} attribute {name:?} type mismatch ({} vs {})",
                ca.attr_type(),
                cb.attr_type()
            ),
            (ca, cb) => ca.or(cb).expect("name came from one side").attr_type(),
        };
        let side = |geometry: &Geometry, set: &AttributeSet, len| match set.get(name) {
            Some(column) => column.as_ref().clone(),
            None => absent_column(geometry, domain, name, attr_type, len),
        };
        let column = concat_columns(side(a, set_a, len_a), &side(b, set_b, len_b))
            .ok_or_else(|| anyhow::anyhow!("geometry.merge: {name:?} columns disagree in type"))?;
        out.insert(name.to_owned(), column)?;
    }
    Ok(out)
}

/// `a ++ b`; `None` when the two are not the same type.
fn concat_columns(mut a: AttributeArray, b: &AttributeArray) -> Option<AttributeArray> {
    macro_rules! extend {
        ($($variant:ident),*) => {
            match (&mut a, b) {
                $((AttributeArray::$variant(a), AttributeArray::$variant(b)) => {
                    a.extend(b.iter().cloned())
                })*
                _ => return None,
            }
        };
    }
    extend!(F32, Vec2, Vec3, Vec4, Color, I32, Bool, Str);
    Some(a)
}

/// `geometry.connect`: run one path through the points without adding any.
///
/// `mode` picks the points and their order (`order` / `nearest` / `group`),
/// `interpolation` decides whether the path is straight or gets Catmull-Rom
/// `in_tan` / `out_tan` written for `rasterize` to curve.
pub struct GeometryConnectProcessor;

impl GeometryConnectProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GeometryConnectProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.connect")?;
        let group = params.str_or("group", "");
        let mode = match params.str_or("mode", "order") {
            "nearest" => ConnectMode::Nearest,
            "group" => ConnectMode::Group(group),
            _ => ConnectMode::Order,
        };
        let interpolation = match params.str_or("interpolation", "linear") {
            "bezier" => ConnectInterpolation::Bezier,
            _ => ConnectInterpolation::Linear,
        };
        Ok(Arc::new(connect(
            geometry,
            mode,
            interpolation,
            params.bool_or("closed", false),
        )?))
    }
}

/// `geometry.sort`: reorder the elements of one domain and renumber `index`.
///
/// `domain` picks which elements move, `mode` decides the order. `center`,
/// `seed`, `attribute`, and the `path` input each belong to one mode and are
/// ignored by the others; only `along_path` requires its input, because an
/// order along a curve with no curve has no meaning.
pub struct GeometrySortProcessor;

impl GeometrySortProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GeometrySortProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.sort")?;
        let domain = crate::attribute::domain_param(params, "domain", Domain::Point);
        let attribute = params.str_or("attribute", "");
        let center = params.vec3_or("center", [0.0, 0.0, 0.0]);
        let mode = match params.str_or("mode", "x") {
            "y" => SortMode::Y,
            "radial" => SortMode::Radial {
                center: Vec3(center[0], center[1], center[2]),
            },
            "along_path" => SortMode::AlongPath {
                path: geometry_input(inputs, 1, "geometry.sort")
                    .context("geometry.sort: mode \"along_path\" needs a path on input 1")?,
            },
            "random" => SortMode::Random {
                seed: params.i32_or("seed", 0) as u32,
            },
            "attribute" => SortMode::Attribute(attribute),
            "reverse" => SortMode::Reverse,
            _ => SortMode::X,
        };
        Ok(Arc::new(sort(geometry, domain, mode)?))
    }
}

/// `geometry.blast`: delete the elements a Bool `group` attribute flags.
///
/// An empty or unresolvable `group` deletes nothing (see
/// [`ravel_geometry::blast`]); `invert` flips which side goes.
pub struct GeometryBlastProcessor;

impl NodeProcessor for GeometryBlastProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.blast")?;
        let domain = crate::attribute::domain_param(params, "domain", Domain::Point);
        Ok(Arc::new(ravel_geometry::blast_with_options(
            geometry,
            domain,
            params.str_or("group", ""),
            params.bool_or("invert", false),
            params.bool_or("remove_unused_points", true),
        )?))
    }
}

/// `geometry.measure`: write one geometric measurement as an attribute.
///
/// The `measure` parameter picks the quantity and with it the domain the
/// attribute lands on; an unknown string falls back to `perimeter` the way
/// `geometry.sort`'s unknown `mode` falls back to `x`.
pub struct GeometryMeasureProcessor;

impl NodeProcessor for GeometryMeasureProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.measure")?;
        let what = match params.str_or("measure", "perimeter") {
            "area" => Measure::Area,
            "curvature" => Measure::Curvature,
            "segment_length" => Measure::SegmentLength,
            "bounds" => Measure::Bounds,
            "size" => Measure::Size,
            _ => Measure::Perimeter,
        };
        Ok(Arc::new(measure(
            geometry,
            what,
            params.str_or("name", ""),
        )?))
    }
}

/// `geometry.resample`: re-place the points of every path at even spacing.
///
/// `length` wins when positive, otherwise `segments` decides; see
/// [`ravel_geometry::resample`] for how attributes and corners behave.
pub struct GeometryResampleProcessor;

impl NodeProcessor for GeometryResampleProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let geometry = geometry_input(inputs, 0, "geometry.resample")?;
        Ok(Arc::new(resample(
            geometry,
            params.f32_or("length", 0.0),
            params.i32_or("segments", 16).max(1) as usize,
            params.bool_or("keep_corners", false),
        )?))
    }
}

/// `geometry.switch`: pass one of the variadic inputs through, picked by
/// `index`. The index clamps to the last connected input, so a typo or an
/// animated overshoot never reads past the wired ones; a slot picked while
/// unconnected yields an empty geometry.
pub struct GeometrySwitchProcessor;

impl NodeProcessor for GeometrySwitchProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let Some(last) = inputs.iter().rposition(Option::is_some) else {
            return Ok(Arc::new(Geometry::new()));
        };
        let index = (params.i32_or("index", 0).max(0) as usize).min(last);
        match &inputs[index] {
            Some(input) if input.downcast_ref::<Geometry>().is_some() => Ok(input.clone()),
            Some(_) => anyhow::bail!("geometry.switch: input {index} is not Geometry"),
            None => Ok(Arc::new(Geometry::new())),
        }
    }
}

/// `geometry.null`: the identity. Returns the input `Arc` itself, no copy.
pub struct GeometryNullProcessor;

impl NodeProcessor for GeometryNullProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        geometry_input(inputs, 0, "geometry.null")?;
        Ok(inputs[0]
            .as_ref()
            .expect("checked by geometry_input")
            .clone())
    }
}

/// `geometry.from_image`: wrap a frame buffer as one instance that stamps it.
///
/// The output is the smallest geometry that draws the picture once: a single
/// instance at the origin whose only source is the image. Point and primitive
/// domains stay empty — an image is not a shape, and giving it a placeholder
/// rectangle of points would make every downstream operator act on vertices
/// that mean nothing.
///
/// Feeding the result to `scatter.*` nests it one level deep and repeats the
/// picture; that is the whole point (`REQ-MOGRAPH-001`, decision 3 of
/// `docs/implementation/M3-responsiveness/image-instancing.md`).
///
/// The frame is wrapped in whichever representation it arrived in, CPU or
/// GPU-resident: no conversion, and therefore no readback (decision 6). The
/// rectangle is the source's own pixel resolution centred on the origin, so
/// the aspect ratio holds by construction and **scaling a copy up makes it
/// blurry** — the image is not re-evaluated at the copy's resolution
/// (decisions 1 and 5).
pub struct GeometryFromImageProcessor;

impl GeometryFromImageProcessor {
    pub fn from_node(_node: &Node) -> Self {
        Self
    }
}

impl NodeProcessor for GeometryFromImageProcessor {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ResolvedParams,
        _scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        let frame = inputs
            .first()
            .and_then(|input| input.as_ref())
            .context("geometry.from_image: input 0 is not connected")?;
        let (width, height) = crate::gpu_util::frame_size(frame.as_ref()).with_context(|| {
            format!(
                "geometry.from_image: the input must be a frame buffer, but its data type is {}",
                frame.data_type_id().raw()
            )
        })?;

        let mut geo = Geometry::new();
        geo.instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(0.0, 0.0)]))?;
        geo.instances_mut()
            .insert(names::INDEX, AttributeArray::I32(vec![0]))?;
        geo.set_sources(vec![InstanceSource::Image(InstanceImage::new(
            Arc::clone(frame),
            width,
            height,
        )?)]);
        geo.validate()?;
        Ok(Arc::new(geo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::eval::Evaluator;
    use ravel_core::graph::{Graph, ParameterValue};
    use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
    use ravel_core::types::{Color, FrameBuffer, FrameRate};
    use ravel_geometry::Primitive;

    fn ctx() -> EvalContext {
        EvalContext::new(0, FrameRate::new(30, 1), (64, 64))
    }

    /// Two points around (2, 0)–(4, 0); bbox center (3, 0).
    fn source_geometry() -> Geometry {
        Geometry::from_points(vec![Vec2(2.0, 0.0), Vec2(4.0, 0.0)])
    }

    /// Source node that always emits the given geometry `Arc`.
    struct Fixed(Arc<Geometry>);
    impl NodeProcessor for Fixed {
        fn process(
            &self,
            _node: &Node,
            _ctx: &EvalContext,
            _inputs: &[Option<Arc<dyn NodeData>>],
            _params: &ResolvedParams,
            _scope: &mut dyn EvalScope,
        ) -> anyhow::Result<Arc<dyn NodeData>> {
            Ok(self.0.clone())
        }
    }

    // -----------------------------------------------------------------------
    // geometry.from_image
    // -----------------------------------------------------------------------

    /// Run `geometry.from_image` on one already-evaluated frame value.
    fn from_image(frame: Option<Arc<dyn NodeData>>) -> anyhow::Result<Arc<dyn NodeData>> {
        let node = Node::new(NodeId::new(1), "geometry.from_image")
            .with_input("image", &[DataTypeId::FRAME_BUFFER])
            .with_output("output", DataTypeId::GEOMETRY);
        let mut scope = Evaluator::new();
        GeometryFromImageProcessor.process(
            &node,
            &ctx(),
            &[frame],
            &ResolvedParams::default(),
            &mut scope,
        )
    }

    fn as_geometry(value: &Arc<dyn NodeData>) -> &Geometry {
        value
            .downcast_ref::<Geometry>()
            .expect("output is Geometry")
    }

    /// The output shape: one instance at the origin whose only source is the
    /// image, and nothing in the point or primitive domains.
    #[test]
    fn from_image_outputs_one_instance_stamping_the_image() {
        let out = from_image(Some(Arc::new(FrameBuffer::new_zeroed(320, 180)))).unwrap();
        let geo = as_geometry(&out);

        assert_eq!(geo.instance_count(), 1);
        assert_eq!(geo.point_count(), 0, "an image is not a shape");
        assert_eq!(geo.primitive_count(), 0);
        assert_eq!(geo.validate(), Ok(()), "the instance domain owes a P");

        let positions = geo
            .instances()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap();
        assert_eq!(positions, &[Vec2(0.0, 0.0)]);
        assert_eq!(
            geo.instances()
                .get(names::INDEX)
                .unwrap()
                .as_i32(names::INDEX),
            Ok(&[0][..])
        );

        assert_eq!(geo.sources().len(), 1);
        let image = geo.sources()[0].image().expect("the source is an image");
        assert_eq!((image.width(), image.height()), (320, 180));
        // The rectangle is the source's pixel size, centred on the origin.
        let rect = image.rect();
        assert_eq!((rect.x, rect.y), (-160.0, -90.0));
        assert_eq!((rect.width, rect.height), (320.0, 180.0));
    }

    /// The frame arrives and leaves as the very same value: no copy, no
    /// conversion, and therefore no readback whichever representation it is
    /// in.
    #[test]
    fn from_image_wraps_a_cpu_frame_without_converting_it() {
        let frame: Arc<dyn NodeData> = Arc::new(FrameBuffer::new_zeroed(16, 8));
        let out = from_image(Some(Arc::clone(&frame))).unwrap();
        let held = as_geometry(&out).sources()[0]
            .image()
            .expect("the source is an image")
            .frame()
            .clone();
        assert!(
            Arc::ptr_eq(&held, &frame),
            "the frame must be held as it arrived"
        );
        assert!(!as_geometry(&out).is_gpu_resident());
    }

    /// The GPU half of the same claim: a resident frame goes in, the identical
    /// handle comes out, and no transfer is recorded. Skipped without an
    /// adapter.
    #[test]
    fn from_image_wraps_a_gpu_frame_without_reading_it_back() {
        let Ok(gpu) = ravel_gpu::GpuContext::new_blocking() else {
            eprintln!("skipping: no GPU adapter available");
            return;
        };
        let pool = crate::shared_texture_pool(&gpu);
        let resident = ravel_gpu::GpuFrameBuffer::from_frame_buffer(
            gpu.clone(),
            &pool,
            &FrameBuffer::new_zeroed(16, 8),
        )
        .expect("upload");
        let frame: Arc<dyn NodeData> = Arc::new(resident);

        let before = gpu.transfer_stats();
        let out = from_image(Some(Arc::clone(&frame))).unwrap();
        let delta = before.delta(&gpu.transfer_stats());
        assert_eq!(delta.readbacks, 0, "wrapping must not read back: {delta:?}");

        let geo = as_geometry(&out);
        let image = geo.sources()[0].image().expect("the source is an image");
        assert_eq!((image.width(), image.height()), (16, 8));
        assert!(
            Arc::ptr_eq(image.frame(), &frame),
            "the resident handle must be held as it arrived"
        );
        assert!(
            geo.is_gpu_resident(),
            "a geometry holding a resident frame is resident"
        );
    }

    /// Feeding the output to a scatter puts the image two levels down, well
    /// inside the rasterizer's nesting limit — which is what makes "repeat an
    /// image" work with no new mechanism.
    #[test]
    fn a_scattered_image_geometry_nests_two_levels_deep() {
        let image = from_image(Some(Arc::new(FrameBuffer::new_zeroed(32, 32)))).unwrap();
        let node = Node::new(NodeId::new(2), "scatter.grid")
            .with_input("instance_source", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let mut params = ResolvedParams::default();
        params.set("count_x", ravel_core::eval::ResolvedValue::Int(3));
        params.set("count_y", ravel_core::eval::ResolvedValue::Int(2));
        let mut scope = Evaluator::new();
        let out = crate::scatter::GridProcessor
            .process(&node, &ctx(), &[Some(image)], &params, &mut scope)
            .unwrap();

        let scattered = as_geometry(&out);
        assert_eq!(scattered.instance_count(), 6, "3 x 2 copies");

        // Walk down to the image, counting the levels the rasterizer would
        // recurse through.
        let mut depth = 1;
        let mut level = scattered.sources()[0]
            .geometry()
            .expect("the scatter stamps the from_image geometry")
            .clone();
        while let Some(inner) = level.sources().first().and_then(|s| s.geometry()) {
            depth += 1;
            level = inner.clone();
        }
        depth += 1;
        assert!(
            level.sources()[0].image().is_some(),
            "the bottom of the nesting is the image"
        );
        assert_eq!(depth, 2, "from_image → scatter is two levels");
        assert!(
            depth < ravel_geometry::MAX_INSTANCE_DEPTH,
            "two levels stay inside the rasterizer's limit"
        );
    }

    #[test]
    fn from_image_rejects_a_value_that_is_not_a_frame_buffer() {
        let Err(error) = from_image(Some(Arc::new(source_geometry()))) else {
            panic!("a geometry is not a frame buffer");
        };
        assert!(
            format!("{error:#}").contains("must be a frame buffer"),
            "unexpected error: {error:#}"
        );

        let Err(error) = from_image(None) else {
            panic!("an unconnected input has no image");
        };
        assert!(
            format!("{error:#}").contains("not connected"),
            "unexpected error: {error:#}"
        );
    }

    fn eval_connect(params: &[(&str, ParameterValue)], geo: Arc<Geometry>) -> Geometry {
        let source =
            Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY);
        let mut node = Node::new(NodeId::new(2), "geometry.connect")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("geometry", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(geo)));
        ev.register(NodeId::new(2), Arc::new(GeometryConnectProcessor));
        let output = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
        output.downcast_ref::<Geometry>().unwrap().clone()
    }

    /// `bezier` has to reach the renderer as a curve, not just as two extra
    /// attribute columns: this flattens the result with
    /// [`crate::flatten::flatten_path`], the one function both the CPU and
    /// GPU rasterize paths consume (`rasterize::path_polyline`).
    #[test]
    fn connect_bezier_reaches_rasterize_as_a_curve() {
        // An L: the straight version is exactly this control polygon, so any
        // vertex off it comes from the tangents.
        let corner = Arc::new(Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(10.0, 0.0),
            Vec2(10.0, 10.0),
        ]));
        let flattened = |geometry: &Geometry| {
            let positions = geometry
                .points()
                .get(names::P)
                .unwrap()
                .as_vec2(names::P)
                .unwrap()
                .to_vec();
            let column = |name: &str| {
                geometry
                    .points()
                    .get(name)
                    .map(|c| c.as_vec2(name).unwrap().to_vec())
            };
            crate::flatten::flatten_path(
                &positions,
                column(names::IN_TAN).as_deref(),
                column(names::OUT_TAN).as_deref(),
                false,
            )
        };

        let straight = eval_connect(
            &[("interpolation", ParameterValue::String("linear".into()))],
            corner.clone(),
        );
        assert_eq!(
            flattened(&straight),
            [Vec2(0.0, 0.0), Vec2(10.0, 0.0), Vec2(10.0, 10.0)],
            "linear stays on the control polygon"
        );

        let curved = eval_connect(
            &[("interpolation", ParameterValue::String("bezier".into()))],
            corner,
        );
        let polyline = flattened(&curved);
        assert!(
            polyline.len() > 3,
            "a curved segment subdivides: {polyline:?}"
        );
        assert!(
            polyline.iter().any(|point| point.1 < -0.1),
            "the curve leaves the straight chord: {polyline:?}"
        );
    }

    #[test]
    fn connect_processor_defaults_to_one_open_path_in_index_order() {
        let cloud = Arc::new(Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(10.0, 0.0),
            Vec2(5.0, 9.0),
        ]));
        let wired = eval_connect(&[], cloud);
        assert_eq!(wired.primitive_count(), 1);
        assert!(matches!(
            wired.primitives()[0],
            Primitive::Path {
                verts: std::ops::Range { start: 0, end: 3 },
                closed: false,
            }
        ));
    }

    /// A path's bezier tangents follow the transform's **linear part**.
    ///
    /// They are offsets from their point, so a rotation turns them, a scale
    /// stretches them, and a translation must not touch them. Leaving them
    /// behind is what made a rotated circle an egg (`MED-GPU-10`): the points
    /// moved and their control offsets stayed put. The values are asserted
    /// against the analytic result rather than against a rendering, because
    /// the defect is in the column and shows up in every consumer of it.
    #[test]
    fn a_transform_turns_and_stretches_the_bezier_tangents() {
        let tangent = Vec2(3.0, 0.0);
        let mut geo = Geometry::from_points(vec![Vec2(10.0, 4.0), Vec2(-6.0, 12.0)]);
        for name in [names::IN_TAN, names::OUT_TAN] {
            geo.points_mut()
                .insert(name, AttributeArray::Vec2(vec![tangent, tangent]))
                .unwrap();
        }
        geo.push_primitive(Primitive::Path {
            verts: 0..2,
            closed: false,
        });
        let geo = Arc::new(geo);

        // A quarter turn about Z: (3, 0) becomes (0, 3).
        let turned = eval_transform(
            &[
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("use_centroid", ParameterValue::Bool(false)),
            ],
            geo.clone(),
        );
        let turned = turned.downcast_ref::<Geometry>().unwrap();
        for name in [names::IN_TAN, names::OUT_TAN] {
            let tans = turned.points().get(name).unwrap().as_vec2(name).unwrap();
            for t in tans {
                assert!(
                    t.0.abs() < 1e-4 && (t.1 - 3.0).abs() < 1e-4,
                    "{name} has to turn with the points: {t:?}"
                );
            }
        }

        // A non-uniform scale stretches each axis on its own.
        let stretched = eval_transform(
            &[
                ("scale", ParameterValue::vec3(2.5, 0.5, 1.0)),
                ("use_centroid", ParameterValue::Bool(false)),
            ],
            geo.clone(),
        );
        let stretched = stretched.downcast_ref::<Geometry>().unwrap();
        let tans = stretched
            .points()
            .get(names::OUT_TAN)
            .unwrap()
            .as_vec2(names::OUT_TAN)
            .unwrap();
        assert!(
            (tans[0].0 - 7.5).abs() < 1e-4 && tans[0].1.abs() < 1e-4,
            "the tangent takes the scale it was given: {:?}",
            tans[0]
        );

        // A translation moves the points and leaves the offsets alone: this is
        // the half `apply` would get wrong if the tangents went through it.
        let moved = eval_transform(
            &[
                ("translate", ParameterValue::vec3(40.0, -17.0, 0.0)),
                ("use_centroid", ParameterValue::Bool(false)),
            ],
            geo.clone(),
        );
        let moved = moved.downcast_ref::<Geometry>().unwrap();
        let tans = moved
            .points()
            .get(names::IN_TAN)
            .unwrap()
            .as_vec2(names::IN_TAN)
            .unwrap();
        assert_eq!(
            tans[0], tangent,
            "a translation cannot reach a difference: {:?}",
            tans[0]
        );
        let positions = moved
            .points()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap();
        assert_eq!(positions[0], Vec2(50.0, -13.0), "the point still moves");
    }

    fn eval_transform(params: &[(&str, ParameterValue)], geo: Arc<Geometry>) -> Arc<dyn NodeData> {
        let source =
            Node::new(NodeId::new(1), "test.source").with_output("output", DataTypeId::GEOMETRY);
        let mut node = Node::new(NodeId::new(2), "geometry.transform")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(geo)));
        ev.register(NodeId::new(2), Arc::new(GeometryTransformProcessor));
        ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap()
    }

    fn transformed(params: &[(&str, ParameterValue)], geo: Geometry) -> Geometry {
        eval_transform(params, Arc::new(geo))
            .downcast_ref::<Geometry>()
            .unwrap()
            .clone()
    }

    fn point_positions(geo: &Geometry) -> Vec<Vec2> {
        geo.points()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap()
            .to_vec()
    }

    fn anchor(geometry: &Geometry) -> Vec2 {
        geometry
            .detail()
            .get(names::ANCHOR)
            .expect("anchor present")
            .as_vec2(names::ANCHOR)
            .unwrap()[0]
    }

    #[test]
    fn translate_moves_points() {
        let out = transformed(
            &[("translate", ParameterValue::vec3(10.0, -5.0, 0.0))],
            source_geometry(),
        );
        assert_eq!(
            point_positions(&out),
            vec![Vec2(12.0, -5.0), Vec2(14.0, -5.0)]
        );
    }

    #[test]
    fn rotation_uses_degrees_around_the_centroid() {
        // 90° around bbox center (3, 0): (2,0)→(3,-1), (4,0)→(3,1).
        let out = transformed(
            &[("rotation", ParameterValue::vec3(0.0, 0.0, 90.0))],
            source_geometry(),
        );
        let pos = point_positions(&out);
        assert!((pos[0].0 - 3.0).abs() < 1e-5 && (pos[0].1 + 1.0).abs() < 1e-5);
        assert!((pos[1].0 - 3.0).abs() < 1e-5 && (pos[1].1 - 1.0).abs() < 1e-5);
    }

    /// `rotation` is a `Channel3` of Euler degrees whose Z component is the
    /// former scalar. The 2D result must be bit-identical to rotating by that
    /// scalar, and the X / Y components must not perturb it.
    #[test]
    fn euler_rotation_z_reproduces_the_scalar_rotation_bit_for_bit() {
        let degrees = 37.5f32;
        let reference = {
            // The pre-fold arithmetic: one `to_radians`, one `sin_cos`,
            // rotation about the bbox center (3, 0).
            let (sin_r, cos_r) = degrees.to_radians().sin_cos();
            let pivot = Vec2(3.0, 0.0);
            source_geometry()
                .points()
                .get(names::P)
                .unwrap()
                .as_vec2(names::P)
                .unwrap()
                .iter()
                .map(|p| {
                    let local = Vec2(p.0 - pivot.0, p.1 - pivot.1);
                    Vec2(
                        pivot.0 + cos_r * local.0 - sin_r * local.1,
                        pivot.1 + sin_r * local.0 + cos_r * local.1,
                    )
                })
                .collect::<Vec<_>>()
        };
        let folded = transformed(
            &[("rotation", ParameterValue::vec3(0.0, 0.0, degrees))],
            source_geometry(),
        );
        assert_eq!(point_positions(&folded), reference);
        // X and Y Euler components are inert in the 2D pipeline.
        let with_xy = transformed(
            &[("rotation", ParameterValue::vec3(11.0, -22.0, degrees))],
            source_geometry(),
        );
        assert_eq!(point_positions(&with_xy), reference);
    }

    /// The Z defaults of the folded `Channel3` parameters are inert: a
    /// translate of 0, a scale of 1 and a rotation of (0, 0, 0) still take
    /// the identity fast path.
    #[test]
    fn channel3_z_defaults_keep_the_identity_fast_path() {
        let input = Arc::new(source_geometry());
        let out = eval_transform(
            &[
                ("translate", ParameterValue::vec3(0.0, 0.0, 0.0)),
                ("scale", ParameterValue::vec3(1.0, 1.0, 1.0)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 0.0)),
            ],
            input.clone(),
        );
        assert_eq!(
            point_positions(out.downcast_ref::<Geometry>().unwrap()),
            point_positions(&input),
            "the Z defaults leave the geometry untouched"
        );
    }

    fn point_positions3(geo: &Geometry) -> Vec<Vec3> {
        geo.points()
            .get(names::P)
            .unwrap()
            .as_vec3(names::P)
            .unwrap()
            .to_vec()
    }

    /// Two points around (2, 0, 1)–(4, 0, 3); bbox center (3, 0, 2).
    fn spatial_geometry() -> Geometry {
        Geometry::from_points3(vec![Vec3(2.0, 0.0, 1.0), Vec3(4.0, 0.0, 3.0)])
    }

    #[test]
    fn translate_and_scale_use_every_component_of_a_three_dimensional_p() {
        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("translate", ParameterValue::vec3(10.0, -5.0, 7.0)),
                ("scale", ParameterValue::vec3(1.0, 1.0, 2.0)),
            ],
            spatial_geometry(),
        );
        assert_eq!(
            point_positions3(&out),
            vec![Vec3(12.0, -5.0, 9.0), Vec3(14.0, -5.0, 13.0)],
            "z is scaled and translated like x and y"
        );
        assert_eq!(out.validate(), Ok(()));
    }

    /// The spec fixes the Euler order at ZYX (Z applied first). A 90° Y
    /// rotation of the unit x axis has to land on -z, which only holds for
    /// that handedness.
    #[test]
    fn euler_rotation_follows_the_fixed_zyx_order() {
        let unit_axes = || {
            Geometry::from_points3(vec![
                Vec3(1.0, 0.0, 0.0),
                Vec3(0.0, 1.0, 0.0),
                Vec3(0.0, 0.0, 1.0),
            ])
        };
        let close = |actual: Vec3, expected: Vec3| {
            assert!(
                (actual.0 - expected.0).abs() < 1e-6
                    && (actual.1 - expected.1).abs() < 1e-6
                    && (actual.2 - expected.2).abs() < 1e-6,
                "{actual:?} != {expected:?}"
            );
        };
        let rotated = |degrees: [f32; 3]| {
            transformed(
                &[
                    ("use_centroid", ParameterValue::Bool(false)),
                    (
                        "rotation",
                        ParameterValue::vec3(degrees[0], degrees[1], degrees[2]),
                    ),
                ],
                unit_axes(),
            )
        };

        let about_x = point_positions3(&rotated([90.0, 0.0, 0.0]));
        close(about_x[1], Vec3(0.0, 0.0, 1.0));
        close(about_x[2], Vec3(0.0, -1.0, 0.0));

        let about_y = point_positions3(&rotated([0.0, 90.0, 0.0]));
        close(about_y[0], Vec3(0.0, 0.0, -1.0));
        close(about_y[2], Vec3(1.0, 0.0, 0.0));

        let about_z = point_positions3(&rotated([0.0, 0.0, 90.0]));
        close(about_z[0], Vec3(0.0, 1.0, 0.0));
        close(about_z[1], Vec3(-1.0, 0.0, 0.0));

        // Z then Y: x → y (by Z) → still y (Y leaves y alone).
        let zy = point_positions3(&rotated([0.0, 90.0, 90.0]));
        close(zy[0], Vec3(0.0, 1.0, 0.0));
        // z → z (by Z) → x (by Y): the order would swap this if X ran first.
        close(zy[2], Vec3(1.0, 0.0, 0.0));
    }

    /// A `Vec2` column has no third component to act on, so the extra channels
    /// stay inert exactly as they were before 3D positions existed — including
    /// the identity fast path.
    #[test]
    fn two_dimensional_positions_ignore_the_spatial_channels() {
        let input = Arc::new(source_geometry());
        let spatial_only = [
            ("translate", ParameterValue::vec3(0.0, 0.0, 9.0)),
            ("rotation", ParameterValue::vec3(30.0, 45.0, 0.0)),
            ("scale", ParameterValue::vec3(1.0, 1.0, 5.0)),
        ];
        let out = eval_transform(&spatial_only, input.clone());
        assert!(
            std::ptr::eq(out.downcast_ref::<Geometry>().unwrap(), input.as_ref()),
            "z-only channels are still the identity for a 2D geometry"
        );

        // And with a real 2D transform on top, the result is the 2D one.
        let mut combined = spatial_only.to_vec();
        combined[0] = ("translate", ParameterValue::vec3(10.0, -5.0, 9.0));
        assert_eq!(
            point_positions(&transformed(&combined, source_geometry())),
            point_positions(&transformed(
                &[("translate", ParameterValue::vec3(10.0, -5.0, 0.0))],
                source_geometry()
            ))
        );
    }

    /// The same channels are *not* inert once the geometry is 3D, so the
    /// identity fast path has to widen with the dimension.
    #[test]
    fn spatial_channels_are_not_the_identity_for_a_three_dimensional_p() {
        let input = Arc::new(spatial_geometry());
        let out = eval_transform(
            &[("translate", ParameterValue::vec3(0.0, 0.0, 9.0))],
            input.clone(),
        );
        assert!(!std::ptr::eq(
            out.downcast_ref::<Geometry>().unwrap(),
            input.as_ref()
        ));
        assert_eq!(
            point_positions3(out.downcast_ref::<Geometry>().unwrap()),
            vec![Vec3(2.0, 0.0, 10.0), Vec3(4.0, 0.0, 12.0)]
        );
    }

    /// A 2D instance source placed by 3D instances: each domain is transformed
    /// at its own dimension, and the 2D-only `rot` / `scale` still compose.
    #[test]
    fn instance_placement_transforms_at_its_own_dimension() {
        let mut geo = Geometry::from_points(vec![Vec2(0.0, 0.0), Vec2(2.0, 0.0)]);
        geo.instances_mut()
            .insert(
                names::P,
                AttributeArray::Vec3(vec![Vec3(2.0, 0.0, 5.0), Vec3(-2.0, 0.0, -5.0)]),
            )
            .unwrap();

        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("translate", ParameterValue::vec3(0.0, 0.0, 1.0)),
                ("scale", ParameterValue::vec3(1.0, 1.0, 2.0)),
            ],
            geo,
        );
        assert_eq!(
            out.instances()
                .get(names::P)
                .unwrap()
                .as_vec3(names::P)
                .unwrap(),
            &[Vec3(2.0, 0.0, 11.0), Vec3(-2.0, 0.0, -9.0)]
        );
        assert_eq!(
            point_positions(&out),
            vec![Vec2(0.0, 0.0), Vec2(2.0, 0.0)],
            "the 2D point domain is untouched by the z-only transform"
        );
        assert_eq!(out.validate(), Ok(()));
    }

    #[test]
    fn scale_applies_before_rotation_around_an_explicit_pivot() {
        // Pivot (0,0), scale x2, rotate 90°, translate (1,0):
        // (2,0) → scale (4,0) → rotate (0,4) → translate (1,4).
        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("scale", ParameterValue::vec3(2.0, 2.0, 1.0)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("translate", ParameterValue::vec3(1.0, 0.0, 0.0)),
            ],
            source_geometry(),
        );
        let pos = point_positions(&out);
        assert!((pos[0].0 - 1.0).abs() < 1e-5 && (pos[0].1 - 4.0).abs() < 1e-5);
        assert!((pos[1].0 - 1.0).abs() < 1e-5 && (pos[1].1 - 8.0).abs() < 1e-5);
    }

    #[test]
    fn translate_rotate_and_scale_transform_the_anchor_like_a_point() {
        let mut geometry = source_geometry();
        geometry
            .detail_mut()
            .insert(names::ANCHOR, AttributeArray::Vec2(vec![Vec2(2.0, 1.0)]))
            .unwrap();
        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("scale", ParameterValue::vec3(2.0, 3.0, 1.0)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("translate", ParameterValue::vec3(2.0, -1.0, 0.0)),
            ],
            geometry,
        );
        let transformed_anchor = anchor(&out);
        assert!((transformed_anchor.0 + 1.0).abs() < 1e-5);
        assert!((transformed_anchor.1 - 3.0).abs() < 1e-5);
    }

    #[test]
    fn instances_compose_placement_rotation_and_scale() {
        let mut geo = Geometry::new();
        geo.instances_mut()
            .insert(names::INDEX, AttributeArray::I32(vec![0]))
            .unwrap();
        geo.instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(2.0, 0.0)]))
            .unwrap();
        geo.instances_mut()
            .insert(names::ROT, AttributeArray::F32(vec![0.5]))
            .unwrap();
        geo.instances_mut()
            .insert(names::SCALE, AttributeArray::Vec2(vec![Vec2(2.0, 3.0)]))
            .unwrap();

        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("scale", ParameterValue::vec3(2.0, 2.0, 1.0)),
            ],
            geo,
        );
        let p = out
            .instances()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap()[0];
        // (2,0) → scale (4,0) → rotate 90° → (0,4).
        assert!((p.0 - 0.0).abs() < 1e-5 && (p.1 - 4.0).abs() < 1e-5);
        let rot = out
            .instances()
            .get(names::ROT)
            .unwrap()
            .as_f32(names::ROT)
            .unwrap()[0];
        assert!((rot - (0.5 + std::f32::consts::FRAC_PI_2)).abs() < 1e-5);
        let scale = out
            .instances()
            .get(names::SCALE)
            .unwrap()
            .as_vec2(names::SCALE)
            .unwrap()[0];
        assert_eq!(scale, Vec2(4.0, 6.0));
    }

    /// A turned, non-uniform transform over unturned instances is shear-free,
    /// so it must not grow a `shear` column (a rounding residue would).
    #[test]
    fn a_shear_free_transform_adds_no_shear_column() {
        let mut geo = Geometry::new();
        geo.set_instance_source(Some(Arc::new(Geometry::from_points(vec![Vec2(1.0, 0.0)]))));
        geo.instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(0.0, 0.0)]))
            .unwrap();
        let params = [
            ("rotation", ParameterValue::vec3(0.0, 0.0, 45.0)),
            ("scale", ParameterValue::vec3(3.0, 2.0, 1.0)),
        ];
        let out = transformed(&params, geo);
        assert!(out.instances().get(names::ROT).is_some());
        assert!(out.instances().get(names::SHEAR).is_none());
    }

    /// What `text.on_path` hands over: instances turned to follow a curve. A
    /// non-uniform transform over them shears, which no per-column product can
    /// hold; the reference is flattening first and transforming the points.
    #[test]
    fn a_non_uniform_transform_over_turned_instances_matches_expand_then_transform() {
        let mut glyph =
            Geometry::from_points(vec![Vec2(1.0, 0.0), Vec2(0.0, 2.0), Vec2(-1.0, 1.0)]);
        glyph.push_primitive(ravel_geometry::Primitive::Path {
            verts: 0..3,
            closed: true,
        });
        let mut geo = Geometry::new();
        geo.set_instance_source(Some(Arc::new(glyph)));
        geo.instances_mut()
            .insert(
                names::P,
                AttributeArray::Vec2(vec![Vec2(0.0, 0.0), Vec2(5.0, 1.0), Vec2(9.0, 4.0)]),
            )
            .unwrap();
        geo.instances_mut()
            .insert(names::ROT, AttributeArray::F32(vec![0.0, 0.7, 1.5]))
            .unwrap();
        geo.instances_mut()
            .insert(
                names::SCALE,
                AttributeArray::Vec2(vec![Vec2(1.0, 1.0), Vec2(1.5, 0.5), Vec2(-1.0, 2.0)]),
            )
            .unwrap();
        let params = [
            ("use_centroid", ParameterValue::Bool(false)),
            ("pivot", ParameterValue::vec3(2.0, 1.0, 0.0)),
            ("translate", ParameterValue::vec3(3.0, -1.0, 0.0)),
            ("rotation", ParameterValue::vec3(0.0, 0.0, 25.0)),
            ("scale", ParameterValue::vec3(2.5, 0.6, 1.0)),
        ];
        let placed_then_flattened =
            ravel_geometry::expand_instances(&transformed(&params, geo.clone())).unwrap();
        let flattened_then_placed =
            transformed(&params, ravel_geometry::expand_instances(&geo).unwrap());
        let (a, b) = (
            point_positions(&placed_then_flattened),
            point_positions(&flattened_then_placed),
        );
        assert_eq!(a.len(), 9);
        for (a, b) in a.iter().zip(&b) {
            assert!(
                (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4,
                "{a:?} vs {b:?}"
            );
        }
        // The turned instances really did pick up a shear.
        assert!(
            transformed(&params, geo)
                .instances()
                .get(names::SHEAR)
                .is_some_and(|c| c.as_f32(names::SHEAR).unwrap().iter().any(|v| *v != 0.0))
        );
    }

    #[test]
    fn identity_shares_the_input_arc() {
        let mut geometry = source_geometry();
        geometry
            .detail_mut()
            .insert(names::ANCHOR, AttributeArray::Vec2(vec![Vec2(3.0, 0.0)]))
            .unwrap();
        let input = Arc::new(geometry);
        let out = eval_transform(&[], input.clone());
        let out_geo = out.downcast_ref::<Geometry>().unwrap();
        assert!(
            std::ptr::eq(out_geo, input.as_ref()),
            "identity must pass the input Arc through untouched"
        );
    }

    /// Instances without rot/scale columns (valid — consumers default them
    /// to 0 / (1,1)) gain materialized columns so the composition reaches
    /// the nested instance source.
    #[test]
    fn instances_gain_missing_rot_and_scale_columns() {
        let mut geo = Geometry::new();
        geo.instances_mut()
            .insert(names::INDEX, AttributeArray::I32(vec![0, 1]))
            .unwrap();
        geo.instances_mut()
            .insert(
                names::P,
                AttributeArray::Vec2(vec![Vec2(0.0, 0.0), Vec2(1.0, 0.0)]),
            )
            .unwrap();

        let out = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("scale", ParameterValue::vec3(2.0, 3.0, 1.0)),
            ],
            geo,
        );
        let rot = out
            .instances()
            .get(names::ROT)
            .expect("rot column materialized")
            .as_f32(names::ROT)
            .unwrap()
            .to_vec();
        assert_eq!(rot.len(), 2);
        assert!((rot[0] - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        let scale = out
            .instances()
            .get(names::SCALE)
            .expect("scale column materialized")
            .as_vec2(names::SCALE)
            .unwrap()
            .to_vec();
        assert_eq!(scale, vec![Vec2(2.0, 3.0), Vec2(2.0, 3.0)]);
    }

    #[test]
    fn untouched_columns_keep_structural_sharing() {
        let mut geo = source_geometry();
        geo.points_mut()
            .insert(names::PSCALE, AttributeArray::F32(vec![1.0, 2.0]))
            .unwrap();
        geo.detail_mut()
            .insert(names::ANCHOR, AttributeArray::Vec2(vec![Vec2(3.0, 0.0)]))
            .unwrap();
        geo.detail_mut()
            .insert("tag", AttributeArray::Str(vec!["source".to_owned()]))
            .unwrap();
        let input = Arc::new(geo);
        let out = transformed(
            &[("translate", ParameterValue::vec3(1.0, 0.0, 0.0))],
            (*input).clone(),
        );
        // P was rewritten; pscale still shares the input's column.
        let shared = Arc::ptr_eq(
            input.points().get(names::PSCALE).unwrap(),
            out.points().get(names::PSCALE).unwrap(),
        );
        assert!(shared, "pscale column must stay shared");
        assert!(
            !Arc::ptr_eq(
                input.points().get(names::P).unwrap(),
                out.points().get(names::P).unwrap(),
            ),
            "P column must be copied on write"
        );
        assert!(
            !Arc::ptr_eq(
                input.detail().get(names::ANCHOR).unwrap(),
                out.detail().get(names::ANCHOR).unwrap(),
            ),
            "anchor column must be copied on write"
        );
        assert!(
            Arc::ptr_eq(
                input.detail().get("tag").unwrap(),
                out.detail().get("tag").unwrap(),
            ),
            "untouched detail columns must stay shared"
        );
    }

    #[test]
    fn transform_does_not_materialize_a_missing_anchor() {
        let mut geometry = source_geometry();
        geometry
            .detail_mut()
            .insert("tag", AttributeArray::Str(vec!["source".to_owned()]))
            .unwrap();
        let input = geometry.clone();
        let out = transformed(
            &[("translate", ParameterValue::vec3(1.0, 0.0, 0.0))],
            geometry,
        );

        assert!(out.detail().get(names::ANCHOR).is_none());
        assert!(Arc::ptr_eq(
            input.detail().get("tag").unwrap(),
            out.detail().get("tag").unwrap(),
        ));
    }

    fn eval_merge(a: Option<Arc<Geometry>>, b: Option<Arc<Geometry>>) -> Arc<dyn NodeData> {
        let node = Node::new(NodeId::new(3), "geometry.merge")
            .with_input("A", &[DataTypeId::GEOMETRY])
            .with_input("B", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let mut graph = Graph::new().add_node(node).unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(3), Arc::new(GeometryMergeProcessor));
        for (slot, geo) in [(0u32, a), (1u32, b)] {
            let Some(geo) = geo else { continue };
            let id = NodeId::new(10 + slot as u64);
            let source = Node::new(id, "test.source").with_output("output", DataTypeId::GEOMETRY);
            graph = graph
                .add_node(source)
                .unwrap()
                .add_edge(
                    EdgeId::new(20 + slot as u64),
                    id,
                    OutputPortIndex(0),
                    NodeId::new(3),
                    InputPortIndex(slot),
                )
                .unwrap();
            ev.register(id, Arc::new(Fixed(geo)));
        }
        ev.evaluate(&graph, NodeId::new(3), &ctx()).unwrap()
    }

    /// A `Vec3` `P` with `Primitive::Path` is a 3D polyline, one of the four
    /// combinations the dimension and the primitive kind produce. It has to
    /// survive construction, merging (which re-bases vertex ranges) and
    /// transformation without ever going through a 2D column.
    #[test]
    fn three_dimensional_polylines_merge_and_transform() {
        let leg = |z: f32| {
            let mut geo = Geometry::from_points3(vec![
                Vec3(0.0, 0.0, z),
                Vec3(4.0, 0.0, z),
                Vec3(4.0, 4.0, z),
            ]);
            geo.push_primitive(Primitive::Path {
                verts: 0..3,
                closed: false,
            });
            geo
        };
        assert_eq!(leg(1.0).validate(), Ok(()));

        let merged = eval_merge(Some(Arc::new(leg(1.0))), Some(Arc::new(leg(-1.0))));
        let merged = merged.downcast_ref::<Geometry>().unwrap();
        assert_eq!(merged.validate(), Ok(()));
        assert_eq!(merged.point_count(), 6);
        assert_eq!(
            merged.primitives()[1],
            Primitive::Path {
                verts: 3..6,
                closed: false
            },
            "the second path is re-based onto the combined point list"
        );
        assert_eq!(
            point_positions3(merged)
                .iter()
                .map(|p| p.2)
                .collect::<Vec<_>>(),
            vec![1.0, 1.0, 1.0, -1.0, -1.0, -1.0],
            "depth survives the merge"
        );

        let moved = transformed(
            &[
                ("use_centroid", ParameterValue::Bool(false)),
                ("translate", ParameterValue::vec3(0.0, 0.0, 10.0)),
            ],
            merged.clone(),
        );
        assert_eq!(
            point_positions3(&moved)
                .iter()
                .map(|p| p.2)
                .collect::<Vec<_>>(),
            vec![11.0, 11.0, 11.0, 9.0, 9.0, 9.0]
        );
        assert_eq!(moved.primitives(), merged.primitives());
    }

    /// Closed unit-square path with a `pscale` column A-side only.
    fn geo_a() -> Geometry {
        let mut geo = Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(1.0, 0.0),
            Vec2(1.0, 1.0),
            Vec2(0.0, 1.0),
        ]);
        geo.push_primitive(Primitive::Path {
            verts: 0..4,
            closed: true,
        });
        geo.points_mut()
            .insert(names::PSCALE, AttributeArray::F32(vec![1.0, 2.0, 3.0, 4.0]))
            .unwrap();
        geo
    }

    /// Open two-point path with a `Cd` column B-side only.
    fn geo_b() -> Geometry {
        let mut geo = Geometry::from_points(vec![Vec2(5.0, 5.0), Vec2(6.0, 5.0)]);
        geo.push_primitive(Primitive::Path {
            verts: 0..2,
            closed: false,
        });
        geo.points_mut()
            .insert(
                names::CD,
                AttributeArray::Vec3(vec![Vec3(1.0, 0.0, 0.0), Vec3(0.0, 1.0, 0.0)]),
            )
            .unwrap();
        geo
    }

    /// Merge is kind-agnostic. Both index blobs are concatenated and each
    /// mesh's two ranges move; the index *values* stay put because they are
    /// relative to `verts.start`, which is what makes the concatenation a
    /// copy rather than a remap.
    #[test]
    fn merge_rebases_meshes_and_concatenates_their_indices() {
        let mut a = Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(1.0, 0.0),
            Vec2(1.0, 1.0),
            Vec2(0.0, 1.0),
        ]);
        a.push_mesh(0..4, &[0, 1, 2, 0, 2, 3]);

        let mut b = Geometry::from_points(vec![Vec2(5.0, 5.0), Vec2(6.0, 5.0), Vec2(6.0, 6.0)]);
        b.push_mesh(0..3, &[0, 1, 2]);

        let out = eval_merge(Some(Arc::new(a)), Some(Arc::new(b)));
        let geo = out.downcast_ref::<Geometry>().unwrap();

        assert_eq!(geo.validate(), Ok(()));
        assert_eq!(geo.point_count(), 7);
        assert_eq!(geo.primitive_count(), 2);
        assert_eq!(
            geo.indices(),
            &[0, 1, 2, 0, 2, 3, 0, 1, 2],
            "B's triangles are appended verbatim"
        );

        let Primitive::Mesh { verts, indices } = &geo.primitives()[1] else {
            panic!("B contributed a mesh");
        };
        assert_eq!(*verts, 4..7, "B's vertex range re-based past A's points");
        assert_eq!(*indices, 6..9, "B's index range re-based past A's indices");
        assert_eq!(geo.mesh_indices(&geo.primitives()[1]), Some(&[0, 1, 2][..]));
    }

    /// A path and a mesh in the same merge each relocate by their own offset
    /// without disturbing the other.
    #[test]
    fn merge_mixes_paths_and_meshes() {
        let mut b = Geometry::from_points(vec![Vec2(5.0, 5.0), Vec2(6.0, 5.0), Vec2(6.0, 6.0)]);
        b.push_mesh(0..3, &[0, 1, 2]);

        let out = eval_merge(Some(Arc::new(geo_a())), Some(Arc::new(b)));
        let geo = out.downcast_ref::<Geometry>().unwrap();

        assert_eq!(geo.validate(), Ok(()));
        assert!(matches!(
            &geo.primitives()[0],
            Primitive::Path { verts, closed: true } if *verts == (0..4)
        ));
        assert!(matches!(
            &geo.primitives()[1],
            Primitive::Mesh { verts, indices } if *verts == (4..7) && *indices == (0..3)
        ));
        assert_eq!(geo.indices(), &[0, 1, 2], "only B carried triangles");
    }

    #[test]
    fn merge_concatenates_points_and_rebases_primitives() {
        let out = eval_merge(Some(Arc::new(geo_a())), Some(Arc::new(geo_b())));
        let geo = out.downcast_ref::<Geometry>().unwrap();
        assert_eq!(geo.point_count(), 6);
        assert_eq!(point_positions(geo)[4], Vec2(5.0, 5.0));
        assert_eq!(geo.primitive_count(), 2);
        let Primitive::Path { verts, closed } = &geo.primitives()[1] else {
            panic!("B contributed a path, not a mesh");
        };
        assert_eq!(*verts, 4..6, "B's vertex range re-based past A's points");
        assert!(!closed);
    }

    #[test]
    fn merge_unions_attributes_filling_each_side_with_its_absent_value() {
        let out = eval_merge(Some(Arc::new(geo_a())), Some(Arc::new(geo_b())));
        let geo = out.downcast_ref::<Geometry>().unwrap();
        let pscale = geo
            .points()
            .get(names::PSCALE)
            .unwrap()
            .as_f32(names::PSCALE)
            .unwrap();
        // B's points carry no `pscale`, which a reader takes as radius 2 (not
        // 0, which would draw them with no radius).
        assert_eq!(pscale, [1.0, 2.0, 3.0, 4.0, 2.0, 2.0]);
        // `Cd` is reserved but this column is a `Vec3`, not the colour the
        // name means, so the typed zero is still the right fill.
        let cd = geo
            .points()
            .get(names::CD)
            .unwrap()
            .as_vec3(names::CD)
            .unwrap();
        assert_eq!(cd[..4], vec![Vec3(0.0, 0.0, 0.0); 4]);
        assert_eq!(cd[4], Vec3(1.0, 0.0, 0.0));
    }

    #[test]
    fn merge_type_conflict_is_an_error() {
        let mut conflicted = geo_b();
        conflicted
            .points_mut()
            .insert(names::PSCALE, AttributeArray::I32(vec![1, 2]))
            .unwrap();
        let node = Node::new(NodeId::new(3), "geometry.merge")
            .with_input("A", &[DataTypeId::GEOMETRY])
            .with_input("B", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let graph = Graph::new()
            .add_node(node)
            .unwrap()
            .add_node(
                Node::new(NodeId::new(10), "test.source")
                    .with_output("output", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(11), "test.source")
                    .with_output("output", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(20),
                NodeId::new(10),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(21),
                NodeId::new(11),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(3), Arc::new(GeometryMergeProcessor));
        ev.register(NodeId::new(10), Arc::new(Fixed(Arc::new(geo_a()))));
        ev.register(NodeId::new(11), Arc::new(Fixed(Arc::new(conflicted))));
        assert!(ev.evaluate(&graph, NodeId::new(3), &ctx()).is_err());
    }

    /// A side with primitives but no primitive attributes still yields
    /// full-length merged columns (fill length = primitive count, not the
    /// empty attribute set's element count).
    #[test]
    fn merge_fills_primitive_attrs_for_the_attributeless_side() {
        let a = geo_a(); // 1 primitive, no primitive attrs.
        let mut b = geo_b(); // 1 primitive...
        b.primitive_attrs_mut()
            .insert("mat", AttributeArray::I32(vec![7]))
            .unwrap();
        let out = eval_merge(Some(Arc::new(a)), Some(Arc::new(b)));
        let geo = out.downcast_ref::<Geometry>().unwrap();
        assert_eq!(geo.primitive_count(), 2);
        let mat = geo
            .primitive_attrs()
            .get("mat")
            .unwrap()
            .as_i32("mat")
            .unwrap();
        assert_eq!(mat, [0, 7], "A's row zero-filled, B's row appended");
    }

    /// `rasterize` (fill, no stroke unless asked) of `geo` on the test canvas.
    fn rasterized(geo: &Geometry, fill: bool, stroke_width: f32) -> FrameBuffer {
        let node = Node::new(NodeId::new(2), "rasterize")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("frame", DataTypeId::FRAME_BUFFER)
            .with_param("fill", ParameterValue::Bool(fill))
            .with_param("stroke_width", ParameterValue::Float(stroke_width));
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test.source")
                    .with_output("output", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(node.clone())
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(Arc::new(geo.clone()))));
        ev.register(
            NodeId::new(2),
            Arc::new(crate::rasterize::RasterizeProcessor::from_node(&node)),
        );
        let out = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
        out.downcast_ref::<FrameBuffer>()
            .expect("a frame buffer")
            .clone()
    }

    fn pixel(fb: &FrameBuffer, x: u32, y: u32) -> [f32; 4] {
        let at = ((y * fb.width + x) * 4) as usize;
        fb.as_f32()[at..at + 4].try_into().unwrap()
    }

    /// A rectangle path `x..x + 8`, `y..y + 8`.
    fn square_at(x: f32, y: f32) -> Geometry {
        let mut geo = Geometry::from_points(vec![
            Vec2(x, y),
            Vec2(x + 8.0, y),
            Vec2(x + 8.0, y + 8.0),
            Vec2(x, y + 8.0),
        ]);
        geo.push_primitive(Primitive::Path {
            verts: 0..4,
            closed: true,
        });
        geo
    }

    /// An image next to the same image scaled by 2: the side that was never
    /// transformed has no `scale` column, which reads as (1, 1), so its image
    /// keeps its size instead of collapsing to a point.
    #[test]
    fn merging_with_a_scaled_image_keeps_the_unscaled_one_at_full_size() {
        let frame: Arc<dyn NodeData> =
            Arc::new(FrameBuffer::from_f32(8, 8, [1.0, 0.0, 0.0, 1.0].repeat(64)));
        let from = || as_geometry(&from_image(Some(frame.clone())).unwrap()).clone();
        let mut plain = from();
        plain
            .instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(12.0, 10.0)]))
            .unwrap();
        let mut moved = from();
        moved
            .instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(40.0, 10.0)]))
            .unwrap();
        let scaled = transformed(&[("scale", ParameterValue::vec3(2.0, 2.0, 1.0))], moved);

        let out = eval_merge(Some(Arc::new(plain)), Some(Arc::new(scaled)));
        let merged = as_geometry(&out);
        let scale = merged
            .instances()
            .get(names::SCALE)
            .unwrap()
            .as_vec2(names::SCALE)
            .unwrap();
        assert_eq!(scale, [Vec2(1.0, 1.0), Vec2(2.0, 2.0)]);

        let fb = rasterized(merged, true, 0.0);
        // 8 px wide at (12, 10): spans 8..16.
        assert!(pixel(&fb, 12, 10)[3] > 0.9 && pixel(&fb, 9, 10)[3] > 0.9);
        assert!(pixel(&fb, 17, 10)[3] < 1e-6, "not larger than 8 px");
        // 16 px wide at (40, 10): spans 32..48.
        assert!(pixel(&fb, 40, 10)[3] > 0.9 && pixel(&fb, 46, 10)[3] > 0.9);
    }

    /// A styled path next to a bare one: the bare one is drawn the way
    /// `rasterize` draws a path with no colour (white, filled), where a typed
    /// zero would make its `Cd` transparent and the path vanish.
    #[test]
    fn a_bare_path_merged_with_a_styled_one_is_still_drawn_in_the_default_colour() {
        let red = Color::new(1.0, 0.0, 0.0, 1.0);
        let mut styled = square_at(2.0, 2.0);
        // What `style.fill` writes on the primitive domain.
        styled
            .primitive_attrs_mut()
            .insert(names::FILL, AttributeArray::Bool(vec![true]))
            .unwrap();
        styled
            .primitive_attrs_mut()
            .insert(names::CD, AttributeArray::Color(vec![red]))
            .unwrap();
        let out = eval_merge(Some(Arc::new(styled)), Some(Arc::new(square_at(20.0, 2.0))));
        let fb = rasterized(as_geometry(&out), true, 0.0);
        assert_eq!(pixel(&fb, 5, 5), [1.0, 0.0, 0.0, 1.0], "the styled path");
        assert_eq!(pixel(&fb, 23, 5), [1.0, 1.0, 1.0, 1.0], "the bare path");
    }

    /// A line whose points carry `Cd`, beside a line coloured only through its
    /// primitive: the second line's points read as its primitive's colour, so
    /// its stroke stays blue rather than turning transparent.
    #[test]
    fn a_line_without_point_colours_keeps_its_primitive_colour_when_merged() {
        let line = |y: f32| {
            let mut geo = Geometry::from_points(vec![Vec2(4.0, y), Vec2(28.0, y)]);
            geo.push_primitive(Primitive::Path {
                verts: 0..2,
                closed: false,
            });
            geo
        };
        let red = Color::new(1.0, 0.0, 0.0, 1.0);
        let blue = Color::new(0.0, 0.0, 1.0, 1.0);
        let mut points_coloured = line(10.0);
        points_coloured
            .points_mut()
            .insert(names::CD, AttributeArray::Color(vec![red; 2]))
            .unwrap();
        let mut primitive_coloured = line(40.0);
        primitive_coloured
            .primitive_attrs_mut()
            .insert(names::CD, AttributeArray::Color(vec![blue]))
            .unwrap();
        let out = eval_merge(
            Some(Arc::new(points_coloured)),
            Some(Arc::new(primitive_coloured)),
        );
        let fb = rasterized(as_geometry(&out), false, 4.0);
        assert_eq!(pixel(&fb, 16, 10), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(pixel(&fb, 16, 40), [0.0, 0.0, 1.0, 1.0]);
    }

    /// One side's `alpha` is the only one on the page: the other reads as
    /// opaque, not as 0.
    #[test]
    fn a_side_without_alpha_merges_as_opaque() {
        let mut half = geo_b();
        half.points_mut()
            .insert(names::ALPHA, AttributeArray::F32(vec![0.5, 0.5]))
            .unwrap();
        let out = eval_merge(Some(Arc::new(geo_a())), Some(Arc::new(half)));
        let alpha = as_geometry(&out)
            .points()
            .get(names::ALPHA)
            .unwrap()
            .as_f32(names::ALPHA)
            .unwrap()
            .to_vec();
        assert_eq!(alpha, [1.0, 1.0, 1.0, 1.0, 0.5, 0.5]);
    }

    #[test]
    fn merge_concatenates_instances() {
        let instance_geo = |x: f32| {
            let mut geo = Geometry::new();
            geo.instances_mut()
                .insert(names::INDEX, AttributeArray::I32(vec![0]))
                .unwrap();
            geo.instances_mut()
                .insert(names::P, AttributeArray::Vec2(vec![Vec2(x, 0.0)]))
                .unwrap();
            geo
        };
        let out = eval_merge(
            Some(Arc::new(instance_geo(1.0))),
            Some(Arc::new(instance_geo(2.0))),
        );
        let geo = out.downcast_ref::<Geometry>().unwrap();
        assert_eq!(geo.instance_count(), 2);
        let p = geo
            .instances()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap();
        assert_eq!(p, [Vec2(1.0, 0.0), Vec2(2.0, 0.0)]);
    }

    #[test]
    fn merge_preserves_matching_plural_instance_sources() {
        let first = Arc::new(Geometry::from_points(vec![Vec2(0.0, 0.0)]));
        let second = Arc::new(Geometry::from_points(vec![Vec2(1.0, 0.0)]));
        let instance_geo = |x: f32| {
            let mut geo = Geometry::new();
            geo.instances_mut()
                .insert(names::P, AttributeArray::Vec2(vec![Vec2(x, 0.0)]))
                .unwrap();
            geo.set_instance_sources(vec![first.clone(), second.clone()]);
            geo
        };

        let out = eval_merge(
            Some(Arc::new(instance_geo(1.0))),
            Some(Arc::new(instance_geo(2.0))),
        );
        let merged = out.downcast_ref::<Geometry>().unwrap();
        let sources = merged.sources();
        assert_eq!(sources.len(), 2);
        assert!(Arc::ptr_eq(sources[0].geometry().unwrap(), &first));
        assert!(Arc::ptr_eq(sources[1].geometry().unwrap(), &second));
    }

    #[test]
    fn merge_rejects_conflicting_plural_instance_sources() {
        let shared = Arc::new(Geometry::from_points(vec![Vec2(0.0, 0.0)]));
        let mut a = geo_a();
        a.set_instance_sources(vec![shared.clone()]);
        let mut b = geo_b();
        b.set_instance_sources(vec![
            shared,
            Arc::new(Geometry::from_points(vec![Vec2(1.0, 0.0)])),
        ]);

        let node = Node::new(NodeId::new(3), "geometry.merge")
            .with_input("A", &[DataTypeId::GEOMETRY])
            .with_input("B", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let graph = Graph::new()
            .add_node(node)
            .unwrap()
            .add_node(
                Node::new(NodeId::new(10), "test.source")
                    .with_output("output", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(
                Node::new(NodeId::new(11), "test.source")
                    .with_output("output", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(20),
                NodeId::new(10),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(0),
            )
            .unwrap()
            .add_edge(
                EdgeId::new(21),
                NodeId::new(11),
                OutputPortIndex(0),
                NodeId::new(3),
                InputPortIndex(1),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(3), Arc::new(GeometryMergeProcessor));
        ev.register(NodeId::new(10), Arc::new(Fixed(Arc::new(a))));
        ev.register(NodeId::new(11), Arc::new(Fixed(Arc::new(b))));

        assert!(ev.evaluate(&graph, NodeId::new(3), &ctx()).is_err());
    }

    /// A detail-only side is not "empty": its detail survives the merge
    /// (A's detail wins; here A is the detail-only side).
    #[test]
    fn merge_keeps_a_detail_only_side() {
        let mut detail_only = Geometry::new();
        detail_only
            .detail_mut()
            .insert("resolution", AttributeArray::Vec2(vec![Vec2(64.0, 64.0)]))
            .unwrap();
        let out = eval_merge(Some(Arc::new(detail_only)), Some(Arc::new(geo_b())));
        let geo = out.downcast_ref::<Geometry>().unwrap();
        assert_eq!(geo.point_count(), 2, "B's points survive");
        let res = geo
            .detail()
            .get("resolution")
            .expect("A's detail survives")
            .as_vec2("resolution")
            .unwrap();
        assert_eq!(res, [Vec2(64.0, 64.0)]);
    }

    #[test]
    fn merge_with_one_side_missing_or_empty_passes_through() {
        let input = Arc::new(geo_a());
        // B unconnected: A's Arc passes through untouched.
        let out = eval_merge(Some(input.clone()), None);
        assert!(std::ptr::eq(
            out.downcast_ref::<Geometry>().unwrap(),
            input.as_ref()
        ));
        // A empty: B passes through.
        let out = eval_merge(Some(Arc::new(Geometry::new())), Some(input.clone()));
        assert!(std::ptr::eq(
            out.downcast_ref::<Geometry>().unwrap(),
            input.as_ref()
        ));
        // Both missing: empty result, no error.
        let out = eval_merge(None, None);
        assert_eq!(out.downcast_ref::<Geometry>().unwrap().point_count(), 0);
    }

    #[test]
    fn missing_input_is_an_error() {
        let node = Node::new(NodeId::new(1), "geometry.transform")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let graph = Graph::new().add_node(node).unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(GeometryTransformProcessor));
        assert!(ev.evaluate(&graph, NodeId::new(1), &ctx()).is_err());
    }

    #[test]
    fn is_not_time_dependent() {
        assert!(!GeometryTransformProcessor.is_time_dependent());
    }

    /// Runs `geometry.sort` with `params`, optionally with `path` on input 1.
    fn eval_sort(
        params: &[(&str, ParameterValue)],
        geo: Arc<Geometry>,
        path: Option<Arc<Geometry>>,
    ) -> anyhow::Result<Geometry> {
        let source =
            Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY);
        let path_source =
            Node::new(NodeId::new(3), "test.path").with_output("out", DataTypeId::GEOMETRY);
        let mut node = Node::new(NodeId::new(2), "geometry.sort")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_input("path", &[DataTypeId::GEOMETRY])
            .with_output("geometry", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let mut graph = Graph::new()
            .add_node(source)
            .unwrap()
            .add_node(path_source)
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        if path.is_some() {
            graph = graph
                .add_edge(
                    EdgeId::new(2),
                    NodeId::new(3),
                    OutputPortIndex(0),
                    NodeId::new(2),
                    InputPortIndex(1),
                )
                .unwrap();
        }
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(geo)));
        ev.register(
            NodeId::new(3),
            Arc::new(Fixed(path.unwrap_or_else(|| Arc::new(Geometry::new())))),
        );
        ev.register(NodeId::new(2), Arc::new(GeometrySortProcessor));
        let output = ev.evaluate(&graph, NodeId::new(2), &ctx())?;
        Ok(output.downcast_ref::<Geometry>().unwrap().clone())
    }

    /// Six points whose creation order is none of x order, y order or radial
    /// order, tagged so the permutation reads back off `id`.
    fn scrambled_points() -> Arc<Geometry> {
        let mut geometry = Geometry::from_points(vec![
            Vec2(23.0, 7.0),
            Vec2(-9.0, 31.0),
            Vec2(11.0, -13.0),
            Vec2(37.0, 19.0),
        ]);
        geometry
            .points_mut()
            .insert(names::ID, AttributeArray::I32(vec![10, 11, 12, 13]))
            .unwrap();
        Arc::new(geometry)
    }

    fn sorted_ids(geometry: &Geometry) -> Vec<i32> {
        geometry
            .points()
            .get(names::ID)
            .unwrap()
            .as_i32(names::ID)
            .unwrap()
            .to_vec()
    }

    /// Every `mode` string the template offers reaches its own ordering, and
    /// an unknown one falls back to `x` rather than failing the evaluation.
    #[test]
    fn every_sort_mode_parameter_reaches_its_ordering() {
        let mode = |value: &str| ParameterValue::String(value.into());
        for (params, expected) in [
            (vec![("mode", mode("x"))], vec![11, 12, 10, 13]),
            (vec![("mode", mode("y"))], vec![12, 10, 13, 11]),
            (
                vec![
                    ("mode", mode("radial")),
                    ("center", ParameterValue::vec3(23.0, 7.0, 0.0)),
                ],
                vec![10, 13, 12, 11],
            ),
            (vec![("mode", mode("reverse"))], vec![13, 12, 11, 10]),
            (
                vec![("mode", mode("attribute")), ("attribute", mode(names::ID))],
                vec![10, 11, 12, 13],
            ),
            // Unknown modes and domains warn and fall back rather than
            // failing a frame.
            (vec![("mode", mode("sideways"))], vec![11, 12, 10, 13]),
            (
                vec![("mode", mode("x")), ("domain", mode("nowhere"))],
                vec![11, 12, 10, 13],
            ),
        ] {
            let result = eval_sort(&params, scrambled_points(), None).unwrap();
            assert_eq!(sorted_ids(&result), expected, "{params:?}");
        }
    }

    /// `domain` decides which elements move. A point sort and an instance
    /// sort of the same geometry therefore disagree, which is what a node
    /// that ignored the parameter could not show.
    #[test]
    fn the_domain_parameter_picks_which_elements_move() {
        let mut geometry = Geometry::from_points(vec![Vec2(19.0, 0.0), Vec2(-3.0, 0.0)]);
        geometry
            .points_mut()
            .insert(names::ID, AttributeArray::I32(vec![20, 21]))
            .unwrap();
        geometry
            .instances_mut()
            .insert(
                names::P,
                AttributeArray::Vec2(vec![Vec2(41.0, 0.0), Vec2(-17.0, 0.0)]),
            )
            .unwrap();
        geometry
            .instances_mut()
            .insert(names::ID, AttributeArray::I32(vec![30, 31]))
            .unwrap();
        let geometry = Arc::new(geometry);
        let ids = |geometry: &Geometry, domain: Domain| {
            geometry
                .attribute_set(domain)
                .get(names::ID)
                .unwrap()
                .as_i32(names::ID)
                .unwrap()
                .to_vec()
        };

        let by_point = eval_sort(
            &[("domain", ParameterValue::String("point".into()))],
            geometry.clone(),
            None,
        )
        .unwrap();
        assert_eq!(ids(&by_point, Domain::Point), [21, 20]);
        assert_eq!(
            ids(&by_point, Domain::Instance),
            [30, 31],
            "a point sort leaves the instances where they were"
        );

        let by_instance = eval_sort(
            &[("domain", ParameterValue::String("instance".into()))],
            geometry,
            None,
        )
        .unwrap();
        assert_eq!(ids(&by_instance, Domain::Instance), [31, 30]);
        assert_eq!(
            ids(&by_instance, Domain::Point),
            [20, 21],
            "an instance sort leaves the points where they were"
        );
    }

    /// `random` reads `seed`, so two seeds give two orders and one seed
    /// repeats.
    #[test]
    fn the_random_sort_mode_reads_the_seed_parameter() {
        let sorted = |seed: i32| {
            sorted_ids(
                &eval_sort(
                    &[
                        ("mode", ParameterValue::String("random".into())),
                        ("seed", ParameterValue::Int(seed)),
                    ],
                    scrambled_points(),
                    None,
                )
                .unwrap(),
            )
        };
        assert_eq!(sorted(4321), sorted(4321));
        assert_ne!(sorted(4321), sorted(1234));
    }

    /// `along_path` reads input 1, and says so when nothing is wired to it —
    /// an order along a curve with no curve is not a silent identity.
    #[test]
    fn the_along_path_mode_requires_the_path_input() {
        // 50 units long, and angled so that the projected arc lengths of the
        // four points are 1, 11.4, 22.6 and 41 — no tie, and neither the x
        // nor the y order.
        let mut path = Geometry::from_points(vec![Vec2(0.0, 0.0), Vec2(40.0, 30.0)]);
        path.push_primitive(Primitive::Path {
            verts: 0..2,
            closed: false,
        });
        let params = [("mode", ParameterValue::String("along_path".into()))];

        let wired = eval_sort(&params, scrambled_points(), Some(Arc::new(path))).unwrap();
        assert_eq!(sorted_ids(&wired), [12, 11, 10, 13]);

        let error = eval_sort(&params, scrambled_points(), None).expect_err("no path is wired");
        assert!(
            format!("{error:#}").contains("along_path"),
            "unexpected error: {error:#}"
        );
    }

    /// The stagger case the sort exists for: `field.attribute("index")` reads
    /// the storage slot, so reordering the points changes which point gets
    /// which value — the same graph, a different animation order.
    #[test]
    fn sorting_changes_the_order_a_field_reads_index_in() {
        let staggered = |sort_mode: Option<&str>| {
            let source =
                Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY);
            let sort_node = Node::new(NodeId::new(2), "geometry.sort")
                .with_input("geometry", &[DataTypeId::GEOMETRY])
                .with_input("path", &[DataTypeId::GEOMETRY])
                .with_output("geometry", DataTypeId::GEOMETRY)
                .with_param(
                    "mode",
                    ParameterValue::String(sort_mode.unwrap_or("x").into()),
                );
            let field = Node::new(NodeId::new(3), "field.attribute")
                .with_output("field", DataTypeId::FIELD)
                .with_param("name", ParameterValue::String(names::INDEX.into()))
                .with_param("component", ParameterValue::String("x".into()));
            let apply = Node::new(NodeId::new(4), "field.apply")
                .with_input("geometry", &[DataTypeId::GEOMETRY])
                .with_input("field", &[DataTypeId::FIELD])
                .with_output("geometry", DataTypeId::GEOMETRY)
                .with_param("domain", ParameterValue::String("point".into()))
                .with_param("target", ParameterValue::String(names::PSCALE.into()))
                .with_param("combine", ParameterValue::String("set".into()));

            let mut graph = Graph::new()
                .add_node(source)
                .unwrap()
                .add_node(sort_node)
                .unwrap()
                .add_node(field)
                .unwrap()
                .add_node(apply)
                .unwrap();
            // With no sort in the chain the geometry reaches `apply` straight
            // from the source, which is the comparison the test is making.
            let (upstream, edges) = match sort_mode {
                Some(_) => (NodeId::new(2), vec![(1, NodeId::new(1), NodeId::new(2), 0)]),
                None => (NodeId::new(1), Vec::new()),
            };
            for (edge, from, to, port) in edges {
                graph = graph
                    .add_edge(
                        EdgeId::new(edge),
                        from,
                        OutputPortIndex(0),
                        to,
                        InputPortIndex(port),
                    )
                    .unwrap();
            }
            graph = graph
                .add_edge(
                    EdgeId::new(10),
                    upstream,
                    OutputPortIndex(0),
                    NodeId::new(4),
                    InputPortIndex(0),
                )
                .unwrap()
                .add_edge(
                    EdgeId::new(11),
                    NodeId::new(3),
                    OutputPortIndex(0),
                    NodeId::new(4),
                    InputPortIndex(1),
                )
                .unwrap();

            let mut ev = Evaluator::new();
            ev.register(NodeId::new(1), Arc::new(Fixed(scrambled_points())));
            ev.register(NodeId::new(2), Arc::new(GeometrySortProcessor));
            ev.register(
                NodeId::new(3),
                Arc::new(crate::field::AttributeFieldProcessor::from_node(
                    &Node::new(NodeId::new(3), "field.attribute"),
                )),
            );
            ev.register(
                NodeId::new(4),
                Arc::new(crate::field::ApplyFieldProcessor::from_node(&Node::new(
                    NodeId::new(4),
                    "field.apply",
                ))),
            );
            let output = ev.evaluate(&graph, NodeId::new(4), &ctx()).unwrap();
            let geometry = output.downcast_ref::<Geometry>().unwrap();
            let scales = geometry
                .points()
                .get(names::PSCALE)
                .unwrap()
                .as_f32(names::PSCALE)
                .unwrap()
                .to_vec();
            // Read back per `id`, so the two chains are compared by point
            // identity rather than by storage slot.
            let mut paired: Vec<(i32, f32)> =
                sorted_ids(geometry).into_iter().zip(scales).collect();
            paired.sort_by_key(|(id, _)| *id);
            paired
        };

        // Without a sort, `index` is creation order: id 10 is first.
        assert_eq!(
            staggered(None),
            [(10, 0.0), (11, 1.0), (12, 2.0), (13, 3.0)]
        );
        // Sorted by x, the leftmost point (id 11) leads instead.
        assert_eq!(
            staggered(Some("x")),
            [(10, 2.0), (11, 0.0), (12, 1.0), (13, 3.0)]
        );
    }

    // -----------------------------------------------------------------------
    // geometry.switch / geometry.null
    // -----------------------------------------------------------------------

    /// Geometry with `n` points, so which input was picked reads off the count.
    fn n_points(n: usize) -> Arc<Geometry> {
        Arc::new(Geometry::from_points(vec![Vec2(0.0, 0.0); n]))
    }

    /// Runs `geometry.switch` with one source per entry of `sources` (`None`
    /// leaves that slot unconnected) and returns the node's output.
    fn eval_switch(index: i32, sources: &[Option<Arc<Geometry>>]) -> Arc<dyn NodeData> {
        let mut node = Node::new(NodeId::new(100), "geometry.switch")
            .with_output("output", DataTypeId::GEOMETRY)
            .with_param("index", ParameterValue::Int(index));
        for i in 0..sources.len() {
            node = node.with_input(format!("geometry_{i}"), &[DataTypeId::GEOMETRY]);
        }
        let mut graph = Graph::new();
        let mut ev = Evaluator::new();
        let mut edges = Vec::new();
        for (i, source) in sources.iter().enumerate() {
            if let Some(geo) = source {
                let id = NodeId::new(i as u64 + 1);
                graph = graph
                    .add_node(Node::new(id, "test.source").with_output("out", DataTypeId::GEOMETRY))
                    .unwrap();
                ev.register(id, Arc::new(Fixed(geo.clone())));
                edges.push((i, id));
            }
        }
        graph = graph.add_node(node).unwrap();
        for (slot, from) in edges {
            graph = graph
                .add_edge(
                    EdgeId::new(slot as u64 + 1),
                    from,
                    OutputPortIndex(0),
                    NodeId::new(100),
                    InputPortIndex(slot as u32),
                )
                .unwrap();
        }
        ev.register(NodeId::new(100), Arc::new(GeometrySwitchProcessor));
        ev.evaluate(&graph, NodeId::new(100), &ctx()).unwrap()
    }

    #[test]
    fn switch_picks_the_indexed_input_and_clamps_out_of_range() {
        let sources = [Some(n_points(1)), Some(n_points(2)), Some(n_points(3))];
        let picked = |index| as_geometry(&eval_switch(index, &sources)).point_count();
        assert_eq!(picked(0), 1);
        assert_eq!(picked(1), 2);
        assert_eq!(picked(2), 3);
        assert_eq!(picked(99), 3, "past the end clamps to the last input");
        assert_eq!(picked(-4), 1, "negative clamps to the first input");
    }

    #[test]
    fn switch_clamps_to_the_last_connected_input_and_shares_it() {
        let a = n_points(1);
        let b = n_points(2);
        // Slot 2 is the empty trailing slot a fresh variadic group leaves.
        let out = eval_switch(5, &[Some(a), Some(b.clone()), None]);
        assert!(std::ptr::eq(as_geometry(&out), b.as_ref()));
        // Nothing connected is an empty geometry, not an error.
        assert_eq!(as_geometry(&eval_switch(0, &[None])).point_count(), 0);
    }

    #[test]
    fn null_returns_the_input_arc_without_copying() {
        let input: Arc<dyn NodeData> = n_points(3);
        let node = Node::new(NodeId::new(1), "geometry.null")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        let mut scope = Evaluator::new();
        let out = GeometryNullProcessor
            .process(
                &node,
                &ctx(),
                &[Some(input.clone())],
                &ResolvedParams::default(),
                &mut scope,
            )
            .unwrap();
        assert!(Arc::ptr_eq(&out, &input));
    }

    // -----------------------------------------------------------------------
    // geometry.blast
    // -----------------------------------------------------------------------

    /// Runs `geometry.blast` with `params` over `geo`.
    fn eval_blast(params: &[(&str, ParameterValue)], geo: Arc<Geometry>) -> Geometry {
        let mut node = Node::new(NodeId::new(2), "geometry.blast")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(geo)));
        ev.register(NodeId::new(2), Arc::new(GeometryBlastProcessor));
        let output = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
        output.downcast_ref::<Geometry>().unwrap().clone()
    }

    /// Four points, a Bool `doomed` on the points and another on the instances,
    /// the two flagging different rows so the `domain` parameter shows.
    fn blast_input() -> Arc<Geometry> {
        let mut geometry = Geometry::from_points(vec![Vec2(0.0, 0.0); 4]);
        geometry
            .points_mut()
            .insert(
                "doomed",
                AttributeArray::Bool(vec![true, false, false, false]),
            )
            .unwrap();
        geometry
            .instances_mut()
            .insert(names::P, AttributeArray::Vec2(vec![Vec2(0.0, 0.0); 3]))
            .unwrap();
        geometry
            .instances_mut()
            .insert("doomed", AttributeArray::Bool(vec![true, true, false]))
            .unwrap();
        Arc::new(geometry)
    }

    fn text(value: &str) -> ParameterValue {
        ParameterValue::String(value.into())
    }

    /// `domain`, `group` and `invert` each change the outcome, and an unset
    /// or unresolvable group deletes nothing rather than everything.
    #[test]
    fn every_blast_parameter_reaches_the_operation() {
        let counts = |params: &[(&str, ParameterValue)]| {
            let out = eval_blast(params, blast_input());
            (out.point_count(), out.instance_count())
        };
        assert_eq!(counts(&[("group", text("doomed"))]), (3, 3), "point domain");
        assert_eq!(
            counts(&[("group", text("doomed")), ("domain", text("instance"))]),
            (4, 1)
        );
        assert_eq!(
            counts(&[
                ("group", text("doomed")),
                ("invert", ParameterValue::Bool(true))
            ]),
            (1, 3)
        );
        assert_eq!(counts(&[]), (4, 3), "no group, no deletion");
        assert_eq!(counts(&[("group", text("missing"))]), (4, 3));
    }

    #[test]
    fn blast_primitive_removes_unused_points_when_enabled() {
        let mut geo = Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(1.0, 0.0),
            Vec2(1.0, 1.0),
            Vec2(10.0, 10.0),
            Vec2(11.0, 10.0),
            Vec2(11.0, 11.0),
            Vec2(99.0, 99.0), // unreferenced loose point — must survive
        ]);
        geo.push_primitive(Primitive::Path {
            verts: 0..3,
            closed: true,
        });
        geo.push_primitive(Primitive::Path {
            verts: 3..6,
            closed: true,
        });
        geo.primitive_attrs_mut()
            .insert("doomed", AttributeArray::Bool(vec![true, false]))
            .unwrap();
        let geo = Arc::new(geo);

        let cleaned = eval_blast(
            &[
                ("domain", text("primitive")),
                ("group", text("doomed")),
                ("remove_unused_points", ParameterValue::Bool(true)),
            ],
            geo.clone(),
        );
        assert_eq!(cleaned.primitive_count(), 1);
        assert_eq!(cleaned.point_count(), 4); // 3 kept-primitive + 1 loose point
        assert_eq!(
            cleaned.primitives(),
            &[Primitive::Path {
                verts: 0..3,
                closed: true,
            }]
        );

        let kept = eval_blast(
            &[
                ("domain", text("primitive")),
                ("group", text("doomed")),
                ("remove_unused_points", ParameterValue::Bool(false)),
            ],
            geo,
        );
        assert_eq!(kept.primitive_count(), 1);
        assert_eq!(kept.point_count(), 7);
    }

    #[test]
    fn blast_gives_the_same_result_on_every_evaluation() {
        let params = [("group", text("doomed"))];
        let (a, b) = (
            eval_blast(&params, blast_input()),
            eval_blast(&params, blast_input()),
        );
        assert_eq!(a.point_count(), b.point_count());
        for (name, column) in a.points().iter() {
            assert_eq!(Some(column), b.points().get(name), "{name}");
        }
    }

    // -----------------------------------------------------------------------
    // geometry.resample
    // -----------------------------------------------------------------------

    /// Runs `geometry.resample` with `params` over a straight 10-long path.
    fn eval_resample(params: &[(&str, ParameterValue)]) -> Geometry {
        let mut geometry = Geometry::from_points(vec![Vec2(0.0, 0.0), Vec2(10.0, 0.0)]);
        geometry.push_primitive(Primitive::Path {
            verts: 0..2,
            closed: false,
        });
        let mut node = Node::new(NodeId::new(2), "geometry.resample")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(Arc::new(geometry))));
        ev.register(NodeId::new(2), Arc::new(GeometryResampleProcessor));
        let output = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
        output.downcast_ref::<Geometry>().unwrap().clone()
    }

    #[test]
    fn resample_parameters_pick_the_spacing() {
        let count = |params: &[(&str, ParameterValue)]| eval_resample(params).point_count();
        assert_eq!(count(&[("length", ParameterValue::Float(2.0))]), 6);
        assert_eq!(count(&[("segments", ParameterValue::Int(4))]), 5);
        assert_eq!(
            count(&[
                ("length", ParameterValue::Float(5.0)),
                ("segments", ParameterValue::Int(40)),
            ]),
            3,
            "length wins over segments when positive"
        );
        assert_eq!(count(&[]), 17, "the default is 16 segments");
        assert_eq!(
            count(&[("segments", ParameterValue::Int(-3))]),
            2,
            "at least one segment"
        );
    }

    // -----------------------------------------------------------------------
    // geometry.measure
    // -----------------------------------------------------------------------

    /// Runs `geometry.measure` with `params` over a 4x3 rectangle.
    fn eval_measure(params: &[(&str, ParameterValue)]) -> Geometry {
        let mut geometry = Geometry::from_points(vec![
            Vec2(0.0, 0.0),
            Vec2(4.0, 0.0),
            Vec2(4.0, 3.0),
            Vec2(0.0, 3.0),
        ]);
        geometry.push_primitive(Primitive::Path {
            verts: 0..4,
            closed: true,
        });
        let mut node = Node::new(NodeId::new(2), "geometry.measure")
            .with_input("geometry", &[DataTypeId::GEOMETRY])
            .with_output("output", DataTypeId::GEOMETRY);
        for (key, value) in params {
            node = node.with_param(*key, value.clone());
        }
        let graph = Graph::new()
            .add_node(
                Node::new(NodeId::new(1), "test.source").with_output("out", DataTypeId::GEOMETRY),
            )
            .unwrap()
            .add_node(node)
            .unwrap()
            .add_edge(
                EdgeId::new(1),
                NodeId::new(1),
                OutputPortIndex(0),
                NodeId::new(2),
                InputPortIndex(0),
            )
            .unwrap();
        let mut ev = Evaluator::new();
        ev.register(NodeId::new(1), Arc::new(Fixed(Arc::new(geometry))));
        ev.register(NodeId::new(2), Arc::new(GeometryMeasureProcessor));
        let output = ev.evaluate(&graph, NodeId::new(2), &ctx()).unwrap();
        output.downcast_ref::<Geometry>().unwrap().clone()
    }

    /// Every `measure` string the template offers reaches its own quantity on
    /// its own domain, and an unknown one falls back to `perimeter`.
    #[test]
    fn every_measure_parameter_reaches_its_quantity() {
        let measure_of = |value: &str| vec![("measure", text(value))];
        let primitive_f32 = |g: &Geometry, name: &str| {
            g.primitive_attrs()
                .get(name)
                .unwrap()
                .as_f32(name)
                .unwrap()
                .to_vec()
        };
        let out = eval_measure(&measure_of("perimeter"));
        assert_eq!(primitive_f32(&out, "perimeter"), [14.0]);
        let out = eval_measure(&measure_of("area"));
        assert_eq!(primitive_f32(&out, "area"), [12.0]);
        let out = eval_measure(&measure_of("segment_length"));
        assert_eq!(
            out.points()
                .get("segment_length")
                .unwrap()
                .as_f32("segment_length")
                .unwrap(),
            [4.0, 3.0, 4.0, 3.0]
        );
        let out = eval_measure(&measure_of("curvature"));
        assert_eq!(out.points().get("curvature").unwrap().len(), 4);
        let out = eval_measure(&measure_of("bounds"));
        assert_eq!(
            out.detail()
                .get("bounds")
                .unwrap()
                .as_vec4("bounds")
                .unwrap(),
            [ravel_core::types::Vec4(0.0, 0.0, 4.0, 3.0)]
        );
        let out = eval_measure(&measure_of("size"));
        assert_eq!(
            out.primitive_attrs()
                .get("size")
                .unwrap()
                .as_vec2("size")
                .unwrap(),
            [Vec2(4.0, 3.0)]
        );
        // Unknown falls back; `name` renames.
        let out = eval_measure(&measure_of("sideways"));
        assert_eq!(primitive_f32(&out, "perimeter"), [14.0]);
        let out = eval_measure(&[("measure", text("area")), ("name", text("a"))]);
        assert_eq!(primitive_f32(&out, "a"), [12.0]);
    }

    // -----------------------------------------------------------------------
    // geometry.transform: the `group` element scope
    // -----------------------------------------------------------------------

    fn warnings_from(f: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Sink(Arc<std::sync::Mutex<Vec<u8>>>);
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
        let sink = Sink::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(sink.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        String::from_utf8(sink.0.lock().unwrap().clone()).unwrap()
    }

    fn group_param(name: &str) -> (&'static str, ParameterValue) {
        ("group", ParameterValue::String(name.into()))
    }

    fn point_bits(g: &Geometry) -> Vec<(u32, u32)> {
        g.points()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap()
            .iter()
            .map(|p| (p.0.to_bits(), p.1.to_bits()))
            .collect()
    }

    fn grouped_points() -> Geometry {
        let mut g = Geometry::from_points(vec![Vec2(0.0, 0.0), Vec2(10.0, 0.0), Vec2(100.0, 0.0)]);
        g.points_mut()
            .insert(
                names::OUT_TAN,
                AttributeArray::Vec2(vec![Vec2(4.0, 1.0); 3]),
            )
            .unwrap();
        g.points_mut()
            .insert("pick", AttributeArray::Bool(vec![true, true, false]))
            .unwrap();
        g.points_mut()
            .insert("not_bool", AttributeArray::F32(vec![1.0; 3]))
            .unwrap();
        g
    }

    #[test]
    fn transform_group_moves_only_flagged_points_and_keeps_the_rest_bit_exact() {
        let input = grouped_points();
        let out = transformed(
            &[
                ("translate", ParameterValue::vec3(7.0, 3.0, 0.0)),
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("use_centroid", ParameterValue::Bool(false)),
                group_param("pick"),
            ],
            input.clone(),
        );
        let (before, after) = (point_bits(&input), point_bits(&out));
        assert_ne!(after[0], before[0]);
        assert_ne!(after[1], before[1]);
        assert_eq!(after[2], before[2], "point outside the group is bit-exact");
        let tangents = |g: &Geometry| {
            g.points()
                .get(names::OUT_TAN)
                .unwrap()
                .as_vec2(names::OUT_TAN)
                .unwrap()
                .to_vec()
        };
        assert_ne!(
            tangents(&out)[0],
            tangents(&input)[0],
            "flagged tangent turns"
        );
        assert_eq!(tangents(&out)[2], tangents(&input)[2]);
    }

    #[test]
    fn transform_group_pivots_on_the_flagged_elements() {
        // Flagged points span x = 0..10, so the centroid is 5. Scale 2 about
        // it gives -5 and 15; whole-geometry centroid (50) would not.
        let out = transformed(
            &[
                ("scale", ParameterValue::vec3(2.0, 2.0, 1.0)),
                group_param("pick"),
            ],
            grouped_points(),
        );
        let p = out
            .points()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap();
        assert_eq!((p[0].0, p[1].0, p[2].0), (-5.0, 15.0, 100.0));
    }

    #[test]
    fn transform_group_resolves_instances_on_their_own_column() {
        let mut g = Geometry::new();
        g.instances_mut()
            .insert(
                names::P,
                AttributeArray::Vec2(vec![Vec2(0.0, 0.0), Vec2(10.0, 0.0)]),
            )
            .unwrap();
        g.instances_mut()
            .insert(names::ROT, AttributeArray::F32(vec![0.25, 0.5]))
            .unwrap();
        g.instances_mut()
            .insert("pick", AttributeArray::Bool(vec![false, true]))
            .unwrap();
        let out = transformed(
            &[
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("use_centroid", ParameterValue::Bool(false)),
                group_param("pick"),
            ],
            g.clone(),
        );
        let bits = |g: &Geometry, name: &str| -> Vec<u32> {
            g.instances()
                .get(name)
                .unwrap()
                .as_f32(name)
                .unwrap()
                .iter()
                .map(|v| v.to_bits())
                .collect()
        };
        assert_eq!(bits(&out, names::ROT)[0], bits(&g, names::ROT)[0]);
        assert_ne!(bits(&out, names::ROT)[1], bits(&g, names::ROT)[1]);
        let p = out
            .instances()
            .get(names::P)
            .unwrap()
            .as_vec2(names::P)
            .unwrap();
        assert_eq!(p[0], Vec2(0.0, 0.0));
        assert_ne!(p[1], Vec2(10.0, 0.0));
    }

    #[test]
    fn transform_unusable_group_falls_back_to_every_element_and_warns() {
        let params = |group: Option<&str>| {
            let mut v = vec![
                ("translate", ParameterValue::vec3(7.0, 3.0, 0.0)),
                ("use_centroid", ParameterValue::Bool(false)),
            ];
            v.extend(group.map(group_param));
            v
        };
        let everything = point_bits(&transformed(&params(None), grouped_points()));
        for name in ["typo", "not_bool"] {
            let mut moved = Vec::new();
            let logged = warnings_from(|| {
                moved = point_bits(&transformed(&params(Some(name)), grouped_points()));
            });
            assert_eq!(moved, everything, "{name}");
            assert!(logged.contains(name), "{name}: {logged}");
        }
        // An empty name is no group at all and says nothing.
        let logged = warnings_from(|| {
            assert_eq!(
                point_bits(&transformed(&params(Some("")), grouped_points())),
                everything
            );
        });
        assert!(logged.is_empty(), "{logged}");
    }

    // ----- normals and 3D instances ------------------------------------------

    use ravel_core::types::Vec4;
    use ravel_geometry::{InstanceColumns3, expand_instances};

    fn near3(a: Vec3, b: Vec3) {
        assert!(
            (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4 && (a.2 - b.2).abs() < 1e-4,
            "{a:?} != {b:?}"
        );
    }

    /// A one-triangle mesh whose three points all carry normal `n`.
    fn mesh_with_normal(n: Vec3) -> Geometry {
        let mut geo = Geometry::from_points3(vec![
            Vec3(1.0, 0.0, 0.0),
            Vec3(0.0, 1.0, 0.0),
            Vec3(0.0, 0.0, 1.0),
        ]);
        geo.points_mut()
            .insert(names::N, AttributeArray::Vec3(vec![n; 3]))
            .unwrap();
        geo.push_mesh(0..3, &[0, 1, 2]);
        geo
    }

    fn normals_of(geo: &Geometry) -> Vec<Vec3> {
        geo.points()
            .get(names::N)
            .unwrap()
            .as_vec3(names::N)
            .unwrap()
            .to_vec()
    }

    fn pivot_at_origin(
        extra: &[(&'static str, ParameterValue)],
    ) -> Vec<(&'static str, ParameterValue)> {
        let mut params = vec![("use_centroid", ParameterValue::Bool(false))];
        params.extend(extra.iter().cloned());
        params
    }

    /// Hand-worked quarter turns: Z takes x to y, X takes y to z, Y takes z to
    /// x; and the combined ZYX order `(90, 0, 90)` is Z first, then X, so
    /// `(1, 0, 0) → (0, 1, 0) → (0, 0, 1)`.
    #[test]
    fn rotating_a_mesh_rotates_its_normals() {
        let turned = |euler: [f32; 3], n: Vec3| {
            let out = transformed(
                &pivot_at_origin(&[(
                    "rotation",
                    ParameterValue::vec3(euler[0], euler[1], euler[2]),
                )]),
                mesh_with_normal(n),
            );
            normals_of(&out)[0]
        };
        near3(
            turned([0.0, 0.0, 90.0], Vec3(1.0, 0.0, 0.0)),
            Vec3(0.0, 1.0, 0.0),
        );
        near3(
            turned([90.0, 0.0, 0.0], Vec3(0.0, 1.0, 0.0)),
            Vec3(0.0, 0.0, 1.0),
        );
        near3(
            turned([0.0, 90.0, 0.0], Vec3(0.0, 0.0, 1.0)),
            Vec3(1.0, 0.0, 0.0),
        );
        near3(
            turned([90.0, 0.0, 90.0], Vec3(1.0, 0.0, 0.0)),
            Vec3(0.0, 0.0, 1.0),
        );
    }

    /// A non-uniform scale takes the inverse transpose, not the scaled vector:
    /// the 45° normal under `x · 2` is `(1/2, 1, 0)` normalised, which is
    /// `(0.4472, 0.8944, 0)`; scaling the vector itself would give
    /// `(0.894, 0.447, 0)`, the wrong way round.
    #[test]
    fn a_non_uniform_scale_gives_the_inverse_transpose_normal() {
        let d = 0.5_f32.sqrt();
        let out = transformed(
            &pivot_at_origin(&[("scale", ParameterValue::vec3(2.0, 1.0, 1.0))]),
            mesh_with_normal(Vec3(d, d, 0.0)),
        );
        for n in normals_of(&out) {
            near3(n, Vec3(0.447_213_6, 0.894_427_2, 0.0));
        }
        // And it really is perpendicular to the scaled surface: the edge
        // (1,0,0) → (0,1,0) becomes (2,0,0) → (0,1,0), direction (−2, 1, 0).
        let n = normals_of(&out)[0];
        assert!((n.0 * -2.0 + n.1 * 1.0).abs() < 1e-5);
    }

    /// A mirror keeps the normal pointing out of the solid and reverses the
    /// winding so the corners still agree: `x → −x` sends `(1, 0, 0)` to
    /// `(−1, 0, 0)` and `[0, 1, 2]` to `[0, 2, 1]`. Two mirrors are a
    /// rotation and leave the winding alone.
    #[test]
    fn a_mirror_flips_the_winding_and_reflects_the_normal() {
        let out = transformed(
            &pivot_at_origin(&[("scale", ParameterValue::vec3(-1.0, 1.0, 1.0))]),
            mesh_with_normal(Vec3(1.0, 0.0, 0.0)),
        );
        near3(normals_of(&out)[0], Vec3(-1.0, 0.0, 0.0));
        assert_eq!(out.indices(), &[0, 2, 1]);

        let twice = transformed(
            &pivot_at_origin(&[("scale", ParameterValue::vec3(-1.0, -1.0, 1.0))]),
            mesh_with_normal(Vec3(1.0, 0.0, 0.0)),
        );
        near3(normals_of(&twice)[0], Vec3(-1.0, 0.0, 0.0));
        assert_eq!(twice.indices(), &[0, 1, 2]);
    }

    /// Geometry without normals gains none, and a planar `P` is untouched by
    /// the normal handling (it has no `N`).
    #[test]
    fn geometry_without_normals_gets_no_normal_column() {
        let out = transformed(
            &pivot_at_origin(&[("scale", ParameterValue::vec3(2.0, 1.0, 1.0))]),
            spatial_geometry(),
        );
        assert!(out.points().get(names::N).is_none());
    }

    fn instanced(orient: Option<Vec4>, scale3: Option<Vec3>) -> Geometry {
        let mut host = Geometry::new();
        let set = host.instances_mut();
        set.insert(names::P, AttributeArray::Vec3(vec![Vec3(5.0, -2.0, 3.0)]))
            .unwrap();
        if let Some(q) = orient {
            set.insert(names::ORIENT, AttributeArray::Vec4(vec![q]))
                .unwrap();
        }
        if let Some(v) = scale3 {
            set.insert(names::SCALE3, AttributeArray::Vec3(vec![v]))
                .unwrap();
        }
        host.set_instance_source(Some(Arc::new(mesh_with_normal(Vec3(0.3, 0.5, 0.8)))));
        host
    }

    fn quarter_about_y() -> Vec4 {
        let h = std::f32::consts::FRAC_PI_4;
        Vec4(0.0, h.sin(), 0.0, h.cos())
    }

    /// Transforming the instancing geometry and then expanding it gives the
    /// same points and normals as expanding and then transforming — the
    /// definition of composing the node's transform into the placement. Once
    /// with a uniform scale over a turned instance, once with a non-uniform
    /// one over an unturned instance.
    #[test]
    fn transforming_instances_commutes_with_expanding_them() {
        let cases = [
            (
                instanced(Some(quarter_about_y()), Some(Vec3(2.0, 3.0, 4.0))),
                vec![
                    ("rotation", ParameterValue::vec3(30.0, 50.0, 70.0)),
                    ("scale", ParameterValue::vec3(1.5, 1.5, 1.5)),
                    ("translate", ParameterValue::vec3(1.0, 2.0, 3.0)),
                ],
            ),
            (
                instanced(None, Some(Vec3(2.0, 3.0, 4.0))),
                vec![
                    ("rotation", ParameterValue::vec3(30.0, 50.0, 70.0)),
                    ("scale", ParameterValue::vec3(1.0, 2.0, 3.0)),
                    ("translate", ParameterValue::vec3(-4.0, 0.5, 2.0)),
                ],
            ),
            (
                instanced(Some(quarter_about_y()), None),
                vec![("scale", ParameterValue::vec3(-1.0, -1.0, -1.0))],
            ),
        ];
        for (host, extra) in cases {
            let params = pivot_at_origin(&extra);
            let first = expand_instances(&transformed(&params, host.clone())).unwrap();
            let second = transformed(&params, expand_instances(&host).unwrap());
            for (a, b) in point_positions3(&first)
                .iter()
                .zip(point_positions3(&second))
            {
                near3(*a, b);
            }
            for (a, b) in normals_of(&first).iter().zip(normals_of(&second)) {
                near3(*a, b);
            }
            assert_eq!(first.indices(), second.indices());
        }
    }

    /// The written columns, by hand: a quarter turn about Z lands in `orient`
    /// (`rot` is left alone), and a uniform 2 multiplies `scale3`.
    #[test]
    fn the_transform_composes_into_orient_and_scale3() {
        let out = transformed(
            &pivot_at_origin(&[
                ("rotation", ParameterValue::vec3(0.0, 0.0, 90.0)),
                ("scale", ParameterValue::vec3(2.0, 2.0, 2.0)),
            ]),
            instanced(None, Some(Vec3(1.0, 3.0, 1.0))),
        );
        assert!(out.instances().get(names::ROT).is_none());
        let placement = InstanceColumns3::of(out.instances())
            .unwrap()
            .placement(0, Vec3(0.0, 0.0, 0.0));
        // scale3 (1, 3, 1) · 2 = (2, 6, 2); then the quarter turn about Z.
        near3(placement.scale, Vec3(2.0, 6.0, 2.0));
        near3(
            placement.apply_vector(Vec3(1.0, 0.0, 0.0)),
            Vec3(0.0, 2.0, 0.0),
        );
    }

    /// A non-uniform scale over a turned instance has no representation
    /// without a shear column, so it is refused rather than approximated.
    #[test]
    fn a_non_uniform_scale_over_a_turned_instance_is_refused() {
        let mut params = ResolvedParams::default();
        params.set("use_centroid", ravel_core::eval::ResolvedValue::Bool(false));
        params.set(
            "scale",
            ravel_core::eval::ResolvedValue::Vec3([2.0, 1.0, 1.0]),
        );
        let error = apply_transform(&instanced(Some(quarter_about_y()), None), &params)
            .expect_err("a shear cannot be written");
        assert!(format!("{error:#}").contains("shear"), "{error:#}");
    }

    fn curved_path3() -> Geometry {
        let mut geo = Geometry::from_points3(vec![Vec3(1.0, 0.0, 2.0), Vec3(3.0, 0.0, 2.0)]);
        geo.points_mut()
            .insert(
                names::OUT_TAN,
                AttributeArray::Vec2(vec![Vec2(0.0, 1.0), Vec2(0.0, 0.0)]),
            )
            .unwrap();
        geo.push_primitive(Primitive::Path {
            verts: 0..2,
            closed: false,
        });
        geo
    }

    /// A 3D path with `Vec2` tangents keeps transforming them as 2D while the
    /// transform stays in the XY plane (turn about Z, xy scale, any z move) —
    /// `(0, 1)` turned 90° about Z is `(-1, 0)`, and an xy scale of 2 doubles
    /// it — and is refused when the turn would leave the plane.
    #[test]
    fn tangents_of_a_3d_path_follow_in_plane_transforms_and_refuse_the_rest() {
        let mut params = ResolvedParams::default();
        params.set("use_centroid", ravel_core::eval::ResolvedValue::Bool(false));
        params.set(
            "rotation",
            ravel_core::eval::ResolvedValue::Vec3([0.0, 0.0, 90.0]),
        );
        params.set(
            "scale",
            ravel_core::eval::ResolvedValue::Vec3([2.0, 2.0, 3.0]),
        );
        params.set(
            "translate",
            ravel_core::eval::ResolvedValue::Vec3([0.0, 0.0, 5.0]),
        );
        let out = apply_transform(&curved_path3(), &params)
            .unwrap()
            .into_owned();
        let tangent = out
            .points()
            .get(names::OUT_TAN)
            .unwrap()
            .as_vec2(names::OUT_TAN)
            .unwrap()[0];
        assert!(
            (tangent.0 + 2.0).abs() < 1e-5 && tangent.1.abs() < 1e-5,
            "{tangent:?}"
        );
        assert_eq!(point_positions3(&out)[0].2, 2.0 * 3.0 + 5.0);

        for euler in [[90.0, 0.0, 0.0], [0.0, 45.0, 0.0]] {
            let mut turned = ResolvedParams::default();
            turned.set("use_centroid", ravel_core::eval::ResolvedValue::Bool(false));
            turned.set("rotation", ravel_core::eval::ResolvedValue::Vec3(euler));
            let error = apply_transform(&curved_path3(), &turned)
                .expect_err("the curves would be left behind in XY");
            assert!(format!("{error:#}").contains("tangents"), "{error:#}");
        }
        // A straight 3D path (no tangents) turns freely.
        let mut straight = curved_path3();
        straight.points_mut().remove(names::OUT_TAN);
        let mut turned = ResolvedParams::default();
        turned.set(
            "rotation",
            ravel_core::eval::ResolvedValue::Vec3([90.0, 0.0, 0.0]),
        );
        assert!(apply_transform(&straight, &turned).is_ok());

        // Only selected points count: unselected curves do not move, so a
        // group that leaves them out turns freely, and one that takes them in
        // is refused.
        for (pick, refused) in [([false, false], false), ([true, false], true)] {
            let mut grouped = curved_path3();
            grouped
                .points_mut()
                .insert("pick", AttributeArray::Bool(pick.to_vec()))
                .unwrap();
            assert_eq!(
                apply_transform_in_group(&grouped, &turned, "pick").is_err(),
                refused,
                "{pick:?}"
            );
        }
    }
}
