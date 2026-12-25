# closed / medium — ravel-app / ravel-ui（シェル・パネル・状態管理）

解決済みの medium 項目。個票は起票時のまま残し、各項目の **解決済み** 行が結果を記録している。

未解決分は [`../medium/app-shell.md`](../medium/app-shell.md)。

---

## MED-APP-01 | bug | 分離パネルの OS ウィンドウを閉じるとシェルが desync、`reattach_window` は dead API

> **解決済み**: PR #236（2026-08-01）。全ウィンドウ同型モデルで**故障モード自体が
> 消えた**。分離ウィンドウは全て `on_window_should_close` を登録し、クローズは
> 必ず `AppShell::close_window` を通る（＝レイアウトからの窓削除 + インスタンス
> 破棄）。論理 `WindowId` ↔ GPUI ハンドルの表は `WindowRegistry` 1 つに集約され、
> `DetachedWindowHandles` と `reattach_window` は削除した。多重インスタンス化に
> よりクローズは非可逆でも喪失にならない（同じパネルは View トグルで出し直せる）。
> 統合テスト: `tests/detached_window_host.rs`。設計は
> `docs/implementation/M3-responsiveness/free-pane-docking.md` の `DOCK-6`。

**該当**: `crates/ravel-app/src/workspace.rs:566-605`, `crates/ravel-ui/src/shell.rs:132-145`

`AppShell::reattach_window` は「分離 OS ウィンドウがユーザーに閉じられたときホストが呼ぶ」と
文書化されているが呼び出し元がゼロ。`open_detached` はクローズハンドラを登録しない。

タイトルバーで分離ウィンドウを閉じると、そのパネルはどこにも表示されなくなり
（メインドック内では hidden、ウィンドウは消滅）、`DetachedWindowHandles` に stale ハンドルが残り、
シェルは分離状態のままになる。復帰手段は Cmd+Shift+R（「最後に分離したパネル」へのフォールバック）だけ。

**修正方針**: 分離ウィンドウに `on_window_should_close` を登録し、
`shell.reattach_window(id)` を呼んでパネルをドックへ復帰させる。

**引受先**: `docs/implementation/M3-responsiveness/free-pane-docking.md` の `DOCK-6`。
全ウィンドウ同型モデルでは分離窓クローズ = インスタンス破棄となり、
「シングルトンの行方不明」という故障モード自体が消える。現行系への
先行修正はしない（計画の決定事項）。

---

## MED-APP-11 | debt | クラッシュ復旧ジャーナルが core に存在するが完全に未配線

**該当**: `crates/ravel-core/src/undo/{journal,recovery}.rs`（`crates/ravel-app` に呼び出し元なし）

> **解決済み**: `SWEEP-1-01`（PR #665）。削除で解決。ジャーナル・スレッドプール群を削除し、
> `tokio` / `bincode` を外した。理由は [ADR-0002](../../docs/adr/0002-remove-crash-journal.md)。

ジャーナルの writer / reader と `recover()` のリプレイ機構は実装・テスト済みだが、
アプリは編集時にジャーナルを書かず、起動時に復旧も試みない。
オートセーブ無し（MED-APP-10）+ 保存失敗が不可視
（[CRIT-02](../closed/CRIT-02-save-failure-invisible-and-swallows-quit.md)）と組み合わせると、
クラッシュ時に最後の手動保存以降の作業がすべて失われる。

**修正方針**: `DocumentStore` のコミットにジャーナル書き込みを配線し、起動時に復旧プロンプトを出す。
より安価な暫定策としてオートセーブを先に入れる。

**関連**: [medium/core-evaluator.md](medium-core-evaluator.md) の MED-CORE-08（core 側から見た同じ問題と設計上の障害）

---

## MED-APP-12 | bug | GPU コンテキスト初期化が起動時に panic、エラーダイアログ無し

**該当**: `crates/ravel-app/src/project_state.rs:184`

> **解決済み**: フェーズ A2。`ProjectEvent::GpuInitializationFailed { error }` が
> 起動時の初期化失敗を通知に落とす（`crates/ravel-app/src/project_state.rs:96-98`）。

`GpuContext::new_blocking().expect("GPU context initialization failed")` —
wgpu がアダプタを得られないマシン / ドライバでは毎回の起動でクラッシュする。
同ファイルのメインウィンドウ失敗経路（`main.rs:101-105` はログ出力して正常終了）と不整合。

**修正方針**: エラーを伝播させて致命的エラーダイアログを表示する
（またはウィンドウ経路と同様に log-and-quit）。

---

## MED-APP-16 | bug | 資産由来のキーバインドが context なしで登録され、テキスト入力から矢印キーを奪う

**該当**: `crates/ravel-app/src/workspace.rs:256`, `assets/keybindings/default.toml:45-46`

> **解決済み**: フェーズ A。資産由来のバインドはすべて `Some("!Input")` context で
> 登録され、フォーカス中のテキスト入力が矢印・編集・クリップボードを保持する
> （`crates/ravel-app/src/workspace.rs:254-259`）。

キーバインド資産から読んだ**全バインドが context `None`（グローバル）**で登録される。

```rust
// workspace.rs:256
out.push(KeyBinding::new(&gpui_chord, $Action, None));
```

`default.toml:45-46` は `step_forward = "Right"` / `step_backward = "Left"`。
context なしのバインドはあらゆる context でマッチするため、テキスト入力に
フォーカスがある状態でも矢印がアクションに食われる。

gpui-component の Input は `Left` / `Right` を**アクションとして処理している**
（`InputState::left` / `right` を `on_action` で登録。バインドは `Some("Input")`
context 付き）。両方がマッチするので、どちらが勝つかは登録順に依存する
不安定な状態になっている。

同じファイルのパネル固有バインド（`workspace.rs:269-284`）は
`Some(panels::node_editor::KEY_CONTEXT)` などを正しく渡しており、
**資産由来のバインドだけが穴**。

**修正方針**: 資産に context 欄を追加し、矢印・単独英字のような単一キー系を
パネル context か否定述語に閉じる。GPUI の context predicate は `!` / `&&` /
`||` / `>` を解釈するので、Input の key context（`"Input"`）に対して
`Some("!Input")` が書ける。

**検証**: テキスト入力にフォーカスがある状態で `Right` を押してもフレームが
進まず、キャレットが動くテスト。フォーカスが無い状態ではフレームが進むテスト。

---

## MED-APP-18 | bug | ScrubInput のテキスト編集が全選択で始まらない（`defer_in` のタイミングで dispatch が捨てられる）

**該当**: `crates/ravel-app/src/widgets/scrub_input.rs:221-232`

> **解決済み**: フェーズ A。`begin_edit` が `SelectAll` の dispatch をやめ、
> `state.set_selected_range(0..text_len, cx)` を直接呼ぶ。回帰テストは
> `text_edit_starts_with_the_value_selected`
> （`crates/ravel-app/src/widgets/scrub_input.rs:221-230`, `:490-503`）。

クリックでテキスト編集に入るとき、値を全選択して打ち始めれば置き換わるように
`SelectAll` を dispatch している。

```rust
// scrub_input.rs:226-232
let editor = cx.new(|cx| InputState::new(window, cx).default_value(text));
editor.update(cx, |state, cx| state.focus(window, cx));
// Select the whole value so typing replaces it (AE behavior). The
// action must dispatch after the Input has rendered into the tree.
cx.defer_in(window, |_this, window, cx| {
    window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
});
```

`SelectAll` の受け側は存在する。gpui-component の Input はルート div に
`key_context("Input")` と `track_focus(state.focus_handle)` を張り、
`on_action(window.listener_for(&self.state, InputState::select_all))` を
登録している。

**問題は dispatch のタイミング**。`cx.defer_in` は現在のエフェクトサイクル末尾で
流れるため、その時点で新規作成した Input の div はまだ dispatch ツリーに
入っていない（次の render で入る）。`window.dispatch_action` はハンドラを
見つけられず**黙って捨てられる**。コメントの意図（"after the Input has
rendered"）は正しいが、`defer_in` はそれを保証しない。

**修正方針**: `window.on_next_frame` で dispatch すれば 1 フレーム後になるが、
打ち始めが速いと取りこぼすため再発する。gpui-component は narusenia の fork
（`Cargo.toml:33-34`）なので、**上流に公開の `select_all` を足して直接呼ぶ**のが
確実（`InputState::select_all` は現在 `pub(super)`、公開されている
`set_value` / `selected_range` では選択範囲を設定できない）。

**検証**: 編集に入った直後の `selected_range()` が値全体になるテスト。

---

## MED-APP-22 | bug | `Cmd+Shift+D` の直後の `Cmd+Shift+R` が空振りする

> **解決済み**: PR #247（2026-08-01）。分離窓は「あるペインの周りに開く窓」なので、
> 開いた時点でそのペインへ focus を渡すようにした（ホストのフレームではなく）。
> `FocusedPanelGlobal` は実 focus イベントに従う規約のままで、グローバルの直書きは
> していない。回帰テスト `a_detached_window_focuses_the_pane_it_was_opened_around`。

**該当**: `crates/ravel-app/src/window_host.rs`（`WindowHost::new` の focus）、
`crates/ravel-ui/src/shell.rs`（`handle_reattach`）

detach で開いた窓はホスト自身の `focus_handle` にフォーカスするので、移された
インスタンスは `FocusedPanelGlobal` に入らない。一方で元の窓ではそのパネルの
`on_focus_out` が走って `FocusedPanelGlobal = None` になるため、続けて
`Cmd+Shift+R`（フォーカス窓のパネルをメインへ戻す）を押しても対象が解決できず
何も起きない。**分離窓のパネルを 1 回クリックすれば動く**。

キーボードだけで detach → 即 reattach という自然な操作が沈黙するのが問題で、
ユーザーには「ショートカットが壊れている」ように見える。

→ 分離窓を開いたときに、移送したインスタンスのペインへフォーカスを渡す
（ホストの focus_handle ではなくペイン側）。DOCK-10 の実機確認で決定論的に再現。

---

## MED-APP-23 | gap | 4 つのパネルに View トグルコマンドが無く、メニューから開けない

> **解決済み**: 2026-08-05。`CommandId::ViewToggle{TextEditor,ShaderEditor,
> LuaConsole,RenderQueue}` を追加し、`COMMAND_TABLE` / `label_key()` /
> `for_each_command!` テーブル / View メニュー / ロケール（en / ja）まで配線した。
> 4 つとも既存の `toggle_panel(PanelKind::…)` に乗るので `AppShell::handle_command`
> の分岐は 1 行ずつで、`ViewToggleScopes` のような例外にはしていない。
> **この 4 つにキーバインドは付けていない。** `assets/keybindings/default.toml`
> の `[view]` は `Alt+1`〜`Alt+6` を Timeline / Node Graph / Viewer /
> Properties / Curve Editor / Scopes に割り当てている。当初 `toggle_outliner`
> と `toggle_media_bin` も未割り当てだったが、こちらは常用パネルなので
> **後追いで `Alt+7` / `Alt+8` を付けた**（ユーザー判断、2026-08-05）。
> Text Editor / Shader Editor / Lua Console / Render Queue の 4 つは
> 中身がまだプレースホルダで常用しないため、意図的に未割り当てのまま残す。
> 再発防止の網羅テストは 2 本ある。`ravel-ui` の
> `every_panel_kind_is_reachable_from_a_view_toggle_command` は対応表を
> 書き下さず、`view.toggle_*` の全コマンドを実際に dispatch して各
> `PanelKind` の在否が反転するかで到達性を判定するので、**トグルコマンドの
> 無い `PanelKind` を足すと落ちる**。`every_view_toggle_command_appears_in_the_view_menu`
> はその裏返しで、**View メニューに項目を持たない `view.toggle_*` があると
> 落ちる** — この issue の症状は「コマンドが無い」ではなく
> 「メニューから開けない」なので、メニュー側にも歯止めが要る。
> 開閉そのものは
> `view_toggle_commands_reach_the_editor_and_queue_panels` が固定する。
> これで `REQ-UI-005` の受入条件「全プリセットで全 16 パネルの View トグルが
> 機能する」が埋まった。

**該当**: `crates/ravel-ui/src/command.rs:45-53`（`ViewToggle*` は 9 個）、
`crates/ravel-ui/src/shell.rs:29-35`（`SCOPE_PANELS` が 4 種をまとめて動かす）、
`crates/ravel-ui/src/panel.rs`（`PanelKind::ALL` は 16 種）

`ViewToggle*` は 9 コマンドで、`ViewToggleScopes` が Waveform / Vectorscope /
Histogram / Parade の 4 種をまとめて動かすので、**到達できるのは 12 種**。
残る 4 種 — **TextEditor / ShaderEditor / LuaConsole / RenderQueue** — には
対応するコマンドが存在しない。プリセットが最初から配置していない限り、
ユーザーがそのパネルを開く手段が無い。

ドッキング側の穴ではない。レイアウトモデルは 16 種すべてを扱え、
`every_panel_toggles_into_every_preset`（`ravel-ui`）が 16 × 4 の全組み合わせで
既定スロットへの挿入が成立することを固定している。**欠けているのはコマンド層**。

これが埋まるまで **REQ-UI-005 の受入条件「全プリセットで全 16 パネルの View
トグルが機能する」は満たせない**（`docs/requirements/REQ-UI.md` で未チェックの
まま残してある）。

→ `CommandId::ViewToggle{TextEditor,ShaderEditor,LuaConsole,RenderQueue}` を足し、
`for_each_command!` テーブル・View メニュー・ロケール（en / ja）・
`assets/keybindings/default.toml`（付けるなら）まで通す。
手順は `docs/dev/add-command.md`。既存の `toggle_panel(PanelKind::…)` に乗るので
シェル側の分岐は 1 行ずつ。

---

## MED-APP-24 | bug | View トグルでパネルを開いても実フォーカスが移らず、シェルと GPUI の認識がずれる

