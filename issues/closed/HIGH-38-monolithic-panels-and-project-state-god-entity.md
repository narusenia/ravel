# [HIGH-38] `ProjectState` の 6 責務混在と主要 4 パネル（4.5k〜6.7k プロダクション LOC）の巨大化

> **解決済み**: `OVERHAUL-3-02`（#680）で `ProjectState` をコーディネータ＋5 責務別 GPUI Entity（`DocumentState` / `ViewerDisplayState` / `GpuDeviceSession` / `EvalSession` / `PersistenceState`）へ分割し、`mirror_epoch` / `MirrorEpoch` 手動ゲートを完全撤去した。続く `OVERHAUL-3-03`（#681）で主要 4 パネルをそれぞれ責務別サブモジュール（`panels/viewer/{mod,state,interaction,paint,tests}.rs`、`panels/timeline/{mod,rows,interaction,paint,toolbar,tests}.rs`、`panels/properties/{mod,bindings,rows,expression,tests}.rs`、`panels/node_editor/{mod,interaction,render_cache,overlays,tests}.rs`）へ分割し、`PropertiesGpuiPanel` の 13 束縛テーブルを 6 構造体へ集約（46→22 フィールド）、`NodeEditorPanel` の 6 キャッシュマップを `GraphRenderCache` へ統合した。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | arch / debt |
| 領域 | ravel-app / project_state, panels |
| 該当 | `crates/ravel-app/src/project_state.rs:279-492`, `crates/ravel-app/src/panels/{viewer.rs,properties.rs,timeline.rs,node_editor.rs}` |

## 現状

### 1. `ProjectState` が 6 つの独立サブシステムを 1 つの GPUI `Entity` に同居させている

`ProjectState`（`crates/ravel-app/src/project_state.rs:279-492`、**34 フィールド、3,019 prod LOC / 8,804 total LOC**）が以下すべてを 1 エンティティに抱え込んでいる:

1. ドキュメントストアと Undo（`store`, `registry`, `compiled`, `pending_hint`）
2. GPU デバイスとデバイス喪失復旧ステートマシン（`gpu`, `gpu_state`, `gpu_loss_notified`, `eval_restart_in_progress`, `restore_surface_after_swap`, `viewer_surface_enabled`, `startup_gpu_error`）
3. バックグラウンド評価ワーカー・世代フェンス・キャッシュ予算（`eval`, `cache_budget`, `published_generation`, `published_provisional`, `published_band`, `structure_epoch`, `live_nodes`, `live_nodes_epoch`, `viewer_eval_requests`）
4. 非同期保存/読み込みステートマシン（`project_path`, `generation`, `revision`, `saved_revision`, `save_in_flight`, `pending_saves`, `load_request`）
5. UI ミラーエポック制御（`mirror_epoch`）
6. ビューア表示・適応解像度状態（`display_channel`, `pixel_readout`, `viewer_resolution`, `viewer_input_active`, `viewer_input_epoch`）

無関係な状態更新（保存完了、GPU 状態変化、ピクセル読み出し更新など）がすべて単一の `Entity<ProjectState>` の `notify` チャンネルを流れるため、下流パネル側で `mirror_epoch` ゲートを手動で張り巡らせる構造になっている（`timeline.rs:691`, `properties.rs:2279`, `node_editor.rs:650`）。

### 2. 主要 4 パネルがそれぞれ 1 万〜2 万行規模のモノリスになっている

| ファイル | 総 LOC | Prod LOC | Test LOC | フィールド数 | 主な混在責務 |
|---|---:|---:|---:|---:|---|
| `panels/viewer.rs` (+ `overlay.rs`, `field.rs`) | 20,140 | 9,842 | 10,298 | 43 | 9 種のジェスチャ状態、14 種の表示トグル、7 購読、オーバーレイ描画 |
| `panels/timeline.rs` | 11,308 | 6,670 | 4,638 | 32 | 12 購読、5 個の `Rc<Cell>` レイアウト捕捉、行レイアウト、キーフレーム編集 |
| `panels/properties.rs` | 11,355 | 5,642 | 5,713 | 45 | 13 本の `Vec<(String, *Binding)>` テーブル、6 購読、独自 `NodeRegistry` |
| `panels/node_editor.rs` (+ `painting.rs`) | 12,083 | 7,071 | 5,012 | 40 | ローカル `Graph` コピー、独自 `NodeRegistry`、6 種のキャッシュマップ、10 購読 |

## 影響

- 1 つのパネルを修正するだけでも数千行のファイルを読み解く必要があり、変更の衝突・回帰リスクが高い。
- 状態変更の通知粒度が粗すぎるため、パネル側が個別にリビジョン/エポック比較と手動同期を実装し続ける負債が蓄積している。
- `ravel-app` 自体が 108,377 LOC・33 バイナリターゲットに達しており、単一ファイル編集時の再コンパイルも重い。

## 修正方針

1. `ProjectState` を通知粒度の合う責務単位の Entity 群に分割する（例: `DocumentEntity` / `EvalSessionEntity` / `GpuDeviceEntity` / `PersistenceEntity` / `ViewerDisplayState`）。
2. 巨大 4 パネルを責務ごとのサブモジュール（例: `state.rs` / `interaction.rs` / `render.rs` / `paint.rs`）とサブコンポーネントに分割し、45 フィールド超の単一 struct を解体する。
