# GPUI / GPUI-Kit フォーク変更履歴

> 索引: [`README.md`](README.md)

Ravel がピン留めしている 2 つのフォーク（`narusenia/gpui-ce-ravel`、`narusenia/gpui-kit-ravel`）に対する変更とピン `rev` の履歴。フォーク側へコミットを積むときは、フォーク内の `FORK_CHANGELOG.md` と本ファイルの両方へ追記する。

## `narusenia/gpui-kit-ravel`

| 日付 | `rev` / ブランチ | 内容 |
|---|---|---|
| 2026-12-25 | `cbd83775` (`chore/bump-gpui-ce-escape-window-wgpu`) | `gpui-ce-ravel` のピンを `50686be0`（macOS 素の Escape 配送・クローズ後ウィンドウコールバック抑止・Windows `CW_USEDEFAULT` 正規化）へ追従 |
| 2026-12-10 | `54e13abb` (`feat/ravel-host-hooks`) | `ThemeRegistry::replace_themes` 追加と `reload` の `is_default` 2 回目スキップバグ修正（`MED-APP-48` / `LOW-APP-21`）；`SettingField::{get_value,set_value}`・`AnySettingField::{value_any,set_value_any}` 公開（`LOW-APP-20`）；`Root::tooltip_overlay` 公開と `Root::set_tooltip_overlay` 追加（二重ツールチップオーバーレイ解消） |
| 2026-12-10 | `38ebd638` (`chore/align-deps-with-gpui-ce`) | `notify` / `resvg` / `windows` などの推移依存バージョンを `gpui-ce-ravel` に揃えて `Cargo.lock` の重複を削減（`HIGH-41`） |
| 2026-12 | `6ed6e038` / `b751abf5` | `gpui-ce-ravel` のデバッグ bounds 公開・macOS `NSNotFound` センチネル修正へ追従 |
| 2026-12 | `7eafdc2a` | `PopupMenu` / `AppMenuBar` のキーコンテキスト名を公開し、ホストのキーバインド述語が開いたメニューへ譲れるようにした（`MED-APP-31`） |
| 2026-12 | `5789c1c8` | hex カラー変換で切り捨てではなく丸めを使用 |

## `narusenia/gpui-ce-ravel`

| 日付 | `rev` / ブランチ | 内容 |
|---|---|---|
| 2026-12-25 | `50686be0` (`fix/ravel-macos-escape-window-close-and-wgpu-size`) | macOS の非変換時 Escape が `NSTextInputContext` に握り潰される不具合修正（`MED-APP-43`）；削除済みウィンドウへの遅延プラットフォームコールバックによる `window not found` ERROR 抑止（`LOW-APP-23`）；Windows `WM_NCCREATE` の `CW_USEDEFAULT`（`-2^31`）による初回 wgpu サーフェスサイズ `2^31` 要求を正規化（`LOW-UI-04`） |
| 2026-12 | `417a30bb` | `gpui-ce` 0.2.2 ベース、wgpu 29 / Windows DX12 共有デバイス・デバッグ bounds 公開・macOS `NSNotFound` センチネル修正を含む現行ピン |
