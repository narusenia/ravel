# ProjectState と巨大パネルの分割・パネル横断ヘルパー共有設計

- REQ: `REQ-UI-001`
- 状態: [M10 単位表](../M10-overhaul/README.md)（`OVERHAUL-3-02`, `OVERHAUL-3-03`）/ [M9 単位表](README.md)（`SWEEP-3-11`〜`3-17`）
- 依存: `OVERHAUL-3-01`（`SWEEP-3-08`〜`3-10`）

## 1. 問題

1. **`ProjectState` への 6 責務混在と粗粒度の通知**（`HIGH-38`）
   - `crates/ravel-app/src/project_state.rs` の `ProjectState`（33 フィールド・約 3,020 prod LOC / 8,829 total LOC；監査起票時は 34 フィールド）が以下の 6 責務を単一の GPUI `Entity` に同居させている。
     1. ドキュメントストアと Undo・ノードレジストリ
     2. GPU デバイス・デバイス喪失復旧ステートマシン
     3. バックグラウンド評価ワーカー・世代フェンス・キャッシュ予算・タイムラインキャッシュバンド
     4. 非同期保存/読み込みステートマシン
     5. UI ミラーエポック制御（`mirror_epoch`）
     6. ビューア表示・適応解像度状態
   - 保存完了、GPU 状態変化、ピクセル読み出し切替、プロジェクト設定変更の dirty マークまで単一の `Entity<ProjectState>` で `cx.notify()` するため、ドキュメントをミラーする全パネルが不要な通知を受け取り、パネル側で `MirrorEpoch` 手動ゲートを張り巡らせる構造になっている。
2. **巨大 4 パネルのモノリス化**（`HIGH-38`）
   - `panels/viewer.rs`（12.8k LOC + `panels/viewer/*`）、`panels/timeline.rs`（11.3k LOC）、`panels/properties.rs`（11.4k LOC）、`panels/node_editor.rs`（9.5k LOC + `node_editor/*`）が単一ファイルに状態・操作・描画・テストを混在させている。
3. **パネル横断の小さな重複**（`LOW-APP-12`, `LOW-APP-13`, `LOW-APP-34`）
   - `field_label` / `hsla_from_rgba` / `with_node_editor` / シェイプ生成配線 / `duplicate_layer` の重複、文字列リテラルキーの散在、prepaint 捕捉用 `Rc<Cell<...>>` の 10 箇所重複が 4 パネル分割前に残っている。

## 2. `ProjectState` の責務別 Entity 分割（`SWEEP-3-12`）

### 2.1 5 つの責務別 Entity とコーディネータ

`crates/ravel-app/src/project_state/` モジュールを導入し、`ProjectState` が所有していた状態を通知粒度の合う 5 つの独立 `Entity` へ分割する。`ProjectState` 自体はこれら 5 Entity へのハンドルを束ねるコーディネータ（兼クロス Entity 調停ファサード）として残し、`ProjectEvent` / `DocumentReplaced` の `EventEmitter` となる。

| Entity | モジュール | 責務 | `cx.notify()` を発火する契機 |
|---|---|---|---|
| `DocumentState` | `project_state/document.rs` | ライブ `Document`（`DocumentStore`）・`Arc<NodeRegistry>`・ドキュメント編集/Undo/Redo | **ドキュメント内容が変化したときのみ**（`apply` / `commit` / `revert` / `restore` / `undo` / `redo` / `replace` / `rederive`） |
| `ViewerDisplayState` | `project_state/viewer_display.rs` | 表示チャンネル・ピクセル読み出し・プレビュー解像度・適応ダウングレードタイマー | 表示チャンネル・ピクセル読み出し・プレビュー解像度・適応状態が変化したときのみ |
| `GpuDeviceSession` | `project_state/gpu_device.rs` | `GpuContext`・`GpuDeviceState`・ゼロコピーサーフェス可否・喪失/復旧ステートマシン | GPU 状態・サーフェス可否・復旧進行状態が変化したときのみ |
| `EvalSession` | `project_state/eval_session.rs` | `EvalService`・`CompiledRoot`・世代フェンス・`SharedCacheBudget`・`BandKey`・`live_nodes`・評価リクエスト数 | 評価結果は `ViewerFrame` / `EvalResults` / `NodeEvalTimings` Global で配信するため、原則パネル向けに `notify()` しない |
| `PersistenceState` | `project_state/persistence.rs` | `.ravprj` パス・`generation` / `revision` / `saved_revision`・保存キュー・読み込み latest-wins | 保存開始/完了・パス変更・`revision`（dirty）変化時のみ |

