# medium — ravel-app / ravel-ui / ravel-cli（シェル・パネル・状態管理・ヘッドレス経路）

---

## MED-APP-09 | bug | 音声トラック構築がライブ編集ごとに UI スレッドで無制限の作業を行う

**該当**: `crates/ravel-app/src/audio/mixdown.rs:213-219`, `:255-272`,
`crates/ravel-app/src/audio/mod.rs:188-295`

`AudioService::sync` はドキュメント observer から UI スレッド上で、
ライブジェスチャーを含む全編集で走る。
トリムハンドルのドラッグはマウス移動ごとにビルドキーを変えるため、
移動1回あたり最大約 128MiB のサンプル memcpy と、サンプル単位のゲインカーブ評価
（48kHz の数分 = 数百万回のチャンネル評価）が発生する。
リポジトリ自身の「UI スレッド外で行う」ルール違反。

**修正方針**: `build_track` を generation ガード付きでバックグラウンドエグゼキュータへ移す。
またはコミット時のみ再構築し、ジェスチャー中はデバウンスする。

**関連**: [HIGH-15](../closed/HIGH-15-settrack-resamples-on-prep-thread.md)（エンジン側の同種問題）

---

## MED-APP-10 | debt | 解決済み設定のうち autosave / proxy / OCIO に消費側が無い

**該当**: `crates/ravel-project/src/settings.rs`,
`crates/ravel-app/src/app_settings.rs:532-541`

**2026-09-07 に範囲を狭めた。** 起票時は「設定レイヤー全体が一切適用されない」
と書いていたが、その後 `app_settings::install` が `apply(Changed::ALL, cx)` を
呼ぶ形で配線され、**locale / appearance / cache は適用されている**
（`ravel_i18n::set_locale` も `apply_resolved_appearance` も走り、
設定ダイアログからロケールとテーマを選べる）。

残っているのは `apply` が分岐を持たない 3 つ:

- **autosave**（`auto_save_interval_seconds`）— オートセーブタスクが存在しない
- **proxy 再生**（`proxy_resolution`）— 消費側が存在しない
- **OCIO カラー設定** — 消費側が存在しない（`M4-color/color-management.md` の
  `CM-6` が開くまで動かない）

`app_settings.rs` の外でこれらの名前が出てこないことで確認できる。

**修正方針**: autosave から着手する（ユーザー価値があり、他に依存しない）。
proxy は `VRES-*`、OCIO は `CM-6` に紐づくので、それぞれの計画で消費側が
できるまで dead フィールドのまま置く判断でもよい。

---

## MED-APP-11 | debt | クラッシュ復旧ジャーナルが core に存在するが完全に未配線

**該当**: `crates/ravel-core/src/undo/{journal,recovery}.rs`（`crates/ravel-app` に呼び出し元なし）

ジャーナルの writer / reader と `recover()` のリプレイ機構は実装・テスト済みだが、
アプリは編集時にジャーナルを書かず、起動時に復旧も試みない。
オートセーブ無し（MED-APP-10）+ 保存失敗が不可視
（[CRIT-02](../closed/CRIT-02-save-failure-invisible-and-swallows-quit.md)）と組み合わせると、
クラッシュ時に最後の手動保存以降の作業がすべて失われる。

**修正方針**: `DocumentStore` のコミットにジャーナル書き込みを配線し、起動時に復旧プロンプトを出す。
より安価な暫定策としてオートセーブを先に入れる。

**関連**: [medium/core-evaluator.md](core-evaluator.md) の MED-CORE-08（core 側から見た同じ問題と設計上の障害）

---

## MED-APP-13 | debt | Timeline の行レイアウト走査が4箇所に手動で複製され、チャンネル数のソースが2種類ある

**該当**: `crates/ravel-app/src/panels/timeline.rs:1744`, `:2501`, `:2535`, `:2585-2723`

`keyframes_in_rect`、`row_at_content_y_in`、`total_layer_height`、描画コードが
それぞれ行 / チャンネルの y レイアウトを再導出している。
2つは `row.channel_names.len()`、2つは `row_channels(...)` を使う。
現在一致しているのは ravel-ui `keyframes.rs` の構築の仕方に依存した偶然であり、
乖離すればその行以下すべてでヒットテストと描画が無言でずれる。

