# 動作中のアプリを外から編集する（ライブ編集ソケット）

> 索引: [`README.md`](README.md)

同じマシンのエージェントが、開いている文書を編集するための**ローカル接続口**。
計画は [`../implementation/M8-platform/ai-assistant-mcp.md`](../implementation/M8-platform/ai-assistant-mcp.md)
の `AI-4`。実装は `crates/ravel-app/src/live_edit/`（`protocol.rs` が I/O を持たない
プロトコル、`unix.rs` / `windows.rs` が通信路）。**このページは「どう使うか」だけ**で、
入口は [`../agent-api-reference.md`](../agent-api-reference.md)。

## 有効にする

既定は**閉じている**。global 設定（`<config>/ravel/settings.toml`）に書く。

```toml
[agent]
live_edit_enabled = true
```

- 値は**起動時に 1 回**読む。実行中に切り替えても口は開閉しない（再起動する）
- **プロジェクト層（`.ravprj` の設定）に書いても無視する。** 他人から届いた
  プロジェクトが口を開けられないようにするため
- 設定画面の項目は無い（設定ファイルだけ）
- **設定を触らずに開ける（テスト・自動操作向け）。** `ravel --live-edit-socket <path>`
  （環境変数 `RAVEL_LIVE_EDIT_SOCKET` でも可、フラグが優先）で、その起動だけ
  `live_edit_enabled` に関係なく `<path>` に口を開ける。既定のソケットは使わないので
  利用者の Ravel と混ざらない。CLI は `ravel-cli mcp --attach --socket <path>`
  （同じ環境変数でも可）。通常終了で口のファイルは消える。`kill` では残るが、
  次に同じ path へ開くときに掃除される

## 口の場所

| OS | 場所 | 権限 |
|---|---|---|
| macOS / Linux | `<runtime_dir>/ravel/live-edit.sock`（`runtime_dir` が無ければ `cache_dir`） | 親ディレクトリ 0700、ソケット 0600 |
| Windows | 名前付きパイプ `\\.\pipe\ravel-live-edit-<ユーザー SID>` | 現在のユーザーと SYSTEM だけ。リモートクライアント拒否 |

- TCP では待ち受けない
- 既存のソケットファイルに接続できなければ古いものとして消して作り直す。
  接続できれば別の Ravel が使用中なので、開かずに警告ログを出す
- アプリ終了時にソケットファイルを消す

## プロトコル

改行区切りの JSON。1 行 1 要求 → 1 行 1 応答。要求の 1 行は 4 MiB まで
（読み取りの応答だけは読む側が 64 MiB まで許す。下の「読み取り」）。

```text
-> {"id": 1, "ops": [<EditOp>, ...]}
<- {"id": 1, "ok": {"created": [{"kind": "layer", "id": 4}]}}
<- {"id": 1, "error": {"code": "layer-not-found", "index": 0, "message": "..."}}
```

- `ops` は [`add-edit-operation.md`](add-edit-operation.md) の `EditOp`（`"op"` タグ）
- 参照は id でもエイリアスでもよい。`as` で付けたエイリアスは同じ要求の後続の操作から、
  ネットワークの指定（`path: {"comp": "c", "layer": "l"}`）を含めて使える
- 1 要求は 1 回の `ProjectState::commit_edit_ops`。成功すれば undo が 1 段増え、
  Cmd+Z で戻る。何も変えない要求（空の `ops` を含む）は undo を積まない
- 失敗は全体が適用されない。`code` は `EditError::code()`、`index` は失敗した操作
- 壊れた JSON・形の違う要求は `{"id": null, "error": {"code": "bad-request", ...}}`

## 読み取り（`read`）

計画の `AI-7`。文書を変えない要求で、確認も undo の段も無い。

```text
-> {"id": 2, "read": "document"}
<- {"id": 2, "ok": {"project_path": "/p/a.ravprj" | null, "document": "<RON>"}}
```

- `document` は `ravel_project::document_to_ron` の文字列（`.ravprj` の文書と同じ形式）。
  JSON にしないのは、永続化形式が数値と id を正確に運べるため。受け取る側は
  `document_from_ron`
- `project_path` は素材の相対パスを解くため。未保存のプロジェクトは `null`
- `read` が `"document"` 以外なら `bad-request`。`read` と `ops` を両方持つ要求は `read` が勝つ
- 写しは構造共有のクローンを主スレッドで取り、RON への書き出しは
  バックグラウンドで行う（`live_edit::read_document`）。要求は 1 つずつ処理するので、
  確認待ちの削除があれば読み取りもその後ろに並ぶ
- 応答は文書全体なので 4 MiB を超えうる。上限は読み取り側（CLI の `live::live_read`）が
  64 MiB で持つ。要求の側は 4 MiB のまま（[`mcp-cli.md`](mcp-cli.md)）

## 画面の撮影（`capture`）

文書を変えない要求で、確認も undo の段も無い。主ウィンドウ（`WindowRegistry::main`）だけを PNG にする。

```text
-> {"id": 3, "capture": {"target": "window", "path": "/abs/shot.png"}}
<- {"id": 3, "ok": {"path": "/abs/shot.png", "width": 3600, "height": 2098}}
```

- `target` は今は `"window"` のみ（省略可）。要求の種類を増やす入口で、UI 要素ツリーなど
  別の検査も同じ `capture` / `read` の並びに足す。`path` は絶対パス（書くのはアプリで、
  作業ディレクトリが CLI と違うため）。違反は `bad-request`
