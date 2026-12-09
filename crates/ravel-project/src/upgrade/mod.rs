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
