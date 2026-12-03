// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Criterion benchmarks for graph evaluation.

use criterion::{Criterion, criterion_group, criterion_main};
use ravel_core::eval::{EvalContext, Evaluator, NodeProcessor};
use ravel_core::graph::{Graph, Node};
use ravel_core::id::{DataTypeId, EdgeId, InputPortIndex, NodeId, OutputPortIndex};
use ravel_core::types::{FrameRate, NodeData, Scalar};
use std::hint::black_box;
use std::sync::Arc;

const FPS: FrameRate = FrameRate { num: 30, den: 1 };

struct PassThrough;

impl NodeProcessor for PassThrough {
    fn process(
        &self,
        _node: &Node,
        _ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        _params: &ravel_core::eval::ResolvedParams,
        _scope: &mut dyn ravel_core::eval::EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> {
        if let Some(first) = inputs.first().and_then(|i| i.as_ref()) {
            let s = first
                .downcast_ref::<Scalar>()
                .copied()
                .unwrap_or(Scalar(0.0));
            Ok(Arc::new(s))
        } else {
            Ok(Arc::new(Scalar(0.0)))
        }
    }
}

fn build_chain(len: u64) -> (Graph, Evaluator) {
    let mut g = Graph::new();
    let node = |id: u64| -> Node {
        Node::new(NodeId::new(id), "bench")
            .with_input("in", &[DataTypeId::SCALAR])
            .with_output("out", DataTypeId::SCALAR)
    };
    g = g.add_node(node(1)).unwrap();
    for i in 2..=len {
        g = g.add_node(node(i)).unwrap();
        g = g
            .add_edge(
                EdgeId::new(i),
                NodeId::new(i - 1),
                OutputPortIndex(0),
                NodeId::new(i),
                InputPortIndex(0),
            )
            .unwrap();
    }
    let mut ev = Evaluator::new();
    for i in 1..=len {
        ev.register(NodeId::new(i), Arc::new(PassThrough));
    }
    (g, ev)
}

/// Longest chain the benchmark evaluates. Every chain link is one recursion
/// level, so the length has to stay inside
/// [`MAX_EVALUATION_DEPTH`](ravel_core::eval::MAX_EVALUATION_DEPTH) — a longer
/// chain is rejected with `EvalError::DepthLimitExceeded` rather than measured.
/// The limit is what keeps a recursive pull from overflowing the evaluation
/// worker's stack (measured: about 1 KiB of stack per level).
const DEEPEST_CHAIN: u64 = 250;

fn bench_chain_eval(c: &mut Criterion) {
    const _: () = assert!(DEEPEST_CHAIN < ravel_core::eval::MAX_EVALUATION_DEPTH as u64);

    let mut group = c.benchmark_group("chain_eval");
    for &len in &[10, 100, DEEPEST_CHAIN] {
        group.bench_function(format!("len_{len}"), |b| {
            let (g, mut ev) = build_chain(len);
            let ctx = EvalContext::new(0, FPS, (1920, 1080));
            b.iter(|| {
                ev.invalidate_all();
                black_box(ev.evaluate(&g, NodeId::new(len), &ctx).unwrap());
            });
        });
    }
    group.finish();
}

fn bench_cached_eval(c: &mut Criterion) {
    let (g, mut ev) = build_chain(100);
    let ctx = EvalContext::new(0, FPS, (1920, 1080));
    ev.evaluate(&g, NodeId::new(100), &ctx).unwrap();

    c.bench_function("cached_100", |b| {
        b.iter(|| {
            black_box(ev.evaluate(&g, NodeId::new(100), &ctx).unwrap());
        });
    });
}

criterion_group!(benches, bench_chain_eval, bench_cached_eval);
criterion_main!(benches);