> **解決済み**: 2026-08-05。**実 GPUI フォーカスを唯一の真とする側**に寄せた。
> `toggle_panel` は `self.focused` を書くのをやめ、挿入したインスタンスを
> `CommandOutcome::OpenPanel { instance }` としてホストへ返す。
> `RavelWorkspace::dispatch_outcome` がそれを受けて
> `window_host::focus_pane` でそのペインへ**実フォーカス**を渡し、返ってくる
> focus イベントが `track_panel_focus` 経由で `FocusedPanelGlobal` を張り替え、
> その値が次の dispatch の `set_focused_instance` でシェルへ戻る。
> **`focused` を書く経路がホスト由来の 1 本だけ**になったので、2 つの状態が
> 別々に動くことはない（`MED-APP-22` が分離窓側で採った解き方のメイン窓版）。
> detach / reattach の対象決定（`handle_detach` / `handle_reattach`）は無改変で、
> `self.focused` の意味が「シェルの意見」から「実フォーカスの写し」に変わっただけ。
> 回帰テストは `crates/ravel-app/tests/detached_window_host.rs` の
> `view_toggle_focuses_the_panel_it_opened` と
> `detach_after_a_view_toggle_moves_the_opened_panel`。後者は修正前だと
> トグル前に focus していた Viewer のほうが分離されて落ちる。
> `ViewToggleScopes` は 4 枚同時に開くコマンドなので、どれを focus すべきか
> 決まらない。**今回はフォーカスを動かさないまま**にした（シェル側も書かないので
> 乖離は生じない）。
> ダイアログが出ている間は focus を動かさない（`window.has_active_dialog`）。
> パネルは背後で開くが、設定ダイアログに入力中のフォーカスを奪わない。
>
> **起票時の分析はここが間違っていた**（下の本文はその起票時のまま）:
> 「シェルと GPUI が別々に focused を持って**ずれる**」と書いたが、実際には
> `RavelWorkspace::dispatch_command` が `handle_command` の**前**に
> `set_focused_instance(FocusedPanelGlobal)` でシェルを上書きしている
> （`workspace.rs:667-670`）。だから `toggle_panel` の `self.focused = Some(id)` は
> **次のコマンドで必ず捨てられる死んだ書き込み**で、勝負がついた状態が
> 「ずれる」ことは無かった。**常にグローバル側が勝つ。**
> 症状も起票時の記述より単純で、「予測できないほうが分離する」のではなく
> **トグルで開いたパネルは分離対象に一度もならない**（直前に focus していた
> パネルが分離される）。回帰テスト
> `detach_after_a_view_toggle_moves_the_opened_panel` がこれを固定していて、
> 修正前は `left: [Viewer], right: [Dopesheet]` で落ちる。
> 修正の方向（実フォーカスを唯一の真にする）は変わらないが、**動機は
> 「2 つの状態の同期」ではなく「死んだ書き込みを消して、ホストに本物の
> フォーカス移動をさせる」**。

**該当**: `crates/ravel-ui/src/shell.rs:298-311`（`toggle_panel` が
`self.focused = Some(id)` を書く）、`crates/ravel-app/src/panels/mod.rs:931`
（`PanelViews::focus_pane`）、`crates/ravel-app/src/window_host.rs:796`
（その唯一の呼び出し元）

`AppShell::toggle_panel` はパネルを挿入したとき **ヘッドレスの
`self.focused` を新しいインスタンスへ移す**。ところが GPUI ホスト側で
`PanelViews::focus_pane` を呼ぶのは**分離ウィンドウを開くときだけ**で、
メインウィンドウの挿入経路には対応する処理が無い。`focused_panel()` /
`focused_instance()` は `crates/ravel-app/src` から**一度も呼ばれていない**。

結果、View メニューまたは `Alt+N` でパネルを開いた直後に 2 つの状態がずれる:

- **シェル**は新しいパネルを focused とみなす
- **GPUI の実フォーカス**は直前のパネルに残ったまま。タブバーの
  focused 表示は `FocusedPanelGlobal`（実フォーカスイベント由来）なので、
  **画面には古いパネルが focused と出る**

帰結が 2 つ。1 つ目は素直な不便で、開いたパネルにキーボード操作が行かない。
2 つ目のほうが重い: `self.focused` は
`handle_detach`（`shell.rs:353`）と `handle_reattach`（`:383`）の**対象決定に
使われている**ので、パネルを開いた直後に `Cmd+Shift+D` を押すと
**画面上 focused と表示されていないほうのパネルが分離する**。ユーザーには
どのパネルが動くか予測できない。

`MED-APP-22`（分離窓を開いた直後の `Cmd+Shift+R` が沈黙する）と同じ
「シェルの focused と GPUI の実フォーカスの乖離」で、あちらは分離窓側を
`focus_pane` で塞いだ。**これはそのメインウィンドウ側の片割れ**。

`MED-APP-23`（#286）で View トグルが 16 種すべてに届くようになり、
`Alt+7` / `Alt+8` も付いたので、この経路を通る頻度が上がっている。

→ `CommandOutcome` にフォーカス移送を載せるか、ホストがコマンド適用後に
`shell.focused_instance()` と実フォーカスを突き合わせて `focus_pane` を
呼ぶ。**どちらか一方を単一の真とすること** — 2 つの focused 状態を
別々に更新し続けると同じずれが別の経路で再発する。

**検証**: トグルでパネルを開いた直後の `FocusedPanelGlobal` が
そのパネルであることを見る GPUI 統合テスト（実フォーカスに依存するので
ヘッドレスでは足りない）。開いた直後の `Cmd+Shift+D` が
**そのパネルを**分離することのテスト。

## MED-APP-30 | perf | ノードエディタのラバーバンド選択中に Properties が作り直され続ける

**解決済み**: PR #344。因果は起票時の「未確認」どおりで、バンドのマウス移動
ハンドラが毎 move で無条件に選択を公開していた。ガードは全呼び出し側が通る
`set_selected_nodes` の中（`selection_matches` なら早期 return）と、
`CanvasSelection` と `PropertiesTarget` の両方を抑える
`publish_band_selection` に置いた。`refresh_from_document` の意図的な
再公開（選択が同じでも値・露出・driven が動いたとき）は経路が別なので無傷。

**該当**: `crates/ravel-app/src/panels/node_editor.rs:1760-1764`, `:1923-1949`
（バンドの選択公開）、`crates/ravel-app/src/panels/properties.rs:1802`
（`refresh_values_checked`）

ラバーバンドでノードを囲っている間、Properties が目に見えて荒ぶる。

バンドはドラッグ中に選択を公開し、Properties は選択が変わるたびに
セクションを組み直す。`MED-UI-02`（Properties が再生中フレームあたり 2 回
全セクションを再構築）と同じ経路で、**マウス移動のたびに**それが起きる。

`HIGH-28` と同じ再構築経路なので、**ジェスチャ中の再構築を抑える修正が
入れば一緒に収まる可能性がある**。

**未確認**: 「マウス移動ごとに選択が公開されている」ことをソースで特定できて
いない（バンドの公開箇所は `LOW-APP-03` が指す行を参照）。
着手時にまずそこを確かめること。

**修正方針**: バンド中は選択の公開をドラッグ終了までまとめる。
最低でも、前回公開した集合と同じなら公開しない。

## MED-APP-25 | bug | Subnet のコピー＆ペーストが内部グラフの `NodeId` を複製しない

**解決済み**: PR #346。個票が名指ししていたとおり、採番規則を 2 本にせず
既存の再帰に載せた。`Graph::duplicate_nodes_with_fresh_ids` がエッジ無しの
scratch `Graph` を組んで `allocate_duplicate_node_ids` →
`duplicate_with_id_map` → `remap_parameter_node_outputs` にそのまま流すので、
入れ子の全階層の採番も `ChannelSource::NodeOutput` の付け替えも既存コードが担う。

`HIGH-27`（Timeline が Subnet の中へ降りる）の前提でもあった — 行を bare
`NodeId` でアドレスする前提が、内部 ID の重複があると崩れるため。

`NodeEditorPanel::paste_content`（`crates/ravel-app/src/panels/node_editor.rs:1735`）は
ノード自身に `NodeId::next()` を採るが、`node.clone()` が `node.subnet`
（`Arc<Graph>`）を丸ごと写すため、**内部グラフのノード ID が複製元と同一のまま
残る**。

これは `Evaluator` が明文化している不変条件を破る:

```rust
/// (`NodeId::next`), so nodes from every graph (root graph, layer networks)
/// share one registry while cache/dirty state is keyed by full path.
processors: HashMap<NodeId, Arc<dyn NodeProcessor>>,   // crates/ravel-core/src/eval.rs:1348
```

プロセッサ表は平坦な `NodeId → Processor` の写像なので、複製元と複製先の内部
ノードが 1 エントリを奪い合う。

正しい形は既にある。`Graph::duplicate_with_fresh_ids`（レイヤー複製が使う）は
`allocate_duplicate_node_ids`（`crates/ravel-core/src/graph.rs:663`）で
`node.subnet` を**再帰走査して採番し直す**。`paste_content` だけがその再帰を
していない。

**いつから踏めるようになったか**: `NETIF-5`（Add Node から Subnet を作る）と
`NETIF-6`（Collapse to Subnet）が入るまで、Subnet はテストフィクスチャと
デモデータの外に存在できなかった。**ユーザーが Subnet を作れるようになった
時点で初めて到達可能になった**。

**修正方針**: `paste_content` の ID 採番を `allocate_duplicate_node_ids` と
同じ再帰形に寄せる。写像を先に全階層ぶん作ってから
`duplicate_with_id_map` 相当で写すのが既存の形。**2 箇所に別々の採番規則を
置かない**こと。

**検証**: Subnet ノードをコピー＆ペーストして、複製元と複製先の内部ノード ID が
交わらないテスト（`ravel-app` のパネルテストで書ける）。入れ子の Subnet
（Subnet の中の Subnet）でも交わらないこと。

---

## MED-APP-26 | bug | 「プロジェクトへ露出」のトグルが片道 — チェックボックスに見えて解除できない

> **解決済み**: PR #348（2026-08-09）。`toggle_exposed_parameter` が
> `declared` で分岐し、宣言済みなら既にあった `remove_declaration` を呼ぶ。
> どちらの半分が走るかは**描画時のフラグではなくドキュメントを読み直して**
> 決めるので、1 フレーム前の状態で撤回が二重宣言に化けることがない。
> 束縛を辿って名前を取るため、改名済みの宣言も正しく外れる。
> **束縛は一意でない**（`bound_to` の docstring がそう書いている）ので、
> トグルはそのパラメータに束縛された宣言を**全部**外す — 先頭 1 件だけ外すと
> チェックが埋まったままになり、クリックが無視されたように見える。
> ツールチップは状態で出し分ける（`properties.toggle.exposed_remove`）。
> `exposed-parameters-plan.md` の「押し戻しで取り消さない」という判断は
> **この修正で撤回した**（理由は同計画書に記録）。

**該当**: `crates/ravel-app/src/panels/properties.rs:598-631`（`exposed_toggle_button`）、
解除の実体は同ファイル `:2548`（`remove_declaration`）

ボタンは `declared` で `SquareFilled` / `Square` を塗り分け、**チェックボックスとして
描かれている**のに、`on_mouse_down` は状態を見ずに常に `expose_parameter` を呼ぶ。

```rust
let (icon, color) = if declared { (SquareFilled, active) } else { (Square, muted) };
…
.on_mouse_down(MouseButton::Left, move |_, _window, cx| {
    …this.expose_parameter(node_id, &key, cx);   // declared でも同じ
})
```

一度露出させると、その場では戻せない。`remove_declaration` は同じパネルに
既にあり、宣言セクション側の削除ボタン（`:513`）からは呼ばれている
— **繋がっていないだけ**。

対比: ポートの露出は `node_editor.rs:1147` の `toggle_param_port` が
`param_port_index(key).is_some()` で分岐して正しくトグルする。

**修正方針**: `declared` で分岐し、真なら `remove_declaration` を呼ぶ。
`toggle_param_port` と同じ形にする。ツールチップも状態で出し分ける。

---

## MED-APP-27 | bug | Tab で開くノード検索パレットがカーソル位置に来ない（キャンバス中央固定）

> **解決済み**: PR #348（2026-08-09）。`last_pointer`（キャンバスローカル）を
> `on_mouse_move` で持ち、`pointer_or_canvas_center` が使用時にキャンバス矩形の
> 内側かを検査して返す。ポインタがキャンバス外、または一度も乗っていない
> ときだけ従来どおり中央へ落とす。

**該当**: `crates/ravel-app/src/panels/node_editor.rs:2517-2536`（`on_search_palette`）

```rust
let (w, h) = self.canvas_size.get();
let local = (w * 0.5, h * 0.5);      // ← 常にキャンバス中央
```

ダブルクリック経路（`:2816`）は `event.position` を渡しているので、
**同じパレットが開き方によって違う場所に出る**。Tab は手を止めずに使う操作なので、
毎回中央へ視線が飛ぶ。置かれるノードの位置も中央になる。

**修正方針**: 最後のポインタ位置を持っておき、Tab のときそれを渡す。
ポインタがキャンバス外なら現在どおり中央へ落とす。

---

## MED-APP-28 | bug | Timeline のバードラッグが複数選択を無視して 1 レイヤーしか動かさない

> **解決済み**: PR #348（2026-08-09）。**個票の修正方針だけでは足りなかった**:
> バーの mousedown は `LayerClickMode::Replace` で
> `layer_selection_after_click` を通しており、**ドラッグが始まる前に選択が
> 1 枚へ潰れていた**。押下時点で「掴んだバーが既に選択に含まれるなら選択を
> 保つ」に変え、動かさずに離したときだけ mouseup で 1 枚へ絞る
> （`MoveKeyframe` が既に使っていた `collapse_on_click` と同じ規則）。
> そのうえで `MoveBar` / `TrimIn` / `TrimOut` の 3 つが
> `Vec<BarBaseline>` を持ち、`operation_targets` からロック済みを除いて作る。
> **トリムも含めた**（個票が「同じ形」と書いていたもの）。制限は
> レイヤーごとに自分の表示区間で掛かる。1 マウス移動 = 1 `apply_document`。
> ジェスチャが**始まらない**押下（修飾クリック / ロック済み / バーを外した
> 押下）は普通のクリックなので、その場で選択を 1 枚へ絞る — mouseup 側の
> 絞り込みは走らないため。判断は `press_layer_bar` 1 箇所に置いた。

**該当**: `crates/ravel-app/src/panels/timeline.rs:1491-1512`（`drag_moved` の
`TimelineDrag::MoveBar`）

```rust
TimelineDrag::MoveBar { layer, origin_start, grab_x, .. } => {
    …
    self.edit_layer(layer, …, |l| l.start_frame = new_start, …)
}
```

`MoveBar` は**単一の `LayerId`** を持ち、ドラッグはその 1 つだけを動かす。
複数レイヤーを選択してバーを掴んでも、掴んだ 1 本しか動かない。

削除（`delete_layer`）と複製（`duplicate_layers_from_row`）は
`operation_targets` を通して選択全体へ広げているので、**バードラッグだけが
選択の規約から外れている**。トリム（in / out）も同じ形。

**修正方針**: `MoveBar` に対象集合を持たせ、`operation_targets` で決める。
1 ジェスチャ = 1 undo は維持する（各レイヤーに同じ差分を当てて 1 コミット）。
ロックされたレイヤーは `delete_layer` と同じく保護する。

---

## MED-APP-31 | bug | ポップアップメニューが開いている間もワークスペースのショートカットが勝つ

