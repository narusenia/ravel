# low — 軽微なバグ・磨き込み・小さな負債

影響が限定的、または発現条件が狭い項目。個別 issue にせずまとめて管理する。
着手時は該当セクションを切り出して個別ファイル化してよい。

---

## ravel-core

**LOW-CORE-04 | bug | `a_load_time_pin_removal_is_logged` が稀に落ちる（機構未特定）**
`crates/ravel-core/src/composition/mod.rs`（`warnings_from` と
`a_load_time_pin_removal_is_logged`）
`mise run check` の workspace テストで **1 回だけ**、捕まえた警告文が空で落ちた。
その後 `ravel-core --lib` 全体を 6 回、`composition::` を 3 回、
`mise run check` を計 4 回回して再現していない。
機構の候補は潰してある: `sync_subnet_pins` は単一スレッド（`rayon` も
`thread::spawn` も無い）、`warnings_from` は `tracing::subscriber::with_default`
＝スレッドローカルなので並列テストに奪われない、警告に warn-once の
ガードは無い、`ravel-core` のテストは環境変数を触らない。
→ **CI で赤を見たらこの項目に追記する。**再現の筋道が立つまで直せない。
1 回の観測だけで消すには惜しいので記録だけ残す（次に見た人が同じ 20 分を
使わないため）。
**追記**: `OVERHAUL-4-05` / `SWEEP-5-10`（#687）で、`a_load_time_pin_removal_is_logged` の
失敗メッセージに `tracing` サブスクライバの `LevelFilter`・`warn_enabled_inside`・
スレッド ID・残存ピン/エッジ数を出力する診断を追加済み。閉じる判断は `SWEEP-5-24` 待ち。

## ravel-gpu / ravel-nodes

## ravel-media / ravel-audio

## UI レンダリング（軽微）

**LOW-UI-04 | bug | Windows の wgpu レンダラが初回サーフェスサイズに 2^31 を要求する（上流）**
gpui-ce フォーク `gpui_wgpu/src/wgpu_renderer.rs`（Ravel 側にコードは無い）
`ZC-7` の実機確認（PR #390）で、ウィンドウ生成のたびに次が出る:
`Requested surface size (2147483648, 2147483648) exceeds maximum texture dimension 16384.`
`2147483648` は 2^31 ちょうどで、実サイズではなく**未初期化ないし
プレースホルダの値**が伝わっている。レンダラが 16384 にクランプするため
描画は正常で、実害は確認されていない（実機でテキスト・パネル・Viewer とも
問題なし）。**Windows で `gpui_platform` の `wgpu` feature を有効にした
場合のみ**現れる（macOS の Metal レンダラ、Linux の既定経路では出ない）。
→ フォーク側の問題なので上流 gpui-ce に投げるのが筋。クランプが効いている
うちは実害が無いため優先度は低いが、**ウィンドウサイズ計算の初期化順序に
本当のバグがあるなら他の症状も出る**ので、`ZC-7` ステップ 2 で Windows を
触るときに一度追うこと。

---

## ravel-app / ravel-ui（軽微なバグ）

## ravel-app / ravel-ui（軽微な負債）

**LOW-APP-27 | bug | `ui_state.json` に載る UI 状態を変えてもプロジェクトが dirty にならず、保存確認も出ずに失われる**
`crates/ravel-app/src/project_state.rs:659`（`is_dirty` は `revision != saved_revision` だけを見る）
`ui_state.json` に永続化される状態 — Timeline の BPM グリッド、コンポジションごとの
ループ範囲、Properties で畳んだパラメータグループ（`PGRP-3`）、ノード本体の
パラメータ値表示（`PGRP-5`）— はどれも Global を書くだけで `revision` を
動かさない。したがって:
- 保存済みプロジェクトで畳んだ / トグルしたあと**明示的に Save せずに**
  終了・File ▸ New・File ▸ Open すると、**保存確認が出ない**