### 2.2 33 フィールドの行き先表

| # | 旧フィールド（`ProjectState`） | 行き先 Entity | 備考 |
|---:|---|---|---|
| 1 | `store: DocumentStore` | `DocumentState` | ドキュメントと Undo 履歴の唯一の所有者 |
| 2 | `registry: Arc<NodeRegistry>` | `DocumentState` | パネルは `DocumentState` 経由で共有参照を取得 |
| 3 | `display_channel: Arc<AtomicU32>` | `ViewerDisplayState` | ワーカー用 `Arc` セルと同一実体 |
| 4 | `pixel_readout: Arc<AtomicBool>` | `ViewerDisplayState` | ワーカー用 `Arc` セルと同一実体 |
| 5 | `viewer_resolution: ViewerResolution` | `ViewerDisplayState` | 選択されたプレビュー解像度倍率 |
| 6 | `viewer_input_active: bool` | `ViewerDisplayState` | 適応ダウングレード中フラグ（`VRES-4`） |
| 7 | `viewer_input_epoch: u64` | `ViewerDisplayState` | セトルタイマー世代 |
| 8 | `gpu: Option<GpuContext>` | `GpuDeviceSession` | 共有 GPU コンテキスト |
| 9 | `gpu_state: GpuDeviceState` | `GpuDeviceSession` | デバイス喪失状態セル |
| 10 | `gpu_loss_notified: bool` | `GpuDeviceSession` | セッション内 1 回通知ガード |
| 11 | `eval_restart_in_progress: bool` | `GpuDeviceSession` | エポック切替の再入防止 |
| 12 | `restore_surface_after_swap: bool` | `GpuDeviceSession` | 切替完了後のサーフェス復帰意図 |
| 13 | `viewer_surface_enabled: Arc<AtomicBool>` | `GpuDeviceSession` | ゼロコピーサーフェス有効フラグ |
| 14 | `startup_gpu_error: Option<String>` | `GpuDeviceSession` | 起動時アダプタ初期化エラー |
| 15 | `eval: Option<EvalService>` | `EvalSession` | 背景評価ワーカー |
| 16 | `cache_budget: SharedCacheBudget` | `EvalSession` | 共有キャッシュ予算 |
| 17 | `compiled: Option<CompiledRoot>` | `EvalSession` | アクティブコンポのコンパイル済みチェーン |
| 18 | `pending_hint: InvalidationHint` | `EvalSession` | 未送信の無効化ヒント蓄積 |
| 19 | `published_generation: u64` | `EvalSession` | 画面出力済み世代フェンス |
| 20 | `published_provisional: bool` | `EvalSession` | 暫定フレーム掲載中フラグ |
| 21 | `published_band: Option<BandKey>` | `EvalSession` | Timeline キャッシュバンドの前提キー |
| 22 | `structure_epoch: u64` | `EvalSession` | 構造変化エポック（`live_nodes` 走査ゲート） |
| 23 | `live_nodes: HashSet<NodeId>` | `EvalSession` | 到達可能ノード ID キャッシュ |
| 24 | `live_nodes_epoch: Option<u64>` | `EvalSession` | `live_nodes` 計測時点の `structure_epoch` |
| 25 | `viewer_eval_requests: u64` | `EvalSession` | 評価リクエスト累計カウンタ |
| 26 | `project_path: Option<PathBuf>` | `PersistenceState` | 現在の `.ravprj` パス |
| 27 | `generation: u64` | `PersistenceState` | ドキュメント置換世代 |
| 28 | `revision: u64` | `PersistenceState` | 未保存判定用ミューテーションカウンタ |
| 29 | `saved_revision: u64` | `PersistenceState` | 最新保存時点のリビジョン |
| 30 | `save_in_flight: bool` | `PersistenceState` | 非同期保存の直列化フラグ |
| 31 | `pending_saves: VecDeque<SaveRequest>` | `PersistenceState` | FIFO 保存待ちキュー |
| 32 | `load_request: u64` | `PersistenceState` | 非同期読み込み latest-wins カウンタ |
| 33 | `mirror_epoch: u64` | **廃止** | 通知粒度の分離により不要（§2.4） |

### 2.3 Entity 間の通知・協調の向き