> **解決済み**: PR #349（2026-08-09）。**個票の診断は半分だけ当たっていた。**
>
> - **矢印は個票どおり。** gpui は同じ深さのバインドを登録順で決め
>   （`Keymap::bindings_for_input` は深さ降順 → index 降順）、Ravel は
>   `gpui_component::init` の後に束縛する。述語を
>   `!Input && !PopupMenu && !AppMenuBar` に広げて降りるようにした。
>   組み立ては `workspace::workspace_binding_context` の 1 箇所で、
>   文脈名は `gpui_component::menu` の `POPUP_MENU_CONTEXT` /
>   `APP_MENU_BAR_CONTEXT`（この PR でフォークに `pub` として生やした）を
>   参照するので、Ravel は文字列を二重に持たない。
>   **パネル固有のバインドも同じ narrowing を受ける**（`yield_to_open_menus`。
>   個票に無い判断）— ポップアップは開いたパネルの子として dispatch tree に
>   載るので、パネルの文脈はメニューが開いている間もスタックに残り、
>   narrowing が無いと `L`（自動整列）がメニューの裏で走る
> - **Escape は別原因だった。** `DropdownMenuPopover` は `PopupMenu` を
>   **初回生成時にしか focus していなかった**（`dropdown_menu.rs` の `None`
>   分岐）。キャッシュを捨てるのはメニュー自身の `DismissEvent` のときだけで、
>   トリガー再クリックや外側クリックで閉じた場合は残る。一方
>   `Popover::toggle_open` は開くたび**自分の** focus handle を取る
>   （`DropdownMenu` は `track_focus` を呼ばない）。結果、**2 回目以降に開いた
>   ドロップダウンは PopupMenu が focus を持たず**、矢印も Enter も Escape も
>   死ぬ。フォーク側で `on_open_change` を足し、閉じたらキャッシュを捨てて
>   次の開閉で必ず組み直して focus するようにした
>
> **述語の副作用を意図として記録する**: 否定文脈はその文脈がスタックにある間
> バインドを丸ごと無効にするので、メニューが開いている間は Space も含め
> どのワークスペース chord も発火しない。開いているメニューはキーボードに
> 対してモーダル、という判断。
>
> **実機確認済み**（2026-08-09）。手順は「パネルの `…` を開く → 外側クリックで
> 閉じる → もう一度開く → Escape」で、修正前は閉じなかったものが閉じる。
>
> **自動テストは無い。** 述語のテストが見ているのは `eval()` の意味論で、
> 実行中のアプリで `PopupMenu` が dispatch stack に載っているかは見ていない。
> フォーク側の再 focus も同様（ヘッドレスで `PopupMenu` を開くと gpui の
> テストウィンドウが panic する）。同じ症状が再発したら、まず上の手順で
> 再現するかを見ること。

**該当**: `crates/ravel-app/src/workspace.rs:424`（`build_keybindings` が
アセット由来のバインドに与える文脈 `"!Input"`）、
`crates/ravel-app/src/main.rs:64` / `:100`（登録順）、
`assets/keybindings/default.toml`（`playback.step_forward` = `Right`、
`step_backward` = `Left`）

`gpui_component` のポップアップは自前のキー操作を持っている。
`PopupMenu` は上下と Enter、`AppMenuBar` は左右でのトップレベル移動を
それぞれ専用の文脈（`PopupMenu` / `AppMenuBar`）に登録する
（`gpui_component::init` 内）。

**それが Ravel 側のバインドに潰される。** アセット由来のコマンドは
すべて `"!Input"` 文脈で登録され、これは**テキスト入力しか避けていない**。
ポップアップの文脈は除外していないうえ、Ravel の `cx.bind_keys` は
`gpui_component::init` より**後**に走るので、同じ和音では Ravel 側が勝つ。

結果、**メニューを開いた状態で ← → を押すとトップレベルが動かずフレームが
送られ、メニューが閉じる**。

在窓のアプリメニューバー（非 macOS、`HIGH-29` で入った）で目に見えるが、
**バー固有ではない**。パネルの `…` ドロップダウンなど、**すべての
`PopupMenu` に同じことが起きる**。到達不能にはならず（マウスで操作できる）、
macOS では OS のメニューバーなので影響しない。

**未確認**: **Escape でポップアップが閉じない**現象も同時に観測されている
（既存のパネル `…` ドロップダウンでも同じ）。ただし Ravel は Escape を
アセットにもコードにも束縛しておらず、`DockRoot` の `observe_keystrokes`
（`crates/ravel-dock/src/dock.rs:223`）はキーを消費しない観測なので、
**上記の登録順とは別の原因**。着手時に切り分けること。

**修正方針**: アセット由来のバインドの文脈述語を、テキスト入力だけでなく
**ポップアップの文脈も避ける**形にする。文脈名は `gpui_component` 側の
定数が正で、Ravel が文字列を二重に持たないこと。
全ワークスペースコマンドの経路に触るので、`for_each_command!` の 1 表を
通る変更として入れる。

---

## MED-APP-32 | bug | EXR / HDR のサムネイルが暗い（リニア値を表示変換なしで量子化する）

**該当**: `crates/ravel-app/src/media/thumbnail.rs:397`（`encode_thumbnail`）、
`:455`（`read_image_frame`）

> **解決済み**: サムネイル生成が解決済みの入力色空間
> （`MediaAssetEntry::input_color_space()`）を受け取るようになり、
> `read_image_frame_in` / `with_input_color_space` で作業空間へ読んでから
> `to_display_rgba8`（解決済み入力 → 作業空間 → `ColorSpace::DISPLAY`）で
> 量子化する。sRGB 素材ではこの往復が恒等なのでバイト列は従来と同一
> （`srgb_frames_keep_their_bytes`）、リニア素材は display 空間で生成される
> （`linear_frames_are_display_encoded`）。色空間はディスクキャッシュの
> derivative key にも入った。`lint-patterns.allow` の
> `raw-pixel-quantisation` 免除は不要になったので削除。

サムネイルは**ファイルそのものの値**を読む。`ThumbnailSource::Still` /
`Sequence` は `image_seq::read_image_frame` を、`Container` は
`FfmpegDecoder::open` を通り、どちらも入力色空間の既定
（`ColorSpace::WORKING` = 無変換）なので伝達関数は外れない。
そのうえで `encode_thumbnail` が

```rust
(component.clamp(0.0, 1.0) * 255.0).round() as u8
```

と**直接量子化**する。

**整数素材ではこれが正しい。** ファイルが sRGB で符号化された値を持ち、
それをそのまま量子化するので、元のファイルと同じ絵が出る。表示変換を
足すと逆にすべてのサムネイルが明るくなる。`scripts/lint-patterns.allow` の
`raw-pixel-quantisation` 免除はこの理屈で入っている。

**float 素材では成立しない。** EXR / HDR が持つのは**リニア値**なので、
それを sRGB 符号化済みとみなして量子化すると暗くなる。リニア 0.5 は
sRGB では 188 だが、この経路は 128 を書く。中間調ほど落ち込みが大きく、
**素材ビンの EXR だけが一様に暗いサムネイルになる**。

**影響**: 表示だけの問題で、合成にも書き出しにも波及しない。ただし
素材ビンは「どのファイルか」を絵で選ぶ場所なので、露出の判断ができない。

**修正方針**: **解決済みの入力色空間が作業空間（リニア）だったときに**
表示変換を通す（`ravel_core::color::to_display_rgba8`）。

**「float なら」ではない。** 判定の軸はビット深度ではなく色空間で、
明示指定やメタデータで `LinearRec709` と解決された整数素材も変換が要る。
逆に `Rec709` / `Rec2020 + PQ` と解決された素材は**そのまま量子化しては
いけない**（display-referred なのは sRGB の場合だけ）。厳密には
「解決済み入力色空間 → `ColorSpace::DISPLAY`」の変換を通すのが正で、
sRGB 素材ではそれが恒等になるので現状の見え方が保たれる。

そのためには**この呼び出し側が持っていない情報**が要る — 素材の入力色空間。
`MediaAssetEntry::input_color_space` はプロジェクト側の解決結果で、
サムネイル生成はそれを受け取っていない。素直な形は
`read_image_frame_in` に解決済みの色空間を渡し、作業空間で読んだうえで
表示変換を掛けること。**中で拡張子を見て分岐するのはやってはいけない** —
解決順（明示指定 > メタデータ > 拡張子既定）が 2 箇所に分かれる。

**関連**:
- [HIGH-31](HIGH-31-float-decode-through-8bit-rgba.md) — 同じ EXR が
  8bit を経由して取り込まれるので、暗さに加えて 1 超がクリップされている。
  暗さだけ直しても白飛びは残る
- `MED-MED-07`（[media-audio.md](medium-media-audio.md)）— 入力色空間の解決に
  メタデータが効いていない。この修正が渡す値の質はそちらに依存する

---

## MED-APP-33 | bug | `ravel-cli` が設定層を一切読まないので、ヘッドレスレンダーが `settings.toml` と `.ravprj` の設定を無視する

**該当**: `crates/ravel-cli/src/lib.rs:219`

`ravel-cli` は `ResolvedSettings` を `::default()` としてしか使わない。
`ResolvedSettings` への参照はこの 1 箇所だけで、`read_global_settings` に
相当する呼び出しがどこにも無い。コメントもそう明言している:

```rust
// Settings layers are not loaded by the CLI, so the limits are the
// canonical defaults — the same ones `ProjectState` starts from.
let budget = SharedCacheBudget::new(ResolvedSettings::default().cache_budget());
```

`SET-8`（#374）が GUI 側でキャッシュ設定を走行中の予算へ配線したことで、
**同じ `settings.toml` を GUI とヘッドレスで読ませたときに挙動が分かれる**
ようになった。ユーザーが VRAM / RAM の上限や sim 予約率を絞っても、
`ravel-cli render` はそれを見ない。プロジェクト層（`.ravprj` の `[cache]`）も
同様に届かない。

`SET-8` が入れた検証（範囲外の値と相対パスを弾く）もこの経路には掛からない。

## 影響

レンダーファームやバッチ用途で**メモリ上限を指定する手段が無い**。
GUI で調整した設定がそのまま効くという期待も裏切る。
`SET-8` 以前は GUI 側も既定だったので差が無く、この単位が差を作った。

## 修正方針

1. `ravel-cli` の起動時に設定層を解決する（グローバル層 + 開いた
   `.ravprj` のプロジェクト層）。`ravel-project` は GUI-free なので
   依存の追加は要らない
2. 解決した設定を予算へ流す。**範囲検証を二重に書かないこと** —
   `SET-8` は `app_settings` に `cache_limit_mb` / `cache_sim_reserve_ratio` /
   `cache_root_setting` を置いたが、それは `ravel-app` にあるので
   `ravel-cli` からは呼べない。共有するなら `ravel-project` へ下ろす判断が要る
3. CLI から層を上書きする口（`--cache-vram-limit` 等）を出すかは別の判断。
   **まず設定ファイルが効くようにするのが先**

## 検証

- `settings.toml` に上限を書いてヘッドレスレンダーを回し、予算がその値になること
- 範囲外の値と相対パスが GUI と**同じ規則で**弾かれること

## 関連

- `docs/implementation/M3-responsiveness/settings-screen.md` の `SET-8`（#374）— 差を作った単位
- `MED-APP-10`（同ファイル）— 設定が効かない件の本体（GUI 側は解消済み）

**解決済み**: この PR。global → project の設定層を `ravel-cli` の予算へ接続し、
検証関数を `ravel-project::settings` に集約した。

---

---

> **解決済み**: PR #419（2026-08-13）。カーブ点のドラッグと行の高さドラッグが
> `pressed_button` を検査し、ボタンを失ったらドラッグを**コミットして**終える
> （見えている編集を捨てない）。`param_ramp_editor.rs` が `PARAM-4` で入れた形に
> 揃えた。回帰テストは `a_point_drag_ends_and_commits_when_the_button_is_lost` と
> `losing_the_button_ends_an_inline_editor_resize`。

## MED-APP-34 | bug | パラメータエディタのドラッグが `pressed_button` を確認せず、行の高さドラッグも後始末が無い

**該当**: `crates/ravel-app/src/widgets/param_curve_editor.rs:1571-1581`（カーブ点の
`on_drag_move`）、`crates/ravel-app/src/panels/properties.rs:908-920`（行の高さドラッグ）

`MED-APP-03`（NodeEditor）と同じ形の穴が Properties 側にも 2 箇所ある。

1. **カーブ点のドラッグ**が `event.pressed_button` を確認しない。ウィンドウ外で
   左ボタンを離してから戻ると、ボタンを押していない状態でドラッグが継続する。
   `on_mouse_up_out` が付いているので窓外の離しは拾えるが、**離した後の移動
   イベント**は素通しになる
2. **行の高さドラッグ**（アコーディオンのリサイズ）に `pressed_button` の検査も
   mouse-up-out 相当の後始末も無い。リサイズ中にボタンを失うと `row_resize` が
   残留する

`viewer.rs:1741-1747` と `timeline.rs:3464-3467` が同じ問題に対する防御を持って
いるので、**形は既にリポジトリ内にある**。

**ランプエディタ側は防御済み**（`param_ramp_editor.rs` の `on_drag_move` が
`pressed_button != Some(Left)` で `end_drag_without_pointer` を呼ぶ）。
カーブ側が同じ形に揃っていないだけ。

**修正方針**: `event.pressed_button != Some(MouseButton::Left)` のとき、
カーブは `end_drag`（ランプと同じく**コミットする** — 見えている編集を捨てない）、
行の高さは `row_resize` をクリアする。

**検証**: ボタン喪失後の移動イベントでドラッグが継続しないテスト
（`param_ramp_editor` の同種テストに倣う）。


---

---

> **解決済み**: PR #419（2026-08-13）。`gesture_row_disappeared` が「ジェスチャの
> 対象行が消えた」を検出し、次の render で `end_gestures` を通してから再構築する。
> **行が同じままの再構築は従来どおり延期**する。
>
> 3 種のうちガードが効くのは**スクラブ行だけ**で、それが正しい —
> `ParameterValue::Curve` / `Ramp` は構造パラメータで `port_accepted_types` が
> 空を返すため driven 化できず、カーブ行・ランプ行が消える経路はノード削除だけ
> （既存経路が処理する）。回帰テストは
> `a_scrub_ends_before_rebuild_when_its_row_becomes_driven` ほか 3 本。

## MED-APP-35 | bug | ジェスチャ中に行が消えると Properties が来ない release を待ち続ける

**該当**: `crates/ravel-app/src/panels/properties.rs:2121-2129`, `:2148-2162`, `:4235-4239`

`gesture_in_flight()` が真の間、外部由来の再構築は `needs_rebuild` を立てるだけで
延期される（ジェスチャと再構築が喧嘩しないための設計）。ところが**ジェスチャの
対象そのものが消える**経路がある:

- ドラッグ中に別経路（他パネル、undo、ノード接続）でそのパラメータが
  driven になる、または行ごと消える
- 行がツリーから外れるので、**mouse-up / release イベントがもう届かない**
- ウィジェットの `drag` は立ったまま → `gesture_in_flight()` が真のまま →
  再構築が永久に延期される

カーブ行・ランプ行・スクラブ行のすべてに同じ形で存在する（**ランプ固有では
ない**。`PARAM-4` の実装で発見されたが、`PARAM-2` の時点で同じ構造）。

**修正方針**: 再構築を延期するのではなく、**行が消えるときにそのジェスチャを
強制終了して undo ステップを取る**（`end_gestures` を再構築の前に必ず通す）。
`caf929a`「ジェスチャは始めた対象の上で確定する」と同じ規律を、対象が
消える場合へ広げる形になる。

**検証**: ドラッグ中に対象パラメータを driven 化し、(1) undo ステップが 1 つ
記録される、(2) 再構築が延期されずに走る、を落とすテスト。

---

## MED-APP-21 | debt | Viewer の bbox が `type_key` の固定 match でパラメータから再構成される

**該当**: `crates/ravel-app/src/panels/viewer.rs:2388-2423`, `:453`, `:527`

`shape_node_bounds` はジオメトリを評価せず、`type_key` の match で
パラメータ名を直読みして矩形を作る。

```rust
"shape.rect"    => (width * 0.5, height * 0.5)
"shape.ellipse" => (radius_x, radius_y)
"shape.polygon" => (radius, radius)
"shape.star"    => (outer_radius, outer_radius)
```

帰結が 3 つ:

1. shape ノードを追加するたびにこの match を編集しないと bbox が出ない
   （`M6-expression/geometry-ops.md` 単位 11 の `shape.line` / `shape.grid` が該当）
2. `geometry.transform` や `scatter.*` を経た**実際の形状が反映されない**
3. `docs/specifications/procedural-geometry.md` の設計原則 1
   「固定機能のリピーターを作らない」に対する既存の例外

ドラッグ経路（`:453`, `:527`）も同じ関数に依存している。

**修正方針**: 評価済み Geometry から bbox を出す。設計と実装単位は
`docs/implementation/M5-ux/viewer-overlay-manipulator.md` 単位 3
（`shape_node_bounds` の廃止を含む）。**推測値と実測値を並存させない** —
並存させると評価前後で bbox が飛ぶ。

**検証**: `type_key` を知らないノードで bbox が描かれるテスト。
`geometry.transform` を経た形状の bbox が変換後になるテスト。

> **解決済み**: `M5-ux/viewer-overlay-manipulator.md` 単位 3。`shape_node_bounds` を
> 削除し、bbox・点・パス・クリック判定・レイヤードラッグのすべてを**評価済み
> Geometry** から引くようにした（`crates/ravel-app/src/panels/viewer/geometry.rs`）。
> 対象ノードの評価は `EvalRequest::scoped` に載せてコンプ要求と同じ
> `Evaluator` から引くので、シェル評価が既に走らせたノードはキャッシュヒットになる。
>
> **推測値と実測値は並存しない**: 結果が未着なら描かず、クリックも当たらない。
> `type_key` を知らないノードで bbox が出ること、`geometry.transform` 後の
> bbox が変換後になること、`scatter.*` の全インスタンスが点として描かれることを
> それぞれテストで固定した。

## MED-APP-36 | bug | 殻マニピュレータが「レイヤー 1 枚だけ選択」で出ない（評価要求の相互待ち）

> **解決済み**: 2026-08-24。`ShellManipulator::is_active` を**選択だけ**から
> 決める形へ直し、`eval_targets` を実装して自分が必要とするジオメトリ評価を
> 自分で頼むようにした（`GeometryOverlay` と同じ規律）。描画とハンドルは従来
> どおり `ShellState::resolve` を通すので、評価が届くまでは何も描かず何も
> 掴めない。回帰テストは
> `one_selected_layer_requests_its_own_geometry_evaluation`
> （`crates/ravel-app/src/panels/viewer/overlay.rs`。旧実装では
> 「nobody asked for the selected layer's geometry: []」で落ちる）。

**該当**: `crates/ravel-app/src/panels/viewer/overlay.rs:1248-1260`（`GeometryOverlay::networks`、
`BboxScope::Layer`）、`:2027`（`ShellManipulator::is_active`）、`:852`（`eval_targets` の既定実装）

`ShellManipulator::is_active` は `ShellState::resolve(ctx).is_some()` で、これは
`layer_comp_rect` → `geometry::evaluated_bounds` → `ctx.eval_result(..)` と辿るので
**そのレイヤーのジオメトリノードの評価結果が既に手元にあること**を要求する。
ところが `ShellManipulator` は `eval_targets` を実装していない（既定は空 Vec）ので、
その評価を頼むのは `GeometryOverlay` だけ。そして `BboxScope::Layer` の
`networks()` は **`layer_selection.layers().len() < 2` で空を返す** ため、
**レイヤーを 1 枚だけ選んでいるときは誰も頼まない** → 結果が来ない →
`is_active` が false のまま。`GeometryOverlay::is_active` の doc コメントが
「結果から is_active を決めると、頼まれないから結果が来ない相互待ちになる」と
警告している、まさにその形。

`BboxScope::Node`（ノード選択）が同じネットワークのジオメトリを頼むので、
**Node Graph でノードを選んでいる間は出る**。だから普段の作業では気づきにくい。

**再現**（実機、2026-08-24 / macOS）:
1. 新規プロジェクト → `Layer ▸ Add Shape Layer`
2. Outliner でそのレイヤーをクリック（`set_layer_selection` は走る。
   Properties も Transform を出す）
3. Viewer は Select ツール。**bbox もハンドルも出ず、図形をドラッグしても
   `position` は動かない**（Properties の数値編集でしか動かせない）

`docs/ui-impl-status.md` の「レイヤー殻のマニピュレータ」は ✅ と書いており、
**実装状況の記述と挙動が食い違っている**。

→ `ShellManipulator` に `eval_targets` を実装し、選択中の 1 枚について
`geometry::geometry_targets(document, &NetworkPath::layer(comp, layer))` を返す
（`GeometryOverlay` と同じ形）。`is_active` を結果に依存させたままにするなら、
**その結果を自分で頼むのが唯一の直し方**。

**検証**: レイヤー 1 枚選択・ノード選択なしの状態で `eval_targets` が空でない
テスト。オーバーレイの登録経路（`OverlayRegistry::builtin`）越しに、1 枚選択で
`ShellManipulator` の要求が畳み込まれることを検査する。

---

---

## MED-APP-15 | debt | Hand / Zoom ツールが機能しない dead UI

**該当**: `crates/ravel-app/src/panels/viewer.rs:1242-1249`, `:1795-1815`

> **解決済み**: `TOOLX-1`。Hand の左ドラッグは中ボタンと同じ `pan_mouse_down` /
> `pan_dragged` / `pan_ended` へ、Zoom のクリックは `zoom_toward`、ドラッグは
> 新設の `ViewerViewport::zoom_to_rect` へ流れる（`Alt`+クリックで縮小、倍率は
> スクロールズームと同じ `zoom_factor` の段）。左ボタンがどのジェスチャーに
> なるかは `ViewerPanel::left_mouse_down` の網羅 `match` 1 か所が決めるので、
> Hand / Zoom 中は選択・シェイプ描画・ペン・オーバーレイハンドル・ガイドの
> どれも始まらない。カーソルも同時に付いた（Hand = `OpenHand`、パン中 =
> `ClosedHand`、Zoom = `Crosshair`）ので、`M1-correctness/pointer-feedback.md` の
> 保留も解消している。

ツールバーは Hand / Zoom を提供し 'H' 押下で Hand に切り替わるが、
Hand の左ドラッグパンも Zoom のクリックズームもハンドラが存在しない
（中ボタンドラッグのみがパンし、それはどのツールでも動く）。
選択すると左ボタン編集が無効化されるだけ。

**修正方針**: Hand は左ドラッグをパン経路へ、Zoom はクリック / alt+クリックを `zoom_toward` へ
ルーティングする。または実装まではツールを外す。

**引受先**: `docs/implementation/M5-ux/viewer-tool-extensions.md` の `TOOLX-1`
（実装する方を採る）。`docs/implementation/M1-correctness/pointer-feedback.md` は
この 2 ツールのカーソルを意図的に見送っており、`TOOLX-1` がカーソルも同時に付ける
（機能が無いものに UI の約束をしないため）。

## MED-APP-03 | bug | ノードエディタのドラッグが `pressed_button` を確認せず、Escape / ボタン喪失の復帰もない

**該当**: `crates/ravel-app/src/panels/node_editor.rs:1868-1954`

> **解決済み**: `UIX-6`。マウス移動の入口
> （`NodeEditorPanel::canvas_mouse_moved`、旧クロージャを Viewer の
> `left_dragged` と同じ形でメソッドへ出した）が `pressed_button` を見て、
> 左でも中でもなければ `cancel_drag` する。`cancel_drag` は移動中のノードを
> 押下時の位置と z（`NodeMoveOrigin`）へ戻すので、半端な状態も
> 未コミットの raise も残らない（invariant 3 も同時に満たす）。
> Escape は `on_key_down`（`scripts/lint-patterns.allow` に
> 「transient drag mode」として登録、Viewer と同じ扱い）で同じ経路へ入る。
> 回帰 pin は `a_node_move_ends_when_the_button_is_no_longer_down` と
> `escape_abandons_a_node_move`（`crates/ravel-app/src/panels/node_editor.rs`）。
> **注意**: macOS では素の Escape が GPUI に届かない（`MED-APP-43`）ので、
> Escape 経路が実機で効くのはそちらが直ってから。

`DragMode::Pan/MoveNodes/Connect/SelectBox` がボタン状態に関係なく全マウス移動で適用される。
キャンバス外でマウスアップするとドラッグが armed のまま残り、
ボタンを押していない状態で再入するとパン / 移動 / ラバーバンドが続く。
Viewer と Timeline は同じ問題に対する防御を持つ
（`viewer.rs:1741-1747`, `timeline.rs:3464-3467`）。
ノードエディタにはどのドラッグにも Escape キャンセルが無い。

**修正方針**: `event.pressed_button != Some(Left)` のとき `drag = DragMode::None` にリセット。
`node_origins` を復元する Escape キャンセルを追加。

---

---


## MED-APP-04 | bug | Timeline のレイヤーヘッダクリックが stale なキーフレーム選択を残し、Delete を横取りする

**該当**: `crates/ravel-app/src/panels/timeline.rs:3084-3101`（対比 `:3977-3983`, `:958-967`）

> **解決済み**: `UIX-6`。`selected_keyframes.clear()` を
> `TimelineGpuiPanel::select_layer_with_mode` へ置いたので、ヘッダクリック・
> バークリック・右クリック・プログラム的な選択のすべてが同じ規則を通る。
> 回帰 pin は `a_layer_header_click_ends_the_keyframe_selection`
> （`crates/ravel-app/src/panels/timeline.rs`）。

バークリックは「Delete がレイヤーを対象にし続けるように」`selected_keyframes` をクリアするが、
ヘッダクリックはしない。
レイヤー A のキーフレームを選択 → レイヤー B のヘッダをクリック → Delete で、
レイヤー B ではなく A のキーフレーム（折りたたまれた行にあり不可視の可能性）が削除される。

**修正方針**: ヘッダ選択経路でも `selected_keyframes` をクリアする。

---

---


## MED-APP-05 | bug | Viewer が `SelectedPropertiesTarget` を無条件に上書きし、自分の所有でない Layer ターゲットを消す

**該当**: `crates/ravel-app/src/panels/viewer.rs:371-387`, `:673-687`

> **解決済み**: `UIX-6`。ノード選択を Properties の主題として publish する規則を
> `panels::publish_node_properties_target`（`crates/ravel-app/src/panels/mod.rs`）
> 1 か所に集約し、Viewer の `publish_selection` / `restore_selection` と
> NodeEditor の `notify_properties_selection` がそこを通る。選択が空のときに
> 取り下げるのは `Nodes` ターゲット（と未設定）だけで、`Layer` / `Layers` /
> `Composition` / `MediaAsset` は他パネルの所有物として残る。回帰 pin は
> `an_empty_canvas_selection_leaves_a_foreign_properties_target` と
> `an_empty_canvas_selection_withdraws_its_own_properties_target`
> （`crates/ravel-app/src/panels/viewer.rs`）。

`NodeEditorPanel::notify_properties_selection` はターゲット所有権を尊重する
（ノード選択が空のとき自分の `Nodes` ターゲットのみ取り下げる）が、
Viewer の `publish_selection` は無条件に `Empty` を設定する。
Timeline でレイヤーを選択 → Select ツールで空キャンバスをクリックすると、
レイヤーはまだ選択されているのに Layer プロパティが空になる。

**修正方針**: ノードエディタと同じガードを適用。
2パネルが分岐したコピーを持っているので、共有の publish ヘルパーに抽出する。

---

---


## MED-APP-06 | bug | `prune_media_selection` が無関係な対象から Properties ターゲットを奪う

**該当**: `crates/ravel-app/src/panels/mod.rs:182-210`

> **解決済み**: `UIX-6`。`prune_media_selection` は `set_media_selection` を
> 経由せず `MediaSelection` を直接刈り、Properties の再 publish は
> `properties_shows_media_selection`（レイヤー側の
> `properties_shows_layer_selection` と同じ形）が真のときだけ行う。
> 回帰 pin は `pruning_the_media_selection_leaves_a_foreign_properties_target`
> （`crates/ravel-app/tests/media_bin.rs`）。

`set_media_selection` が `SelectedPropertiesTarget` を無条件に上書きし、
`prune_media_selection` はドキュメント変更ごとに走る。
レイヤーを検査中に、以前選択したメディアアセットを削除する undo が入ると、
Properties パネルが強制的に `Empty` / `MediaAsset` にリセットされる。
レイヤー側の prune 経路には明示的な所有権ガードがある
（`properties_shows_layer_selection`, `mod.rs:416-453`）が、メディア側に相当物が無い。

**修正方針**: 選択グローバルを直接 prune し、
現在のターゲットが既に `MediaAsset` の場合のみターゲットを再 publish する。

---

---


## MED-APP-07 | bug | Timeline のバードラッグが no-op の undo ステップを記録する

**該当**: `crates/ravel-app/src/panels/timeline.rs:1323-1428`, `:1655-1698`

