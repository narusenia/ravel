# M0: 基盤

状態: 完了。吸収するフェーズ: TASK-ID 世代（`task-*.md`）と初期の基盤（レイヤーネットワーク、コマンド / フォーカス、再生基盤）。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`developer-docs.md`](developer-docs.md)

単位表は無い。

## 完了した計画

単位表を持たない完了計画。

| 計画 | 題名 | 状態 | PR |
|---|---|---|---|
| [`layer-network-model.md`](layer-network-model.md) | レイヤーネットワークモデル実装計画 | ✅ | #72〜#76 |
| [`gpui-command-focus-refactor.md`](gpui-command-focus-refactor.md) | GPUI Command / Focus リファクタ計画 | ✅ | #42〜#48, #163 |
| [`playback-foundation.md`](playback-foundation.md) | 再生基盤計画（TASK-013 のメディアデコード非依存部分） | ✅ | #70, #71 |
| [`eval-render-performance.md`](eval-render-performance.md) | 評価・描画パフォーマンス計画（バックグラウンド評価 + GPU 常駐パイプライン） | ✅ | #65〜#69 |
| [`geometry-pipeline-ui.md`](geometry-pipeline-ui.md) | ジオメトリパイプライン UI 結合計画（TASK-043 + TASK-039 + 最小 Viewer） | ✅ | #60〜#63 |
| [`param-input-ports.md`](param-input-ports.md) | パラメータ InputPort 化実装計画（ノード駆動パラメータ） | ✅ | #83〜#86 |
| [`node-expansion.md`](node-expansion.md) | Node expansion plan — scalar math, geometry transform/merge, frame port | ✅ | #87〜#90 |
| [`param-range-scrub-input.md`](param-range-scrub-input.md) | パラメータレンジ + ScrubInput 実装計画 | ✅ | #64 |
| [`smoke-test-fixes.md`](smoke-test-fixes.md) | スモークテスト修正計画 | ✅ | #92〜#135 |
| [`task-016.md`](task-016.md) | TASK-016: ビルトインノード実装 (基本セット) | ✅ | — |
| [`task-017.md`](task-017.md) | TASK-017: NodeEditor Interaction 強化 + Properties パネル | ✅ | — |
| [`task-019.md`](task-019.md) | TASK-019: Composition/Layer モデル移行（AEモデル） | ✅ | — |

