# [HIGH-48] アプリ UI のスクリーンショット取得と要素検査の組み込み経路が無く、視覚検証が macOS 手作業儀式に依存している

**解決済み**: `SWEEP-0-10`（#656）、`SWEEP-0-11`（#663）、`SWEEP-0-12`（#664）。`ravel --live-edit-socket <path>` で隔離ソケットを開け、`ravel-cli mcp --attach` の `capture_window`（主ウィンドウの PNG。前面化不要で他ウィンドウは写らない、macOS 専用）と `inspect_ui_tree`（`debug_selector` の矩形と親からはみ出した要素、debug ビルドのみ）で検証できる。gpui フォークには `Window::debug_bounds` の公開と debug ビルドでの記録を足した。パネル単位の切り出しと要素のテキストは未対応。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | dx / testing |
| 領域 | ravel-app / ravel-cli / mcp / gpui |
| 該当 | `docs/dev/testing.md:114-200`, `crates/ravel-cli/src/mcp.rs`, `crates/ravel-app/src/live_edit.rs` |

## 現状

`ravel-cli mcp --attach` には `live_edit` / `inspect_document` / `render_preview` があるが、**`render_preview` は CLI 側 GPU でコンポジション映像だけを描画するものであり、GPUI のアプリ画面（パネル・レイアウト・ウィジェット）は一切撮れない**（`docs/dev/testing.md:168`）。

そのため UI の見た目を 1 枚確認するだけで、現在以下の 6 段階の脆い手作業が必要になっている（`docs/dev/testing.md:114-200`）:

1. ユーザー共通の `$HOME/Library/Application Support/ravel/settings.toml` を退避して `[agent] live_edit_enabled = true` を追記し、終了後に復元する（失敗すると設定破壊）。
2. `./target/debug/ravel` を起動して `~/Library/Caches/ravel/live-edit.sock` の出現を待つ。
3. macOS 専用 `osascript`（System Events）で PID 指定して前面化・`{position, size}` を取得する。
4. macOS 専用 `screencapture -x -o -R<x>,<y>,<w>,<h>` で撮る（画面収録権限が必要・他ウィンドウが被ると写り込む・ヘッドレスや CI では実行不可）。
5. 終了時に `kill` した後、残った `live-edit.sock` を手動削除する。

一方、GPUI エコシステムでは **`1bye/rake`**（`--capture` / `--cdp` による Chrome DevTools Protocol 連携で `{"action":"screenshot","path":"/tmp/app.png"}` と `rake ctl inspect tree --json` を提供）や `gpui-preview` のように、アプリ側から直接ウィンドウ/コンポーネントのスクリーンショットと要素ツリーを返せる仕組みが実用化されている。

## 影響

- UI・デザイン・プロパティパネル等の改善サイクルで「変更 → 見た目確認」のコストが高すぎ、視覚的な不具合（`HIGH-47` 等）が長期間見過ごされる原因になっている。
- エージェントによる自律的な UI レビュー・回帰確認が macOS 実機＋画面収録権限＋前面占有に縛られている。

## 修正方針

1. **起動フラグによる一時的な `live-edit` 有効化**: グローバル `settings.toml` を書き換えずに済むよう、`ravel --live-edit-socket <path>`（または環境変数）で隔離ソケットを開けるようにする。
2. **MCP / `live-edit` への UI スクリーンショット & 要素ツリー検査コマンド追加**（`1bye/rake` の `screenshot` / `inspect tree` 設計を参考）:
   - `capture_window`（または `screenshot`）ツール: GPUI ウィンドウ（または指定パネル `debug_selector` 領域）をアプリ内または OS ウィンドウ ID 指定（`CGWindowID` / プラットフォーム API）で前面化不要・他ウィンドウ非混入で PNG 保存する。
   - `inspect_ui_tree` ツール: `debug_selector` / パネル境界・テキスト・レイアウト矩形を JSON で返し、レイアウト崩れ（クリップ・幅不足・重なり）を機械的に検出できるようにする。
3. 必要であれば `gpui-ce-ravel` フォーク側へオフスクリーン/ウィンドウフレーム取得フックを足すか、`ravel-widgets` の `examples/gallery` にコンポーネント単位の PNG スナップショット出力モードを持たせる。
