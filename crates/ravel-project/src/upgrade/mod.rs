// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Format-version document upgrade passes for legacy `.ravprj` archives.
//!
//! Moving these version-gated rewrites here keeps `ravel-core` focused on the
//! current document model and keeps all historical persistence migrations inside
//! `ravel-project`.

pub mod asset_legacy;
mod asset_upgrade;
mod color_upgrade;
mod curve_upgrade;
mod layer_ref_upgrade;

pub use asset_legacy::{LegacyAssetKeys, deserialize_legacy_document};
pub use color_upgrade::{ColorMigrationNote, ColorMigrationReport, is_color_param};

use std::cell::RefCell;
use std::sync::Arc;

use ravel_core::composition::Document;
use ravel_core::id::CompId;
use ravel_core::registry::NodeRegistry;

/// Convert `.ravprj` v5 curve parameters stored as `"in:out,…"` strings into
/// `ParameterValue::Curve` across every graph and nested subnet.
pub fn upgrade_curve_params(document: Document) -> Document {
    document.map_graphs(curve_upgrade::upgrade_graph)
}

/// Convert `.ravprj` v12 `layer.ref` targets from `Int` to decimal `String`
/// `LayerId`s across every graph and nested subnet.
pub fn upgrade_layer_ref_targets(document: Document) -> Document {
    document.map_graphs(layer_ref_upgrade::upgrade_graph)
}

/// Point `.ravprj` v8 asset references at the minted [`ravel_core::id::AssetId`]
/// values recorded in `legacy` during deserialization.
pub fn upgrade_asset_references(document: Document, legacy: &LegacyAssetKeys) -> Document {
    asset_upgrade::upgrade(document, legacy)
}

/// Reinterpret authored sRGB colours as linear working-space values
/// (`.ravprj` v7 → v8). Not idempotent — gated on `source_version < 8`.
pub fn linearize_colors(
    document: Document,
    registry: &NodeRegistry,
) -> (Document, ColorMigrationReport) {
    let report = RefCell::new(ColorMigrationReport::default());
    let mut document =
        document.map_graphs(|graph| color_upgrade::upgrade_graph(graph, registry, &report));

    let comp_ids: Vec<CompId> = document.compositions.keys().copied().collect();
    for id in comp_ids {
        let Some(comp) = document.compositions.get(&id) else {
            continue;
        };
        let mut updated = (**comp).clone();
        updated.background_color = color_upgrade::linearize_color(updated.background_color);
        report.borrow_mut().converted += 3;
        document.compositions.insert(id, Arc::new(updated));
    }
    document.exposed_parameters = document
        .exposed_parameters
        .map_defaults(|value| match value {
            ravel_core::exposed::ExposedValue::Color(color) => {
                report.borrow_mut().converted += 3;
                ravel_core::exposed::ExposedValue::Color(color_upgrade::linearize_color(color))
            }
            other => other,
        });

    (document, report.into_inner())
}

/// Retype legacy `.ravprj` (< v17) `ExposedType::Color` declarations bound to
/// non-colour `Channel4` parameters (e.g. `constant` or `attribute.set` with
/// `type = "vec4"`) into `ExposedType::Vec4` (`SWEEP-5-17`, `LOW-APP-32`).
///
/// Only nodes whose template is present in `registry` are retyped so unknown
/// or plugin nodes whose colour declaration is unavailable keep their existing
/// contract untouched.
pub fn upgrade_exposed_vec4_declarations(
    mut document: Document,
    registry: &NodeRegistry,
) -> Document {
    fn find_node(
        graph: &ravel_core::graph::Graph,
        id: ravel_core::id::NodeId,
    ) -> Option<&ravel_core::graph::Node> {
        if let Some(node) = graph.node(id) {
            return Some(node);
        }
        for node in graph.nodes() {
            if let Some(sub) = node.subnet.as_deref()
                && let Some(found) = find_node(sub, id)
            {
                return Some(found);
            }
        }
        None
    }

    let mut retype_bindings: std::collections::HashSet<ravel_core::exposed::ExposedBinding> =
        std::collections::HashSet::new();
    for declaration in document.exposed_parameters.iter() {
        if declaration.value_type() != ravel_core::exposed::ExposedType::Color {
            continue;
        }
        let binding = declaration.binding();
        let node = document
            .compositions
            .values()
            .flat_map(|comp| comp.layers.iter())
            .find_map(|layer| find_node(&layer.network, binding.node));
        if let Some(node) = node
            && node.parameters.iter().any(|param| {
                param.key == binding.key
                    && matches!(param.value, ravel_core::graph::ParameterValue::Channel4(_))
            })
            && registry.get(&node.type_key).is_some()
            && !ravel_core::registry::is_color_parameter(registry, node, &binding.key)
        {
            retype_bindings.insert(binding.clone());
        }
    }

    if !retype_bindings.is_empty() {
        document.exposed_parameters = document
            .exposed_parameters
            .retype_color_to_vec4_where(|binding| retype_bindings.contains(binding));
    }
    document
}