```text
                ┌─────────────────────────────────────────────┐
                │            ProjectState (Coordinator)       │
                │  emits: ProjectEvent, DocumentReplaced      │
                └───┬──────────┬──────────┬──────────┬────┬───┘
                    │          │          │          │    │
       ┌────────────▼─┐  ┌─────▼──────┐ ┌─▼────────┐ │  ┌─▼────────────────┐
       │ DocumentState│  │Persistence │ │GpuDevice │ │  │ViewerDisplayState│
       │  (Doc+Undo)  │  │  State     │ │ Session  │ │  │(Res/Chan/Readout)│
       └──────┬───────┘  └─────┬──────┘ └────┬─────┘ │  └─────────┬────────┘
              │                │             │       │            │
         observe           observe       read/obs  ┌─▼─────────┐  read/obs
              │                │             │     │EvalSession│  │
              ▼                ▼             │     └─────┬─────┘  │
    5 ドキュメントパネル   RavelWorkspace      │           │        │
    (Outliner/Timeline/   (Title Bar /       │     Global 配信    │
     Properties/MediaBin/  Unsaved Guard)    │  (ViewerFrame /    │
     NodeEditor)                             │   EvalResults /    │
                                             │   NodeEvalTimings) │
                                             └───────────┴────────┘
                                                         ▼
                                                    ViewerPanel
```

- **一方向の更新**: 協調メソッドは `ProjectState` 上に置き、`ProjectState` から各子 Entity へ `read` / `update` する。子 Entity が親 `ProjectState` へ逆向きに `update` してネスト更新を起こさない。
- **購読の分離**:
  - `Outliner` / `Timeline` / `Properties` / `NodeEditor` / `MediaBin` は `DocumentState` のみを `cx.observe` する。
  - `RavelWorkspace` のウィンドウタイトルは `PersistenceState` を `cx.observe` する。
  - `ViewerPanel` は `ViewerDisplayState` / `GpuDeviceSession` と結果 Global を参照する。

### 2.4 `mirror_epoch` の手動ゲートが消える条件

以下の 3 条件がすべて揃うため、`ProjectState::mirror_epoch`、`panels::MirrorEpoch`、および 5 パネルの手動比較を完全に削除できる。

1. **通知粒度の分離**: ドキュメントミラーパネルが `DocumentState` のみを購読し、`DocumentState::notify()` はドキュメント内容の変更時および置換時のみ発火する。保存完了・GPU 状態変化・ピクセル読み出し・解像度変更・`mark_settings_changed` では通知そのものが届かないため、エポック比較で弾く必要がない。
2. **コンポジション切替の単一通知化**: `set_active_composition` は `Document` を変更しないため `DocumentState` を `notify()` せず、`SelectionState`（`comp_rev`）だけが通知する。`Outliner` と `Timeline` への二重到着（`MED-UI-06`）が構造的に消え、`SelectionState` と `mirror_epoch` を相互吸収するゲートが不要になる。
3. **非表示パネルの遅延同期（`VisiblePanels`）の置換**: 非表示中にドキュメント通知をスキップした事実だけを持つ単純な債務フラグ（`doc_dirty_while_hidden: bool`；`Properties` はプレイヘッド用に `playhead_dirty_while_hidden: bool` を併用）に置き換える。タブ復帰時（`on_became_visible`）に債務フラグ（`Outliner` / `Timeline` は `active_composition(cx)` との差分も併用）を確認して 1 回だけ同期し、フラグをクリアする。

## 3. パネル横断の重複共有化（`SWEEP-3-13`）

4 パネル分割（`SWEEP-3-14`〜`3-17`）の前に共通ヘルパーとキー定数を引き上げる。

1. **`crates/ravel-app/src/panels/shared.rs`（新設）**:
   - `field_label(key: &str) -> String`: `properties.rs` と `composition_form.rs` の `properties.field.*` 翻訳・フォールバックを統合（`CUSTOM_FIELD_PREFIX` 剥離を含む）。
   - `hsla_from_linear_rgba` / `linear_rgba_from_hsla`（および `Color` ラッパー）: `properties.rs` と `composition_form.rs` の色空間変換ペアを統合。
   - `with_active_node_editor`: `outliner.rs` のクロスウィンドウ遅延ヘルパーを共有化（`properties.rs` 側の重複は `OVERHAUL-3-01` で廃止済み）。
   - `CapturedCell<T: Copy>`（`Rc<Cell<T>>` ラッパー）: `timeline.rs`（5 箇所）・`node_editor.rs`（3 箇所）・`viewer.rs`（2 箇所）の計 10 箇所の prepaint 捕捉セルを共通型に統一。
