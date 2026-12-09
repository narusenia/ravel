// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Unified node template and processor factory registries (`PLUG-1` / `OVERHAUL-1-01`).
//!
//! Built-in nodes and plugins register through the exact same API:
//! - [`NodeCatalog`] pairs each [`NodeTemplate`] (the shape shown in the UI and
//!   validated by the graph) with its [`ProcessorFactory`] (the runtime
//!   implementation) in a single registration call, preventing template/processor
//!   drift (`MED-CORE-09`).
//! - [`ProcessorRegistry`] maps `type_key` (and synthetic prefixes such as
//!   `comp.merge.*` / `comp.matte.*`) to [`ProcessorFactory`] closures and wraps
//!   transform-section nodes automatically.

use crate::field::GpuFieldBackend;
use crate::transform_section;
use ravel_core::eval::NodeProcessor;
use ravel_core::graph::Node;
use ravel_core::registry::{NodeRegistry, NodeTemplate};
use ravel_gpu::{GpuContext, ShaderManager, TexturePool};
use ravel_media::frame_cache::MediaFrameCache;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Error returned when [`ProcessorRegistry::build`] is asked to construct a
/// processor for a `type_key` that neither a built-in nor a plugin registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownNodeType {
    pub type_key: String,
}

impl std::fmt::Display for UnknownNodeType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown node type: {}", self.type_key)
    }
}

impl std::error::Error for UnknownNodeType {}

/// Shared runtime services available when constructing a [`NodeProcessor`].
pub struct ProcessorServices<'a> {
    pub ctx: &'a GpuContext,
    pub shaders: &'a mut ShaderManager,
    pub pool: &'a Arc<Mutex<TexturePool>>,
    pub fields: Option<&'a Arc<GpuFieldBackend>>,
    pub media_frames: &'a MediaFrameCache,
}

/// Factory closure that builds a [`NodeProcessor`] for a [`Node`].
///
/// Returning `None` indicates that the node's `type_key` matched a prefix rule
/// (e.g. an invalid `comp.matte.<unknown>` suffix) whose variant is unknown.
pub type ProcessorFactory =
    Arc<dyn Fn(&Node, &mut ProcessorServices<'_>) -> Option<Arc<dyn NodeProcessor>> + Send + Sync>;

/// Declarative single-site definition of a node type (template + processor).
///
/// Implementing this trait lets a node module declare its template and its
/// processor constructor side-by-side and register both through
/// [`NodeCatalog::register_node`].
pub trait BuiltinNode: Send + Sync + 'static {
    const TYPE_KEY: &'static str;

    fn template() -> NodeTemplate;

    fn build_processor(node: &Node, services: &mut ProcessorServices<'_>)
    -> Arc<dyn NodeProcessor>;
}

/// Registry mapping node `type_key`s to [`ProcessorFactory`] constructors.
///
/// Built-ins and plugins share this registry (`PLUG-1`): built-in factories are
/// registered at startup via [`crate::builtin::register_builtin_catalog`], and
/// plugins register additional entries with [`Self::register`].
#[derive(Clone, Default)]
pub struct ProcessorRegistry {
    exact: HashMap<String, ProcessorFactory>,
    prefixes: Vec<(String, ProcessorFactory)>,
}

impl std::fmt::Debug for ProcessorRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessorRegistry")
            .field("exact_count", &self.exact.len())
            .field("prefix_count", &self.prefixes.len())
            .finish()
    }
}