- 次に開くと既定値に戻っている（利用者からは「覚えてくれない」に見える）
**永続化そのものは動いている**（明示的に Save → Load で残る）。欠けているのは
「UI 状態も未保存の変更である」という扱い。
→ 判断が要る: (a) UI 状態の変更も dirty にする（`revision` とは別のフラグでも
よい。保存確認の条件に足す）、(b) UI 状態は明示保存の対象外と割り切って
文書にそう書く。**(a) なら「保存しますか」が UI 設定の変更でも出る**ので、
どちらが望ましいかはプロダクトの判断。
**備考**: #468（`PGRP-5`）の独立レビューで指摘された。`PGRP-3` から在る形で、
`bpm_grid` / `loop_ranges` まで遡る。

**LOW-APP-26 | debt | 非アクティブなコンプのノード行 / レイヤー行はシングルクリックが無反応で、理由が画面に出ない**
`crates/ravel-app/src/panels/outliner.rs:698`（`on_row_click`）
`active = active_composition == row.comp()` で、ノード行とレイヤー行の
シングルクリックは `else if active` の中にある。**非アクティブなコンプの行を
1 回クリックしても何も起きない**（行のハイライトすら変わらない）。
これは設計どおりで、理由は関数の doc にある（`LayerSelection.comp ==
ActiveComposition` を保つため）。問題は**そう見えないこと** — 「壊れている」と
読めるので、ダブルクリックならコンプを切り替えて選択できることに気づけない。
ヘッドレステスト（`a_node_row_selects_the_node_in_its_layer_network`）は
アクティブなコンプの行しか押さないので、**この経路はテストにも無い**。
→ (a) 非アクティブなコンプの行を「今は選べない」と見て分かるようにする、
または (b) シングルクリックでコンプを切り替えてから選択する。
どちらも 1 行の判断が要るので、まず**無反応であることのテスト**を足して
現状を固定するだけでも良い。

**LOW-APP-31 | debt | Vector 行に均一スケールのリンクトグルが無い**
`crates/ravel-app/src/panels/properties.rs`（`PropertyField::Vector` の腕）
`MED-APP-20` の後半。`UIX-7` B は成分ラベル（`X` / `Y` / `Z` / `W`）だけを
入れて 3 票を閉じ、**リンクトグルは分離した**（ユーザーの決定）。
今は 3 成分のベクタを等倍で拡大するのに 3 つのスクラブを順に動かす。
C4D / Houdini / AE はいずれも行にリンクの鎖アイコンを持つ。

**修正方針**: `MED-APP-20` の記述を引き継ぐ — **`ParamRole::Size` を宣言した
パラメータにのみ出す**（位置や角度をリンクしても意味が無い。宣言は
`crates/ravel-core/src/registry/mod.rs` の `param_roles`、`shape.ellipse` の
`radius` が唯一の `Size`）。

**未決**: 状態の置き場。ビュー状態（パネルが持つ `HashSet<key>`。
プロジェクトに残らないので別マシンで開くと外れる）か、文書
（`.ravprj` に残るが、絵に影響しない値を文書に入れることになり、
undo の単位にもなる）か。`BpmGrid` は前者、`param_groups` は後者で、
先例が両方あるので決めるところから。

## 参考: 監査で問題なしと確認された箇所

- 永続化のマイグレーション連鎖 v1→v4 は防御的でテスト十分
  （破損入力で panic しない、`TooNew` を拒否、`ui_state.json` は優雅に劣化、
  アセットパスは正しく相対化）
- `DocumentStore` の undo / redo / revert セマンティクスと `ProjectState` の
  save/load における generation・revision フェンシングは正しい
  （順序が乱れた保存キューイング、stale なロードの破棄を含む）
- グローバルなベアキーバインド（Space/K/矢印）は入力中も安全 —
  gpui-ce fork の `prefer_character_input` が、テキストを受け付けるフォーカス入力がある間
  バインディングをスキップする（vendored `window.rs` で確認）
- キーバインド衝突検出、コード解析、command↔action マクロテーブルは網羅的で乖離テストあり
- ロケールファイル en/ja はキー同一（235/235）、`t!` のフォールバック連鎖は健全
- トレースレコーダは有界
- 上記 LOW-APP-16 と [medium/app-shell.md](../medium/app-shell.md) の MED-APP-12 以外、
  パネル内に到達可能な production の `unwrap` / `expect` / インデックス panic は見つからなかった

---