**修正方針**: 描画・ヒットテスト・ラバーバンド・高さ計算を駆動する
単一の `(RowHit, y_range)` イテレータを抽出する。

---

## MED-APP-14 | debt | NodeEditorPanel がプロジェクトのレジストリではなく自前の `NodeRegistry` を作る

**該当**: `crates/ravel-app/src/panels/node_editor.rs:474`, `:497-498`

パネルは自分のレジストリに `register_builtins` するが、
authoritative なレジストリは `ProjectState` が所有している（Viewer は `project.registry()` を使う）。
プロジェクトレジストリにのみ登録されたものは Add Node メニュー、`param_range` のクランプ、
カテゴリ色から欠落する。2つが無言で乖離しうる。

**修正方針**: レジストリを `ProjectState` から解決し、プロジェクトが無い場合のみ builtins にフォールバック。

---

## MED-APP-40 | debt | macOS では GPUI 自身の Metal device の喪失を問う口が fork に無い

**該当**: `crates/ravel-app/src/workspace.rs`（`host_gpu_context` / capability 判定の
`#[cfg(target_os = "macos")]` 腕）、`crates/ravel-app/src/panels/viewer.rs`
（`host_device_loss` を `false` に固定する `cfg(not(...))` 腕）、
gpui fork の `crates/gpui/src/platform.rs`（`gpu_device_lost`）

fork の `PlatformWindow::gpu_device_lost()` と `gpu_context_full()` は
`#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]` の
中にしか無く、`gpui_macos`（Metal ネイティブ）はどちらも実装していない。したがって
macOS では**問う口自体が無い** — `None` が返るのではなく呼べない。

結果として Ravel が macOS で検出できるのは**自前 wgpu device の喪失だけ**である
（`GPULOSS-1` で登録した loss callback）。GPUI の Metal renderer / command queue 側の
喪失と再生成は検出されない。`GPULOSS-4` はこれを安全側で確定させた: 自前 device が
死んだら zero-copy を永久に切って CPU フレームで描き続ける（復旧ではない）。

**実害**: 大きくない。Ravel と GPUI が同じ Metal device を共有している（`ZC-2` の
`native_device_matches` がそれを確認している）ので、GPUI 側の device が死ぬ状況は
Ravel 自前 context の callback も撃つ可能性が高く、そのときは検出できる。「GPUI が自分の renderer を作り直して**別の** device に移った」場合は
**検出できる** — `with_surface_texture` は renderer の現在の device ハンドルを
毎フレーム受け取って `native_device_matches` を通すので、identity が変われば
描かずに `false` を返し、`surface_lost` の経路が capability を落として CPU
フレームを要求する。**残る穴は「identity が変わらないまま device が失われた」
場合だけ** — Ravel 自前 context の callback は撃たれず（別の device なので）、
GPUI 側にそれを問う口が無いので、zero-copy を試み続けて毎 paint が失敗する。
不正なサンプリングは起きない（照合が弾く）ので、症状は「絵が出ない / 出るのが
遅い」に留まる。

**修正方針**: fork の `PlatformWindow` に「callback を上書きせず native device の
identity / loss status を読む口」を macOS でも足せるか調べる（`gpui_macos` の
`MetalRenderer` は `MTLDevice` を保持しているので identity は返せる。喪失は Metal に
`MTLDeviceWasRemoved` 相当の通知があるかに依る）。足せるなら macOS も
`GPULOSS-3` と同じ recovery coordinator に載せられる。足せないなら
`GPULOSS-4` の安全側確定が macOS の最終形になる。

**severity の根拠**: bug ではなく debt。安全側の fallback が既に入っていて、
絵は出続け、不正なサンプリングも起きない。high でないのはデータ損失もクラッシュも
無いため、low でないのは 1 プラットフォームが device 喪失検出を持たない状態が
`GPULOSS-5`（macOS の実機確認）と macOS の recovery 実装をそのまま塞ぐため。

**検証**: fork 側の調査が先。`gpui_macos` に口が付いたら、Linux / Windows と同じ
identity 照合と loss polling のテストを macOS 腕に足す。

---

## MED-APP-41 | debt | zero-copy の可否が session 全体で 1 個なので、別 GPU の 2 枚目の window が main window の zero-copy も落とす

