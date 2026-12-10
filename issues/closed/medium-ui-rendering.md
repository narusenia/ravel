# closed / medium — UI レンダリング（ravel-app パネル）

解決済みの medium 項目。個票は起票時のまま残し、各項目の **解決済み** 行が結果を記録している。

未解決分は [`../medium/ui-rendering.md`](../medium/ui-rendering.md)。

---

## MED-UI-01 | perf | 編集ごとに UI スレッドでコンポジションを再コンパイル（純粋なパラメータ変更でも）

**該当**: `crates/ravel-app/src/project_state.rs:763`（`document_changed` 内の `self.compiled = None`）、
`:860-877`（`compiled_root` → `compile_composition`）

> **解決済み**: `RESP3-6`（PR #397）。`document_changed` は
> `InvalidationHint::Structural` のときだけコンパイル済みシェルチェーンを破棄する。
> `Params` / `None` では保持する — チェーンが焼き込むのは**形**だけで、値は
> リクエストが運ぶ Document から process 時に読まれるので、パラメータ編集は
> チェーンを作り直さなくてもビューアに出る。

`document_changed` は `InvalidationHint::Params` でもコンパイル済みシェルチェーンを
無条件に破棄する。次の `request_viewer_eval`（同じ UI スレッドの呼び出しスタック、
スクラブティックごと）がアクティブコンポジションを再コンパイルする。
コストはレイヤー数に比例し、任意のジェスチャー中はマウス移動ごとに走る。

**修正方針**: ヒントが `Params` のときはコンパイル済みチェーンを保持する
（構造は不変。コンパイラは既に決定的 ID を使っている）。
`Structural` ヒントとコンポジション切替時のみ再構築。

---

## MED-UI-02 | perf | Properties パネルが再生中フレームあたり2回、全セクションを再構築する

**該当**: `crates/ravel-app/src/panels/properties.rs:579-597`（project observer と
PlaybackPosition observer）、`:1220-1255`（`refresh_values`）

> **解決済み**: `RESP3-7`（PR #397）+ `VIS-2`〜`VIS-4`。二段で閉じた。
>
> - `RESP3-7`（#397）: 「プレイヘッドで再サンプルされるものが何も無いときは
>   スキップ」。静的ターゲットの再生 1 秒あたりの `refresh_values` が
>   30 → 1 回。アニメーション有りのターゲットは 30 回のまま据え置きで、
>   これは正しい（削ると再生中に値が止まる）。
> - `VIS-2`〜`VIS-4`: 残っていた「パネル非表示のときスキップ」。
>   `panels::VisiblePanels`（`WindowHost::show_tree` が唯一の書き手）を
>   `panels::is_instance_visible` / `on_became_visible` 経由で読み、裏のタブに
>   いる間は sync を**遅らせる**。飛ばした分は `MirrorEpoch` を記録しない
>   ことで借りとして残り、表に戻った瞬間に 1 回で返す。裏で再生 30 フレーム
>   流しても `refresh_values` は 0 回、5 パネルすべてを裏に置いた
>   ドラッグ 10 move で sync 合計 0 回
>   （`crates/ravel-app/tests/panel_rebuild_gate.rs`）。
>   Viewer は対象外 — 裏でも評価要求を出し続ける必要がある（理由は
>   `ViewerPanel::new` のコメント）。

再生中は `PlaybackPosition` observer（`publish_position` ごと、`playback.rs:417`）と
ProjectState observer（[CRIT-01](CRIT-01-eval-update-notifies-whole-workspace.md)
経由で評価結果ごと）の**両方**が `refresh_values` を呼ぶ。
`refresh_values` はドキュメントからターゲットを再解決し、全アニメーションチャンネルを再サンプルし、
新しい文字列を伴う全 `PropertySection` を再構築して notify する — 30〜60fps で毎フレーム2回。

**修正方針**: 2つのトリガーを重複排除（フレームあたり最大1回）。
アニメーションチャンネル由来のフィールドのみ再構築。パネル非表示時はスキップ。