- macOS: ウィンドウの `NSView` から CGWindowID を取り、`screencapture -x -o -l <id>` で
  そのウィンドウだけを書く（`live_edit::capture`）。前面化は要らず、上に別ウィンドウが
  重なっても写らない。画像は Retina のピクセル単位（ポイントの 2 倍）
- 取得は主スレッド、`screencapture` の待ちと PNG ヘッダの読みはバックグラウンド
- エラー: `unsupported-platform`（macOS 以外）、`no-window`（主ウィンドウが無い）、
  `capture-failed`（画面収録の権限が無い、ウィンドウが画面に無い、など）
- パネル単位の切り出しは未対応（ウィンドウ全体を撮る。要素の矩形は下の `inspect`）

## UI 要素ツリーの検査（`inspect`）

文書を変えない要求で、確認も undo の段も無い。主ウィンドウの、直前に描画したフレームにある
`debug_selector` 付きの要素（名前と矩形。ウィンドウ座標・ポイント単位）と、親の矩形から
はみ出した要素を返す。

```text
-> {"id": 5, "inspect": {"target": "window"}}
<- {"id": 5, "ok": {"debug_build": true,
     "elements": [{"selector": "timeline/toolbar", "bounds": {"x": 0, "y": 30, "width": 900, "height": 28}}, ...],
     "clipped": [{"selector": "timeline/toolbar/timecode/input", "ancestor": "timeline/toolbar/timecode",
                  "overflow": {"top": 0, "right": 0, "bottom": 2, "left": 0}}]}}
```

- 親子は `/` 区切りの名前で表す（gpui の読み口は平らな表）。`clipped` は各要素を、名前の
  接頭辞のうち実在する最も近い祖先と比べ、はみ出した辺と量（pt）を返す純粋関数
  （`live_edit::inspect::clipped`）。0.5pt 以下の差は丸め誤差として無視する
- **debug ビルドだけ**: 名前を記録するのは `debug_assertions` のときだけ。release ビルドは
  何も記録せず、`elements` も `clipped` も空で、`debug_build` が `false` になる
- 付いている名前: パネルは種別（`PanelKind::panel_id`。`timeline`、`viewer`、`properties` …、
  `ravel-dock` が各ペインの内容領域に付ける）。同じ種別を 2 つ開くと名前が重なり、
  片方だけが残る。Timeline は `timeline/toolbar`、`timeline/toolbar/timecode`、
  `timeline/toolbar/timecode/input`（タイムコードをクリックして編集中のときだけ存在）。
  新しく足すときは、見たい要素の宣言に `.debug_selector(|| "panel/part".to_owned())` を付ける
- テキストは返さない: gpui の読み口は矩形だけで、文字列は取れない
- エラー: `no-window`（主ウィンドウが無い）

## 削除は確認ダイアログで承認されるまで保留される

`RemoveComposition` / `RemoveLayer` / `RemoveNode` を 1 つでも含む要求は、拒否も
適用もせず**確認待ち**にする（`AI-5`）。確認は MCP クライアントの画面ではなく
Ravel の画面で取る（クライアントの自動承認に左右されないため）。

- `LiveEdit` がウィンドウを持たないので、`LiveEditEvent::ConfirmRemoval` を
  `EventEmitter` で出し、ウィンドウを持つ `RavelWorkspace` が購読してダイアログを開く。
  Global にも `render()` にも載せない
- ダイアログは消すものを列挙する（コンプ名・レイヤー名・ノードの種類と id）。名前は
  文書の中身なので、文字として表示するだけ
- **承認** → 1 回の `commit_edit_ops`（undo 1 段）で適用して `ok` を返す
- **拒否** → 文書を変えず `confirmation-denied`（`index` は最初の削除の位置）。
  Escape・閉じるボタン・ほかのダイアログが開いていた・購読者がいない、も同じ。
  答えは 1 回きりの送信側で、落ちた（答えなかった）ことが「拒否」になるので、
  拒否を忘れずに書く経路は無い
- 待っている間、その接続のスレッドは応答を待つ。**ほかの接続の要求は順番に待つ**
  （受け付けは 1 要求ずつ）。確認待ちに終わりは無い（閉じるまで）
- 確認待ちの間に文書が変わった（利用者が編集した・別のプロジェクトを開いた）場合は、
  承認されても適用せず `document-changed` を返す。質問したときと同じプロジェクト（`ProjectState::generation`）で文書も一致するときだけ適用する。
  開き直した同じ内容の文書は別物として扱う
- `Disconnect` は確認しない。`EditOp::is_destructive()` は分類で、確認の条件ではない
  （条件は `protocol::first_removal`）
- 「上書き」（既存ファイルへの上書き書き出し、保存先の変更）を確認する対象は、
  今の `EditOp` に**無い**。その操作ができたときに同じ経路へ足す
- `set_keyframes` / `clear_animation` / `set_expression` / `set_layer` も確認しない（undo で戻る）。駆動されたチャンネルへの
  `set_keyframes` は `driven-parameter` で拒否する
- 駆動されたパラメータへの書き込みは、従来どおり `driven-parameter` で拒否する

## 呼ぶ側

`ravel-cli mcp --attach` の `live_edit` ツールが、この口へつなぐ（
[`mcp-cli.md`](mcp-cli.md)）。口の場所は `ravel_project::paths::live_edit_endpoint()`
の 1 か所で決まり、アプリと CLI の両方がこれを呼ぶ。