impl ProcessorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a registry populated with all built-in node processors.
    pub fn with_builtins() -> Self {
        crate::builtin::builtin_catalog().processors().clone()
    }

    /// Register an exact `type_key` → processor factory mapping.
    pub fn register(
        &mut self,
        type_key: impl Into<String>,
        factory: impl Fn(&Node, &mut ProcessorServices<'_>) -> Arc<dyn NodeProcessor>
        + Send
        + Sync
        + 'static,
    ) {
        self.exact.insert(
            type_key.into(),
            Arc::new(move |node, services| Some(factory(node, services))),
        );
    }

    /// Register a fallible exact `type_key` → processor factory mapping.
    pub fn register_opt(&mut self, type_key: impl Into<String>, factory: ProcessorFactory) {
        self.exact.insert(type_key.into(), factory);
    }

    /// Register a prefix rule (e.g. `"comp.merge."`, `"comp.matte."`).
    pub fn register_prefix(&mut self, prefix: impl Into<String>, factory: ProcessorFactory) {
        self.prefixes.push((prefix.into(), factory));
    }

    /// Register a declarative [`BuiltinNode`] processor.
    pub fn register_node<N: BuiltinNode>(&mut self) {
        self.register(N::TYPE_KEY, N::build_processor);
    }

    /// Whether a factory is registered for `type_key` (checked without a GPU).
    pub fn has_factory(&self, type_key: &str) -> bool {
        self.exact.contains_key(type_key)
            || self
                .prefixes
                .iter()
                .any(|(prefix, _)| type_key.starts_with(prefix.as_str()))
    }

    /// All exact `type_key`s registered in this registry.
    pub fn exact_type_keys(&self) -> impl Iterator<Item = &str> {
        self.exact.keys().map(String::as_str)
    }

    /// Construct the processor for `node`, wrapping transform-section nodes
    /// automatically, or return [`UnknownNodeType`] if no factory matches.
    pub fn build(
        &self,
        node: &Node,
        services: &mut ProcessorServices<'_>,
    ) -> Result<Arc<dyn NodeProcessor>, UnknownNodeType> {
        let built = if let Some(factory) = self.exact.get(node.type_key.as_str()) {
            factory(node, services)
        } else if let Some((_, factory)) = self
            .prefixes
            .iter()
            .find(|(prefix, _)| node.type_key.starts_with(prefix.as_str()))
        {
            factory(node, services)
        } else {
            None
        };
        built
            .map(|inner| transform_section::wrap(node, inner))
            .ok_or_else(|| UnknownNodeType {
                type_key: node.type_key.clone(),
            })
    }

    /// Convenience adapter returning `Option` for call sites that skip unknown
    /// types (such as legacy callers).
    pub fn try_build(
        &self,
        node: &Node,
        services: &mut ProcessorServices<'_>,
    ) -> Option<Arc<dyn NodeProcessor>> {
        self.build(node, services).ok()
    }
}

/// Paired registry of user-visible [`NodeTemplate`]s and runtime
/// [`ProcessorFactory`] entries.
///
/// Registering through [`NodeCatalog::register`] or [`NodeCatalog::register_node`]
/// guarantees that every template has a matching processor factory.
#[derive(Default)]
pub struct NodeCatalog {
    templates: NodeRegistry,
    processors: ProcessorRegistry,
}

impl NodeCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a user-visible node template together with its processor factory.
    pub fn register(
        &mut self,
        template: NodeTemplate,
        factory: impl Fn(&Node, &mut ProcessorServices<'_>) -> Arc<dyn NodeProcessor>
        + Send
        + Sync
        + 'static,
    ) {
        let key = template.type_key.clone();
        self.templates.register(template);
        self.processors.register(key, factory);
    }

    /// Register a declarative [`BuiltinNode`] (template + processor together).
    pub fn register_node<N: BuiltinNode>(&mut self) {
        let template = N::template();
        debug_assert_eq!(
            template.type_key,
            N::TYPE_KEY,
            "BuiltinNode::TYPE_KEY must match template().type_key"
        );
        self.templates.register(template);
        self.processors.register_node::<N>();
    }

    /// Register an internal / synthetic processor that has no user-facing
    /// template in the Add Node menu (e.g. `net.in`, `net.out`, `comp.transform`,
    /// `precomp`, legacy `video` alias).
    pub fn register_internal(
        &mut self,
        type_key: impl Into<String>,
        factory: impl Fn(&Node, &mut ProcessorServices<'_>) -> Arc<dyn NodeProcessor>
        + Send
        + Sync
        + 'static,
    ) {
        self.processors.register(type_key, factory);
    }

    /// Register a prefix-matched synthetic processor (e.g. `comp.merge.`, `comp.matte.`).
    pub fn register_prefix(&mut self, prefix: impl Into<String>, factory: ProcessorFactory) {
        self.processors.register_prefix(prefix, factory);
    }

    pub fn templates(&self) -> &NodeRegistry {
        &self.templates
    }

    pub fn processors(&self) -> &ProcessorRegistry {
        &self.processors
    }

    pub fn into_parts(self) -> (NodeRegistry, ProcessorRegistry) {
        (self.templates, self.processors)
    }
}