---

## MED-UI-03 | perf | Timeline に行の仮想化が無い — 全レイヤーのヘッダとレーンを毎フレーム構築・描画

**該当**: `crates/ravel-app/src/panels/timeline.rs:3022-3057`（`build_layer_headers`）、
`:2586-2723`（レイヤー領域の描画ループ）、`:2535-2549`（`total_layer_height`）

> **解決済み**: `RESP3-8`（PR #397）。ヘッダ構築は `ScrollHandle` の
> オフセットから、キャンバス描画は `window.content_mask()` から可視 y 範囲を
> 取り、その範囲の行だけを構築・描画する。行レイアウトの算術は
> `row_at_content_y` 側を再利用している。
>
> **票の「`keyframes::property_rows` を全レイヤー分計算する」は実測では
> 起きていなかった** — 折り畳まれたレイヤーでは行モデル構築が元から走らない
> （100 枚折り畳みで 0 回）。カリングで消えたのはヘッダのウィジェット構築と
> キャンバス描画の方。

`build_layer_headers` はスクロールビューポートに関係なく**全**レイヤーの div/button サブツリーを
構築し、`keyframes::property_rows` を計算する。
レイヤー領域のキャンバスループはレーン境界・バー・キーフレームを全レイヤー分描画する
（バーは x 方向にカリングされるが、可視スクロール範囲に対する**垂直カリングは無い**）。
レイヤー数に線形にスケールする。

**修正方針**: ヘッダビルダーと キャンバス描画の両方で可視 y 範囲にカリングする
（行レイアウトは既に算術的 — `row_at_content_y` にその計算がある）。
またはヘッダを `uniform_list` に移す。

---

## MED-UI-04 | perf | Timeline が Composition を deep compare し、レンダーごとにパネル状態を約5回 clone する

**該当**: `crates/ravel-app/src/panels/timeline.rs:354-401`（`sync_from_project`）、
`:2385`, `:2557`, `:2773`, `:2793`, `:3432`（状態 clone）

> **解決済み**: `RESP3-9`（PR #397）。`sync_from_project` の deep compare を
> `ProjectState.revision` + `MirrorEpoch` のゲートに置き換えた。revision が
> 進んでいなければ sync も `cx.notify()` も走らない。
>
> **レンダーごとの `self.state` clone 5 箇所は残っている。** `move`
> クロージャが所有権を要求するので参照にできず、`im` の構造共有で
> clone 自体は安い（票も「clone 自体は比較的安い」と書いている）。
> 消えたのは notify ごとの deep compare と確定再レンダーの方。

`sync_from_project` は ProjectState notify ごとに走り、
`self.state.composition() != comp.as_ref()` — 全レイヤー / 全ネットワークにわたる
深い等価判定を実行し、**何も変わっていなくても** `cx.notify()` を呼ぶ。
各レンダーは `self.state`（Composition を内包）をルーラー・レイヤー領域・カーブグリッド・
カーブシェル・コンテキストメニュー用に clone する。
`im` の構造共有で clone 自体は比較的安いが、notify ごとの比較 + 確定再レンダーは無駄。

**修正方針**: deep equality ではなく ProjectState が既に持つ `revision` カウンタを比較。
ミラーしたコンポジションまたは選択が実際に変化したときのみ notify。

---

## MED-UI-05 | perf | Outliner と MediaBin が ProjectState notify ごとに全行モデルを再構築する

**該当**: `crates/ravel-app/src/panels/outliner.rs:97`, `:146-168`,
`crates/ravel-app/src/panels/media_bin.rs:78`,
`crates/ravel-ui/src/panels/outliner.rs:181-208`

