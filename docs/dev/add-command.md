# コマンド・ショートカット・メニュー項目を追加する

> 索引: [`README.md`](README.md)

規約は [`.agents/rules/gpui.md`](../../.agents/rules/gpui.md) の
「Command path invariants」。

## チェックリスト

- [ ] `crates/ravel-ui/src/command.rs` の `CommandId` に variant を追加
- [ ] 同ファイルの `label_key()` にロケールキーを追加
- [ ] `crates/ravel-app/src/workspace.rs` の `for_each_command!` テーブルに追加
- [ ] `assets/locales/en.toml` / `ja.toml` にラベルを追加
- [ ] キーバインドを付けるなら `assets/keybindings/default.toml`
      （グローバルは文字列、パネル固有は `{ chord = "...", context = "..." }`
      またはその配列で記述する。どちらもユーザー上書きが効く）
- [ ] メニューに出すなら `crates/ravel-ui/src/menu.rs`
- [ ] ハンドラを置く（パネル固有なら `on_action`、それ以外は
      `RavelWorkspace::dispatch_command`）
- [ ] 文書を編集するコマンドなら、ハンドラは `ravel_core::edit` を通す
      （`ProjectState::commit_edit_ops`）。足し方は
      [add-edit-operation.md](add-edit-operation.md)
- [ ] `mise run check`

**忘れやすいもの**: ロケールキーは `CommandId` 全 variant を走査するテストが
強制する。`for_each_command!` テーブルの漏れは網羅 `match` がコンパイルエラーで
教えてくれる。

## 経路は 1 本だけ

```text
キーバインド / メニュー / ボタン
        └→ GPUI Action → 最も近い focus 上の on_action ハンドラ
                          └─ 未処理 → RavelWorkspace::dispatch_command()
```

やってはいけないこと:

- `actions!` を `workspace.rs` の外で宣言する
- Command ↔ Action の対応表を 2 つ持つ
- Global にコマンドを積んで別のエンティティが拾う（`Global<Option<Event>>`）
- `render()` の中でコマンドを処理する

`for_each_command!` の網羅 `match` が「テーブルに無い `CommandId`」を
コンパイルエラーにするので、テーブルが唯一の対応表になっている。

コンテキストメニューから既存のコマンドを出すときは
`ravel_app::workspace::command_action(cmd)` で Action を取り、
`window.dispatch_action(...)` に渡す。**Action 型を自分で名指ししない** —
名指しが増えると対応表が 2 つ目になる。

## キーバインドの置き場所

| 種類 | 置き場所 |
|---|---|
| グローバル（File / Edit / View / Playback …） | `assets/keybindings/default.toml` に `"Cmd+S"` のような文字列で記述。セクション名 + アクション名が `CommandId` と一致必須 |
| パネル固有（ツール切替、Fit View、Delete …） | 同じく `assets/keybindings/default.toml` に `{ chord = "P", context = "Viewer" }` または配列で記述。新コンテキストを増やす場合はパネルのルート要素に `.key_context(...)` を設定し（[`add-panel.md`](add-panel.md)）、`workspace::panel_for_key_context` にも 1 行足す |
| ユーザーによる上書き | `<config>/ravel/keybindings.toml`。既定と同じ形式（グローバル・`context` 付きの両方）で、起動時に上へ重ねる（`ravel_app::keybindings`） |

グローバル・パネル固有ともに `assets/keybindings/default.toml` が唯一の既定表で、
GPUI への登録（`workspace::build_keybindings`）と環境設定のキーバインド一覧
（`ravel_app::keybindings`）の両方が `KeyBindings` を読む。**バインドを直接
`KeyBinding::new` で足すな** — 一覧に出てこないショートカットができ、ユーザーには
「割り当てなし」と見える。また `KeyChord` の `Display` は保存形（`Cmd+S`）で、
画面表示には `KeyChord::display_label()`（macOS は `Cmd+`、非 macOS は `Ctrl+`）
を使う。

ユーザーファイルは既定へ**重ねる**（`parser::overlay_user_toml`）。同じコマンドを
別 chord に割り当てると既定の chord は外れ、chord が既定と衝突すればユーザーが
勝つ。ファイル内で同じ chord が衝突した場合は id の昇順で先のものが勝つ。
解釈できない行はその行だけ警告して捨てるので、1 行の typo が起動や他の
バインドを壊すことはない。**追加した経路は必ず `AppShell` 経由**にすること —
`build_keybindings` が全バインドに文脈述語を付けており（アセット由来は
`workspace_binding_context()` = `!Input && !PopupMenu && !AppMenuBar`、
パネル固有は自分の文脈を `panel_binding_context` で narrowing したもの
= `<パネル文脈> && !Input && !PopupMenu && !AppMenuBar`）、
そこを迂回して `KeyBinding` を作ると `MED-APP-16`（テキスト入力から矢印を奪う）と
`MED-APP-31`（開いたメニューからキーを奪う）が戻る。

生の `on_key_down` で修飾キーを見るのは、テキスト入力や一時的なドラッグモード
（Viewer の `H` ホールドなど）のような本当に低レベルな入力に限る。

## ハンドラの置き場所

- **パネル固有の意味を持つコマンド**（Delete、キーフレーム補間の変更など）は
  パネルの `on_action` で受ける。focus 階層で最も近いハンドラが勝つので、
  同じ Action を複数パネルが持ってよい
- **アプリ全体のコマンド**は `RavelWorkspace::dispatch_command()` の 1 箇所。
  ここが `AppShell::handle_command` を呼ぶ唯一の場所
- パネルが受けて処理しない場合は `cx.propagate()` で上へ流す