**LOW-APP-23 | debt | スプラッシュを閉じた直後に gpui が毎起動 1 回 `window not found` を ERROR で出す**
`crates/ravel-app/src/splash.rs`（`dismiss`）、fork の
`gpui/src/window.rs`（`on_resize` / `on_moved` / `on_appearance_changed` の
`handle.update(...).log_err()`）

スプラッシュを閉じた直後、gpui 側のプラットフォームコールバックが**既に削除
済みのウィンドウ**を更新しようとして `ERROR gpui::window: window not found` を
1 行吐く。`remove_window()` は `removed` フラグを立てるだけで、コールバックの
後続処理は正常に終わるので**動作には影響しない**。

`cx.defer` で囲んでも消えない（コールバックはプラットフォーム側の都合で
発火するので、アプリ側に発火順を決める手がない）。既存の分離ウィンドウの
close 経路（`window_host::close`）も同じ形なので、**元からある挙動が
起動時に毎回到達可能になった**もの。

→ ERROR レベルなので**毎起動ログが 1 行汚れる**。直すなら fork 側で
`log_err()` を「削除済みウィンドウなら黙る」形にする（`removed` フラグは
既にあるので条件は書ける）。アプリ側では塞げない。

**LOW-APP-33 | bug | bbox が `rasterize` ノードパラメータの基底線幅を見ないので、属性を持たないシェイプが枠から溢れる**

**該当**: `crates/ravel-core/src/geometry/ops.rs` の `drawn_bounds` /
`local_extent`、`crates/ravel-nodes/src/rasterize/mod.rs:329`
（`params.f32_or("stroke_width", 0.0)`）

**半分は解決済み。** `BBOX-2`（`M5-ux/geometry-drawn-bounds.md`）が
`stroke_margin` をコアへ移して `ops::stroke_reach(width, miter)` にし、
`drawn_bounds` は**属性由来の `stroke_width`**（`style.stroke` が
Detail / Primitive / Point / Instance のどれかに書く値）の分だけ矩形を膨らませる。
インスタンスの倍率も掛かる。太い線を属性で持つシェイプは枠に収まる。

**残っているのは基底値。** `rasterize` の線幅は**ノードパラメータ**が既定で、
`element_style`（`mod.rs:1749`）が `attr_f32(…).unwrap_or(inherited.stroke_width)`
と書いているとおり、`stroke_width` 属性を 1 つも持たない要素はパラメータの値で
描かれる。`shape.rect` は `stroke_width` を書かないので、**`shape.rect` →
`rasterize(stroke_width = 40)` は今も bbox が内容より 21 小さい**。

**ジオメトリ 1 つを引数に取る関数では原理的に塞げない。** ジオメトリは自分が
どのノードにどう描かれるかを知らない。塞ぐには 2 通りある:

1. **線幅を属性へ寄せる。** `M6-expression/style-attributes.md` の方向（線の指定を
   ジオメトリの属性に持たせる）と同じで、`rasterize` のパラメータが
   「属性が無い要素の既定値」でなくなれば `drawn_bounds` が全部見える。
   **こちらが筋。** この票はそちらに合流する
2. Viewer が下流の `rasterize` ノードのパラメータを読む。測る関数の外側の
   機能で、`drawn_bounds` の「1 つの答え」を 2 つに戻すので採らない

影響は表示のずれだけで、選択もドラッグも動く（当たり判定が内容より少し
小さいだけ）。`BBOX-2` の独立レビューで範囲を切り出した残余。

---

## 2026-12 監査の追加項目

**LOW-APP-35 | ui | Timeline のレイヤー名フォントサイズ（14px）が Outliner / MediaBin（12px）と食い違い、パネル各所が `text_xs()` を直書きしている**
`crates/ravel-app/src/panels/{timeline.rs:5046, outliner.rs:886, media_bin.rs:605, properties.rs}`
同じ 24px 行高なのに Timeline のレイヤー名だけ `.text_sm()`（14px）、Outliner / MediaBin は `.text_xs()`（12px）。また各パネルが `cx.tokens().text.font_size_compact` ではなく `.text_xs()` を直書きしている。
→ 24px 行のフォントサイズを `font_size_compact` トークンへ統一する。