> **解決済み**: Outliner 側は `RESP3-10`（PR #397、フェーズ C3）、
> MediaBin 側は PR #400（2026-08-13）。`MediaBinGpuiPanel` は行を作った時点の
> `media_assets`（`MediaAssets` = 永続マップ）を保持し、次の notify で
> `im::HashMap::ptr_eq` が真なら行の走査ごと飛ばす。レイヤーの追加・削除・
> 移動・パラメータ編集は同じマップを共有するので、パラメータドラッグ
> 10 move の `media_bin.rebuild_rows` は **10 → 0 回**になった。
>
> **`panel_rebuild_gate.rs` の既存テストから MediaBin を外した。**
> 「ドキュメント編集ではすべてのミラーパネルが再構築する」という主張は
> MediaBin には成り立たない — 映しているのは media 資産で、`add_layer` は
> それを変えない。誤っていたのはスキップではなくテストの前提の方だった。
> 抜けたカバレッジは `a_media_asset_change_rebuilds_media_bin_rows` が埋める
> （インポートで 1 回、削除で 1 回の再構築を主張する）。

`rebuild_rows` は全コンポジション・全レイヤー・全ネットワークノードを走査し、
行ごとにラベル文字列を確保して notify する。
ドキュメント変更ごと（ドラッグティックごと）に、さらに
[CRIT-01](CRIT-01-eval-update-notifies-whole-workspace.md) 経由で
再生中の評価結果ごとにも走る。

**修正方針**: 再構築をドキュメントリビジョンチェックでゲート。
評価更新経路からこれらのパネルへ notify しないようにする
（CRIT-01 の修正で大部分は解消）。

> **部分的に解決（`RESP3-10`、PR #397）**: **Outliner 側は解決した。**
> `push_layer_rows` が `expandable` を決めるために折り畳まれたレイヤーまで
> `network_rows` を走らせていたのを `network_has_rows` に置き換え、
> 割り当てゼロ・走査 1 回にした。行が前回と同一なら `cx.notify()` もしない。
>
>
> **MediaBin 側も解決（2026-08-13）**: 前回の未解決分を回収した。
> `MediaBinGpuiPanel` は直前の `Document` と media-assets の persistent map を
> 比較し、レイヤーの追加・削除・移動・パラメータ編集のように map を共有する
> 変更では行モデルを作らずに返る。インポートや削除など map が変わる変更では
> 行を再構築し、行またはサムネイル入力が変わったときだけ notify する。
> `a_parameter_drag_sync_counts` の 10 move は `media_bin.rebuild_rows` が
> 10 → 0、`a_media_asset_change_rebuilds_media_bin_rows` はインポートと削除が
> それぞれ 1 回である。既存の 2 本の退行テストでは、MediaBin が映すのは
> media 資産であり `add_layer` はそれを変えない理由を明記して対象から外した。

---

## MED-UI-06 | perf | 同じ変更が2経路から届き、パネルが同じ再解決を2回走らせる

**該当**: `crates/ravel-app/src/panels/properties.rs:552-573`（`SelectedPropertiesTarget`
observer）と `:579-597`（project observer）、
`crates/ravel-app/src/panels/timeline.rs:302-310` / `outliner.rs:107-118`
（`ActiveComposition` observer）

> **解決済み**: `RESP3-11`（PR #397）。グローバル駆動の sync のあとに現在の
> epoch を記録し、対になる project notify がそれを見て sync を飛ばす。
> `RESP3-5` の計装で、ドラッグ 1 move あたりの Properties 再解決は
> **16 → 10 回（= 1 回 / move）**、コンポジション切替の Timeline / Outliner は
> **2 → 1 回**。
>
> **Outliner は `sync_tree()` に集約した** — `ActiveComposition` observer と
> project observer のどちらが先に走っても、そこで採用が済む形にしてある。

1つの変更が「グローバル書き込み」と「`ProjectState` notify」の両方として届く箇所がある。

- ノードパラメータのドラッグ: NodeEditor の `refresh_from_document` が
  `notify_properties_selection` を呼ぶ（選択が非空のとき）→ Properties の
  target observer が `refresh_values_checked`。同じ move の project notify でも
  もう一度 `refresh_values_checked`。**move ごとに全セクション2回再解決**