> **解決済み**: `UIX-6`。MoveBar / TrimIn / TrimOut は
> フレームデルタ 0 のあいだ apply せず、いちど動いて戻ってきた場合は
> 新設の `revert_drag_preview`（= `ProjectState::revert_document`）で
> プレビューを捨てる。Reorder は最終インデックスを押下時の
> `from_index` と比べ、同じ枠に戻ったらプレビューを捨てる。
> **ゴミステップだけでなく「dirty なプレビュー」も同じ症状を出す**のが
> 追加で分かった点で（`DocumentStore::undo` は最初の Ctrl+Z を
> 未コミットのプレビュー破棄に使う）、no-op ジェスチャーはそこも掃除する。
> 回帰 pin は `a_bar_drag_that_ends_where_it_started_records_no_undo_step`
> と `a_header_drag_that_returns_to_its_own_slot_records_no_undo_step`
> （`crates/ravel-app/src/panels/timeline.rs`）。
> キーフレーム側の兄弟の腕（`MoveKeyframe` / `GraphKeyframes`）にも同じ穴が
> あったので同時に塞いだ（`.agents/rules/ux.md` 末尾の「チケットが名指しした
> 呼び出し側だけ直すと兄弟は壊れたまま」に従う）。回帰 pin は
> `a_keyframe_drag_that_ends_where_it_started_records_no_undo_step` と
> `a_graph_keyframe_drag_that_ends_where_it_started_records_no_undo_step`。
> **残っている隙間**: クランプに当たってフレームデルタだけ 0 でない
> トリムと、`GraphTangent` の coupling だけが変わる場合は依然 changed 扱い。
> デルタ比較では検出できないので `LOW-APP-29`（押下時スナップショットと
> `drag_ended` 時点の文書比較）へ切り出した。

`MoveKeyframe` / `GraphKeyframes` はデルタ 0 で早期 return するが、
MoveBar / TrimIn / TrimOut / Reorder はしない。
バー上のクリック + 1px のぶれで `changed: true` になり `drag_ended` が無条件にコミットする
（`UndoStack::push` は重複排除しない）。
Ctrl+Z が見た目上何も起こさなくなり、ゴミステップが 200 件上限から実履歴を追い出す。

**修正方針**: キーフレーム側のガードを踏襲する
（フレームデルタ 0 の間は apply をスキップ。Reorder は最終インデックスを起点と比較）。

---

## MED-APP-08 | bug | MediaBin のサムネイルがアセット ID キーのため File ▸ Open を越えて stale になる

> **解決済み**: `UIX-7`。`refresh_thumbnails` が、保存済み画像の identity と
> ドキュメント上の現在の identity（解決済みパス + デコード元 + 入力色空間）を
> 突き合わせ、**一致しないものをその場で捨てる**ようにした。要求を投げるだけでは
> 閉じない — 新しい方が `Unavailable`（オフライン / 読めないファイル）だと
> 差し替えが永久に来ないので、前の絵が残り続ける。ドキュメントから消えた
> アセットの `retain` はこの規則の特殊ケース（現在の identity が無い）なので
> 吸収した。`a_relinked_asset_never_shows_the_previous_file` が固定する。
>
> **起票時の前提との差分**:
> - 「アセット ID キーなのでプロジェクト差し替えを越えて生存する」は**もう古い**。
>   `ThumbnailIdentity`（`MED-APP-32` の CodeRabbit 指摘で入った）が既にあり、
>   `refresh_thumbnails` は identity 不一致を検出して**再取得は投げていた**。
>   残っていた穴は「再取得が成功するまで（成功しなければ永久に）古い画像を
>   保持し、`render`（`:625`）がそれを identity を見ずに描く」こと
> - したがって修正方針の「ドキュメント差し替え時に `thumb_images` をクリア」では
>   足りない。同一ドキュメント内の relink や入力色空間の変更が閉じないため、
>   ドキュメント遷移ではなく identity 不一致で捨てる形にした
> - `render` 側は id キーのままにした。`refresh_thumbnails` の後にマップへ
>   不一致が残らず、identity を変える変更は必ずドキュメントの commit を伴って
>   `mirror_epoch` を進める（= 描画前に observer → `rebuild_rows` →
>   `refresh_thumbnails` が走る）ので、描画側の照合は二重になる
> - `ThumbnailCache::invalidate` に production 呼び出し元がゼロなのは**今も事実**
>   （呼ぶのはテストだけ）。ただし不変条件 9 の違反ではないので、この単位では
>   触っていない

**該当**: `crates/ravel-app/src/panels/media_bin.rs:176-178`, `:214-218`

`thumb_images` はアセット ID キーでプロジェクト差し替えを越えて生存する。
ID はファイル名 stem 由来なので、同名アセット（`clip`）を含む別プロジェクトを開くと
前プロジェクトのサムネイルが永久に表示される。
`AudioService` はこの ID 再利用ケースを generation カウンタで防いでいるが、
サムネイルマップには無い。`ThumbnailCache::invalidate` は production 呼び出し元がゼロ。

**修正方針**: ドキュメント差し替え時に `thumb_images` をクリアする
（`AudioService::on_document_replaced` と同じフックを使う）。
または解決済みパスでキーにする。


---

## MED-APP-17 | bug | カーブエディタの縦ズームが未実装で、Fit ボタンが何もしない

> **解決済み**: `UIX-7`。Timeline のグラフエディタに値（縦）ズームを足し、
> `curve_value_range` に `Some(..)` を書く経路を作った。割り当ては
> **`Cmd`（macOS）/ `Ctrl` + `Shift` + ホイール**で、既存の時間軸ズーム
> （`Cmd`/`Ctrl` + ホイール）の枝の中で `shift` を見て分けている — 素のホイール
> （横スクロール）の枝とは取り合いにならない。焦点はポインタの縦位置
> （グラフ領域の上端を 0 とする 0..1 の比率。Properties のカーブエディタと同じ
> 規約）。**グラフエディタ非表示のときは何もしない**（値軸が無い）。
> これで Fit が「手動レンジを捨てて自動に戻す」という意味を持つ。併せて
> **自動追従中の Fit ボタンは無効表示**にした（不変条件 6 の「できないなら
> 無効化して見せる」）。ツールチップに操作も書いた。
> `a_platform_shift_wheel_zooms_the_value_axis_and_fit_undoes_it` が、
> ホイールイベントの実配線・ポインタ追従・Fit・**`Cmd`+ホイールが時間軸ズームの
> まま**であること・バー表示で無反応であることを固定する。
>
> **起票時の前提との差分**:
> - 行番号はすべて古い。`PARAM-5` 後の実際は `:590`（`CurveValueRange` の宣言）、
>   `:807`（`auto()` 初期化）、`:1742`（`fit_curve_values` → `fit()`）、
>   `:4517`（`resolved(auto_value_bounds)` の読み出し）
> - 個票の「`Some(..)` を代入するコードが 1 行も存在しない」は**書き込み経路が
>   無い**という意味で正しかった（`Option` 自体は `CurveValueRange` の中に移った）
> - ピンチは足していない。ホイールの和音だけで足り、macOS のピンチは
>   同じ `ScrollWheelEvent` に乗らないので別経路になる
> - 実装で足りなかったのはもう 1 つ、**グラフ領域の大きさ**。ホイールハンドラは
>   パネルのルートに居るので、焦点を出すのに `area_origin` と対の
>   `graph_area_size`（prepaint で採る）を新設した

**該当**: `crates/ravel-app/src/panels/timeline.rs:241`, `:345`, `:948-951`, `:2800-2802`

縦方向の手動レンジを持つフィールドがあるが、**`Some(..)` を代入するコードが
1 行も存在しない**。

| 行 | 内容 |
| --- | --- |
| `:241` | `curve_value_range: Option<(f64, f64)>` の宣言 |
| `:345` | `None` で初期化 |
| `:949` | `fit_curve_values` が `None` を代入 |
| `:2801` | 読み出し（`.or(self.curve_value_range)`） |

帰結が 2 つ:

1. **縦ズーム・縦パンが存在しない**。縦の表示範囲は常に
   `curve_value_bounds(&resolved)` の自動 bounds に固定される
2. **Fit ボタンが何もしない**。`fit_curve_values` は `None` に `None` を
   代入して `cx.notify()` するだけ。既に auto なので見た目が変わらない

ツールバーとコンテキストメニューの両方から到達できる（`:2162`, `:3917`）が、
どちらも無反応。

**修正方針**: 縦ズーム（ホイール / ピンチ / ドラッグ）を実装して
`curve_value_range` を書く経路を作る。その時点で `fit_curve_values` が
「手動レンジを捨てて自動に戻す」という意味を持つ。

**現状（`PARAM-5` 実施後）**: 置き場所は済んでいる。`curve_value_range` は
`crates/ravel-app/src/widgets/curve_view.rs` の `CurveValueRange` になり、
`fit_curve_values` はその `fit()`（= データ追従に戻す）を呼ぶ。Properties の
カーブエディタは同じ型をホイールと数値入力から書いている。**残っているのは
Timeline に書き込み操作を足すこと**（ホイールを縦ズームに割り当てると既存の
スクロール挙動が変わるため、`PARAM-5` では足していない）。それまで Timeline
の Fit は自動範囲に自動範囲を代入するので見た目が変わらない。

**検証**: ホイール / ピンチで縦方向にズームでき、Fit で自動範囲へ戻るテスト。


---

---

## MED-APP-19 | bug | `Channel4` パラメータが常に Color として描画される

> **解決済み**: `UIX-7` B。`ParamRole` とは別の宣言
> `NodeTemplate::color_params`（`ColorParam::Always` / `When`）をレジストリに
> 足し、`registry::is_color_parameter` が解決する。色として宣言された
> `Channel4` だけが `PropertyField::Color`、宣言の無いものは 4 成分の
> `PropertyField::Vector`。
>
> **個票との差分**:
> - 該当行は `crates/ravel-ui/src/properties/node.rs:286`（個票の `:141` は古い）
> - `crates/ravel-ui/src/properties/layer.rs:687`（レイヤーのカスタム
>   パラメータ）は**直していない**。レイヤールートの In ノードが選べる
>   4 成分の型は `CustomPortType::Color` だけ（`allowed_for_in` に `Vec4` は
>   無い）なので、あの `Channel4` は構造上必ず色。同じ理由で
>   `is_color_parameter` は In ノードと subnet ノードを無条件に色として扱う
> - `attribute.set` は `type = "color"` と `type = "vec4"` が**同じ**
>   `value` パラメータなので、テンプレート静的な宣言では区別できない。
>   宣言側に条件（`ColorParam::When { key: "type", value: "color" }`）を
>   持たせて解いた。個票が「テンプレート側の宣言で区別する」と書いていた
>   ところが、実際には `type` を読む必要があった点が差分
> - **公開パラメータ宣言の型は触っていない**（`docs/dev/add-node.md` の
>   「対応表を 2 つにしない」）。残る食い違いは `LOW-APP-32` に分離した
>
> **テスト**: `registry::builtin::tests::every_builtin_four_component_parameter_is_classified`
> （組み込みの `Channel4` 全件の分類を固定。宣言を 1 つ落とすと落ちる）、
> `attribute_set_is_a_colour_only_while_its_type_says_so`、
> `custom_port_nodes_read_four_components_as_a_colour`、
> `properties::node::tests::only_a_declared_colour_draws_a_swatch`、
> `attribute_set_follows_its_type_between_colour_and_vector`。

**該当**: `crates/ravel-ui/src/properties/node.rs:141`

ノードパラメータ → Properties フィールドの写像で、`Channel4` が
`PropertyField::Color` に決め打ちされている。`Channel2` / `Channel3` は
`PropertyField::Vector` になる（`:121`, `:131`）のに、4 成分だけ色扱い。

色ではない Vec4 パラメータが色スウォッチと `(r, g, b)` テキストで表示され、
成分を個別に編集できない。**実例**: `attribute.set` の `type = "vec4"`
（`M6-expression/vector-field.md` 単位 5 で `value` が型駆動の 1 パラメータになった）。
同じノードの `type = "color"` は色なので現状の描画が正しく、両者を
テンプレート側の宣言で区別する必要がある。

**wire 型の側は解決済み**（単位 5）。4 成分パラメータポートは `COLOR` と
`VEC4` の両方を受けるので（`ParameterValue::port_accepted_types`）、
`vector.construct.vec4` から駆動できる。残るのは Properties の描画だけ。

**修正方針**: 色かどうかをレジストリのテンプレート側で宣言する
（`M5-ux/viewer-overlay-manipulator.md` が導入する `ParamRole` と同じ層に
`Color` の区別を置くのが素直）。宣言が無い `Channel4` は `Vector` として
4 成分表示にする。

**検証**: 色として宣言されていない `Channel4` が 4 成分の Vector 行になるテスト。
`constant.color` の `color` が従来どおり ColorPicker になるテスト。

---

## MED-APP-20 | debt | Vector フィールドに成分ラベルとリンクトグルが無い

> **解決済み**: `UIX-7` B。各成分の `ScrubInput` の前に軸の文字
> （`X` / `Y` / `Z` / `W`、`ravel_ui::keyframes::AXIS_LETTERS`）を描く。
> 文字幅はスクラブ自身の最小幅に**足す**ので、不変条件 5 の「ラベルは
> 省略、値は省略しない」を崩さない（`UIX-7` A の
> `a_narrow_panel_keeps_every_vector_component_inside_it` は無改変で通る）。
>
> **個票との差分**:
> - 該当行は `crates/ravel-app/src/panels/properties.rs` の
>   `PropertyField::Vector` の腕（`UIX-7` A が縦積み + `flex_wrap` に
>   組み替えたので個票の `:274-309` は古い）
> - **リンクトグル（均一スケール）はこの単位でやらない**（ユーザーの決定）。
>   `LOW-APP-31` に分離した
> - Vector 行は構造上色ではない（色として宣言された `Channel4` は
>   `PropertyField::Color` に行く）ので、行ごとに `R`/`G`/`B`/`A` を選ぶ
>   必要は無く、軸の文字だけでよい
>
> **テスト**: `panels::properties::tests::vector_components_carry_their_axis_letters`
> （3 成分のベクタ行に `x` / `y` / `z` のラベルが出て `w` は出ないことを
> `debug_bounds` で確かめる。ラベルの `child` を外すと落ちる）。

**該当**: `crates/ravel-app/src/panels/properties.rs:274-309`

`PropertyField::Vector` は成分ごとの `ScrubInput` を横並びで描画する
（`:294-299` の `div().flex().gap_1()`、各 `min_w(56px)`）。C4D / Houdini と
同じ行レイアウトだが、

- 各フィールドに**成分ラベル（X / Y / Z）が無い**。成分の区別が位置だけ
- **リンクトグル（均一スケール）が無い**
- キーフレームダイヤはフィールド単位（押すと全成分に打つ）。AE と同じ挙動なので
  仕様として妥当だが、成分別に打つ手段が無い

**修正方針**: 成分ラベルを `ScrubInput` の接頭辞として描く。リンクトグルは
`ParamRole::Size` を宣言したパラメータにのみ出す。