2. **パネル内の重複除去**:
   - `viewer.rs`: シェイプ作成・カスタムパス作成（`create_drawn_shape` / `create_layer_with_drawn_shape` と `create_custom_path` / `create_layer_with_custom_path`）のワイヤリング・レイヤー自動作成を共通ヘルパーへ統合。
   - `timeline.rs`: `duplicate_layer` の手書き `duplicate_layer_document` + `source_index + 1` 探索を `ravel_ui::document::duplicate_layers` 呼び出しに一本化。
3. **共有キー定数（`LOW-APP-13`）**:
   - `crates/ravel-core/src/network.rs`: `SHAPE_TYPE_PREFIX`（`"shape."`）・`PARAM_CENTER`（`"center"`）を定義し、`ravel-core/src/edit/document.rs` と共有。
   - `crates/ravel-nodes/src/keys.rs`（新設）: `TYPE_SHAPE_*`（`rect`, `ellipse`, `polygon`, `star`, `line`, `grid`, `custom_path`）、`TYPE_IMAGE_RASTERIZE`、`PORT_OUTPUT`、`PORT_GEOMETRY`、`PARAM_POINTS`、`PARAM_CLOSED` 等を集約し、`ravel-nodes` 本体と `ravel-app`（`viewer.rs`, `node_editor.rs`, `assets.rs`, `overlay.rs` 等）から参照する。

## 4. 巨大 4 パネルのモジュール分割構成（`OVERHAUL-3-03` / `SWEEP-3-14`〜`3-17`）

`SWEEP-3-13` 完了後、`OVERHAUL-3-03` で各巨大ファイルを以下のサブモジュール構成へ分割する（挙動は変えない）。

| パネル | 分割後のモジュール構成 | 主な責務・整理点 |
|---|---|---|
| `Viewer` (`SWEEP-3-14`) | `panels/viewer/mod.rs`（本体・購読・`FocusHandle`）<br>`panels/viewer/state.rs`（ジェスチャ状態・表示トグル）<br>`panels/viewer/interaction.rs`（ポインタ・描画・キー操作）<br>`panels/viewer/paint.rs`（キャンバス・チェッカー・ツールバー描画）<br>＋既存 `viewport.rs` / `guides.rs` / `snap.rs` / `motion_path.rs` / `geometry.rs` / `field.rs` / `overlay.rs` / `overlay_colors.rs` | `viewer.rs`（12.8k LOC）の責務分離。`panels/mod.rs` は最小限の変更に留める |
| `Timeline` (`SWEEP-3-15`) | `panels/timeline/mod.rs`（本体・購読・Action）<br>`panels/timeline/rows.rs`（単一 `(RowHit, y_range)` レイアウトイテレータ、`MED-APP-13`）<br>`panels/timeline/interaction.rs`（ドラッグ・ラバーバンド・キーフレーム編集）<br>`panels/timeline/paint.rs`（ルーラー・バー・カーブ・キャッシュバンド描画）<br>`panels/timeline/toolbar.rs`（トランスポート・BPM・ズーム UI） | 描画・ヒットテスト・ラバーバンド・高さ計算の 4 走査を単一イテレータに統合し、チャンネル数の正本を一本化 |
| `Properties` (`SWEEP-3-16`) | `panels/properties/mod.rs`（本体・購読・リフレッシュ）<br>`panels/properties/bindings.rs`（13 本の `*Binding` テーブルを統合する構造化バインディング群）<br>`panels/properties/rows.rs`（型別パラメータ行の要素構築）<br>`panels/properties/expression.rs`（式エディタ・フィールド式入力） | 45 フィールド超の単一 struct を解体し、13 本のベクタを型で整理 |
| `NodeEditor` (`SWEEP-3-17`) | `panels/node_editor/mod.rs`（本体・購読・Action・コマンド）<br>`panels/node_editor/interaction.rs`（パン・ズーム・ノード移動・接続・ボックス選択）<br>`panels/node_editor/render_cache.rs`（6 種のキャッシュマップを統合した単一キャッシュ）<br>`panels/node_editor/overlays.rs`（Add Node パレット・ポートリネーム・ホバーポップオーバー連携）<br>＋既存 `crates/ravel-app/src/node_editor/*` | 6 種の独立マップを単一描画キャッシュ構造体へ集約 |