- コンポジション切替: Timeline / Outliner は `ActiveComposition` observer で
  sync し、同じ切替の project notify でもう一度 sync する（deep compare と
  全行走査が2回）

グローバル駆動の sync は生きたドキュメントから読み直すので、その epoch は
既にカバーされている。[HIGH-07](HIGH-07-document-changed-cascade-per-mouse-move.md)
の epoch ゲート（`panels::MirrorEpoch`）に「グローバル駆動の sync 後に
現在の epoch を記録する」を足せば、対になる notify を吸収できる。

**未着手の理由**: GPUI は1エフェクトサイクル内の `cx.notify()` を合流させるため、
observer 数を数えるプローブでは削減も回帰も観測できない。sync 関数の呼び出し回数を
数える計装（`tracing` span カウンタ等）を先に用意しないと、
入れた・戻したの判断が測定に基づかない。ドラッグ経路の方が影響が大きい。

---

## MED-UI-07 | bug | 狭い Properties パネルで Vector 行が横にはみ出して見えなくなる

> **解決済み**: `UIX-7`。Vector 行を `String` / `Enum` と同じ無条件の縦積みに
> した（ラベル行の下に成分行）。成分セルは `flex_1` +
> `ravel_widgets::scrub_input::MIN_WIDTH`（48px）の下限を持ち、成分行は
> `flex_wrap` するので、幅が足りなければ折り返して**値は切らず**ラベルだけが
> 省略される（不変条件 5 の「ラベルは省略、値は省略しない」）。しきい値は
> 導入していない。
> `a_narrow_panel_keeps_every_vector_component_inside_it`（160px / 120px で
> 全成分の左右端とセル幅を `debug_bounds` で採寸）が固定する。
>
> **起票時の前提との差分**:
> - 個票は「いずれの案もパネル幅のしきい値が要る」と書いているが、**要らなかった**。
>   `String` / `Enum` 分岐は既にしきい値なしの縦積みで、同じ形をそのまま使えた
> - 「4成分（`Channel4` 由来）」は**今日は到達不能**。`Channel4` は
>   `PropertyField::Color` になるため（`MED-APP-19`）、`PropertyField::Vector` は
>   `Channel2` / `Channel3` 由来の 2〜3 成分しか存在しない。
>   テストは実在する最大の 3 成分で採寸している
> - はみ出しの主因は `min_w(px(56.0))` だけではない。`ScrubInput` 自身が
>   `min_w(48px)` を持つので、セル側の下限を 0 にしても値が潰れるだけで解決しない
>   （実測: 160px パネルで 37.5px のセル）。48px を下限にして折り返す形にした

**該当**: `crates/ravel-app/src/panels/properties.rs` の `PropertyField::Vector`
分岐（成分ごとのスクラブ入力セル）

Vector 行は成分ごとに `min_w(px(56.0))` のセルを横並びにする。この最小幅が
flex item の自動最小幅を固定するため、行の値セルはパネル幅より狭くなれない。
パネルを狭めると値セルが右へはみ出し、ルートは `overflow_y_scroll` のみで
横スクロールを持たないので、はみ出した成分は**到達不能**になる。

実測（パネル幅 160px、3成分 Vector、`VisualTestContext` の
`debug_bounds` でセル境界を採寸）:

| 状態 | セル幅 | セル右端 | パネル右端 |
|---|---|---|---|
| PR #214 以前 | 176px | 255px | 160px |
| PR #214 以後 | 176px | 211px | 160px |

PR #214（ラベルの `min_w_0().truncate()` 化）でラベルが場所を譲るようになり
はみ出しは 44px 縮んだが、セル幅 176px 自体は変わらないので解消はしていない。
4成分（`Channel4` 由来）ではさらに 56px + gap ぶん悪化する。

