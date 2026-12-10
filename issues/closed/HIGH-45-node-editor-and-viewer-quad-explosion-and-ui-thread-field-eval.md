# [HIGH-45] NodeEditor グリッド（最大 8.3 万クワッド）・Viewer チェッカーボード（最大 1.4 万クワッド）・FieldOverlay（UI スレッド同期 4,096 点評価）の描画ボトルネック

> **解決済み**: `OVERHAUL-4-03` / `SWEEP-2-16`, `2-18`, `2-19`（#684）。(1) NodeEditor グリッドに 2 の冪ステップ LOD（最小画面間隔 16px）を導入してドット数を全ズーム域で有界化（`grid_lod_bounds_dot_count_across_all_zooms`）。(2) Viewer チェッカーボードを 288×288（24×24 セル）の事前ラスタライズ `RenderImage` タイル描画へ置き換え、1080p の発行クワッド数を 14,400 → 28 へ削減（`checkerboard_tiling_caps_draw_count_at_1080p`、`on_release` で `drop_image`）。(3) `FieldOverlay` を `FieldGridCache` + `background_executor` で非同期サンプリング化し、`FieldSampleKey` による前提照合（`accept()`）とキャッシュヒット時の別鍵 `inflight` 破棄を導入（`field_cache_hit_invalidates_different_inflight_request`）。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / ui |
| 領域 | ravel-app / node_editor, panels/viewer |
| 該当 | `crates/ravel-app/src/node_editor/painting.rs:354-394`, `crates/ravel-app/src/panels/viewer.rs:3761-3822`, `crates/ravel-app/src/panels/viewer/field.rs:39, 392-437` |

## 現状

UI スレッドの `paint` 経路に、画面サイズ・ズームに比例して爆発する 3 つの重い描画処理が残っている:

1. **NodeEditor `paint_grid`（`crates/ravel-app/src/node_editor/painting.rs:354-394`）**:
   ドット 1 個ごとに `window.paint_quad(fill(dot, dot_color))` を呼ぶ 2 重ループ。カットオフ直前の `zoom = 0.25`（`spacing = 5.0`）・1920×1080 領域では **`384 × 216 = 82,944` クワッド**を 1 回の paint ごとに発行する。`zoom = 1.0` でも 2,400〜5,000 クワッドをパン・ズーム・マウス移動・再生タイミング更新のたびに発行する。
2. **Viewer `paint_checkerboard`（`crates/ravel-app/src/panels/viewer.rs:3761-3822`）**:
   `CHECKER_CELL_PX = 12.0` で `checkerboard_tiles` が毎回 `Vec` を確保し、12×12 セルごとに `window.paint_quad` を発行する。チェッカーボード表示時は 1280×720 で約 **6,400 クワッド**、1920×1080 で約 **14,400 クワッド**が再生中の毎フレーム発生する。
3. **Viewer `FieldOverlay::paint`（`crates/ravel-app/src/panels/viewer/field.rs:39, 392-437`）**:
   フィールドノード選択かつ `FieldDisplay != Off` のとき、キャッシュなしで毎回 **UI スレッド上で最大 `MAX_FIELD_SAMPLES = 4096` 点の `sample_grid` を同期評価**し、各セルにクワッド/矢印を描画する。マウスホバーやパン・ズームなどフィールドもフレームも変わらない再描画でも毎回 4,096 点を再計算する。

## 影響

- NodeEditor をズームアウトした状態でのパン/操作、チェッカーボード ON での高解像度再生、フィールドノード選択時のビューア操作で UI スレッドのフレームタイムが跳ね上がり、操作が引っ掛かる。

## 修正方針

1. **グリッドの LOD / タイル化**: NodeEditor グリッドはズームに応じて間引きステップを 2x/4x へ切り替えてドット数を常に数百〜数千以下に抑えるか、タイル画像/カスタム描画へ置き換える。
2. **チェッカーボードのタイル画像化**: 2×2 セルの小テクスチャまたは事前生成 `RenderImage` のタイリング描画（または背景色 + 片側セルのみ描画 + 粗い LOD）にしてクワッド数を桁違いに減らす。
3. **FieldOverlay の結果キャッシュと非同期化**: `(field_id, frame, viewport_bounds, resolution)` をキーにサンプル結果をキャッシュし、重いフィールド評価はバックグラウンドへ逃がす。