**該当**: `crates/ravel-app/src/project_state.rs`（`configure_viewer_surface` と
`viewer_surface_enabled: Arc<AtomicBool>`）、`crates/ravel-app/src/panels/viewer.rs`
（paint 側の capability 判定）

`viewer_surface_enabled` は `ProjectState` が 1 本だけ持つ共有 atomic で、評価
worker の `DisplayTransform` がそれを読んで「GPU テクスチャを出すか、CPU フレームを
出すか」を決める。**出力の形が session に 1 つしかない**ので、window ごとに
別の答えを持てない。

結果、`M8-platform/gpu-device-loss-recovery.md` の `GPULOSS-5` が完了条件に書いた
「device mismatch ならその window だけ CPU fallback」は、実装では
**session 全体が CPU fallback になる**。別 GPU に載った 2 枚目の window を開くと、
main window の zero-copy も一緒に落ちる。

**実害**: 小さい。絵は出続け（CPU 経路）、不正なサンプリングも起きない。マルチ GPU
機で分離 window を使ったときに main window のプレビューが遅くなるだけである。

**修正方針**: worker が 2 つの表現を同時に作るか、capability を window ごとに持って
paint 側が選ぶ。どちらも「zero-copy の可否の権威を 2 つにしない」という
`ZC-8` 以来の方針に触るので、per-window が実際に要る状況（マルチ GPU 機での分離
window）が出てから決める。

**severity の根拠**: bug ではなく debt。安全側の劣化であり、完了条件の記述が
アーキテクチャより広かった。low でないのは、計画書の完了条件と実装が食い違って
いる状態そのものが次の単位の設計を誤らせるため。

## MED-APP-42 | bug | macOS の自前 device 喪失では、退役したフレームが Global に残り続けることがある

**該当**: `crates/ravel-app/src/project_state.rs`（`report_gpu_device_loss`）、
`crates/ravel-app/src/panels/mod.rs`（`ViewerFrame` global）

`GPULOSS-5` は device epoch の交換（`restart_eval_worker`）と session の release で
`ViewerFrame` を blank にした。しかし **macOS の自前 device 喪失の経路
（`report_gpu_device_loss`）は blank しない** — zero-copy を切って CPU フレームを
1 枚要求するだけである。

要求が通れば次のフレームが上書きするので自己解消する。**要求が失敗する経路**
（評価がエラーで返る、worker が既に居ない）では、死んだ device のテクスチャを
運ぶ `GpuFrame` が global に残り続ける。paint 側の guard は identity 照合なので
不正なサンプリングは起きないが、**退役した pool への lease が解放されない**。

**実害**: 中程度。喪失時に一度だけ、そのフレーム分の VRAM が返らない。
`GPULOSS-4` のテストが `ViewerFrame::Frame` の publish を期待しているので、
blank を足すならそのテストの意図（「CPU フレームで描き続ける」）と両立させる形に
する必要がある。

**修正方針**: `report_gpu_device_loss` でも fence 付きで blank し、CPU フレームの
要求が成功したときにそれが上書きされる形にする。`GPULOSS-4` のテストは
「blank → CPU フレーム」の順を見るように書き換える。

**severity の根拠**: bug。ただしクラッシュも不正な絵も起こさず、喪失という
既に劣化した状態でしか踏めないので high ではない。low でないのは、GPU
リソースが返らない経路を残すため。


## MED-APP-43 | bug | macOS では素の Escape が GPUI に一切届かない

**該当**: `gpui_macos/src/window.rs` の `handle_key_event`（ピン rev
`a93d6ccd`、2939-2971 行）

`key_char` を持たないキー（Escape、矢印など）は、修飾キーが無いとまず
ウィンドウの input context に渡される:

```rust
if is_composing || is_ime_printable_key
    || (key_down_event.keystroke.key_char.is_none()
        && !modifiers.control && !modifiers.function && !modifiers.platform)
{
    let handled: BOOL = unsafe {
        let input_context: id = msg_send![this, inputContext];
        msg_send![input_context, handleEvent: native_event]
    };
    if let Some(handled) = ...do_command_handled.take() { return handled as BOOL; }
    else if handled == YES { return YES; }          // ← Escape はここで消える
    let handled = run_callback(PlatformInput::KeyDown(key_down_event));
    return handled;
}
```

