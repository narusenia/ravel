# 選択状態の統合とシングルトンパネルハンドルの廃止

REQ: `REQ-UI-001`, `REQ-UI-013`
状態: [M10 単位表](../M10-overhaul/README.md)（`OVERHAUL-3-01`）/ [M9 単位表](README.md)（`SWEEP-3-08`〜`3-10`）
依存: `OVERHAUL-1-04`

## 1. 問題

1. **選択状態の 5 分割と多重通知**（`HIGH-39`）
   - `ActiveComposition`、`LayerSelection`、`CanvasSelection`、`MediaSelection`、`SelectedPropertiesTarget` の 5 つが独立した GPUI `Global` として存在していた。
   - コンポジション切替は 3 回の `set_global`（`ActiveComposition` → `LayerSelection` → `SelectedPropertiesTarget`）、レイヤー選択も最大 3 回の `set_global` を連続発火していた。
   - `NodeEditorPanel::refresh_from_document` がグラフ変更のたびに同一 `SelectedPropertiesTarget` を再発行し、ノードパラメータのドラッグ 1 回につき `ProjectState` 通知と `SelectedPropertiesTarget` 通知の二重通知を起こしていた。
2. **シングルトンパネルハンドル**（`HIGH-39`）
   - `TimelinePanelHandle` と `NodeEditorHandle` は「最後に生成/フォーカスされた 1 インスタンス」を `Global` に保持する設計で、複数 `Timeline` / 複数 `NodeEditor` や NodeEditor 非表示時の操作が脆かった。

## 2. 設計

### 2.1 単一 `SelectionState` Global（5 → 1）

`crates/ravel-app/src/panels/selection.rs` に単一 Global `SelectionState` を導入する。

- 保持フィールド: `active_comp: Option<CompId>`、`layers: LayerSelection`、`canvas: CanvasSelection`、`media: MediaSelection`、`properties_target: PropertiesTarget`。
- スライス別リビジョン: `comp_rev` / `layers_rev` / `canvas_rev` / `media_rev` / `target_rev`（`u64`）。
- すべての更新は `update_selection(cx, |state| ...)` を通る。更新前後で各スライスを比較し、変化したスライスのリビジョンだけをインクリメントする。**1 つも変化しなければ `cx.set_global` を呼ばず 0 回通知**、変化すれば **1 回の `cx.set_global` でアトミックに通知**する。

#### 状態遷移一覧

| 遷移 | 更新するスライス | 通知回数 |
|---|---|---:|
| `set_active_composition(comp)` | `active_comp`, `layers`（リセット）, `properties_target`（陳腐化した `Layer`/`Layers` のみクリア） | 0 または 1 |
| `set_layer_selection(layers)` | `layers`, `properties_target`（陳腐化した `Layer`/`Layers` のみクリア） | 0 または 1 |
| `select_layers_and_publish(layers)` | `layers`, `properties_target`（`Layer`/`Layers`/空） | 0 または 1 |
| `set_canvas_selection(path, nodes, publish)` | `canvas`, `properties_target`（`publish` 時、`Nodes` 所有分のみ） | 0 または 1 |
| `set_media_selection(assets)` | `media`, `properties_target`（`MediaAsset`/空） | 0 または 1 |
| `set_properties_target(target)` | `properties_target` | 0 または 1 |
| `prune_layer_selection(doc)` | `layers`, `properties_target`（レイヤー表示中のみ） | 0 または 1 |
| `prune_media_selection(doc)` | `media`, `properties_target`（メディア表示中のみ） | 0 または 1 |
| `drop_composition_properties_target(comp)` | `properties_target`（該当 `Composition` のみ） | 0 または 1 |

#### パネル購読の前後

| パネル | 変更前（`observe_global`） | 変更後 |
|---|---|---|
| `Outliner` | 4 本（`ActiveComposition`, `LayerSelection`, `CanvasSelection`, `SelectedPropertiesTarget`） | 1 本（`SelectionState`：`comp_rev` でツリー再同期、関連 rev 変化時のみ notify） |
| `Timeline` | 2 本（`ActiveComposition`, `LayerSelection`） | 1 本（`SelectionState`：`comp_rev` / `layers_rev` のみ） + `PlaybackPosition` |
| `NodeEditor` | 2 本（`CanvasSelection`, `LayerSelection`） | 1 本（`SelectionState`：`layers_rev` / `canvas_rev` のみ） |
| `Viewer` | 2 本（`CanvasSelection`, `LayerSelection`） | 1 本（`SelectionState`：`canvas_rev` / `layers_rev` のみ） |
| `Properties` | 1 本（`SelectedPropertiesTarget`） | 1 本（`SelectionState`：`target_rev` 変化時のみ反応） |
| `AttributeSpreadsheet` | 2 本（`SelectedPropertiesTarget`, `ActiveComposition`） | 1 本（`SelectionState`：`comp_rev` / `target_rev` のみ） |
| `MediaBin` | 1 本（`MediaSelection`） | 1 本（`SelectionState`：`media_rev` のみ） |

#### 二重通知が消える理由

- ノードパラメータのドラッグ中、選択中ノード ID も `PropertiesTarget` も変わらないため、`SelectionState` は `cx.set_global` を発行しない。`Properties` は `ProjectState` の通知 1 回だけで値を再解決する。
- コンポジション切替やレイヤー選択は 1 回の `update_selection` に畳み込まれるため、中間状態（`ActiveComposition` だけ更新されて `LayerSelection` が古い瞬間等）が観測されない。

### 2.2 `TimelinePanelHandle` / `NodeEditorHandle` 廃止とマルチペインルーティング

- **`TimelinePanelHandle` 廃止**:
  - `TimelineGpuiPanel` が `PlaybackPosition` を直接購読してプレイヘッドを追従する（複数 Timeline が同時に同期し、ドラッグ発信元は `playhead == frame` で無操作）。
  - `workspace.rs` のレイヤー追加コマンドは `panels::select_layers_and_publish(vec![layer], cx)` を直接呼ぶ。
- **`NodeEditorHandle` 廃止**:
  - Properties からのノード編集（パラメータ値・キーフレーム・式・パラメータポート・カスタムポート）を `crates/ravel-app/src/panels/node_ops.rs` へ抽出し、`ProjectState` + `NetworkPath` に対して直接コミットする。NodeEditor パネルが 0 個のワークスペースでも動作し、開いている全 NodeEditor が `ProjectState` 購読経由で自動同期する。
  - Outliner からのカメラ移動・サブネット進入（ビュー操作）は、`FocusedPanelGlobal` 内のインスタンス単位レジストリ経由で「現在フォーカス中 → 直近フォーカス済み → 生存中」の `NodeEditorPanel` へルーティングする。

### 2.3 `impl Global` 数の削減

- 変更前: 37 個（`ravel-app` 35、`ravel-widgets` 2）
- 変更後: 31 個（`-6`：選択 5 → 1 で `-4`、`TimelinePanelHandle` / `NodeEditorHandle` 廃止で `-2`）
