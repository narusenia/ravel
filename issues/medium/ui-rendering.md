# medium — UI レンダリング（ravel-app パネル）

過去の起票分（`MED-UI-01`〜`07`）は [`../closed/medium-ui-rendering.md`](../closed/medium-ui-rendering.md) へ移動済み。以下は最新の網羅監査で確認された未解決項目。

---

## MED-UI-08 | perf | `NodeEditorPanel` が毎レンダーで 5 つのマップをクローンし、エッジ描画に視錐台カリングが無く、ノード描画で毎回ソートする

**該当**: `crates/ravel-app/src/panels/node_editor.rs:3689-3736`, `crates/ravel-app/src/node_editor/painting.rs:456-525, 677-705`

- `NodeEditorPanel::render` がキャンバス描画クロージャへ渡すためだけに、`selected_edges`, `node_sizes`, `displayed_timings`, `node_categories`, `node_labels`（`HashMap<NodeId, String>`）の 5 コレクションを毎リペイントで丸ごとクローンしている。
- `paint_edges`（`painting.rs:456-525`）はビューポート外のエッジをカリングせず、グラフ内の全エッジに対してベジェ曲線と矢印の `PathBuilder::build()` + `paint_path` を毎回実行する。
- `paint_nodes`（`painting.rs:677-705`）およびヒットテストが毎回 `z_ordered(graph)` を呼び、`Vec` 確保と `O(N log N)` ソートを行う。

**修正方針**: 5 つのマップを `Arc` で共有して `render()` 時の複製を `O(1)` 化する。`paint_edges` に端点バウンディングボックスによるビューポートカリングを入れ、Z 順リストはグラフ構造・選択変更時だけ再計算してキャッシュする。

## MED-UI-09 | perf | `TimelineGpuiPanel::render` が毎フレーム `TimelinePanel` 状態と選択キーフレームを 2 回クローンし、`layer_blocks` も 2 回計算している

**該当**: `crates/ravel-app/src/panels/timeline.rs:4356-4360, 4424, 4927, 5392-5393`

60 FPS で呼ばれる `TimelineGpuiPanel::render` の 1 回の描画中に、`self.state` と `self.selected_keyframes` を 2 回クローンしている（`menu_state` / `menu_selection` 用 `:5392-5393` と `build_layer_area` 内 `:4356-4360`）。さらに `Self::layer_blocks(&self.state)` も `build_layer_headers`（`:4927`）と `build_layer_area`（`:4424`）で 2 回計算している。

**修正方針**: `layer_blocks` は `render()` 冒頭で 1 回だけ計算して共有し、`state` / `selected_keyframes` は `Arc` 共有または必要なフィールドのみの軽量スナップショットに置き換える。

---

## 参考: 監査で問題なしと確認された箇所

- 評価ワーカーの latest-wins 合流（`eval_service.rs:157-181`）は健全。スクラブ中の評価バックログを防いでいる
- 再生ティックループはイベント駆動。ravel-app にアイドルポーリングタイマーは無い
- `frame_buffer_to_render_image` は `render()` の外に正しく置かれている
- `RenderImage` のアトラスリークは `drop_image` で正しく処理されている
- カーブエディタにはサンプル予算がある
- Properties のウィジェット再構築は `needs_rebuild` でゲートされている