`doCommandBySelector:` が呼ばれれば `do_command_by_selector` が KeyDown を
GPUI へ dispatch するので届く。**Escape ではそれが呼ばれず、
`handleEvent:` が YES を返して早期 return する。**

**実測**（2026-09-08、`ravel-widgets` の gallery を release で起動し、
`CGEvent` で送って `observe_keystrokes` にプローブを入れた）:

```
ESCPROBE tooltip entity alive, observer registered
ESCPROBE observer saw Keystroke { key: "tab", key_char: Some("\t") }
ESCPROBE not a dismissal
```

**Tab は届き、Escape は 1 行も出ない。** テキスト入力にフォーカスは無い状態。

**実害**: 中程度。`Window::dispatch_key_event` より下が全部走らないので、
**element のキーリスナ・アクション・`observe_keystrokes` のどれでも
Escape を受け取れない**。`.agents/rules/ux.md` の不変条件 10
（「Escape で離脱」）を満たすことが macOS では原理的に不可能になる。
現に効いていないもの: ツールヒントの Escape 消去、ドラッグの中止
（不変条件 4）。

**テストが通ることに騙されないこと。** `TestAppContext` はプラット
フォーム層を通らないので、`ravel-widgets` の
`escape_takes_down_the_showing` / `escape_dismisses_the_showing_and_nothing_else_does`
は**通るのに実機では動かない**。あの 2 本は「keystroke が配送されたら
正しく畳む」ことの証明であって、配送されることの証明ではない。

**修正方針**: フォーク側で `handleEvent:` の早期 return を Escape に対して
やめる（`do_command_handled` も `handled == YES` も見ずに `run_callback` へ
落とす経路を、`key_char` の無いキーに限って足す）。**上流に投げる価値のある
変更**だが、ユーザーの指示で上流 PR は保留中なのでフォークに載せる。
`gpui_macos` は手元で唯一検証できるプラットフォームなので、
`.agents/rules/` の「検証不能な cfg は判断を外に出す」の対象外。

**severity の根拠**: bug。クラッシュはせず、機能が無いだけ。だが
不変条件 10 と 4 の両方を macOS で満たせなくするので low ではない。

## MED-APP-48 | arch | `gpui-component` から `ravel-widgets` への移行が中途半端で、二重テーマ・クレート境界の歪み・テスト不能領域を生んでいる

**該当**: `crates/ravel-app/src/theme_tokens.rs:25, 140-203`, `crates/ravel-app/src/app_settings.rs:652-668`, `crates/ravel-dock/src/menu.rs:13-16`, `crates/ravel-widgets/src/tooltip.rs:30, 128`, `crates/ravel-app/src/settings_dialog.rs:1421, 1428, 1522`

`cx.tokens()` への移行後も、プロダクションコード **21 ファイル**（`ravel-app` 19、`ravel-dock` 2）が `gpui-component` の 15 サブシステム（`Root`, `TitleBar`, `AppMenuBar`, `PopupMenu`, `TabBar`, `Select`, `Accordion`, `Slider`, `DataTable`, `Progress`, `Radio`, `Popover`, `setting::*` 等）に依存し続けている結果、以下の構造的歪みが残っている:

- **二重テーマパイプライン**: `ravel-widgets` の `ThemeSpec` を毎回 `gpui_component::ThemeSet` JSON に変換して `ThemeRegistry` へ押し込んでおり、`ThemeRegistry` がリロード時にテーマを削除できないため `RavelThemes` を影のレジストリとして並走させている。
- **クレート境界の歪み**: `ravel-widgets` が `gpui-component` 依存を禁止しているため、ドッキング専用クレートである `ravel-dock/src/menu.rs` に汎用 `MenuTrigger` / `MenuButton` を間借りさせている。
- **二重オーバーレイとテスト不能**: `Root::tooltip_overlay` が `pub(crate)` のため `ravel-widgets` が別の `TooltipOverlays` Global を持ち、`gpui_component::setting` の内部が非公開のため `settings_dialog.rs` の設定コールバックをテストから直接呼べない。

**修正方針**: `gpui-component` 依存の残存 15 サブシステムについて「`ravel-widgets` へ自前移行するもの」と「意図的に残す最小境界」を棚卸しし、二重テーマ変換と `ravel-dock` へのメニュー間借りを解消する。