なお**この問題が表面化するのは組み込みノードが Vec を `Channel2` /
`Channel3` で宣言してから**。現状は `center_x` / `center_y` のように
Float 2 本に分解されており（`crates/ravel-core/src/registry/builtin.rs:566-582`
他）、Vector 行にほとんど到達しない。統合は
`docs/implementation/M6-expression/vector-field.md` 単位 5 が担当する。

**検証**: 成分ラベルが型のアリティに応じて X / Y / Z / W になるテスト。

---

## MED-APP-44 | bug | Timeline のキーフレーム行の成分名が arity だけで決まる

> **解決済み**: `UIX-7` B。成分名は arity ではなく
> `registry::is_color_parameter` で決める。色なら `R`/`G`/`B`/`A`、
> そうでなければ `X`/`Y`/`Z`/`W`（`AXIS_LETTERS`）。1 成分の
> `CHANNEL_VALUE` は現状維持。
>
> **採番のやり直し**: この票は起票時 `MED-APP-30` で、同じファイルにある
> 「ノードエディタのラバーバンド選択中に Properties が作り直され続ける」
> （perf、PR #344 で解決）と番号が衝突していた。台帳は ID で引くもので、
> `scripts/docs.sh id MED-APP-30` が 2 票を返すのは索引の不具合なので、
> **`UIX-7` B で `MED-APP-44` に振り直した**。動かしたのはこちら（新しい方）で、
> perf 側は PR #344 / `HIGH-28` / `docs/handoff/2026-08-08-hands-on-findings.md` が
> **当時の記録として**参照しているため触っていない。
>
> **個票との差分**:
> - 該当行は `crates/ravel-ui/src/keyframes.rs:1085-1090`（個票の
>   `:869-874` は古い）
> - `keyframes.rs` はレジストリを一切参照していなかったので、経路を作った:
>   `property_rows(layer, registry)` に引数を足し、`TimelinePanel` が
>   `Arc<NodeRegistry>` を持って `set_registry` で受ける
>   （`sync_offline_layers` と同じ「描画時に借りられないプロジェクトの
>   情報をパネルへ写す」形）。ホストは `ravel-app` の Timeline パネルが
>   `set_composition` の直前に呼ぶ
>
> **テスト**: `keyframes::tests::an_undeclared_vector_is_named_by_its_axes`
> （`constant.vec3` / `constant.vec4` が `X`/`Y`/`Z`/`W` になる。arity で
> 3 成分を色扱いに戻すと落ちる）、既存の
> `multi_component_params_report_component_names`（`constant.color` が
> `R`/`G`/`B`/`A` のまま。`constant.color` の色宣言を外すと落ちる）。

**該当**: `crates/ravel-ui/src/keyframes.rs:869-874`

```rust
let names = match components.len() {
    1 => vec![CHANNEL_VALUE],
    2 => vec!["X", "Y"],
    3 => vec!["R", "G", "B"],      // ← Vec3 でも RGB
    _ => vec!["R", "G", "B", "A"], // ← Vec4 でも RGBA
};
```

2 成分だけ X / Y で、**3 成分以上は無条件に色扱い**。Vec3 パラメータに
キーフレームを打つと、Timeline の子行が `R` / `G` / `B` と表示される。

**再現**: `constant.vec3`（`M6-expression/vector-field.md` 単位 6、#402）の値に
キーフレームを打つ。

**既存の票は覆っていない**:

| 票 | 覆っている範囲 |
| --- | --- |
| `MED-APP-19` | Properties の描画。`Channel4` が `PropertyField::Color` 決め打ち（**4 成分の話で 3 成分に触れていない**） |
| `MED-APP-20` | Properties の Vector 行に成分ラベルが**無い**（**間違っている**話ではない） |
| 本票 | Timeline のキーフレーム行の成分名 |

**修正方針**: 根は 3 票とも同じで、「このパラメータは色か、ベクタか」が
テンプレート側で宣言されていないこと。`MED-APP-19` が挙げている方針
（`M5-ux/viewer-overlay-manipulator.md` の `ParamRole` と同じ層に `Color` の
区別を置く）に相乗りさせ、宣言が無い 3 / 4 成分は `X` / `Y` / `Z` / `W` に
する。**3 票まとめて片付ける**のが素直。

**検証**: 色として宣言されていない `Channel3` のキーフレーム行が
`X` / `Y` / `Z` になるテスト。`constant.color` が従来どおり `R` / `G` / `B` /
`A` のままであるテスト。

---

## MED-APP-29 | bug / debt | `layer.ref` のレイヤー指定が数値スクラブで、参照ポートを変えても出力型が変わらない

> **解決済み**: PR #542 / #544 / #546（2026-09-17）。`contextual-parameter-options-plan.md` の
> `CPO-1`〜`CPO-7` がすべて入り、**2 つとも機構ごと消えた**。`layer` は
> `String` パラメータ（参照先 `LayerId` の十進表記、`.ravprj` v13）になり、
> Properties は `ContextualKind::SiblingLayer` で同じコンポの他レイヤーを
> `"{row}. {name}"` の Select に並べる（`CPO-2` / `CPO-5`、#544）。`port` も
> `ContextualKind::LayerOutputPort` の Select で、参照先レイヤーの `net.out`
> の入力ポートを並べる（`CPO-3`）。**出力ポートの型は選ばれた `port`
> （と `layer`）に追随する** — 決めるのは
> `registry::builtin::dependent_port_updates`、適用は
> `Graph::set_params_and_output_types` で、値・パラメータポート・出力ポートが
> 1 回の呼び出しで書かれるので 1 undo。運べなくなったエッジは
> `network::set_custom_port_type` と同じ規則（相手側が新しい型を受け取れる
> エッジは残す）で破棄される。参照が解決できないときは型を変えない
> （`CPO-4`）。数値スクラブとレジストリ静的候補の話は
> [`contextual-parameter-options.md`](../../docs/implementation/M2-format/contextual-parameter-options.md)
> にある。

**該当**: `crates/ravel-core/src/registry/builtin.rs:529-540`（`layer_ref`）

```rust
.with_output(OutputPort { name: "output".into(), data_type: DataTypeId::FRAME_BUFFER })
.with_param(int_parameter("layer", -1))
.with_param(string_parameter("port", "frame"))
.with_param_range("layer", -1.0..=16_777_215.0, -1.0..=1000.0)
```

2 つある。

1. **`layer` が Int パラメータ**なので、Properties には −1〜16,777,215 の
   数値スクラブが出る。ユーザーはレイヤー ID を知らないし、スクラブすると
   存在しないレイヤーを指す。`port` も自由文字列
2. **出力ポートの型が `FRAME_BUFFER` 固定**。`port` を変えても
   出力の型が追随しないので、フレーム以外を参照した瞬間に型が嘘になる

**修正方針は計画書へ移した**（2026-08-09）。調べたところ、足りないのは
`layer.ref` の書き方ではなく**文脈から候補と型が決まる機構**そのものだった:
`Registry::param_options` はテンプレート静的、`SHELL-5` の Parent
ドロップダウンはレイヤーフィールドの別経路、パラメータ → 出力ポート型の追随は
どこにも無い（`set_params` が retype するのはパラメータポートだけ）。
複数クレートに跨るので Design gate に当たる。
→ [`contextual-parameter-options.md`](../../docs/implementation/M2-format/contextual-parameter-options.md)
の `CPO-1`〜`CPO-7`。この issue はその単位が入った時点で閉じる。

**残余**: v13 より前の文書で `port` に `"frame"` 以外が入っていた `layer.ref`
は、移行しても出力型が追随しない（追随はパラメータ編集の経路にしか入っていない）。
`layer` か `port` を一度触れば直る。→ `LOW-CORE-06`

---

## MED-APP-45 | bug | Viewer の bbox が画像インスタンスの矩形を落とすので、画像ジオメトリのレイヤーが掴めない

> **解決済み**: `BBOX-1` / `BBOX-3`。測るのは `ops::drawn_bounds`
> （`crates/ravel-core/src/geometry/ops.rs`）1 つになり、`geometry_bounds` は
> その呼び出しと `CompRect` への変換だけになった。インスタンスは
> `InstanceSource::Image` なら `InstanceImage::rect()`、`InstanceSource::Geometry`
> なら source 自身の `drawn_bounds` を、それぞれ `InstanceTransform` で置いた
> 矩形として測る（回転があるときは 4 隅を通して AABB を取る）。
> `geometry.from_image` のレイヤーは画像の解像度どおりの bbox を持ち、掴める。
>
> **テスト**: `panels::viewer::tests::an_image_geometry_layer_has_a_grabbable_bbox`
> （`layer_comp_rect` が 320×180 の中心合わせ矩形を返し、中心が
> `MovableBody` になる）、`geometry::ops::tests::an_image_instance_measures_the_images_rectangle`。
> 計画は `docs/implementation/M5-ux/geometry-drawn-bounds.md`。

**該当**: `crates/ravel-app/src/panels/viewer/geometry.rs` の `geometry_bounds`

`geometry_bounds` は Point / Instance ドメインの**位置だけ**を走査して AABB を作る。

```rust
for domain in [Domain::Point, Domain::Instance] {
    let Some(Ok(positions)) = geometry.positions(domain) else { continue };
    for index in 0..positions.len() { /* min/max だけ */ }
}
```

`geometry.from_image` の出力は「**原点に 1 インスタンス**、画像はインスタンスの
source の `rect()`」という形で、`from_image_outputs_one_instance_stamping_the_image`
（`crates/ravel-nodes/src/geometry.rs`）が 320×180 の画像に対し
`rect = (-160, -90, 320, 180)` を返すことを固定している。位置は 1 点しか無いので
**bbox は 0×0** になる。

結果:

- `layer_comp_rect`（`crates/ravel-app/src/panels/viewer.rs`）が幅 0 高さ 0 を返し、
  `ShellManipulator` の枠とハンドルが実質出ない
- **画像ジオメトリを置いたレイヤーが Viewer から掴めない**。評価はできるが
  編集できない状態（`roadmap.md` の基準 4）
- クリックによるレイヤー選択も AABB 近似なので、同じ理由で当たらない

矩形はインスタンス位置に対して**中心合わせ**（`rasterize/mod.rs` の
`raster_image` が「origin-centred rectangle」と書いている）なので、bbox は
インスタンス位置 ± 矩形の半分を含める必要がある。

`layer-content-size-plan.md` の「問題 2」で見つけた 3 件のうちの 1 つ。
残りは `MED-CORE-11`（コアと Viewer で bbox の定義が違う）と
`LOW-APP-33`（ストローク幅が入らない）。

## MED-APP-46 | bug | テンプレートに足したパラメータが、既存の保存済みノードに届かない

> **解決済み**: 方向 1（ロード時にテンプレート宣言のパラメータを実体化する）。
> `Document::normalize_template_params` がノードの型が宣言していて本体が持って
> いないパラメータをテンプレートの既定値で補い、`ProjectFile::from_archive` の
> **最後**（バージョン別アップグレードを全部終えたあと）で走る。挿入位置は
> テンプレートの宣言順に対する相対位置なので、`shape.rect` の `sizing` は
> 保存時期によらず先頭に出る。これで「どのパラメータを持つか」の答えが
> レジストリ 1 つになり、Properties の行も宣言駆動 UI も一度で揃う。
>
> 位置が最後なのが要点。バージョン別アップグレードは「パラメータが**無い**こと」で
> 仕事を見分ける（`fold_component_params` は `center` が無い間だけ `center_x` を
> 読む）か、値を 1 回だけ書き換える（`linearize_colors`）。先に補うと fold の
> 入力が既定値に隠れ、色は線形値をもう一度暗くされる。
>
> 方向 2（Properties がテンプレートから行を作る）は取らなかった: Properties しか
> 直らず、編集経路ごとに push を足すことになる。「旧文書がロード後に書き換わる」
> 懸念は既存の `normalize_*` 5 本が同じことを既にしているので新しい性質ではない。
>
> **挙動が変わるものが 1 つあった。** テンプレートの既定と processor 側の
> `_or` フォールバックが食い違っていると、補完は出力を変える。
> ravel-nodes の `_or` 呼び出し 114 箇所を機械的に突き合わせ、実差分は
> `scatter.*` の `center_input` 1 件だけだった（#124 が宣言を `true` に
> したのに `bool_or("center_input", false)` が残り、**同じノード型が保存
> 時期で違う絵になっていた**）。processor 側を宣言に合わせ
> （`CENTER_INPUT_DEFAULT`）、両者が再び割れないようテストで固定した。
> **#124 より前に保存された `scatter.*` は、開くとソースが
> アンカーに寄る。** 宣言が `true` である以上これが意図された既定。
>
> テスト: `composition::tests::normalize_template_params_*`（挿入位置・既定値・
> レイヤーネットワークとサブネット・冪等）と
> `ravel-project` の `load_backfills_a_parameter_the_stored_node_predates`
> （実際の `shape.rect` が保存往復で `sizing` / `center` を得る）。

**該当**: `crates/ravel-ui/src/properties/node.rs:309` の行の組み立てと、
ロード時の正規化（`crates/ravel-core/src/composition/mod.rs` の
`normalize_*` 一式）

Properties の行は **`&node.parameters` を回して**作られる。ノードが持って
いないパラメータは行が出ない。一方、評価は `ResolvedParams` の既定
（`f32_or` / `str_or` / `vec2_or`）に落ちるので**値としては効く**。

そしてロード時に「テンプレートが宣言しているのにノードが持っていない
パラメータ」を補う経路が**無い**:

| 正規化 | 何をするか |
|---|---|
| `normalize_param_ports` | 旧い露出ピンを `is_param` ポートへ |
| `normalize_net_in_ports` | `net.in` の固定ポートを補う |
| `normalize_variadic_input_ports` | 可変長入力ポートの数を合わせる |
| `normalize_node_type_aliases` | 旧 `type_key` の読み替え |

どれもポートと型エイリアスの話で、パラメータは触らない。
`composition/templates.rs:108` の push は**レイヤーテンプレートの実体化**
（`.ron` から新しいネットワークを組む）で、既存文書の正規化ではない。

したがって**既存ノードの型に後からパラメータを足すと、そのパラメータは
既存プロジェクトでは編集できない**:

- Properties に行が出ない（数値入力もキーフレームも打てない）
- 宣言駆動の UI（`ParamRole` のマニピュレータ、`ParamOptions` の候補、
  `ColorParam` の色判定）はテンプレートを引くので**ハンドルや候補は出る**。
  つまり「ハンドルは出るのに行が無い」という食い違いが起こる

**実例**: `text.layout` の `position`（#550）。新規ノードは掴めて行も出るが、
**#550 より前に保存されたテキストは行が出ない**。#550 は bbox ドラッグ側だけ
「テンプレートから解決して、無ければ書き込み時に挿す」形で塞いだので、
ドラッグでは動く。行は出ないまま。