**修正方針**: 値セルを折り返し可能にする（`flex_wrap` + セルの
`min_w` 引き下げ）か、狭幅ではラベルと値を縦積みにする
（Properties の `String` 分岐が既に採っている形）。いずれもパネル幅の
しきい値が要るので、`Vector` 分岐だけの局所修正では収まらない。
併せて狭幅での境界テストを追加する。

---

## MED-UI-08 | perf | `NodeEditorPanel` が毎レンダーで 5 つのマップをクローンし、エッジ描画に視錐台カリングが無く、ノード描画で毎回ソートする

> **解決済み**: `OVERHAUL-4-03` / `SWEEP-2-17`（#684）。`selected_edges` / `node_sizes` / `displayed_timings` / `node_categories` / `node_labels` / `z_order` / `param_value_labels` を `GraphRenderCache` 内の `Arc` 共有マップへ移し、`render()` 時の複製を `O(1)` 化した。`paint_edges` に端点 AABB カリングを入れ、Z 順リストはグラフ変更時だけ計算してキャッシュする（`graph_derived_caches_are_built_on_graph_change_not_on_render`、`edge_culling_drops_offscreen_edges_and_keeps_crossing_ones`）。1,000 ノード + 999 エッジのズームアウト描画は 8.89 ms → 1.39 ms（6.4×）。

**該当**: `crates/ravel-app/src/panels/node_editor.rs:3689-3736`, `crates/ravel-app/src/node_editor/painting.rs:456-525, 677-705`

- `NodeEditorPanel::render` がキャンバス描画クロージャへ渡すためだけに、`selected_edges`, `node_sizes`, `displayed_timings`, `node_categories`, `node_labels`（`HashMap<NodeId, String>`）の 5 コレクションを毎リペイントで丸ごとクローンしている。
- `paint_edges`（`painting.rs:456-525`）はビューポート外のエッジをカリングせず、グラフ内の全エッジに対してベジェ曲線と矢印の `PathBuilder::build()` + `paint_path` を毎回実行する。
- `paint_nodes`（`painting.rs:677-705`）およびヒットテストが毎回 `z_ordered(graph)` を呼び、`Vec` 確保と `O(N log N)` ソートを行う。

**修正方針**: 5 つのマップを `Arc` で共有して `render()` 時の複製を `O(1)` 化する。`paint_edges` に端点バウンディングボックスによるビューポートカリングを入れ、Z 順リストはグラフ構造・選択変更時だけ再計算してキャッシュする。

---

## MED-UI-09 | perf | `TimelineGpuiPanel::render` が毎フレーム `TimelinePanel` 状態と選択キーフレームを 2 回クローンし、`layer_blocks` も 2 回計算している

> **解決済み**: `OVERHAUL-4-03` / `SWEEP-2-21`（#684）。`layer_blocks` を `render_timeline` 冒頭で 1 回だけ `Arc<[LayerBlock]>` として計算し、ヘッダ・レイヤー領域・カーブエディタへ共有する（`render_calls_layer_blocks_once_per_frame`、Bars 4→1 / Graph 3→1）。さらに `build_layer_area` / `build_curve_editor_shell` / `curve_grid_canvas` / `.context_menu(...)` の `self.state`・`self.selected_keyframes` クローンを撤去し、必要な描画・メニュー構築は `panel_entity.read(cx)` から直接読む形にした。

**該当**: `crates/ravel-app/src/panels/timeline.rs:4356-4360, 4424, 4927, 5392-5393`

60 FPS で呼ばれる `TimelineGpuiPanel::render` の 1 回の描画中に、`self.state` と `self.selected_keyframes` を 2 回クローンしている（`menu_state` / `menu_selection` 用 `:5392-5393` と `build_layer_area` 内 `:4356-4360`）。さらに `Self::layer_blocks(&self.state)` も `build_layer_headers`（`:4927`）と `build_layer_area`（`:4424`）で 2 回計算している。

**修正方針**: `layer_blocks` は `render()` 冒頭で 1 回だけ計算して共有し、`state` / `selected_keyframes` は `Arc` 共有または必要なフィールドのみの軽量スナップショットに置き換える。