## MED-APP-49 | debt | パネル固有キーバインドがユーザー設定で上書きできず、コマンド/パネル追加に 6〜9 ファイルの同期編集が必要

**該当**: `crates/ravel-app/src/workspace.rs` (`PANEL_BINDINGS`, `for_each_command!`), `crates/ravel-ui/src/{command.rs, panel.rs, shell.rs, menu.rs}`, `crates/ravel-app/src/panels/mod.rs:1500-1514`, `assets/keybindings/default.toml`

- `assets/keybindings/default.toml` が GPUI キーコンテキストを表現できないため、パネル固有バインドが `workspace.rs` の `PANEL_BINDINGS` にハードコードされており、ユーザーの `keybindings.toml` で上書きできない（`docs/dev/add-command.md:60-62` にも記載）。
- コマンド 1 件（現在 106 種）の追加に 6〜8 ファイル、パネル 1 件（現在 17 種）の追加に 7〜9 ファイルの手動同期が必要。しかも `PanelKind` 17 種のうち **9 種**（`Dopesheet`, `CurveEditor`, `Waveform`, `Vectorscope`, `Histogram`, `Parade`, `TextEditor`, `ShaderEditor`, `LuaConsole`）は未実装の `PlaceholderPanel` のままメニュー・コマンド・プリセット表を膨らませている。

**修正方針**: `keybindings.toml` スキーマにオプションの `context` フィールドを足して `PANEL_BINDINGS` をデータ駆動へ統合する。未実装プレースホルダパネルは機能フラグまたはメニュー非表示にして表の肥大を抑える。

## MED-APP-50 | debt | `AppShell.properties` が完全に未使用、かつ `PropertiesGpuiPanel` も自前の `NodeRegistry` を複製している

**該当**: `crates/ravel-ui/src/shell.rs:80, 197-204`, `crates/ravel-app/src/panels/properties.rs:2154, 2459`

- `AppShell` がヘッドレスの `properties: ravel_ui::panels::properties::PropertiesPanel` を所有しているが、`ravel-app` のプロダクションコードから一切参照・更新されていない（`PropertiesGpuiPanel` は `SelectedPropertiesTarget` Global を直接読む）。
- `PropertiesGpuiPanel::new` が `ProjectState.registry: Arc<NodeRegistry>` を使わず、毎回 `register_builtins` で自前の `NodeRegistry` を新規構築している（`MED-APP-14` で指摘された `NodeEditorPanel` と同じ重複）。

**修正方針**: 未使用の `AppShell.properties` を配線するか削除し、`PropertiesGpuiPanel`（および `NodeEditorPanel`）が `ProjectState` の共有 `Arc<NodeRegistry>` を参照するよう統一する。

## MED-APP-51 | bug | 実行時の言語切替で `NodeEditorPanel` のキャッシュが旧言語のまま残り、`ravel-i18n` も全 2,426 箇所でグローバル `RwLock` を取る

**該当**: `crates/ravel-app/src/app_settings.rs:322`, `crates/ravel-app/src/panels/node_editor.rs:814-832, 847, 2634-2656`, `crates/ravel-i18n/src/lib.rs:16-25, 56-58`

- 実行時に設定画面からロケールを切り替えても、`NodeEditorPanel` の `settings_sub`（`:814-832`）は `edge_style` と `flow_direction` しか監視しておらず、キャッシュ済みの `node_labels` と `add_node_menu` が切り替え前の言語のまま残る。
- `ravel-i18n` はプロセスグローバルな `OnceLock<RwLock<LocaleStore>>` を使っており、コードベース全体 **2,426 箇所**の `t!()` 呼び出し（多くが `Render::render` 内）が毎回 `RwLock` を取得して `String` をヒープ確保する。またプロセスグローバルなためテスト間のロケール分離ができない（`panels/media_bin.rs:1323`）。

**修正方針**: `NodeEditorPanel` の設定購読でロケール変更を検知して `node_labels` / `add_node_menu` を再構築する。`ravel-i18n` はスナップショット `Arc<LocaleStore>`（`arc-swap` や世代番号付き読み込み）にしてロック競合とテスト分離の問題を解消する。