`media` ノードの `asset` は本番の編集経路
（`ravel-ui/src/document.rs:600` の `bind_media_asset_id`）が
「無ければ push」を既にやっている。つまり**「書くときに挿す」は前例がある**
が、「**読む側（行の一覧）がテンプレートを見ない**」のが残っている。

直す向きは 2 つ:

1. **ロード時にテンプレート宣言のパラメータを実体化する。**
   全ノード型に効き、Properties も宣言駆動 UI も一度で揃う。ただし
   **旧文書がロード後に必ず書き換わる**（保存すると差分が出る）ので、
   `.ravprj` の「開いて閉じただけで変わらない」性質に触る
2. **Properties の行をテンプレートの宣言から作り、値はノード → 既定の順で
   引く。** 文書を書き換えない。編集した時点で `bind_media_asset_id` と
   同じく push する。行の並びもテンプレート順になるので
   `with_param_group` の意図に沿う

**severity の根拠**: bug。クラッシュしないし評価は既定で動くが、
**既存プロジェクトでだけ編集できないパラメータ**が生まれる。UX 不変条件 6
（動かない制御は無効に見せる）と 7（値の意味が編集器に出る）の隣で、
「制御そのものが出ない」形。パラメータを足すたびに増えるので low ではない。

---

## MED-APP-02 | bug | タイムライン終端の自動一時停止が publish されない（再生ボタンが戻らず、音声も止まらない）

> **解決済み**: `2ba8d007`（2026-07-30、`HIGH-24` の修正）で同時に塞がった。
> `Transport::tick_with` の「変化なし」判定が `frame == last_frame` だけでなく
> `playing == was_playing` も見るようになり、**フレームが動かないまま再生状態だけが
> false に落ちたティックが `TransportUpdate` を返す**。ティックループはそれを
> `publish` して `forward_transport(false, …)` へ渡すので、再生ボタンも音声エンジンも
> 終端で止まる。`wall_tick_reports_auto_pause_after_the_last_frame_was_published` が
> この経路を固定している（2026-09-28 に変異で確認 — 判定から状態の比較を外すと落ちる）。
> 個票は `HIGH-24` と別経路として起票されたまま残っていた。


**該当**: `crates/ravel-app/src/playback.rs:220-236`, `:437-472`

通常のティック間隔では最終フレームが `playing=true` で publish される。
次のティックで `frame_from` 内部が自動一時停止するが、フレームが変わらないため
`tick_with` が `None` を返し、`publish` / `forward_transport(false)` が走らない。
再生 / 一時停止アイコンは「再生中」のまま（notify されない）、
音声エンジンには Pause が送られない。
（一時停止が publish されるのはフレームがまだ動く late-tick 経路のみ。）

**修正方針**: フレーム移動が無くても `is_playing()` が false に遷移した時点で
更新を emit する（またはティックループで明示的に publish / forward する）。

---

---

## MED-APP-37 | bug | 評価結果が「届いた時点のコンポジション」と対で扱われ、切替中の結果が別コンプの寸法で解釈される

> **解決済み**: `PROV-1`。案の「`ViewerUpdate` に comp id を載せて照合」は取らず、
> 切替の側で既存の fence を打った。世代は要求順に単調なので、切替時点の
> `EvalService::latest_generation` 以下の結果はすべて切替前の要求で、`ravel-core` の API を
> 変えずに済む。`set_active_composition` / `set_display_channel` / `set_pixel_readout` が
> 再要求の前に `published_generation` をそこまで進める（`fence_in_flight_results`）。
> 精度だけの変更（プレビュー解像度）は fence しない。
> 検証は `switching_the_*_fences_in_flight_results` の 3 本。

**該当**: `crates/ravel-app/src/project_state.rs:2160-2178`（`ViewerOutput::Frame` /
`ViewerOutput::Gpu` の組み立て）

届いた評価結果に `composition_resolution` を付けるとき、**その結果がどのコンプの
ものかではなく「今アクティブなコンプ」**を読んでいる。コンプ A の評価が飛んでいる
最中に B へ切り替えると、A の絵が **B の解像度**で解釈される。

- 症状 1（従来から）: オーバーレイのコンプ座標変換がずれる。bbox やマニピュレータが
  絵と合わない
- 症状 2（`INSP-3` で増えた）: ピクセル読み取りが**別の画素の値**を報告する
  （`comp_to_buffer_index` がコンプ寸法とバッファ寸法の比を使うため）

`ViewerUpdate` は自分がどのコンプを評価したかを持たないので、**受け取り側では
判定できない**のが根本。`load_project_from` の `load_request` / `revision` ガードと
同じ形（要求時の識別子を結果に添えて、届いたときに突き合わせる）が要る。

→ `ViewerUpdate`（`ravel-core` の `ViewerResult`）に評価したコンプ id を載せ、
アクティブなコンプと一致しない結果は捨てる。捨てるだけで良いのは、切替時には
必ず新しい要求が出ているため。

**検証**: 遅い結果を A のまま作り、B へ切り替えてから配達して、
`ViewerFrame` が更新されない（または A の寸法で解釈される）ことを落とすテスト。

## MED-APP-38 | bug | 表示設定の切り替えが「飛んでいる評価」を締め出さないので、古い設定のフレームがキャッシュに戻る

> **解決済み**: フレームキャッシュ側の insert epoch（`InsertTicket`）。個票の案（設定の
> 世代を要求と結果に載せる）は採らず、`SharedFrameCache::clear` / `invalidate_comp` が
> 空でも epoch を進め、ワーカーが要求の取り出し時に ticket を取って `insert_at` に渡す。
> ticket が古い insert は予算の予約もせず捨て、`FrameCacheStats::stale_inserts` に数えて
> `eval result sent` に載せる。要求型と先読みに設定の概念を通さずに済み、UI スレッドからの
> あらゆる無効化を守る。順序の不変条件（setter は設定 store → `clear()`）は
> `InsertTicket` の doc に書いた。ワーカー経由のテスト（通常・先読みの両方）は
> finalize で止まるフックで決定的に走り、epoch の比較を外すと落ちることを確認した。

**該当**: `crates/ravel-app/src/project_state.rs:1780-1795`（`set_display_channel`）、
`:1840-1855`（`set_pixel_readout`）、`crates/ravel-core/src/runtime/eval_service.rs:836`

どちらの setter も**出力段フレームキャッシュを捨ててから**再要求する
（`INSP-2` / `INSP-3`）。しかし**捨てた時点で走っているワーカーの評価**（先読み
`CACHE-9` を含む）は古い設定で finalize を終え、`clear()` の**後に**キャッシュへ
入りうる。

- チャンネル: 古いモードの表示バイト列が入る → 次のヒットで前のモードの絵が返る
- 読み取り: リニアフレームを持たない（または持ったままの）エントリが入る →
  読み取りが空のまま / off にしたのに f32 を運び続ける

いずれも**次の無効化まで残る**（一過性ではない）。

→ 設定の世代（`u64`）を要求と結果に載せ、**世代が古い結果はキャッシュへ入れない**。
`AudioService` の `generation` と `finish_pending_generation`（#472）が同じ形の前例。

**検証**: 古い世代の結果を配達して、キャッシュに入らないことを落とすテスト。

---

## MED-APP-39 | bug | プレビュー解像度を切り替えても、キャッシュ帯が前の係数のまま残ることがある

> **解決済み**: キャッシュ帯の鍵を入力一式にした（`BandKey`: フレームキャッシュの version、
> コンプ id、`viewer_eval_context(comp, 0)` の `EvalContext` 全体）。個票の案
> （`set_viewer_resolution` で `clear_cache_band`）は採らなかった。`VRES-4` の降格解除と
> キャッシュヒットで終わるコンプ切替には呼べる setter が無く、setter を足すたびに穴が
> 残るため。`EvalContext` を丸ごと鍵に入れるのは、`CacheIdentity::mismatch` が見る軸
> （解像度・コンプ解像度・fps・quality・precision）のうち帯の問い合わせで動くものを
> 推測で選ばずに済むため。3 経路（係数の往復、降格解除、キャッシュ済みコンプへの切替）
> のテストは、鍵を version だけに戻すと落ちることを確認した。

**該当**: `crates/ravel-app/src/project_state.rs:2229-2252`（`publish_cache_band`）、
`:1767-1774`（`set_viewer_resolution`）

`publish_cache_band` は**フレームキャッシュの version だけ**を見て早期 return する。
帯そのものは `viewer_eval_context`（実効係数を含む）で計算するので、係数が変われば
帯も変わるべきだが、**`set_viewer_resolution` は `published_band_version` を
落とさない**。

新しい係数のフレームがまだキャッシュに無ければ、続く評価で version が上がるので
1 回分の遅れで収まる。**問題は両方がキャッシュに載っている場合** —
`Full` → `1/2` → `Full` と往復すると version が動かないので、帯は
**別の係数で計算したまま**残る。Timeline は「スクラブがタダで済む」と言い、
`INSP-4` の Viewer 右上は同じ帯から割合を出すので、両方が同じだけ嘘をつく。

→ `set_viewer_resolution` で `clear_cache_band`（`published_band_version = None`）
を通す。表示チャンネル・ピクセル読み取りの setter はキャッシュ自体を捨てるので
version が動き、この穴には当たらない。

**検証**: 2 つの係数のフレームを両方キャッシュに入れてから係数を戻し、帯が
戻した係数のものになることを落とすテスト。

## MED-APP-47 | bug | `cargo bench` のビルドで `set_active_composition_for_tests` が消え、main の `bench` ジョブが 9/30 から毎回落ちる

> **解決済み**（#601）: `set_active_composition_for_tests` から `#[cfg(debug_assertions)]` を外し、
> `#[doc(hidden)]` の常時公開にした（
> `disable_background_eval_for_tests` と同じ形）。bench プロファイルで lib テストと統合
> テストが再びコンパイルできる（`cargo test -p ravel-app --profile bench --no-run`）。
> アプリコードから呼ばれないことの lint は足していない: lib 内 `#[cfg(test)]` の
> 呼び出し側があり、grep では `tests/` と区別できず偽陽性になるため。
>
> **補足**: 上の記述の「統合テストも bench プロファイルで組む」は誤り。CI の
> `cargo bench --workspace -- --test` の `--test` は `--` の後にあるので Cargo の
> ターゲット選択ではなく harness への引数で、既定の `cargo bench` 対象に `tests/` の
> 統合テストは含まれない。実際に落ちていたのは lib 内 `#[cfg(test)]` の呼び出しだけ。

**該当**: `crates/ravel-app/src/panels/mod.rs:873`（`#[cfg(debug_assertions)]`）、
呼び出し側 `crates/ravel-app/src/project_state.rs:7921`（lib 内 `#[cfg(test)]`）、
`crates/ravel-app/tests/playback_transport.rs:226`、
`crates/ravel-app/tests/panel_rebuild_gate.rs:821` / `:879` / `:1644`

ヘルパは `debug_assertions` でゲートされているが、`ci.yml` の `bench` ジョブ
（`cargo bench --workspace -- --test`）は lib のテストと統合テストも
**bench プロファイル（`debug_assertions` 無効）**で組むので、関数が消えて
`error[E0425]: cannot find function set_active_composition_for_tests in module crate::panels`
で落ちる。

**いつから**: #575（`47ce963e`、2026-09-30）が lib 内テストから呼び始めた。
main の push で最後に緑だったのは 2026-09-30 05:54 で、以後の main の
push は `bench` だけ毎回 failure（`check` は緑）。`bench` は main への push
でしか走らないので、PR では見えない。

**実害**: main の CI が常に赤なので、**本物の失敗が混ざっても気づけない**。
製品のバイナリには影響しない。

**修正方針**: ヘルパのゲートを `debug_assertions` から外す（`#[doc(hidden)]`
で常に公開する）か、呼び出し側を同じ `cfg` で囲む。前者が単純。
ゲートを外すときは、アプリコードから呼ばれないことを `scripts/lint-patterns.sh`
で守れるか確かめる。

**severity の根拠**: bug。ビルドは CI の 1 ジョブだけだが、main を常時赤にして
回帰検出を殺すので low ではない。

---

## MED-APP-14 | debt | NodeEditorPanel がプロジェクトのレジストリではなく自前の `NodeRegistry` を作る

> **解決済み**: `OVERHAUL-0-03` / `SWEEP-1-05`（#668）。`NodeEditorPanel` が `ProjectState::shared_registry()` の `Arc<NodeRegistry>` を共有するよう統一し、プロジェクト不在時のみ組み込みへフォールバックするようにした（回帰テスト: `add_node_menu_uses_project_registry_templates`）。

**該当**: `crates/ravel-app/src/panels/node_editor.rs:474`, `:497-498`

パネルは自分のレジストリに `register_builtins` するが、
authoritative なレジストリは `ProjectState` が所有している（Viewer は `project.registry()` を使う）。
プロジェクトレジストリにのみ登録されたものは Add Node メニュー、`param_range` のクランプ、
カテゴリ色から欠落する。2つが無言で乖離しうる。

**修正方針**: レジストリを `ProjectState` から解決し、プロジェクトが無い場合のみ builtins にフォールバック。

---

## MED-APP-50 | debt | `AppShell.properties` が完全に未使用、かつ `PropertiesGpuiPanel` も自前の `NodeRegistry` を複製している

> **解決済み**: `OVERHAUL-0-03` / `SWEEP-1-04`・`SWEEP-1-05`（#668）。未使用の `AppShell.properties` と `ravel_ui::panels::properties::PropertiesPanel` を削除し、`PropertiesGpuiPanel` が `ProjectState::shared_registry()` を共有するよう統一した（回帰テスト: `properties_panel_uses_project_registry_param_ranges`）。

**該当**: `crates/ravel-ui/src/shell.rs:80, 197-204`, `crates/ravel-app/src/panels/properties.rs:2154, 2459`

- `AppShell` がヘッドレスの `properties: ravel_ui::panels::properties::PropertiesPanel` を所有しているが、`ravel-app` のプロダクションコードから一切参照・更新されていない（`PropertiesGpuiPanel` は `SelectedPropertiesTarget` Global を直接読む）。
- `PropertiesGpuiPanel::new` が `ProjectState.registry: Arc<NodeRegistry>` を使わず、毎回 `register_builtins` で自前の `NodeRegistry` を新規構築している（`MED-APP-14` で指摘された `NodeEditorPanel` と同じ重複）。

**修正方針**: 未使用の `AppShell.properties` を配線するか削除し、`PropertiesGpuiPanel`（および `NodeEditorPanel`）が `ProjectState` の共有 `Arc<NodeRegistry>` を参照するよう統一する。

---

## MED-APP-13 | debt | Timeline の行レイアウト走査が4箇所に手動で複製され、チャンネル数のソースが2種類ある

