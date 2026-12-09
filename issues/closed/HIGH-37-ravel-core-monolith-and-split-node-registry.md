# [HIGH-37] `ravel-core` の 10.4 万行モノリス化と、ノード定義・実装のクレート分断がワークスペース全体の再ビルドと変更コストを押し上げている

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | arch / build |
| 領域 | ravel-core / ravel-nodes |
| 該当 | `crates/ravel-core/src/`, `crates/ravel-core/src/registry/builtin.rs` (5,054 LOC), `crates/ravel-core/src/geometry/ops.rs` (8,936 LOC), `crates/ravel-core/src/eval.rs` (10,648 LOC), `crates/ravel-nodes/src/lib.rs:84-98` |

> **解決済み**: `SWEEP-1-01`（#665）で未使用ランタイム・ジャーナル、`SWEEP-1-02`（#666）で `logging.rs` の依存、`OVERHAUL-1-01` / `SWEEP-3-02`（#668）で全組込みノードテンプレートの `ravel-nodes` 移設を完了。さらに `OVERHAUL-1-03` / `SWEEP-3-01`, `3-03`, `3-04`（#676, ADR-0004）でジオメトリ演算カーネル（`ravel-geometry`）とテキスト整形・フォント（`ravel-text`）を独立クレートへ切り出し、レガシー `.ravprj` アップグレード処理を `ravel-project/src/upgrade/` へ移設（`thread_local!` 廃止・`DeserializeSeed` 化）した。`crates/ravel-geometry/src/ops.rs` の編集は `ravel-core` や下流 UI/GPU/media クレートを再ビルドせず 1.26 秒で完了することを確認済み。

## 現状

### 1. `ravel-core` が 104,309 LOC（96 ファイル）の単一コンパイル単位に肥大化している

`ravel-core` は `ravel-i18n` を除く**ワークスペース内 11 クレート中 10 クレートから直接・間接に依存される最下層クレート**であるにもかかわらず、性質の異なる領域がすべて同居している:

- コアデータモデル（`graph.rs` 5,030 LOC、`composition/mod.rs` 4,794 LOC、`network.rs` 5,018 LOC）
- 評価器・シミュレーション（`eval.rs` 10,648 LOC、`eval/sim.rs` 2,717 LOC、`runtime/eval_service.rs` 3,979 LOC）
- プロシージャルジオメトリ演算カーネル（`geometry/ops.rs` 8,936 LOC、`geometry/field.rs` 4,756 LOC、`geometry/container.rs` 2,327 LOC — 計 16k+ LOC、`earcut` 依存）
- タイポグラフィ・テキストシェーピング（`ttf-parser`, `rustybuzz`, `unicode-bidi`, `unicode-linebreak`）
- レガシー `.ravprj` 移行ロジック（`composition/*_upgrade.rs` 等 **3,358 LOC**）
- 組み込みノードのテンプレート定義全件（`registry/builtin.rs` **5,054 LOC**）
- バイナリ起動用ロギング初期化（`logging.rs` — `tracing-subscriber` + `tracing-appender` の 15 パッケージを引き込む）
- 呼び出し元ゼロのランタイム・ジャーナル（`runtime/{io_runtime,eval_pool,decode_pool,channels}.rs`, `undo/{journal,recovery,mutation}.rs` — `tokio` / `bincode` を引き込む）

### 2. ノードのメタデータとプロセッサ実装が 2 クレートに分断されている

- テンプレート（ポート・パラメータ・既定値）: `crates/ravel-core/src/registry/builtin.rs`（5,054 LOC）
- プロセッサ実装: `crates/ravel-nodes/src/lib.rs:84-98`（`register_all_processors`）

両者は文字列キー（`type_key`, パラメータ `key`, ポート名）だけで緩く結合しており、ノードのパラメータを 1 つ追加・変更するだけで `ravel-core` が変更され、下流 10 クレート（`ravel-gpu`, `ravel-media`, `ravel-audio`, `ravel-nodes`, `ravel-ui`, `ravel-widgets`, `ravel-project`, `ravel-cli`, `ravel-app`）すべてが再コンパイルされる。

## 影響

- ジオメトリ演算、テキスト、ノード定義のどれを触ってもワークスペース全体が再ビルドされ、並列コンパイルが効かない（`HIGH-36` の `opt-level = 2` と乗算で悪化）。
- `MED-CORE-09`（テンプレートとプロセッサの登録不整合）が構造的に再発しやすい。

## 修正方針

1. `ravel-core` から独立ドメインを段階的に切り出す:
   - 未使用ランタイム・ジャーナルの削除（`MED-CORE-08` と連動し `tokio` / `bincode` 依存を除去）。
   - `logging.rs` をアプリ/CLI 側または薄い起動クレートへ移し、`ravel-core` から `tracing-subscriber` / `tracing-appender` を外す。
   - ジオメトリ演算カーネル（`geometry/ops.rs`, `geometry/field.rs`）とテキストレイアウト（`text/`）を独立クレート（例: `ravel-geometry`, `ravel-text`）へ分離する。
   - レガシー形式のアップグレード処理（3,358 LOC）を `ravel-project` のマイグレーション層へ寄せる。
2. 組み込みノードのテンプレート登録を `ravel-core` から `ravel-nodes`（プロセッサの隣）へ移し、テンプレートとプロセッサを 1 箇所で宣言できる構造にする。