> **解決済み**: `OVERHAUL-3-03` / `SWEEP-3-15`（#681）。`crates/ravel-app/src/panels/timeline/rows.rs` へ単一の `(RowHit, Range<f32>)` イテレータ（`iter_layer_rows` / `iter_timeline_rows`）および単一のチャンネル数ソース（`row_channel_count`）を抽出し、`layer_blocks` / `total_layer_height`・`row_at_content_y_in`・`keyframes_in_rect`・`build_layer_area` 描画の 4 走査すべてを一本化した（回帰テスト: `row_layout_iterator_keeps_height_hit_test_and_rubber_band_in_sync_across_row_changes`）。

**該当**: `crates/ravel-app/src/panels/timeline.rs:1744`, `:2501`, `:2535`, `:2585-2723`

`keyframes_in_rect`、`row_at_content_y_in`、`total_layer_height`、描画コードが
それぞれ行 / チャンネルの y レイアウトを再導出している。
2つは `row.channel_names.len()`、2つは `row_channels(...)` を使う。
現在一致しているのは ravel-ui `keyframes.rs` の構築の仕方に依存した偶然であり、
乖離すればその行以下すべてでヒットテストと描画が無言でずれる。

**修正方針**: 描画・ヒットテスト・ラバーバンド・高さ計算を駆動する
単一の `(RowHit, y_range)` イテレータを抽出する。

---

## MED-APP-48 | arch | `gpui-component` から `ravel-widgets` への移行が中途半端で、二重テーマ・クレート境界の歪み・テスト不能領域を生んでいる

> **解決済み**: `OVERHAUL-3-04` / `SWEEP-3-19`〜`3-21` + `KIT-3`（#682）。フォーク `gpui-kit-ravel`（`54e13abb`、`docs/dev/fork-changelog.md` に記録）へ `ThemeRegistry::replace_themes`・`AnySettingField::{value_any, set_value_any}`・`Root::set_tooltip_overlay` を追加し、(1) テーマ JSON 往復を廃して `ThemeRegistry::replace_themes(themes.derived_configs())` へ一本化、(2) `gpui-base::Popover` + `gpui-base::Button` による `ravel_widgets::DropdownMenu` を新設して `ravel-dock/src/menu.rs` を撤去し `examples/gallery` へ登録、(3) `window_host::root_with_app_font` で `Root::set_tooltip_overlay` に単一の `TooltipOverlay` を設定して二重オーバーレイを解消、(4) `settings_dialog.rs` の全 11 フィールドの書き込み配線を回帰テスト（変異注入確認済み）で固定した。

**該当**: `crates/ravel-app/src/theme_tokens.rs:25, 140-203`, `crates/ravel-app/src/app_settings.rs:652-668`, `crates/ravel-dock/src/menu.rs:13-16`, `crates/ravel-widgets/src/tooltip.rs:30, 128`, `crates/ravel-app/src/settings_dialog.rs:1421, 1428, 1522`

`cx.tokens()` への移行後も、プロダクションコード **21 ファイル**（`ravel-app` 19、`ravel-dock` 2）が `gpui-component` の 15 サブシステム（`Root`, `TitleBar`, `AppMenuBar`, `PopupMenu`, `TabBar`, `Select`, `Accordion`, `Slider`, `DataTable`, `Progress`, `Radio`, `Popover`, `setting::*` 等）に依存し続けている結果、以下の構造的歪みが残っている:

- **二重テーマパイプライン**: `ravel-widgets` の `ThemeSpec` を毎回 `gpui_component::ThemeSet` JSON に変換して `ThemeRegistry` へ押し込んでおり、`ThemeRegistry` がリロード時にテーマを削除できないため `RavelThemes` を影のレジストリとして並走させている。
- **クレート境界の歪み**: `ravel-widgets` が `gpui-component` 依存を禁止しているため、ドッキング専用クレートである `ravel-dock/src/menu.rs` に汎用 `MenuTrigger` / `MenuButton` を間借りさせている。
- **二重オーバーレイとテスト不能**: `Root::tooltip_overlay` が `pub(crate)` のため `ravel-widgets` が別の `TooltipOverlays` Global を持ち、`gpui_component::setting` の内部が非公開のため `settings_dialog.rs` の設定コールバックをテストから直接呼べない。

**修正方針**: `gpui-component` 依存の残存 15 サブシステムについて「`ravel-widgets` へ自前移行するもの」と「意図的に残す最小境界」を棚卸しし、二重テーマ変換と `ravel-dock` へのメニュー間借りを解消する。

---

## MED-APP-49 | debt | パネル固有キーバインドがユーザー設定で上書きできず、コマンド/パネル追加に 6〜9 ファイルの同期編集が必要

> **解決済み**: `OVERHAUL-3-04` / `SWEEP-3-18`（#682）。`KeyBindings` と `keybindings.toml` / JSON パーサに `context` 付きバインド（不正コンテキスト検証付き）を追加し、`workspace.rs` のハードコード `PANEL_BINDINGS` 40 件すべてを `assets/keybindings/default.toml` へ移してユーザー `keybindings.toml` での上書きを可能にした。また未実装プレースホルダ 9 パネルを既定オフの `experimental-panels` feature でゲートし、メニューとビルトインプリセットから除外した。

**該当**: `crates/ravel-app/src/workspace.rs` (`PANEL_BINDINGS`, `for_each_command!`), `crates/ravel-ui/src/{command.rs, panel.rs, shell.rs, menu.rs}`, `crates/ravel-app/src/panels/mod.rs:1500-1514`, `assets/keybindings/default.toml`

- `assets/keybindings/default.toml` が GPUI キーコンテキストを表現できないため、パネル固有バインドが `workspace.rs` の `PANEL_BINDINGS` にハードコードされており、ユーザーの `keybindings.toml` で上書きできない（`docs/dev/add-command.md:60-62` にも記載）。
- コマンド 1 件（現在 106 種）の追加に 6〜8 ファイル、パネル 1 件（現在 17 種）の追加に 7〜9 ファイルの手動同期が必要。しかも `PanelKind` 17 種のうち **9 種**（`Dopesheet`, `CurveEditor`, `Waveform`, `Vectorscope`, `Histogram`, `Parade`, `TextEditor`, `ShaderEditor`, `LuaConsole`）は未実装の `PlaceholderPanel` のままメニュー・コマンド・プリセット表を膨らませている。

**修正方針**: `keybindings.toml` スキーマにオプションの `context` フィールドを足して `PANEL_BINDINGS` をデータ駆動へ統合する。未実装プレースホルダパネルは機能フラグまたはメニュー非表示にして表の肥大を抑える。

---

## MED-APP-09 | bug | 音声トラック構築がライブ編集ごとに UI スレッドで無制限の作業を行う

**該当**: `crates/ravel-app/src/audio/mixdown.rs:213-219`, `:255-272`,
`crates/ravel-app/src/audio/mod.rs:188-295`

> **解決済み**: `OVERHAUL-4-02` / `SWEEP-2-13`（#683）。トリムはゼロコピーのスライスになったのでサンプル memcpy は UI スレッドから消え、アニメーションゲインの `build_track`（出力レートの全区間をサンプリングする唯一の重い経路）は `background_executor` へ移した。受入地点は `(generation, (build_id, TrackSpec))` を照合し、追い越された構築結果は捨てる（`docs/specifications/architecture.md` の表に 1 行追加）。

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

## MED-APP-51 | bug | 実行時の言語切替で `NodeEditorPanel` のキャッシュが旧言語のまま残り、`ravel-i18n` も全 2,426 箇所でグローバル `RwLock` を取る

> **解決済み**: `OVERHAUL-4-04` / `SWEEP-4-08`, `4-09`（#685）。`ravel-i18n` を新規依存なしの世代番号付き `Arc<LocaleStore>` スナップショット + スレッドローカルキャッシュへ置き換え、ホットパスの `t!()` 読み出しをロックフリー化するとともに `LocaleSnapshot` / `enter_scope` / `with_snapshot` による並列テスト分離を導入した（`parallel_scoped_locales_do_not_interfere`）。`NodeEditorPanel` の `settings_sub` は `ravel_i18n::generation()` を監視し、実行時の言語切替で `add_node_menu`・`node_labels`・縦フローのラベル列幅とノードサイズを再構築する（`runtime_locale_switch_rebuilds_add_node_menu_and_node_labels`）。

**該当**: `crates/ravel-app/src/app_settings.rs:322`, `crates/ravel-app/src/panels/node_editor.rs:814-832, 847, 2634-2656`, `crates/ravel-i18n/src/lib.rs:16-25, 56-58`

- 実行時に設定画面からロケールを切り替えても、`NodeEditorPanel` の `settings_sub`（`:814-832`）は `edge_style` と `flow_direction` しか監視しておらず、キャッシュ済みの `node_labels` と `add_node_menu` が切り替え前の言語のまま残る。
- `ravel-i18n` はプロセスグローバルな `OnceLock<RwLock<LocaleStore>>` を使っており、コードベース全体 **2,426 箇所**の `t!()` 呼び出し（多くが `Render::render` 内）が毎回 `RwLock` を取得して `String` をヒープ確保する。またプロセスグローバルなためテスト間のロケール分離ができない（`panels/media_bin.rs:1323`）。

**修正方針**: `NodeEditorPanel` の設定購読でロケール変更を検知して `node_labels` / `add_node_menu` を再構築する。`ravel-i18n` はスナップショット `Arc<LocaleStore>`（`arc-swap` や世代番号付き読み込み）にしてロック競合とテスト分離の問題を解消する。

---


## MED-APP-10 | debt | 解決済み設定のうち autosave / proxy / OCIO に消費側が無い

> **解決済み**: `OVERHAUL-4-05` / `SWEEP-5-05`（#686）・`SWEEP-5-22`（2026-12-25 利用者判断）。`autosave`（`auto_save_interval_seconds`）は `SWEEP-5-05`（#686）で `ProjectState::reconfigure_auto_save` と `app_settings::apply_resolved_auto_save` を実装・配線済み（設定 UI 行は `SET-9`）。残りの `playback.proxy_resolution` と `color.ocio_config` は既存設定ファイル互換のため `crates/ravel-project/src/settings.rs` に予約フィールドとして残し、消費側（`SET-10` / `SET-11`・`CM-6` 需要ゲート）が開くまで UI 未露出とする方針を `docs/implementation/M3-responsiveness/settings-screen.md` に記録して閉じた。

**該当**: `crates/ravel-project/src/settings.rs`,
`crates/ravel-app/src/app_settings.rs:532-541`

**2026-09-07 に範囲を狭めた。** 起票時は「設定レイヤー全体が一切適用されない」
と書いていたが、その後 `app_settings::install` が `apply(Changed::ALL, cx)` を
呼ぶ形で配線され、**locale / appearance / cache は適用されている**
（`ravel_i18n::set_locale` も `apply_resolved_appearance` も走り、
設定ダイアログからロケールとテーマを選べる）。

残っているのは `apply` が分岐を持たない 2 つ（2026-12-14 の `SWEEP-5-05` / #686 で **autosave** は `ProjectState::reconfigure_auto_save` + `app_settings::apply_resolved_auto_save` として実装・配線済み）:

- ~~**autosave**（`auto_save_interval_seconds`）~~ — **解決済み**（`SWEEP-5-05` / #686。設定 UI 行は `SET-9`）
- **proxy 再生**（`proxy_resolution`）— 消費側が存在しない
- **OCIO カラー設定** — 消費側が存在しない（`M4-color/color-management.md` の
  `CM-6` が開くまで動かない）

`app_settings.rs` の外でこれらの名前が出てこないことで確認できる。

**修正方針**: autosave から着手する（ユーザー価値があり、他に依存しない）。
proxy は `VRES-*`、OCIO は `CM-6` に紐づくので、それぞれの計画で消費側が
できるまで dead フィールドのまま置く判断でもよい。

---


## MED-APP-40 | debt | macOS では GPUI 自身の Metal device の喪失を問う口が fork に無い

> **解決済み**: `OVERHAUL-4-05` / `SWEEP-5-02`（#688）。`gpui-ce-ravel` の `gpui_apple::MetalRenderer` を調査した結果、描画ごとのデバイス同一性照合は `native_gpu_handles()` で既に公開済みである一方、非リムーバブル GPU を起動時に一度選ぶ設計であり Metal 側のデバイス喪失通知やレンダラ再生成経路を持たないことを確認した。そのため `GPULOSS-4` の安全側 CPU フォールバック（喪失時に zero-copy を永久停止し退役リースを解放する）を macOS の最終形と確定し、`docs/specifications/architecture.md` に記録して閉じた。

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

> **解決済み**: `OVERHAUL-4-05` / `SWEEP-5-03`（#688）。`GpuDeviceSession::viewer_surface_enabled` がセッション全体で 1 つの共有フラグであり、別 GPU 上の分離ウィンドウを開くとメインウィンドウを含めセッション全体が安全側として CPU フレームへ切り替わる仕様を `docs/specifications/architecture.md` と `docs/ui-impl-status.md` に明記し、完了条件と実装の食い違いを解消した。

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

---

## MED-APP-42 | bug | macOS の自前 device 喪失では、退役したフレームが Global に残り続けることがある

> **解決済み**: `OVERHAUL-4-05` / `SWEEP-5-02`（#688）。`ProjectState::report_gpu_device_loss` が `GpuLossScope::SelfOwned` を観測した時点で `SharedFrameCache` と `CacheBandState` をクリアし、in-flight 評価をフェンスしたうえで即時に `ViewerFrame::Blank` と空の `EvalResults` を発行し、直接呼び出し時は代替 CPU 評価も要求するように修正。回帰テスト `self_owned_device_loss_blanks_and_releases_retired_lease_before_cpu_fallback`・`direct_self_owned_loss_clears_cache_band_fences_in_flight_and_requests_cpu_replacement` を追加し、`evaluation_continues_after_a_device_loss_and_keeps_publishing` を「Blank → CPU Frame」の順を検証するよう更新した。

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

---

## MED-APP-43 | bug | macOS では素の Escape が GPUI に一切届かない

> **解決済み**: `OVERHAUL-4-05` / `SWEEP-5-04`（#688）。`narusenia/gpui-ce-ravel` の `50686be0`（`gpui_macos/src/window.rs` の `handle_key_event`）で、IME 変換中（`is_composing`）でない素の Escape が `NSTextInputContext -handleEvent:` に `doCommandBySelector:` なしで `YES` 返却されても早期 return せず `run_callback` へ落ちるよう修正し、Ravel と `gpui-kit-ravel`（`cbd83775`）のピンを更新。macOS 実機で `CGEvent` の Tab / Escape 送信プローブにより `observe_keystrokes` へ `Keystroke { key: "escape", key_char: None }` が 1 回届くことを確認済み。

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

---
