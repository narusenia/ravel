# UI 実装状況

各パネルの実装済み挙動・描画要素・未実装項目を記録する。

**この文書が実装状況の正**。「こう動くべき」という設計意図は
[`docs/specifications/ui-spec.md`](specifications/ui-spec.md)（索引）と
`docs/specifications/ui/<view>.md` にある。両方に同じ表を持たせない。

## Node Graph Editor (`panels/node_editor.rs`)

**ステータス**: TASK-014〜017 Done / layer-network Phase 3 Done
（ネットワークコンテキスト化）/ node-discoverability（ロケール化・ホバー
Popover・検索パレット・種別アイコン）Done

### 描画要素

| 要素 | 状態 | 詳細 |
|------|------|------|
| グリッドドット背景 | ✅ | ズームに応じてスペーシング変動、spacing < 5px で非表示 |
| ノード矩形 | ✅ | 角丸 6px、テーマ背景色 + ボーダー、ヘッダーラベル |
| ノードラベル・説明のロケール化 | ✅ | ラベル / 説明 / パラメータ説明は `node.<type_key>.*` ロケールキーから解決（組み込み 43 型すべて en / ja あり）。キー欠落は `type_key` フォールバック、ユーザーリネームは常に優先。Node Editor / Outliner / 追加メニュー / パレットは同一の解決経路（`ravel-app::node_locale`）。Properties の Node Info は `ravel-ui` が発行したキーを `read_only_value` が翻訳する経路で、登録済み型でキーが欠落した場合に限り生キーが出る（走査テストで到達不能） |
| ノードヘッダーアイコン | ✅ | 種別ごとのアイコンをカテゴリ色でキャンバスに直接描画（`paint_svg`）。サイズは 8〜32px の 5 段階に量子化（アトラス保護）、6px 未満では省略。未登録型はカテゴリ既定にフォールバック（カテゴリも不明なら汎用 NodeGraph）。ヘッダ高さ・ノード幅は不変 |
| ポートドット | ✅ | 入力=左端、出力=右端、DataTypeId ごとの Hsla カラーとシルエット（FrameBuffer=角丸四角、Geometry=菱形、Field=三角、Scene=六角、他=円）。色に頼れない場合も型の族が読み分けられる |
| ポートラベル | ✅ | 入力名=左寄せ、出力名=右寄せ |
| パラメータ表示 | ✅ | key: value 形式、セパレータ線付き。View メニューの「パラメータ値を表示」（`CommandId::ViewToggleNodeParamValues`、既定のキーバインドは無い）で消せる（PGRP-5）。**単位はキャンバス全体**で、消すと行とセパレータが高さごと落ちてノードが縮む。`painting::compute_node_size` と `painting::paint_nodes` は同じ旗を受け取り、当たり判定が読む `node_sizes` はその計算の結果なので、絵とヒットボックスが食い違わない。状態は `ui_state.json`（`show_node_param_values`、既定は「描く」で消したときだけ書く）。メニュー項目にチェックは付かない — メニューのチェックはheadless の `MenuBar` が持つ状態（パネル表示・プリセット）だけで、判断材料はキャンバスそのもの |
| ベジェエッジ | ✅ | horizontal_bezier + 矢印付き |
| 選択ハイライト | ✅ | アクセント色ボーダー 2px |
| 接続ドラフト線 | ✅ | ポートドラッグ中に半透明アクセント色ベジェ |
| ビューポートカリング | ✅ | 画面外ノードはスキップ (50px マージン) |

### インタラクション

| 操作 | 状態 | 詳細 |
|------|------|------|
| パン (スクロール) | ✅ | マウスホイール dx/dy |
| パン (Alt+ドラッグ) | ✅ | Alt+左クリックでドラッグ |
| パン (中ボタンドラッグ) | ✅ | 中ボタンでドラッグ |
| ズーム (Cmd/Ctrl+スクロール) | ✅ | カーソル位置を中心にズーム |
| ノードクリック選択 | ✅ | Shift で追加選択 |
| ノードドラッグ移動 | ✅ | 選択中ノード全体を移動、im クレートで構造共有 |
| ポートドラッグ→接続作成 | ✅ | ポートヒットテスト → ドラフト線 → スナップ → エッジ追加 |
| 空白クリックで選択解除 | ✅ | |
| 矩形選択 | ✅ | Shift+ドラッグで矩形選択、AABB 交差判定 |
| エッジ選択 | ✅ | エッジクリックで選択 (ベジェヒットテスト 5px 閾値) |
| エッジ削除 | ✅ | Delete/Backspace で選択エッジ削除 |
| ノード削除 | ✅ | Delete/Backspace で選択ノード削除 (接続エッジも自動カスケード) |
| undo/redo | ✅ | UndoStack 統合、Cmd+Z / Cmd+Shift+Z / Cmd+Y |
| pinch ズーム | ✅ | トラックパッドピンチ |
| コンテキストメニュー (ノード追加) | ✅ | 右クリックで registry のテンプレート（`shape.custom_path` を除く）から追加。項目に種別アイコン付き |
| グリッドスナップ (ドラッグ中) | ✅ | 10px グリッドにスナップ（`node_editor.rs:2000`） |
| コンテキストメニュー (ノード削除) | ✅ | 右クリック → Delete Node |
| コンテキストメニュー (バイパス) | ✅ | 右クリック → Bypass Node (フラグトグル・チェック表示、評価器が入力をパススルー。Bypass 不可ノードでは無効化、Bypass 中は半透明描画) |
| コンテキストメニュー (ポート) | ✅ | ポート上で右クリック → Rename Port / Delete Port（network-interface-editing 計画 単位 4）。**項目はどのポートでも出し、編集できないポートでは無効化する**（固定ポート・通常ノードのポート・Subnet ノードのピン）。判定は `network::is_fixed_port` と In/Out 判定のみ（legacy `f` の例外もそこが持つ）。Rename は Outliner のレイヤー改名と同じ一回きりの `InputState` を、行ではなくポート位置に浮かせる（Enter / blur で確定、Escape で破棄）。Delete は Properties と同じ `remove_custom_port` 経路なので **1 操作 1 undo**（ポート・同名パラメータ・巻き添えのエッジが 1 スナップショット、残るポートのエッジは新しい index へ追随）。拒否された編集はキャンバス左下に理由を出し（Properties と同じ文言）、Rename は入力を開いたまま残す。Delete はメニュー構築時の名前を実行時に引き直し、名前が消えていれば何もしない（枠から推測して別のポートを消さない）。**ポート一覧が変わる編集（このパネル・Properties・undo/redo のいずれでも）は進行中のワイヤードラッグを取り消す** — `PortHit` は index 参照で、`add_edge` が index も型も検証しないため、ずれたままドロップすると誰も読まないエッジが黙って作られる |
| コンテキストメニュー (エッジスタイル切替) | ✅ | Edge Style → Bezier/Straight/Step |
| エッジスタイル描画 | ✅ | Bezier(S字), Straight(直線), Step(直角折れ線) + 各ヒットテスト。**設定に永続化される**（`settings.toml` の `[node_editor] edge_style`、既定 `bezier`）。コンテキストメニューでの変更は global 層へ書き戻し、パネルは設定 Global を観測して追従するので、パネルを開き直しても再起動しても残る。設定ダイアログへの露出はまだ無い（`SET-*`）。縦モードでは 3 スタイルとも軸に従う（Step は縦 → 横 → 縦） |
| ノードエディタのツールバー | ✅ | パンくずの下の 1 行（`build_toolbar`、Ravel の `Button` + トークン）: 流れの向き / エッジスタイル / 整列 / パラメータ値 / 全体表示。**どのボタンもメニュー・キーと同じ Action を dispatch する**（`command_action`、パネルの focus handle から — `cx.listener` で包むとパネルが更新中のまま `on_action` が同じパネルを更新して落ちる）。経路は `ViewToggleNodeFlowDirection` / `ViewCycleNodeEdgeStyle`（どちらも View メニュー、既定キー無し、`workspace.rs` の dispatch が設定 global を書く）/ `NodeAutoLayout` / `ViewToggleNodeParamValues` / `ViewFit`。**ボタンはアイコンのみ**（ツールチップとアクセシビリティラベル付き）。流れの向きとエッジスタイルは**現在値をアイコンで見せ**（矢印 / 補間アイコン。ツールチップが値を名指す）、パラメータ値は選択状態で見せる。値はパネルが設定 / View フラグから追従する同じフィールドなので、メニューやキーで変えても次フレームに追従する。ノードが無いと整列と全体表示は無効。**狭い幅では折り返す**（`flex_wrap`。黙って消えない）。ボタンはタブストップで Enter / Space が同じ経路。`NGR-9` |
| 上→下フローモード | ✅ | `CommandId::ViewToggleNodeFlowDirection`（View メニュー、既定キー無し）と右クリックメニュー「流れの向き」で切替。`settings.toml` の `[node_editor] flow_direction`（既定 `horizontal`、`.ravprj` 変更なし）。ノード本体は**アイコンだけの小さな箱**（72 × 24px、Houdini 流）で、入力が上辺・出力が下辺、**ポート名の行なし**（ポートが多いと点の間隔を保てる幅まで箱が広がる）。名前は箱の外・右、View の「パラメータ値を表示」が ON なら値が名前の下に小さく並ぶ。**ラベル列も当たり領域**（クリック・ドラッグ・矩形選択・整列・全体表示は箱 + ラベルの外形、ポートは箱の辺のみ）。ポート名は点のホバー中と配線ドラッグの吸着先でタグ表示。ポート座標は `painting::port_screen_center` の 1 か所、整列は `LayoutAxis::Vertical`。**切替で座標は動かさない**（整列を押せば収まる）。`NGR-5` |
| Copy/Paste (Cmd+C/V) | ✅ | ノード群+内部エッジをコピー、新IDでペースト |
| Duplicate (Cmd+D) | ✅ | 即時複製 (20,20) オフセット |
| ポート型フィルタリング | ✅ | 接続ドラッグ中に非互換ポートをスナップスキップ |
| 単一入力制約 | ✅ | 既存エッジを自動置換 |
| Fit View (F key) | ✅ | 全ノードが画面に収まるようズーム+パン |
| 自動整列 (L key) | ✅ | `CommandId::NodeAutoLayout`（`NodeEditor` キーコンテキストの `L`。パネル固有なのでユーザー再割り当ての対象外）。**選択が 2 個未満ならネットワーク全体**、2 個以上あればその集合だけを DAG の深さで層に分け、層は右へ、層の中は下へ並べる。層内の順は現在の Y 座標（同値ならノード ID）で決まり、結果は元のバウンディングボックス左上に揃うので選択の一部を整列しても飛ばない。synthetic ノードは動かさない。1 ノードだけの整列は並べる相手が無く定義上何もできないので、空選択と同じく全体へ倒れる — collapse 直後（新しい Subnet ノードが選択されたまま）に押しても重なりが解ける理由。**Document コミット 1 回**（`NodeMetadata::position` は保存データなので undo 1 回で全位置が戻る）。位置が 1 つも変わらないときは undo ステップを作らない。**自動では走らない** — collapse / extract / ノード追加のどの経路からも呼ばない（node-graph-readability 計画の決定事項） |
| Evaluator 連携 | ✅ | ProjectState の EvalService 経由（Document-aware、バックグラウンド） |
| ネットワークコンテキスト | ✅ | 所有パス（Comp/Layer/[Subnet...]）で 1 ネットワークを編集（REQ-LAYER-011）。`LayerSelection` を observe し、**レイヤー 1 つだけ選択中**のときそのネットワークを開く。0 個と複数個は同じ閉じた状態（中央メッセージのみ差し替え、閉じるとき `CanvasSelection` もクリア。REQ-UI-013 単位 6） |
| サブネットへの潜り | ✅ | サブネットノードをダブルクリックで内部 Graph へ |
| Subnet ノードの追加 | ✅ | Add Node / パレットから作った Subnet が内部 `net.in` / `net.out` ペアを持ち、そのまま評価でき（既定の出力ピンは `frame`）ダブルクリックで潜れる。外側ピンは内部 In / Out から導出され、内部のポートを追加・削除・改名・型変更・並び替えすると同じ Document コミットで外側ピンと外側エッジが追随する（**1 操作 1 undo**）。名前で対応付けるので並び替えで配線は保たれ、消えたピンのエッジだけが落ちる。ドリフトしたピンはロード時に修復される（内部グラフを持たない旧データは対象外） |
| Collapse / Extract | ✅ | 選択ノード群を Subnet にまとめる / Subnet を展開する（network-interface-editing 計画 単位 6）。コンテキストメニュー（対象は選択、無ければ右クリック先）と `CommandId::{NodeCollapseToSubnet, NodeExtractSubnet}`（Action 経路は選択に対して働く。既定のキーバインドは無し）の両方から同じパネルメソッドを呼び、**どちらも Document コミット 1 回**。Collapse は `network::can_collapse`、Extract は「Subnet ノード 1 つだけの選択」でメニューを先に無効化する。In / Out ノードと synthetic ノードは選択に含まれても対象外。ピンは境界エッジ 1 本ごとではなく**外側の端点ごとに 1 つ**（1 つの出力が複数ノードを駆動していても外側の配線は 1 本のまま）、名前は境界エッジの入力ポート名で、衝突は `_2` / `_3`。何も出ていかない選択には `frame` 出力ピンが 1 つ付く。ノード ID は移動しても変わらないのでラウンドトリップで接続関係と位置は戻る（エッジ ID は戻らない — 1 本が 2 本になり再び 1 本になるため）。Extract は内部 In の固定ポート（`t` / `f` / `base_geometry` / `source`）を親の In へ繋ぎ直し、外側が未接続だったカスタムピンは未接続へ落とす（promote パラメータの置き場が親に無いため）。**失敗時の UI 通知は無い**（メニューが先に無効化するので届くのはメニューを開いたままグラフが動いた場合だけ。`tracing::warn!` のみ） |
| パンくずバー | ✅ | Comp / Layer / Subnet... を表示、クリックで任意の深さへ戻る |
| synthetic ノード非表示 | ✅ | `NodeMetadata.synthetic` を描画・ヒットテスト両方でフィルタ |
| ノード処理時間表示 | ✅ | ノード下に評価時間（例 12ms）。8ms 以上で黄、33ms 以上で赤 |
| ポインタフィードバック | ✅ | ポート / 空白=`Crosshair`、ノード=`OpenHand`、エッジ=`PointingHand`。接続スナップ時は `DragLink`、移動 / パン中は `ClosedHand` |
| ノード検索パレット | ✅ | Tab（トグル、最後にキャンバス上にあったポインタ位置。一度も乗っていない / キャンバスが縮んで外に出たときのみ中央）/ 空所ダブルクリック（カーソル位置）/ ワイヤーを空所にドロップ（接続可能な型のみ候補）。ロケール解決後の label + description と `type_key` を大小無視の部分一致で検索し（`shape.rect` のような型名で引ける。候補行に `type_key` は出さない）、一致段は label > `type_key` > description の順、その同じ段の中で最近使用（セッション内メモリ、最大 10 件、永続化なし）が上位。カテゴリフィルタチップ、候補行にアイコン + ラベル + カテゴリ。↑↓/Enter/Escape は入力の capture フェーズで処理。閉じると状態は残らない。確定は右クリックメニューと同じ経路（1 undo）。**↑↓/Enter/Escape の実イベントテストは未**（絞り込み・発動・配線はテスト済み） |
| ホバー Popover | ✅ | ノード上に 500ms 滞留で詳細 Popover（gpui-component Popover 制御モード、フォーカスを奪わない、ゼロサイズ absolute wrapper アンカー）。ジェスチャー中（移動 / 接続 / 矩形選択 / パン）は抑制。内容: アイコン + ラベル / カテゴリ / 説明（無ければ節ごと省略）/ 入出力ポート（名前 + 型）/ パラメータ（名前 + 表示フレームの現在値 + 説明。カーブを持たないチャネルソースは 0 表示）。評価要求は出さない。**実機での目視確認は未** |
| Document 単位 undo | ✅ | ネットワーク編集は Document へ splice（replace_network）→ ProjectState commit。undo/redo はパネルでは処理せずワークスペース → Document undo |
| ミニマップ | 🔲 | 後続タスク |

### ファイル構成

| ファイル | 役割 |
|---------|------|
| `ravel-app/src/node_editor/viewport.rs` | Viewport 座標変換、ズーム、fit_to_content |
| `ravel-app/src/node_editor/bezier.rs` | ベジェ曲線計算、距離ヒットテスト |
| `ravel-app/src/node_editor/painting.rs` | canvas 描画関数群、ポートヒットテスト、スナップ検出、ヘッダーアイコン描画（サイズ量子化） |
| `ravel-app/src/node_editor/hover_popover.rs` | ホバー Popover（滞留の状態機械、内容モデル、gpui-component Popover 配線） |
| `ravel-app/src/node_editor/palette.rs` | ノード検索パレット（候補生成、ワイヤードロップの型フィルタ、オーバーレイ UI） |
| `ravel-app/src/node_editor/port_colors.rs` | DataTypeId → Hsla マッピング |
| `ravel-app/src/node_locale.rs` | `node.<type_key>.*` ロケールキーの解決（表示テキスト化はこの 1 箇所） |
| `ravel-ui/src/node_locale.rs` | ロケールキーの組み立てとユーザーリネーム判定（i18n 非依存の純粋層） |
| `ravel-ui/src/node_search.rs` | パレットの検索絞り込み・ランキング（純粋関数） |
| `ravel-app/src/assets.rs` | `RavelIcon::for_node_type` / `for_category`（種別・カテゴリ → アイコンの対応表） |
| `ravel-app/src/panels/node_editor.rs` | Panel 実装、DragMode 状態機械、イベントハンドラ、パレット発動・最近使用管理 |
| `ravel-core/src/registry/` | NodeRegistry + NodeTemplate + builtin テンプレート（40 型） |

### デモデータ

- なし。起動時はコンテキストなし（タイムラインからネットワークを開くまで
  ヒントを表示）。

---

## Properties Panel (`panels/properties.rs`)

**ステータス**: TASK-017 Done

### 描画要素

| 要素 | 状態 | 詳細 |
|------|------|------|
| Accordion セクション | ✅ | Node Info / Parameters をデフォルト展開 |
| パラメータグループ | ✅ | ノードのパラメータを**1 階層**のセクションに割る（PGRP-1〜PGRP-4）。宣言するのは**ノード型**（`NodeTemplate::param_groups`、グループ名 → キーの並び）なので `.ravprj` には何も入らない。例外はネットワークインターフェースの In ノードで、カスタムパラメータはインスタンス側に持つ（`Node::param_groups`、キー → グループ名。割り当てはPorts セクションのカスタム行の「グループ」欄。パラメータを持たないポートには欄が出ない）。**両方あればインスタンスが勝つ**。In ノード以外の非空 `Node::param_groups`（手編集の `.ravprj` のみ）は表示側が無視して型宣言に従う。**宣言に現れないパラメータは宣言されたグループより前**の暗黙セクションなので、宣言の無いノードは 1 枚のまま。宣言の破れは吸収する（存在しないキーは落ち、空のグループはセクションを作らず、同じキーは先に挙げたグループ、同名グループは 1 セクションに統合）。見出しは `node.<type_key>.group.<name>`（ja / en 両方をテストが強制）。組み込みで宣言しているのは**パラメータ 6 個以上の 10 テンプレート**（`attribute.set` / `geometry.transform` / `style.stroke` / `field.apply` / `math.remap` / `math.curve` / `scene.camera` / `scatter.grid` / `scatter.circular` / `scatter.scatter`）で、しきい値は `every_built_in_with_six_or_more_parameters_declares_groups` が強制する |
| パラメータグループの折り畳み | ✅ | 畳んだグループは `(type_key, group)` で `ui_state.json` に持つ（PGRP-3、ノードごとではなく**ノード型**なので選び直しても畳み直さない）。**既定は全展開**で 0 件ならエントリを書かない。パラメータグループ**以外**のセクション（Node Info / Ports / 宣言 / 説明）は畳めない。Accordion は行のクリックでも開閉集合を報告するので、`set_param_group_collapsed` が「変わったか」を返し変わったときだけ再描画する。**保存は明示的な保存に乗る**（折り畳みは `ui_state` を dirty にするだけ。自動保存は `SET-9` で未実装）。**上限**: セクション順はポートの並べ替えに追随しない（`Graph::reorder_ports` は `parameters` を並べ替えない）／インスタンスグループ名にロケールキーそのものを打つと見出しが翻訳される（畳み判定は位置で引くので別セクションを畳む事故は起きない） |
| ReadOnly フィールド | ✅ | key-value テキスト表示 (type, label, id) |
| ノード説明 (Node Info) | ✅ | ロケールの `node.<type_key>.description` を Node Info セクションに表示（無い型では出さない）。選択中ノードのアイコン表示は未実装（未計画） |
| Float/Int フィールド | ✅ | ラベル + ScrubInput（ドラッグスクラブ + クリックでテキスト編集）。テキスト編集中は外部からの値更新（再生）を保留し、入力した値は**編集を始めたフレーム**のキーに書く（触れずに閉じれば何も記録しない） |
| Vector フィールド | ✅ | `Channel2`〜`Channel4` パラメータを成分ごとの ScrubInput で表示・編集（ラベルの下に成分を並べ、幅が足りなければ折り返す）。値ドメインのベクタ定数（`constant.vec2` / `.vec3` / `.vec4`）と、組み込みノードのベクタパラメータ（`shape.*` の `center`、`shape.ellipse` の `radius`、`scatter.grid` の `spacing`、`geometry.transform` の `translate` / `rotation` / `scale` / `pivot`、`transform` の `translate`、`field.falloff` の `center` / `direction`、`scatter.scatter` の `area`、`type` が `vec2` / `vec3` の `attribute.set` の `value`）が到達する。各成分は軸の文字（`X` / `Y` / `Z` / `W`）を伴う。**4 成分も到達する**: レジストリが色として宣言していない `Channel4`（`constant.vec4` の `value`、`attribute.set` の `type = "vec4"`）は 4 成分の Vector 行で、色として宣言されたもの（`constant.color` / `style.fill` / `style.stroke` / `rasterize` の `color`、`attribute.set` の `type = "color"`）だけが Color 行になる。**宣言を持てないネットワーク In ノードと subnet ノードの `Channel4` は無条件に色**（カスタムポート型に `Vec4` が無いため）。リンクトグル（均一スケール）は未実装（LOW-APP-31） |
| Curve フィールド | ✅ | `ParameterValue::Curve`（`field.curve_remap` の `points`）が到達。折り畳み時はカーブのサムネイル、行クリックで直下にインラインエディタを展開。複数行を同時に展開でき、展開高さはハンドルドラッグで変更。展開部はグリッド + 軸目盛（表示範囲から導出、短い軸ではラベルを間引く。表示範囲は f64 で保持し深いズームでも潰れない）、選択点の入力/出力の数値表示・編集、補間種別（Linear/Bezier/Step）の切替、ベジエ接線ドラッグ（Shift で 45 度スナップ）、表示範囲 min/max の数値編集、ホイールズーム、Fit（ベジエ接線ハンドルも可視域に含める）を持つ。展開状態・高さ・表示範囲・選択はビュー状態で Document に入らない（undo 対象外、ターゲット切替で展開はリセット） |
| Ramp フィールド | ✅ | `ParameterValue::Ramp`（`field.ramp` と `color.ramp` の `stops`）が到達。折り畳み時はグラデーションの帯、行クリックで直下にインラインエディタを展開。**展開の状態と高さはカーブ行と同じ 1 つの仕組み**なので、カーブ行とランプ行を同時に開ける。展開部は帯の上のストップマーカー（ドラッグで移動、空所のダブルクリックで追加、マーカーのダブルクリックで削除、クリックで選択）、選択ストップの位置の数値編集、補間種別（Linear/Smooth/Constant）の切替、選択ストップの色を編集する `ColorPicker`（Color 行と同じデバウンス commit）を持つ。位置は `0..=1` にクランプされ、ドラッグは隣接ストップを追い越さない。**最後の 1 個は削除できない**（`RampParam` は空になれない。1 個は単色として正当な状態）。展開状態・高さ・選択はビュー状態で Document に入らない（undo 対象外、ターゲット切替で展開はリセット） |
| Enum フィールド | ✅ | ラベル + 値表示 + Select ドロップダウン。**選択肢は保存値そのもの**（`Normal`、`2: pcm_s16le 44100 Hz 1 ch`）だが、データではなく状態を指す選択肢（Parent の `(none)` = `properties.value.none`）はロケールキーで発行され表示境界で翻訳される。Select は翻訳済みラベルを返すので、パネルは生の選択肢を並べて持ち書き戻す値を言語に依存させない（Ports の型メニューと同じ形） |
| Bool/String/Color | ✅ | key-value テキスト表示 (将来: 専用ウィジェット) |
| Ports セクション | ✅ | **2 つの形がある。** ひとつは `net.in` / `net.out` 選択時の**編集リスト**（network-interface-editing 計画 単位 3）、もうひとつはテンプレートが出力ポートの候補集合を宣言するノード（`layer.info` の 17 候補、`comp.info` の 8 候補）選択時の**候補チェックリスト**（scene-info-nodes 計画 単位 4）。分岐は `registry.output_options(type_key)` の有無だけで、パネルに `type_key` の match は無い。候補チェックリストは候補を 1 行 1 ポートで並べ、チェックで生やす / 外す（名前も型も候補側が持つので Input も型 Select も出さない。候補外の名前は生やせない）。**候補の並びがポートの並び**なので、外して付け直すと元の位置に戻る。外したポートに繋がっていたエッジは落ち、ずれた残りのポートのエッジは index を張り直される（**1 操作 1 undo**）。編集リストの側はノードが宣言する全ポートを 1 行 1 ポートで列挙し、**固定ポート（`net.in` の `base_geometry` / `t` / `f` / `source`、`net.out` の `frame`）は読み取り専用行**（名前と型のみ、ツールチップで組み込みと明示）。カスタム行は名前 Input・型 Select・上下移動・削除ボタンを持ち、末尾に追加行（名前 + 型 + `+`）。型 Select の選択肢は文脈依存（レイヤールートの In は値型 6 種、サブネット内 In は全 10 種、Out は 8 種 — `Int` / `Bool` は Out 側に種別の置き場が無く `Float` と区別できないので提示しない）。拒否された編集（重複名・予約名・許可されない型・空名）はセクション下に理由を表示 |
| 公開パラメータセクション | ✅ | `CommandId::ProjectExposedParameters`（Cmd+Shift+K / コンポジションメニュー）で開くプロジェクト対象のみに表示（exposed-parameters 計画 EXPO-5）。1 行 1 宣言で、名前 Input・型と既定値の読み取り専用表示・説明 Input・上下移動・削除ボタン。**型と既定値は編集できない**（公開した時点でパラメータから導出され、変えると `apply` が書き戻せない宣言になる）。**追加行は無い** — 宣言はパラメータ行の公開トグルから作る。束縛が届かない宣言には警告アイコンと理由（`BindingIssueReason` ごとに 1 ロケールキー）を行の下に表示。宣言ゼロのときはその旨を表示。拒否された編集（重複名・空名）はリスト下に理由を表示 |
| メディアアセットセクション | ✅ | `PropertiesTarget::MediaAsset` のとき表示（media-import 計画 単位 6、`ravel-ui/src/properties/media_asset.rs`）。**アセット**セクションは probe が記録した読み取り専用の値（名前・種別・解像度・フレームレート・長さ・コーデック・音声ストリーム数。記録の無い項目は行を出さない）、**ファイル**セクションは参照そのもの（解決先の絶対パス、または解決しなければ `media_bin.offline`＝オフライン、パス形式の Select（絶対 / プロジェクト相対 / 変数）、保存される文字列の Input、そして `Relink…` ボタン）。パス文字列の編集は `AssetPath::parse` で形式を再判定するので相対の欄に絶対パスを打てば絶対になる。パス形式の Select は**ファイルを変えずに形式を書き換える**ので、いまの位置で表せない形式（ルートの無いプロジェクトでの相対、ルート外のファイルの相対）は拒否して元の形式に戻る。表示名はここでは読み取り専用（改名は MediaBin の行が持つ）。**このモジュールはディスクを触らない**ので「オフライン」は参照が解決しないことだけを指す。`Relink…` はファイルダイアログ → background で probe → パス・種別・メタデータを 1 undo で差し替え（probe が読めないファイルは参照を変えずに理由を出す）。入力色空間の設定は `CM-8` で非対象 |
| 式エディタ | ✅ | 式が付いた成分ごとに 1 行の式エディタ（`ravel-widgets::ExpressionEditor`: 構文の色分け、`Scope::parameter_context()` の語彙の補完ポップアップ、エラー位置の下線）を行の直下に展開。`field.expression` のソースも同じエディタで、語彙は `Scope::field_context()`（`@P` など。`string_parameter_scope` が識別）。補完は Up / Down / Tab / Enter / Escape に加えて行のホバー（選択を移す）とクリック（確定。フォーカスはエディタに残る）。コンパイルエラーは入力欄の下に位置付き（行・列）で表示され、**確定を妨げない**（壊れたソースもそのまま保存され、値はチャネル既定値になる）。ソースは `ChannelSource::Expression` から毎リフレッシュ導出するので undo で巻き戻る |
| 空状態プレースホルダー | ✅ | ノード未選択時に表示 |

### インタラクション

| 操作 | 状態 | 詳細 |
|------|------|------|
| ノード選択連動 | ✅ | SelectedPropertiesTarget Global で自動切替 |
| レイヤー選択連動 | ✅ | Timeline / Outliner のレイヤー選択で Layer セクション表示・編集（殻属性: 時間配置/Transform/opacity/blend/adjustment、音声を持つレイヤーでは Audio セクションの gain/fade/audio mute、およびアセットが持つ音声ストリーム一覧からの選択（コンテナのストリーム番号 + codec/rate/ch。一覧は `AssetMetadata` 由来で probe しない）、ProjectState 経由で Document 更新）。複数選択時は読み取り専用の Layers ターゲット（選択数 + 共通値、相違は「—」。一括編集は後半） |
| In カスタムパラメータ | ✅ | `custom.<name>` フィールドとして表示・編集（REQ-LAYER-002）。編集は In ノードのパラメータへ書き戻し |
| Bool 編集（レイヤー） | ✅ | solo/muted/locked/adjustment を Ravel 自前の `Checkbox`（`ravel-widgets/src/checkbox.rs`、`UIX-9`）で編集。14px の四角、未チェックは枠だけ、チェック済みは `primary` の面に `background` でマークを抜く。disabled でもチェックの塗りは 38% で残す（消すと未チェックと同じ絵になるため）。Tab で到達し Enter / Space がクリックと同じ経路で届く |
| Parent（親レイヤー）の設定 | ✅ | Transform セクション先頭の Parent ドロップダウン（layer-shell-wiring 計画 単位 5、REQ-LAYER-001）。候補は同一コンプの他レイヤー + `(none)`。**自身と自身の子孫は列挙しない**ので UI から親子循環を作れない（評価側の停止保証は残っている）。選択肢は `{layer_id}: {名前}` なので同名レイヤーでも別の親を指す。付け替え・解除はどちらも `InvalidationHint::Structural` で **1 操作 1 undo**（`compile.rs` が親の Transform ノードから辺を張るため構造変化）。親レイヤーを削除すると子の `parent` は `None` に戻る（`Composition::remove_layer` が解決不能な `LayerId` を残さない）。Timeline の Parent 列・Outliner の D&D・Viewer の親子リンク線はこの単位の対象外 |
| Track Matte / Time Remap の設定 | ✅ | Compositing セクションの Track Matte ドロップダウン（`(none)` + 同一コンプの他レイヤー。**自身・調整レイヤー・`frame` 出力の無いレイヤー・自分自身のマットを持つレイヤー（循環・連鎖の排除）は列挙しない**。mute / solo 中のレイヤーも候補で、隠れたままマットとして働く。`{row}. {名前}` で `LayerId` を書く）と、マット元があるときだけ出る Matte Type（Alpha / Alpha Inverted / Luma / Luma Inverted）。どちらも `InvalidationHint::Structural`（マット段が合成チェーンの形を変える）で **1 操作 1 undo**。Timing セクションの Time Remap スイッチは、オンで `in_frame → in_frame` と `out_frame - 1 → out_frame - 1` の恒等 2 キーを入れ（定数 0 だと先頭で静止する）、オフで `time_remap` を捨てる。オン中は Timeline のプロパティツリーに Time Remap 行が出て、キー編集・グラフ表示は他の殻チャネルと同じ経路。マット元は合成から外れる（Merge を作らない）。評価側の挙動は `data-model.md`。**音声はタイムリマップしない**（制限）。Outliner には印を足していない（マット関係は Properties で読める。Outliner の行は Layer → Node の構造を示す場所で、関係の印は別の設計が要る） |
| スクラブでパラメータ変更 | ✅ | 感度=UI レンジ由来、clamp=hard レンジ。Shift=10x / Cmd=0.1x。NodeEditorHandle 経由の deferred direct call で Graph 更新。**式で駆動された成分はスクラブしても変わらない**（値の出どころは式なので、ドラッグ中に動いた表示は離すと戻る）。編集は行の下の式エディタで行う |
| クリックでテキスト入力 | ✅ | Ravel の `Input`（`ravel-widgets`。テキスト編集の状態は `gpui_base::InputState` で、`ravel_widgets` が再エクスポートしている）。全選択で開始、Enter/blur で確定・clamp、パース不能は復元。IME 実機確認は未 (#41) |
| Select でパラメータ変更 | ✅ | Enum パラメータ (merge operation、`attribute.set` の `type` 等)。`type` の変更は `value` のアリティも変え、露出済みパラメータポートの型を追随させる（合わなくなったエッジは破棄。値・ポート・エッジで 1 undo）。**候補は文脈依存にもできる**（`ParamOptions::Contextual`）: `layer.ref` の `layer` は同じコンポの他レイヤーを `"{row}. {name}"` で並べ、選ぶとその `LayerId` を書く（1 undo、`CPO-2`）。`port` は参照先レイヤーの出力ポートを並べ、**選んだポートの型がこのノードの出力型になる**（`layer` を変えても追随。運べなくなったエッジは破棄され、値・ポート・エッジで 1 undo。参照が解決できないときは型を変えない、`CPO-3` / `CPO-4`）。候補が空のときは dropdown を出さず理由を読み取り専用行で出し、候補に無い保存値（別プロジェクトから貼った参照、参照先が持っていないポート）は候補の末尾に加えて選択状態を保つ。`layer.info` の `layer` も同じ仕組みだが**所有レイヤーを候補に含む**（ネットワークを評価しないので自分を指すのが既定の意味そのもの。`layer.ref` は評価するので自分を出せば循環を提示することになる）。`comp.info` の `comp` は**候補ピッカーを持たない** — `contextual_options` は `&Composition` 1 個しか見られず Document のコンプ表を辿れないので、`-1` 以外は `CompId` の十進表記を手で打つ（`precomp` が同じ候補を必要とするので、その単位で一緒に設計する） |
| ノードが決めるパラメータの行 | ✅ | レジストリが「このキーは別のパラメータの値によってノード自身が解決する」と宣言した行は read-only になり、**解決済みの値と解決した理由**を出す（`1920 ← auto`）。今あるのは `shape.rect` の `sizing`（`auto` / `fixed`）だけで、`auto` の間は `center` / `width` / `height` の 3 行がそう扱われる。`fixed` に戻すと編集可能に戻る（行の variant が変わるのでウィジェットが作り直される）。**宣言による駆動が優先** — 同じ行に接続があっても `auto` の間は `← auto` を出す（`auto` の分岐はパラメータを読まないので、接続元の名前を出すとそのノードが出していない数値をその行に書くことになる）。`fixed` に戻せば接続元の名前が出る。判定は `registry::derived_param` の宣言だけで、パネルは `type_key` を見ない。`auto` の値は `registry::comp_frame_rect` で、プロセッサが使うのと同じ 1 関数。**キーフレーム ◆ と式 Σ は出さない**（値が読まれないので、打っても効かない行になる。接続で駆動された行と同じ扱い）。**モード自身（`sizing`）もキーフレームを打てない** — アニメートされたモードはどこでも何も決めない（`registry::mode_param`）ので、打てる顔をすると効かない切り替えを約束することになる。手編集の `.ravprj` でそうなっている行は理由（`properties.value.mode_not_static`）を出す読み取り専用行になる。**Timeline 側の行は出る**（接続で駆動された行と同じで、`property_rows` は識別子パラメータしか外していない） |
| カスタムポートの編集 | ✅ | Ports セクションからの追加・改名・型変更・並び替え・削除。いずれも `NodeEditorHandle` 経由の deferred direct call → `commit_graph` で **1 操作 1 undo**（ポート・同名パラメータ・巻き添えのエッジが 1 スナップショット）。型変更はポートの index を保つ（新しい型を運べないエッジのみ破棄、パラメータは新しい型の既定値に置き換わる）。並び替えは固定ポートを跨がない。改名と削除はノードエディタのポート右クリックからも同じ経路で行える（単位 4、NodeEditor の表を参照） |
| undo/redo | ✅ | Document 単位 undo（ProjectState）。**undo 単位=ジェスチャ**（スクラブ中の Change は undo を積まず、ドラッグ終了の Commit で 1 スナップショット） |
| キーフレームトグル (◆/◇) | ✅ | アニメート可能フィールド左のダイヤボタンで現在フレームにキー追加/削除（1 undo）。殻 Transform/Opacity/Audio Gain・custom.*（Float / Int）・ノード Float/Channel*/Int/String 対象。定数 Float は Channel 化、定数 Int は `IntChannel` 化、定数 String は `StringSteps` 化（REQ-LAYER-004、discrete-keyframes 計画 DISK-3）。**最後のキーを消すと定数へ戻る** — Float / Int はチャネルが定数ソースに戻り、String は `ParameterValue::String` へ戻る。**識別子パラメータ（`layer.ref` / `layer.info` の `layer`、`comp.info` の `comp`、`precomp` の `comp_id`、`media` の `asset_id`）にはトグルを出さない** — 生の ID なのでアニメーションさせると `id_watermarks` が予約すべき ID を決められない（判定は `ravel_core::composition::validate::is_identifier_parameter` の 1 箇所）。Timeline 側でも同じ扱いで、識別子パラメータには行が出ない（`ravel_ui::keyframes::property_rows`）。手編集でそうなっている文書は開けるが、**参照は解決しない**（`ParameterValue::identifier`） |
| 式トグル (Σ) | ✅ | チャネルを持てるノードパラメータ（`Float` / `Channel` / `Channel2-4`）の左、キーフレーム ◇ の隣。押すと**定数の成分にだけ**式が付き、**その成分はいま表示されている値を数値リテラルとして持つ**ので絵は動かない。キーフレーム・ノード出力・ブレンドで駆動された成分は上書きしない（戻り先が消えるため）。全成分がそうなっている行は Σ が無効表示になり tooltip が理由を出す。もう一度押すと外れ、そのとき表示されていた値の定数に戻る（式の付いていない成分のキーフレームは残る。式が `Blend` の中にある場合は **`Blend` を残したまま式の側だけ**定数化する）。入力欄は**打鍵ごとに構文エラーを更新**するが文書には書かず、確定は Enter と blur だけ（undo 後は入力欄が文書へ再同期し、古い内容が blur で書き戻ることはない）。1 操作 1 undo。**レイヤーの殻プロパティ（Transform / Opacity / Audio Gain / `custom.*`）には出ない** — 殻のチャネルも式を評価するが付け外しの UI が無い |
| 式駆動パラメータの値表示 | ✅ | 式で駆動された行はコンプの設定から作った `EvalContext` で評価した値を出す（`fps` / `res.*` / `comp.*` を読む式のため）。ノードグラフのノード本体は評価コンテキストを持たないので、そこでは数値ではなく**ソース文字列**が出る |
| アニメーションチャネル保持 | ✅ | キーフレーム付きチャネルのスクラブは平坦化せず現在フレームにキー挿入/更新（殻・custom.*・ノードパラメータ共通） |
| カーブ点の編集 | ✅ | インライン展開したカーブエディタで点をドラッグ移動、空所ダブルクリックで追加、点のダブルクリックで削除、クリックで選択。**両端 2 点は x 固定（y のみ編集可）** — 両端はカーブの定義域そのもの。定義域が変わるのは明示的な 2 操作だけ（定義域の外側への点の追加で広がる / 端の削除で縮む。ただし 2 点のときは削除不可）。選択点は数値でも編集可（非有限値は拒否して直前値に戻す）。**undo 単位=ジェスチャ**（ドラッグ中の Change は積まず、終了の Commit で 1 スナップショット。接線ドラッグ・数値編集も同じ）。展開・折り畳み・ズーム・Fit は値に影響せず undo にも積まない |
| パラメータの公開トグル (□/■) | ✅ | ノードのパラメータ行左の四角ボタンで、そのパラメータをプロジェクトの公開パラメータ宣言にする（REQ-PROJ-006、1 undo）。宣言名はパラメータキー、型と既定値は `exposed::apply::seed_value` が再生ヘッドのフレームでのパラメータ値から導く（アニメーション中の成分はそのフレームでの評価値。書き戻せないことは宣言リストが `AnimatedComponents` として出す）。外部契約にできないパラメータ（`PathPoints` / `Curve`、素材未設定のメディアノード）にはトグルを出さない。**押し戻しで取り消せる**（`MED-APP-26`）— 四角ボタンはチェックボックスとして描かれているので、宣言済みのパラメータをもう一度押すと宣言を取り下げる（同じく 1 undo）。トグルは**パラメータ単位**なので、そのパラメータに束縛された宣言が複数あれば（手書きの `.ravprj` で可能）全部まとめて外す。どちらの半分が走るかは描画時のフラグではなくドキュメントを読み直して決める。ツールチップは状態で出し分ける |
| 宣言の編集 | ✅ | 公開パラメータセクションで改名・説明の編集・並べ替え・削除（いずれも 1 操作 1 undo）。改名が既存の宣言名と衝突すると拒否して理由を表示し、リストは変わらない。何も変わらない操作（先頭行の「上へ」、同じ説明の再確定）は undo を積まない |
| 値ラベルリアルタイム更新 | ✅ | スクラブ中に値表示更新 |

### ファイル構成

| ファイル | 役割 |
|---------|------|
| `ravel-ui/src/properties/mod.rs` | PropertySection, PropertyField, PropertyValue 型定義 |
| `ravel-ui/src/properties/node.rs` | ノード用セクション生成 (NodeInfo, Parameters, Ports) |
| `ravel-ui/src/properties/layer.rs` | レイヤー用セクション生成 (Layer, Transform, Timing, Compositing) |
| `ravel-ui/src/properties/exposed.rs` | 公開パラメータ宣言のセクション生成（行・既定値の表示形・解決不能理由のロケールキー） |
| `ravel-ui/src/properties/media_asset.rs` | メディアアセット用セクション生成（probe の読み取り専用行、参照のパス形式と文字列、逆写像 `apply_media_asset_field`） |
| `ravel-app/src/panels/properties.rs` | PropertiesGpuiPanel (GPUI描画、ウィジェット管理) |
| `ravel-widgets/src/scrub_input.rs` | ScrubInput（スクラブ + テキスト編集の数値ウィジェット）。テキスト編集は `ravel_widgets::Input` |
| `ravel-widgets/src/param_curve_editor.rs` | ParamCurveEditor（`CurveParam` のインラインエディタ。座標変換と接線スナップは `ravel-widgets/src/curve_editor.rs` と共有） |
| `ravel-widgets/src/param_ramp_editor.rs` | ParamRampEditor（`RampParam` のインラインエディタ。ドラッグのクランプ規則を `param_curve_editor` と共有。色は Ravel 自前の `ColorPicker`（`ravel-widgets/src/color_picker.rs`、`UIX-11`）で選ぶが、**その `ColorPicker` はこのエディタではなくパネル側にある**（`ColorPickerState` の生成に `Window` が要るため。このモジュールは選択ストップの状態だけ持つ）） |
| `ravel-widgets/src/curve_view.rs` | CurveValueRange（表示範囲のビュー状態）と目盛の刻み。Timeline のグラフエディタと Properties が共有 |
| `ravel-app/src/panels/mod.rs` | PropertiesTarget, NodeEditorHandle |

---

## Timeline (`panels/timeline.rs`)

**ステータス**: Document 駆動（layer-network Phase 3）

旧 Track/Clip モデルは廃止済み。現行タイムラインは Document の root
Composition を表示・編集し、レイヤー編集は Document 単位 undo に統合。

### 描画要素

| 要素 | 状態 | 詳細 |
|------|------|------|
| ルーラー | ✅ | 高さ 24px、MM:SS:FF 形式、ズームに応じたティック間隔適応 |
| レイヤーヘッダー | ✅ | 幅 200px、展開矢印、名前、S/M/L トグルボタン |
| オフラインメディアの印 | ✅ | レイヤーのネットワーク（入れ子のサブネット含む）または殻の音声ソースがオフラインのアセットを参照している行に、名前と S/M/L の間に警告アイコンを出す（media-import 計画 単位 7）。ツールチップは MediaBin のバッジと同じ `media_bin.offline`。判定は `ravel_ui::panels::media_bin::layer_is_offline` の 1 箇所で Outliner と共有し、テーブルの引き当てはドキュメント同期時（`TimelinePanel::sync_offline_layers`）なので `render()` はアセット表もグラフも歩かない。**オフライン = 参照が解決しない**（`resolved == None`、アセット表がその `AssetId` を持たない場合も含む）。ファイルの存在は見ないので、解決するパスのファイルを消しただけでは印が出ない |
| レイヤーバー | ✅ | 角丸 4px、start_frame/duration 反映、名前テキスト |
| プロパティ展開行 | ✅ | 殻の AnchorPoint/Position/Scale/Rotation/Opacity（AE の並び。音声を持つレイヤーは Gain も）+ キーフレームを持つネットワーク内パラメータ（In カスタム・サブネット露出含む、REQ-LAYER-004）。**`IntChannel` と `StringSteps` も 1 レーンの行として出る**（discrete-keyframes 計画 DISK-4）。識別子パラメータ（`layer.ref` / `layer.info` の `layer`、`comp.info` の `comp`、`precomp` の `comp_id`、メディアの `asset_id`）は行を出さない |
| チャンネル行の値 | ✅ | 行の右端に再生ヘッド時点の値を出す（`ScrubInput`）。単位は Properties と同じでスケール・不透明度はパーセント、ネットワークパラメータは生値。式・ブレンド・ノード出力に駆動された成分には出さない |
| キーフレームダイヤ | ✅ | 行のキーをレイヤーローカル→Comp 時間へ変換して描画（`comp_frame_for_key`、in_frame 考慮）。選択中は描き分け。列挙は行種別に依らず `keyframes::row_key_frames` の 1 経路（`Keyframes` チャンネルと `StepCurve` の両方） |
| 再生ヘッド | ✅ | 赤色 2px 縦線 |
| コンポ終端の帯 | ✅ | Duration の外をルーラーとレーンで落とす（背景ウォッシュ + tint + 終端 1px 線）。ズームは終端で止めない。グラフモードには敷かない |
| グラフモードのカーブ描画 | ✅ | 選択チャンネルの `KeyframeCurve` を整数フレームでサンプリングした折れ線（ベジエ評価は `KeyframeCurve::sample` の 1 経路）。**`IntChannel` の行は丸めた値の階段**として描く — 段の境界は `round()` が変わるフレームで、水平→垂直の 2 セグメントを打つので隣接フレーム間が斜線にならない。制御点は f32 のままなので掴んで動かすと段が動く。`StringSteps` の行はカーブを持たないのでグラフモードに出ない（`ParameterValue::channels()` が `None`） |
| BPM グリッド | ✅ | フレームグリッドと独立で同時表示。拍 = `offset + n × (fps × 60 / BPM)` をフレームに丸めずに描く。間隔 4px 未満なら描かない。テンポは 1〜999 に丸め込み。状態は `ui_state.json`（`BpmGrid`）で、保存したプロジェクトに残る |
| ループ範囲 | ✅ | コンポジション単位のイン / アウト（`B` / `N` / `Alt+B`、ルーラーの `Alt`+ドラッグ）。ルーラーに帯を描き、終了点を再生してから折り返す。範囲外へのシークでループが外れる。音声はミキサーの読み出し位置を折り返すので折り返しで途切れない。状態は `ui_state.json`（`LoopRange`） |
| キャッシュ帯 | ✅ | ルーラー下端に 3px の緑の帯で、出力段フレームキャッシュが持つフレームを描く（`CACHE-6`）。範囲は `cached_ranges(comp, &EvalContext)` そのままで、**ビューアが次に投げる文脈と同じ**もの（解像度・精度・品質・fps・コンプ解像度の全軸）で引く。再生・スクラブで伸び、手が止まっている間は先読み（`CACHE-9`）が前方を埋めた分も伸びる。編集で**その場で**消えるが、消えるのはノードを名指しした編集ならその所有レイヤーの時間範囲だけ（`CACHE-7`。評価完了を待たない。空コンプ・コンパイルエラーの経路でも消す）。サブフレーム位置は帯にしない。ディスク層（青）は層が未実装。更新は範囲が変わったときだけグローバルへ書き（比較は map を clone する前）、キャッシュヒットだけの評価では `version()` を見て全走査自体を飛ばす。パネルは購読せず再描画のついでに読む（`HIGH-21` を作らない） |
| タイムコード表示 | ✅ | ヘッダー左上コーナーに M:SS:FF（再生ヘッド位置、固定幅表示） |
| 選択ハイライト | ✅ | レイヤーヘッダー背景色変更 |

### インタラクション

| 操作 | 状態 | 詳細 |
|------|------|------|
| 再生ヘッド移動 (ルーラークリック) | ✅ | クリック位置のフレームに移動 + PlaybackClock を seek |
| 再生ヘッドスクラブ (ルーラードラッグ) | ✅ | ドラッグで連続追従 + PlaybackClock を seek（再生位置・評価フレームに反映） |
| キーフレームへのスナップ | ✅ | ルーラーの押下・ドラッグ中に `Shift` を押していると、**画面に出ているキーフレーム**へ 8px のピクセル半径で吸着する（ズームに依らず同じ操作感）。候補は `TimelinePanel::visible_keyframe_frames` が `visible_property_rows` から作るので、畳んだレイヤーのキーにも絞り込みで消えている行のキーにも吸われない。コンプフレーム 0 より前のキーは候補外 |
| 水平スクロール | ✅ | マウスホイール dx、scroll_offset 更新 |
| 垂直スクロール | ✅ | レイヤーリスト領域 overflow_y_scroll |
| ズーム (Cmd/Ctrl+スクロール) | ✅ | カーソル位置アンカー、pixels_per_frame [0.1, 50.0] |
| 値ズーム (Cmd/Ctrl+Shift+スクロール) | ✅ | グラフモードのみ。ポインタ下の値をアンカーに表示範囲を固定（`CurveValueRange`、Properties のカーブエディタと同じ型）。Fit でデータ追従へ戻り、追従中の Fit ボタンは無効 |
| レイヤー選択 (ヘッダー/バークリック) | ✅ | `LayerSelection` Global へ書き込み → Properties / ノードエディタが observe。Shift で範囲選択、Cmd（platform 修飾）でトグル（REQ-UI-013 単位 6、修飾クリックはバー移動・並べ替えを開始しない）。選択中の全レイヤーをハイライト。削除・複写・S/M/L・バーの移動 / トリムは選択全体に効く（各 1 undo、ロック済みは削除と移動から保護。S/M/L は行本体の選択を奪わない） |
| ネットワークを開く | ✅ | レイヤーを 1 つ選択するとノードエディタが `LayerSelection` を observe して開く。ダブルクリック（ヘッダー/バー）は加えてビューを fit する。0 個・複数個選択時は閉じた状態 |
| レイヤー展開 (▶/▼) | ✅ | プロパティグループ・チャンネル行の開閉 |
| プロパティ行の絞り込み | ✅ | AE の reveal 一式（`U` / `A` / `P` / `S` / `R` / `T` / `L`、`Alt+U` = 変更済み、`Alt+E` = 式を持つ行）。**修飾なしは置換、`Shift` 併用は追加**、同じキーの二度目で全表示に戻る。行の生成は変えずフィルタを 1 枚かぶせるだけで、描画・ヒットテスト・ラバーバンド・高さ計算のすべてが `TimelinePanel::visible_property_rows` を通る。絞り込みはパネル状態なのでレイヤーを選び直しても保たれ、`ui_state.json` には載らない（起動時は常に全表示）。展開状態は変えない |
| Solo/Mute/Lock トグル | ✅ | Document 更新（solo/mute は Structural 再評価） |
| レイヤー作成 | ✅ | Layer メニュー（Solid/Shape/Video/Audio/Null/Adjustment、テンプレートから生成）。**Adjustment は `source → frame` の素通し**で作り、間にエフェクトノードを挟むと下のスタックに効く。**Solid は `shape.rect`（`sizing: "auto"`）→ Rasterize** で、`auto` の矩形はコンプのフレームそのものなので見た目は従来と同じ。`fixed` にすると幅・高さを持つ板になり、Viewer の bbox もその矩形になる。**旧 `.ravprj` の Solid は `net.in` の `base_geometry` のまま**（グラフ手術はしない）ので、サイズが要るならノードを差し替える |
| レイヤー削除 | ✅ | Delete/Backspace（locked は保護）、Document undo で復元 |
| レイヤー複製 | ✅ | Cmd+D、または行の右クリック → Duplicate。複数選択なら選択全体を 1 undo で複製し、コピーは各元の直上に入る |
| Document/undo 統合 | ✅ | 追加・削除・並べ替え・トリム・移動すべて Document 単位 undo |
| レイヤーバードラッグ移動 | ✅ | バー本体ドラッグ = start_frame 移動、端 6px = in/out トリム。1 ジェスチャ = 1 undo。**移動もトリムも選択全体に効く**（`MED-APP-28`。ロック済みは対象外、トリムの制限はレイヤーごとに自分の表示区間で掛かる）。選択済みバーの修飾なし押下は選択を保ち、動かさずに離したときだけ 1 枚へ絞る |
| レイヤー並べ替え | ✅ | ヘッダー縦ドラッグ |
| ポインタフィードバック | ✅ | ルーラー / トリム端、バー、ロック、キー / グラフアンカー / 接線を既存ヒット境界で区別。ドラッグ中も操作別カーソルを維持 |
| キーフレーム選択・移動 | ✅ | ダイヤクリックで選択+ドラッグ移動（live apply、mouse-up で 1 undo）。空所クリックで選択解除。**Step 行（`StringSteps`）も追加・移動・削除ができる**が、補間の切り替えは選択に Step キーが 1 つ混ざった時点でツールバーもコンテキストメニューも閉じる — 保持値に中間値が無いので選ぶものが無い |
| チャンネル値のスクラブ | ✅ | チャンネル行の値をドラッグして変更（Properties と同じ `ScrubInput` の挙動、クリックで数値入力、入力値は編集を始めた時点のレイヤーローカルフレームに書く）。**1 ジェスチャ 1 undo**（ドラッグ中は `apply_document`、終端で `commit_document`）。書き込みは `keyframes::set_channel_value` の 1 経路で、キーのある成分は**ジェスチャ開始時に固定した**レイヤーローカルフレームのキーを更新、定数の成分は定数を置換。ジェスチャの終了は 1 経路に集約（行がツリーから消えた・パネルが他をコミットする直前・パネル破棄）。値が動いていないジェスチャは `Commit` を飛ばさないので、コミット可否の判断もウィジェットと確保フレームの破棄もそこで行う。パネル破棄時はライブの値をコミットする（`HIGH-28` と同型の穴を作らない）。ロックの判定は開始時のみで、Timeline のロック操作は先に進行中のスクラブを確定させる。ウィジェットの生成・破棄は文書同期・再生ヘッド移動・展開・絞り込みの各経路で、`render` は読むだけ |
| レイヤーの分割 | ✅ | `Cmd+Shift+D`（Timeline のキーコンテキスト。focus 中は `panel.detach` を覆う）。プレイヘッドで選択レイヤーを 2 枚に割り、後半は真上に入る。写像 `comp - start_frame + in_frame` が両半分で同じなのでキーフレーム・ネットワーク・殻のチャネルは書き換えず、**2 枚が元の時間範囲を過不足なく覆う**。選択全体で 1 undo、後半が選択される。プレイヘッドが内側に厳密に入っていないレイヤーとロック済みは対象外 |
| 始端 / 終端をプレイヘッドへ | ✅ | `[` / `]` で選択レイヤーを尺を変えずに動かす（`]` は半開区間の終端を合わせるので次を `[` で繋ぐと隙間ができない）。ロック済みは動かさない（判定は Document 側。パネルの鏡は 1 flush 遅れる）。選択全体で 1 undo |
| 始端 / 終端へ移動 | ✅ | `I` / `O` で選択の最も早い始端 / 最も遅い終端へプレイヘッドを飛ばす。Document を触らないので undo に積まず、進行中の値スクラブも止めない |
| キーフレーム追加 | ✅ | チャンネル行の空所ダブルクリックでそのフレームに追加（現在値、1 undo） |
| キーフレーム削除 | ✅ | ダイヤ選択中の Delete/Backspace はキーフレームのみ削除（未選択時は従来通りレイヤー削除）。locked 保護あり |
| 再生/停止連携 | ✅ | PlaybackController（Space/K/←/→、メニュー）が playhead を駆動。follow トグル（コーナーの F）で表示範囲がページ追従。停止の着地点は設定（`settings.toml` の `[playback] stop_returns_to_play_start`、既定 `false` = 従来どおりフレーム 0 へ巻き戻し）。`true` ならその再生を開始したフレームへ戻り、一度も再生していなければ再生ヘッドは動かない。環境設定 ▸ 一般 の switch で切り替えられる |

### ファイル構成

| ファイル | 役割 |
|---------|------|
| `ravel-app/src/panels/timeline.rs` | GPUI Panel 実装、canvas 描画、イベントハンドラ |
| `ravel-ui/src/panels/timeline.rs` | ヘッドレス状態 (playhead, scroll, zoom, 選択, 展開, S/M/L, オフライン印の集合) |
| `ravel-core/src/composition/` | Composition, Layer（殻+ネットワーク）, 殻コンパイル |
| `ravel-app/src/playback.rs` | PlaybackController（Transport + tick ループ、評価要求投函） |
| `ravel-core/src/runtime/playback.rs` | PlaybackClock（フレーム精度、wall-clock マスター） |

### デモデータ

- なし。起動時は空の root Composition（"Comp 1"、1920x1080、30fps、300f）。
  レイヤーは Layer メニューのテンプレートコマンドで作成する。

### 既知の制約

- Enum の選択肢値（ブレンドモード等）は識別子を兼ねるため未翻訳
  （セクション名・フィールドラベルは locale 経由）。
- タイムラインのプロパティツリーはサブネット内部まで再帰列挙する
  （深さ無制限。行ラベルは `Outer / Inner / blur · radius` のように
  サブネット名で修飾）。ただしサブネットの inner In が持つ
  カスタムパラメータのうち、外側の subnet ノードが promote している
  キーは列挙しない — 評価時に外側の値で覆われるため、行を出しても
  編集が効かない。

---

## Viewer パネル

`crates/ravel-app/src/panels/viewer.rs`

| 項目 | 状態 | 備考 |
|------|------|------|
| FrameBuffer 表示 | ✅ | `ViewerFrame` Global 経由。**macOS は GPU テクスチャを GPUI の surface としてそのまま描き**（`ZC-2`〜`ZC-4`）、Linux / Windows も wgpu surface 経路（`ZC-7` / `ZC-8`）でフレームを CPU に降ろさず描く — いずれもリードバック 0 回。テクスチャは GPUI の描画完了通知でプールへ返る。共有デバイスが取れない場合（複数 GPU 機など）は従来どおり `RenderImage` を `img` 要素で描く CPU 経路にフォールバックする。デバイス喪失はセッションで 1 度だけ通知して再起動を促し、macOS では自前 device の喪失で zero-copy を止めて CPU 経路へ落ちる（GPUI 側 Metal renderer の喪失は検出しない — `GPULOSS-4`）。Linux / FreeBSD / Windows は採用したデバイスの復旧を追いかけて新しいデバイスで評価を作り直す（`GPULOSS-3`、**実機未確認**）。どちらの経路でも表示バイト列は GPU で出来上がっている（`DisplayFrame`） |
| 表示変換（リニア → sRGB） | ✅ | 評価バッファはリニア光なので、リードバック前に GPU で 1 パス掛ける（`ravel_nodes::DisplayTransform`、`CM-7`）。**変換点はこの 1 箇所**で、CPU 側に画素ごとの色計算は無い。`scripts/lint-patterns.sh` の `raw-pixel-quantisation` が自前の量子化を禁じる。`quality` / `ViewerResolution` と直交。CPU の `to_display_rgba8` との一致基準は **8bit で ±1 コード**。ユーザー提供の `.cube` を差し込めるが**選ぶ UI は `CM-8`**、`.ocio` は `CM-9`（表示色空間は **sRGB 固定**）。変換が走らなかったフレームは Viewer のエラーオーバーレイになる（CPU 救済はしない）|
| プレビュー解像度の選択 | ✅ | ツールバーのセレクトと `View ▸ プレビュー解像度を切り替え`（`Alt+R`）で フル / 1/2 / 1/4 を選ぶ（`VRES-2`、REQ-UI-004）。係数はコンプ解像度に掛かるので 1080p でも 8K でも意味が同じで、`Full` は等倍で結果を確認するための選択。既定は 1/2（1080p で 960x540 ≒ 撤去した 1024px 上限のコスト。理由は `ViewerResolution` の doc）。係数は `ProjectState` が持ち、評価要求はこの実効係数で組む。選んだ係数は `ui_state.json` に載る（`VRES-3`。既定の 1/2 はエントリを書かず、読めない値はその 1 フィールドだけ既定に落ちる。File ▸ New で既定へ戻る）。操作中は自動で 1 段落ちる（`VRES-4`）。落とす合図は 2 つの漏斗だけ — ライブ編集（`apply_document`。全パネルのドラッグとスクラブ値がここを通る）とプレイヘッドのスクラブ（`seek_from_timeline`）。最後の入力から 120 ms で選択係数へ戻して再評価を **1 回**投げる（世代でタイマーを管理するので、ドラッグ中に古いタイマーが戻すことはない）。コミットした単発編集と**再生の tick は落とさない**（1 回の評価で済むものを二重に払わないため／再生中ずっと粗くしないため）。`1/4` を選んでいるときは適応そのものが無効（これ以上落とせない）。落ちている間はツールバーが選択係数と実効係数を並べて出す。**実機確認済み**（2026-08-24、macOS / `cliclick`）: 100% 表示で `1/4` は図形の縁が数ピクセルのにじみ、`Full` は 1 ピクセルの硬い境界。ルーラーのスクラブ中はツールバーが `フル → 1/2` を出し、離すと `フル` に戻る。`Alt+R` でも係数が変わる。**ルーラーの単発クリックと `Home` / `End` も 1 段落ちる**（120 ms で戻る。1 段では体感差が小さく、クリックはドラッグの起点であることが多いので許容した） |
| チャンネル単独表示 | ✅ | ツールバーのセレクトとコマンド（`viewer.channel_*`、`Alt+Shift+P` / `R` / `G` / `B` / `A`）で RGB / R / G / B / アルファ / アルファマットを選ぶ（`INSP-2`、REQ-UI-004）。**評価結果は変えない** — 表示変換 1 パスにモードを u32 で渡すだけで、ホストの `Arc<AtomicU32>` を評価ワーカーの `DisplayTransform` が毎フレーム読む（`EvalContext` には入れないので、ノードのキャッシュ同一性は汚れない）。切り替え時は出力段フレームキャッシュ（`CACHE-5`）を**全コンプ分**捨てて `InvalidationHint::None` で 1 回要求する — このキャッシュは finalize 済みの表示バイト列を持つのでヒットすると前のモードの絵が返り、係数と違って**チャンネルはビューア全体の設定**なので他のコンプの完成フレームも同じだけ古い。つまり**再評価ではなく変換のやり直し**（`ravel-core` の `invalidating_the_finished_frames_refinalizes_without_reprocessing` が `process()` は 1 回・`finalize` は 2 回であることを固定）。単独チャンネルはグレースケールかつ不透明。アルファは**マット自身**、アルファマットは**色にマットを掛けた結果**（リニア光で乗算するので 0.5 の色に 0.5 のアルファは 137、符号化後に掛けた 94 ではない）。CPU 定義（`to_display_rgba8_channel`）との一致基準は他と同じ **8bit で ±1 コード**で、6 モード全部を GPU テストが検査する。モードはセッション内だけの状態で `.ravprj` にも `ui_state.json` にも載らない（同じプロジェクトを開き直したときに前回の検査モードが復元されないように）。アルファマットはコマンドを持たずツールバー専用。**実機未確認**（自動テストのみ） |
| ピクセル値の読み取り | ✅ | ツールバーのボタンとコマンド（`viewer.pixel_readout` / `viewer.pixel_readout_format`、`Alt+Shift+I` / `Alt+Shift+F`）で、ポインタ位置のコンプ座標とその点の RGBA を画面左下に出す（`INSP-3`、REQ-UI-004）。出す値は**評価結果そのもの**（リニア、表示変換前）で、形式は f32（既定）と 8bit 換算。8bit は同じ値を 0-255 の目盛りに置き換えるだけで、画面の表示バイト列ではない（表示変換はユーザーの LUT 込みで評価ワーカー側にあり、UI で近似し直すとグラフのどこにも無い値を報告することになる）。**入手経路**: `CM-7` / `GPUCOMP-9` で f32 → 表示バイト列の変換が評価ワーカーへ移り UI 側に f32 が無くなったので、**読み取りが有効な間だけ**リニアフレームの CPU コピーを `DisplayFrame` に添えて運ぶ（ホストの `Arc<AtomicBool>` を `DisplayTransform` が毎フレーム読む。チャンネルと同じ形）。**ポインタ移動では再評価も読み戻しも起きない** — UI は手元の `FrameBuffer` を添字するだけで、オーバーレイは評価ターゲットを 1 つも宣言しない。on/off の切り替え時だけ出力段フレームキャッシュを捨てて `InvalidationHint::None` で 1 回要求する（キャッシュ済みの完成フレームは f32 を持たないため）。**対価**: 有効な間は `GPUCOMP-9` が外した 1 画素 16 バイトの読み戻しが戻る。**無効な間は 1 バイトも増えない**のが採用理由で、部分読み戻し（`read_texture` の region 版）はポインタ移動ごとの GPU 同期か UI スレッドでの GPU 待ちになるので採らなかった。コンプ座標 → 評価バッファ添字の換算は両解像度から行う（評価バッファはコンプより小さいことがある）。コンプ枠の外とキャンバス領域の外では何も出さない。状態はセッション内だけで `.ravprj` にも `ui_state.json` にも載らない。ズームルーペは非対象。**実機未確認**（自動テストのみ） |
| 再生とキャッシュの状態表示 | ✅ | 画面右上に 1 行（`·` 区切り）で 「今見えている絵は真実ではない」だけを出す（`INSP-4`、REQ-UI-004）。要素は 3 つ: **ドロップフレーム**（`Transport::dropped_frames`。再生開始でリセットされる累積値なので**再生中だけ**。停止したら消える — 終わった区間のカウントはもう確かめられない）、**プレビュー解像度**（**実効係数が選択係数より低いときだけ** = `VRES-4` の適応降格中だけ。選択係数はツールバーが常時出しており、既定が 1/2 なので「コンプより粗い」で出すと警告が居座って隣のドロップ数まで読まれなくなる。降格は編集とスクラブでも起きるので停止中も出す。`1/4` 選択時は適応が無効なので出ない。判定は**係数どうしの比較**で、画素数の対からは復元しない — `apply` は `div_ceil` なので奇数幅で戻せず、そもそも選択係数は画素数に入っていない）、**キャッシュ済みの割合**（`CACHE-6` のキャッシュ帯 ÷ コンプ長。**再生中だけ**。停止中は Timeline の帯がフレーム単位で同じことを言うので二重表示にしない。帯が空＝評価前は割合を出さず他の要素だけ出る）。3 つとも無ければラベルを 1 枚も置かない。**書き手は 1 経路**（`PlaybackController::publish_position` が `panels::PlaybackStatus` Global を値が変わったときだけ書く）で、**観測者は置かない** — 再生中はプレイヘッドの再描画が毎フレーム走るので、購読すると `HIGH-21` と同型の二重再描画になる。要素の判断と 1 行の組み立ては `ravel_ui::panels::viewer::playback_status_text`（純粋関数）。**実機未確認**（自動テストのみ） |
| root comp 常時評価 | ✅ | ProjectState が Document 変更・再生位置ごとに root comp 出力（殻コンパイル + Document-aware 評価）を要求（REQ-LAYER-007）。選択ノードの単独プレビューは不採用（ユーザー判断で削除） |
| Geometry 自動ラスタライズ | ✅ | 評価ワーカーの `GpuEvalHooks::finalize` で CPU reference により rasterize（GPU texture Viewer は後続） |
| 画像インスタンスの描画 | ✅ | `geometry.from_image` で包んだ FrameBuffer を `scatter.*` / `geometry.repeat` などで並べた結果が Viewer に出る。CPU 参照経路と GPU 経路の両方が描き、`source_index` でコピーごとに別の画像を選べる。**GPU 経路は GPU 常駐フレームを読み戻さない**（CPU 参照経路だけがソースごとに 1 回読み戻す）。コピーを拡大するとボケるのは仕様（`M3-responsiveness/image-instancing.md` 決定 1 / 5）|
| コンプ背景と透過確認 | ✅ | `Composition.background_color` は `comp.background` として評価結果へ合成。表示下地をコンプ背景 / 固定セルのチェッカーボード / 黒単色からセッション内で切替 |
| 未選択時プレースホルダ | ✅ | `viewer.no_output` locale キー |
| 再生・スクラブ・タイム同期 | ✅ | PlaybackController が再生/シーク毎に ProjectState へ root comp 評価を要求（latest-wins、ドロップ数カウント）。音声同期も実装済み: 音声トラックあり + デバイス稼働時は `SyncClock` が再生位置の正（`ClockSource::Audio`）、それ以外は従来の wall clock（`M1-correctness/audio.md` 単位 3） |
| GPU テクスチャ共有（ゼロコピー） | ⚠️ | **macOS / Linux / Windows で実装済み**（`ZC-2`〜`ZC-5`、`ZC-7`、`ZC-8`）。macOS は Metal、Linux / Windows は wgpu の出力テクスチャを surface としてそのまま描き、完了通知の後にプールへ返す。Windows は Ravel が GPUI の wgpu/DX12 renderer feature を有効化する。Linux / Windows の実機確認は未了。共有できない場合や context を取得できない場合は評価ワーカーで 1 回読み戻し → `RenderImage`（BGRA u8）の従来経路へフォールバックする。**デバイス喪失は別扱い**: surface 描画は採用したデバイスとレンダラの現デバイスを毎回照合して止まり、ユーザーへはセッションで 1 度だけ通知する（`HIGH-33`）。**Linux / FreeBSD / Windows は復帰する**（`GPULOSS-3`）: 採用元の window のレンダラを 1 秒間隔で polling し、`gpu_device_lost()` が立っている間は zero-copy を切って再描画を促し（GPUI の recovery は Linux / FreeBSD では platform draw の中、Windows では device-lost メッセージの中で走り、後者も復旧後の提示に次の draw を要する。どちらも idle な window は促さないと前に進まない）、レンダラが別デバイスで戻ってきたらそれを `interop::context_from_wgpu` で採り直して `AdoptedHostDevice` を差し替え、`ProjectState::restart_eval_on_gpu`（`GPULOSS-2`）で評価パイプラインを作り直し、交換が始まった場合だけ zero-copy を戻す。**実機未確認**: 実際のデバイス喪失を起こして確認したわけではなく、証明しているのは観測から分岐までの判断（`host_recovery_step` の表）と capability の順序で、cfg の中身は CI のコンパイルしか通っていない（実機確認は `GPULOSS-5`）。なお通知文は喪失の**由来**で分かれる: 採用デバイス（Linux / FreeBSD / Windows）なら「引き継ぐので再起動は不要」、自前デバイス（macOS）なら「このセッションでは復帰しないので再起動を」。**macOS は安全側で確定済み**（`GPULOSS-4`）: Ravel 自前 device の loss callback が立った時点で zero-copy を**セッション中は永久に**無効化し、評価はそのまま続けて CPU フレームを出し続ける。絵は出続けるが**これは復旧ではない** — device は死んだままで、worker も作り直さない（macOS には代わりの device を取る経路が無いので、作り直せば同じ死んだ device に新しい worker を建てることになる）。**GPUI 自身の Metal renderer の喪失を「問う口」は無い**: `gpu_device_lost()` / `gpu_context_full()` は fork の `PlatformWindow` に cfg(linux / freebsd / windows) でしか無く、`gpui_macos` は実装していない（`None` が返るのではなく呼べない）。ただし**別 device への差し替えは毎 paint の照合が捕まえる** — `with_surface_texture` が renderer の現在の device ハンドルを毎回受け取るので、identity が変われば描かずに capability が落ちて CPU 経路へ移る。**残る穴は「identity が変わらないまま device が失われた」場合だけ**で、そのとき macOS は問う手段を持たない（不正なサンプリングは照合が弾くので起きない）。fork に native loss status / epoch の口を足す可否は `MED-APP-40` として別に開けてある |
| ツールバー（選択/ペン等） | ✅ | 選択 / ペン / 矩形 / 楕円 / 多角形 / 星形 / ハンド / ズーム（`ToolState` Global、REQ-UI-011、`tool-system-plan.md`）。多角形 / 星形は押下点を中心にドラッグ距離を外半径として引く（`TOOLX-4`） |
| Hand / Zoom ツール | ✅ | Hand は左ドラッグでパン。**一時ハンド（`H` ホールド）と常時ハンド（ツールバー選択）は同じ経路**で、中ボタンドラッグ（どのツール中でも有効）と同じ 1 つの `PanDrag` を使う。Zoom はクリックで拡大 / `Alt`+クリックで縮小 / ドラッグで矩形ズーム。倍率はスクロールズームと同じ指数の段（1 クリック = ホイール 10 ノッチ相当 ≈ 1.49 倍）で、別の倍率体系を作っていない。アンカーもスクロールズームと同じ「カーソル下のコンプ画素が動かない」規約。矩形ズームは短い側の比で合わせるのでコンプの縦横比は変わらず、矩形の中心がパネル中心へ来る。両軸とも 8px 未満のドラッグはクリック扱い。ドラッグ中は矩形を 1px の枠で描き、`Escape` で取り消す。**Hand / Zoom 中は選択・シェイプ描画・ペン・オーバーレイハンドル・ガイドのどれも始まらない**（左ボタンの分岐は `left_mouse_down` の 1 か所）。`TOOLX-1`、`MED-APP-15` |
| 矩形選択 | ✅ | **Select ツールで何も無い場所からドラッグ**すると矩形選択（`TOOLX-2`）。対象はクリック選択と同じ規約で、**ネットワークが開いていればそのノード、開いていなければアクティブコンプのレイヤー**。判定は箱と**評価済み bbox の交差**（内包ではない。境界は閉じているので接触でも掴む）。**Shift 開始で加算**（押下時点の選択をキャプチャして和を publish するので、Node Editor の `LOW-APP-03` のように既存選択を捨てない）。距離 0 のドラッグはクリック扱いで、押下が publish した内容（空白クリックなら解除）が残る。枠はオーバーレイ機構（`BoxSelectOverlay`）が描く。**未選択の候補の bbox は誰も評価していない**ので、ドラッグ中だけ候補の評価ターゲットを宣言し（開いているネットワークの全 geometry ノード、無ければ全レイヤーの分）、確定はリリース時にその時点の結果で計算する — **結果が届くまでの数フレームは箱の中身が空になりうる**。宣言はジェスチャー中に変わらないのでポインタ移動では評価を要求し直さない（要求は押下の 1 回だけ）。ヒットのある場所からのドラッグは既存の移動ジェスチャーのまま |
| ヒット対象のフォールバック | ✅ | **掴めるものが無かったクリック**（矩形選択が始まった押下を距離 0 で離したとき）が、コンプの**他レイヤーの shape ノード**を上から順に探す（`TOOLX-3`、REQ-UI-011 の v1.5）。見つかればそのノードを選択し、**レイヤー選択もそのレイヤーへ移す**（Outliner のノード行と同じ規約）。アクティブレイヤーでヒットがあれば矩形選択自体が始まらないので、常に全レイヤーを見るコストは払わない。押下時に開いていたネットワークのレイヤーは飛ばす（押下が既に調べている）。探すのは**合成に入るレイヤーだけ**で、muted と（solo があるときの）非 solo は候補にならない（判定はコンポジタの前段と同じ `Composition::composites`）。各レイヤーは自分の殻変換を通して判定するので**変換済みレイヤーも掴める** — これで「2 枚以上選択中に変換済みレイヤーの bbox 内を押すと全部解除される」（`TOOLX-2` の申告した副作用）が解消した。掴んだ後の編集は従来どおり恒等な殻に限る（REQ-UI-011 の v2）。候補の bbox は矩形選択と同じ宣言で測るので、**結果が届く前に離すと空振りする**（既知の制約） |
| パスの点の挿入 / 削除 | ✅ | **ペンツールのときだけ**、選択中の `shape.custom_path` に対してセグメント上のクリックで点を挿入、既存点のクリックでその点を削除する（`TOOLX-3`）。挿入は **de Casteljau の分割**なので曲線の形が変わらない（両隣の向き合う接線を分割後の値に書き換える）。削除は両隣の接線を触らない。点が 2 個のパスは削除を拒否し、そのクリックは消費する（その場に新しいパスは生えない）。掴む半径はパスハンドルと同じ 8px で、優先順位は**接線ハンドル > 削除 > 挿入**（接線の印はアンカーから描かれるので、腕が 8px より短い点では接線が勝つ — 曲げようとした押下が削除になるのを防ぐ。腕を持たない点は接線ハンドルが無いので削除できる）。**クリック 1 回 = 1 undo**（プレビューが無いので押下で即コミット）。選択ツールの挙動（ハンドルのドラッグ）は変えない |
| 接線の対称連動と `Alt` 分離 | ✅ | 滑らかな点の接線をドラッグすると**反対側が鏡像で追従**し、**`Alt` ドラッグは片方だけ**動かす（`TOOLX-3`）。**滑らかかどうかはフラグではなく接線の値で判定する**（`in_tan ≈ -out_tan`。永続化フォーマットは変えない）ので、`Alt` で対称性を壊した点は以後修飾キー無しでも分離済みとして振る舞う。連動させるのは差分なので、わずかに非対称な点が黙って揃えられることはなく、押下点へ戻したドラッグは元の値に戻る。許容差は接線長に対する相対値（1e-4） — f32 のコンプ座標では 10^4 規模で 1 ulp が 10^-3 になるため |
| 選択 bbox とハンドル | ⚠️ | ノード選択（`CanvasSelection`）は評価済みジオメトリから bbox を描く。8 個の印は飾りのままで、ノードのサイズを書く操作は `ParamRole` のマニピュレータが担う。**レイヤー選択が 2 枚以上のときはレイヤー単位 bbox**（そのネットワークの shape ノードの bounds の和 → シェル変換、ハンドル無し。shape ノードを持たないレイヤーは出さない）。ジオメトリを置かないレイヤー（メディア / エフェクトのみ）は bbox 自体が出ない。**測るのは `ravel_core::geometry::ops::drawn_bounds` 1 つ**で、点の位置だけでなくインスタンスが押す source（画像の矩形、グリフの輪郭）と `stroke_width` 属性由来の線の張り出しも入るので、`geometry.from_image` のレイヤーも `text.to_path` を通す前の Text も掴める。**`rasterize` ノードパラメータの基底線幅は入らない**（`LOW-APP-33` の残余）|
| レイヤー殻のマニピュレータ | ✅ | **Select ツールで、ジオメトリを持つレイヤーを 1 枚だけ選んでいるとき**、`ShellManipulator` が殻 bbox に自前の 8 個のスケールハンドル（角は 2 軸、辺の中点は 1 軸）、角の周りに回転リング（描画・当たり判定とも 18px 固定）、中央の移動グリップ、アンカーマーカーを出す。ノード選択 bbox の 8 個の印は飾りで、位置は一致するが別の印である。描画 / ナビゲーションツール中はオーバーレイごと引っ込むので、矩形・楕円・多角形・星形・ペン・ハンド・ズームの押下を奪わない。**Shift はスケールだけ縦横比を固定し、Alt はアンカー基準**（回転の角度スナップと移動の軸拘束は未実装）。アンカーのドラッグは `anchor_point` と `position` を同時に書くので見た目が動かない。キーフレーム付きチャネルは平坦化せず、そのレイヤーのローカルフレームにキーを打ち、親を持つレイヤーは親チェーンの行列込みで表示・編集する。**1 ドラッグ = 1 undo、Esc で revert**。ドラッグ中にレイヤー選択が変わったら押下時のスナップショットへ戻して打ち切る。**読み取りは 2 つに割れている**: 印の位置に「名前 + 現在値（絶対値）」、キャンバス左上に固定の HUD が「`Δ` + 押下からの差分」（スケールは掛かった倍率、回転は掃いた角度、位置とアンカーは符号付きの移動量）。ホバー中は前者だけ、ドラッグ中は両方で、ドラッグ中は掴んでいるハンドルが語る（ホバーは引っ込む）。ホバーの当たり判定はカーソルを決めるものと同じ結果なので、ラベルとカーソルは同じハンドルを指す。ジオメトリを置かないレイヤー（メディア / エフェクトのみ）は bbox とマニピュレータが出ない |
| 親子リンク線 | ✅ | 親を持つレイヤーを 1 枚選ぶと、子のアンカーから親のアンカーへ線を引く（OVL-7）。親の**設定**は Properties の Parent ドロップダウン（`SHELL-5`） |
| 複数レイヤーの同時ドラッグ | ✅ | レイヤー bbox の内側からドラッグで選択レイヤー全体を移動。`center` ベクタ再構築方式（REQ-UI-011）を全 target 分 1 つの Document に適用 → 1 undo。シェル変換が単位行列でないレイヤーは対象外 |
| ノードパラメータのマニピュレータ | ✅ | `ParamRole` は `Position` / `Size` の 2 種だけ。選択ノードの評価済みジオメトリにハンドルを出し、アニメーション付きでも現在のローカルフレームへ書く。接続で駆動されるパラメータにはハンドルを出さない。ホバー中とドラッグ中はその印の位置に**パラメータ名（Properties の行と同じ解決）とパラメータ自身の値**を出し（`Size` は描かれる点ではなくオフセットの値）、ドラッグ中は左上に `Δ` と押下からの移動量も出す。押下時の値は index ではなく**キーで突き合わせる**（ハンドル id が指す宣言順はジェスチャ中は動かない前提 — `drag` が置いている前提と同じ — だが、押下時の文書が同じ順で宣言している必要は無い）。`Direction` / `Angle` は未導入 |
| ジオメトリのアトリビュートオーバーレイ | ✅ | 評価済みジオメトリの bbox / points / instances / paths と属性の矢印・インデックス・グループを表示。矢印は実際の `Vec2` / `Vec3` / `Vec4` 属性から作り、picker で選ぶ。ラベルは最大 64 件、矢印の長さ上限はコンプ座標の短辺 15% なので、殻スケールが大きいレイヤーでは画面上で伸びる |
| Field オーバーレイ | ✅ | 選択した field ノードを対象に、heatmap / 等値線 / ベクトル矢印を表示。等値線は marching squares ではなくセル解像度の階段。ツールバーから表示モード、カラーマップ、opacity を切り替える |
| モーションパス | ✅ | トグルは無く、Select ツールでレイヤーを 1 枚だけ選び、`position` に 2 個以上のキーがあるときに表示。サンプリングした折れ線とキー点を描き、キー点のドラッグはそのローカルキーフレームの両成分を書き換える。空間 Bezier は未実装 |
| ドラッグ中の吸着 | ✅ | レイヤー移動・シェイプ描画・殻のグリップが、コンプ枠の端と中心 / セーフエリア（表示中のみ）/ ユーザーガイド（表示中のみ）/ 動かしていないレイヤーの bbox の端と中心へ吸着する（`SNAP-1`、`SNAP-2`）。判定は**スクリーン 8px** で、コンプ空間へ逆変換して比較するのでズームを変えても効き幅は画面上で一定。同距離はコンプ枠 → セーフエリア → ガイド → レイヤーの列挙順で決まり、同じ入力なら毎回同じ候補を選ぶ。吸着した軸にはそのフレームだけマゼンタの線を描き、ジェスチャーが終われば消える。**Cmd / Ctrl 押下中は吸着しない**（Alt は中心描画・アンカー基準スケールで埋まっているため使わない）。**Shift が拘束として効く 2 経路（シェイプ描画・殻のスケール）では吸着しない** — 拘束が吸着後の座標を上書きしてガイドが嘘をつくため。編集しない軸には補正もガイド線も出さない。1 ドラッグ 1 undo の規約は変わらない |
| 定規とユーザーガイド | ✅ | キャンバス上端・左端の 16px の帯（既定は非表示、ツールバーのメニューで切替）。目盛りは 1-2-5 系列で、画面上の間隔が 6px 以上 15px 未満に収まるようズームに追従し、5 本ごとに長い目盛りを描く。**数値ラベルは無い**。上の帯から横ガイド、左の帯から縦ガイドをドラッグで作り、線から 6px 以内の押下で掴んで動かす。帯の上で離すと削除、メニューに「ガイドを消去」もある。**1 操作 1 undo**、`Escape` で revert、動かさずに離せば何もコミットしない。位置は `Composition.guides` が持ち、`.ravprj` の**版は上げていない**（`#[serde(default)]` の追加フィールド）。表示 / 非表示とロックは**セッション状態**でプロジェクトには保存しない。**非表示のガイドは描かれず吸着候補にもならない**が、**ロック中のガイドは描かれ吸着候補にも残る**（動かせないだけ）。操作は Select ツール限定 |
| ポインタフィードバック | ✅ | 描画、選択本体、パスアンカー / 接線、ペン閉路位置、**殻のスケール（4 方向の `Resize*`）/ 回転 / アンカー**、定規の帯とガイド線（`ResizeLeftRight` / `ResizeUpDown`）を区別。**Hand は `OpenHand`、パン中は `ClosedHand`、Zoom は `Crosshair`**（`TOOLX-1` でジェスチャーが付いたので割り当てた）。パン / 移動 / 描画 / 殻のドラッグ中もカーソルを維持。動作を持たないノード bbox のハンドルには割り当てない。GPUI-CE に回転カーソルが無いため `DragLink` で代用 |

評価はバックグラウンドワーカー（root comp は Composition 解像度）。
フレームは共有 `PlaybackPosition`（再生ヘッド位置）に従い、編集中も
一時停止中のフレームを再評価する。latest-wins でスクラブ Change・
再生フレームを間引き、UI スレッドは要求投函のみ。再生位置のクロックは
音声トラックあり + デバイス稼働時はオーディオデバイス（`SyncClock`）が
マスター、それ以外は wall clock にフォールバック
（`docs/implementation/M1-correctness/audio.md` 単位 3）。

### Viewer オーバーレイの制約

- 殻の移動は bbox 全面を `OverlayHandle` に載せ替えていない。レイヤー内ノードの
  クリック選択を潰すため、動作する移動グリップは bbox 中央だけ。複数レイヤーの
  既存内側ドラッグ移動は別経路で残る。
- ノード選択 bbox の 8 印は飾りで、`ShellManipulator` が同じ位置に自前の印を出す。
  見た目は一致しても、ノード bbox の印から shell の scale / rotation は書けない。
- ドラッグ HUD はキャンバス左上固定で、Shift はスケールだけに効く。回転の角度
  スナップと移動の軸拘束は無い。
- ジオメトリを置かないメディア / エフェクトのみのレイヤーには bbox が出ず、評価
  結果が未到着のときも推測した値は描かない。
- 属性矢印の長さ上限はコンプ座標基準で、等値線はセル解像度の階段である。
- `ParamRole` は `Position` / `Size` だけで、`Direction` / `Angle` は未導入。
  接続で駆動されるパラメータにはハンドルを出さない。
- **定規はオーバーレイではない。** `OverlayPainter` が知るのはコンプ矩形だけで、
  ズームインすると矩形はパネルから出る。定規はパネルの縁に貼り付くので、
  チェッカーボードと同じ `(panel, frame)` の組からキャンバスの描画クロージャで
  描く。定規の帯とガイド線の掴みも `OverlayHandle` ではなくパネル側の押下分岐が
  受ける（帯はコンプ矩形の外、ガイドは線なので「点からの半径」ヒットテストで
  表現できない）。`Select` ツール限定という条件で描画ツールの押下は奪わない。
- 吸着の閾値 8px と抑制キー（Cmd / Ctrl）に設定項目は無い。トグルを先に作らず、
  必要になってから追加する（`M3-responsiveness/settings-screen.md` の規約）。ピクセル
  グリッドへの吸着、回転の角度スナップ、ノードエディタの吸着ガイドは対象外。
- ガイドの表示 / 非表示とロックはセッション状態で、プロジェクトに保存されない
  （保存されるのは位置だけ）。定規に数値ラベルは無い。

---

## プロジェクト永続化（File メニュー）

**ステータス**: `.ravprj` フォーマット v13

| 項目 | 状態 | 備考 |
|------|------|------|
| New / Open / Save / Save As | ✅ | File メニュー配線済み。Save As/Open は GPUI ネイティブダイアログ。未保存時の Save は Save As にフォールスルー。dirty な New/Open は保存確認後に続行 |
| メディアインポート | ✅ | File ▸ Import…（`CommandId::FileImport`、Cmd+I、複数選択）と OS からのファイル D&D（REQ-UI-010）。probe は background executor、成功分だけ `media_assets` に相対化して登録するだけで、レイヤーは作らない（配置は別操作）。バッチ全体で 1 undo。同じ絶対パスは既存アセットを再利用 |
| UI 状態の保存 | ✅ | `ui_state.json`（アクティブコンプ、Timeline の BPM グリッド、コンポジションごとのループ範囲、Properties で畳んだパラメータグループ、ノードエディタのパラメータ値表示、ビューアのプレビュー解像度係数）。任意エントリで、欠落時はそれぞれ `root_comp` フォールバックと `BpmGrid` の既定、ループ範囲なし、**グループは全展開、パラメータ値は描く**、プレビュー解像度は 1/2。既定のままの BPM グリッドとループ範囲ゼロ件、畳んだグループゼロ件、パラメータ値を描く既定、既定の係数はエントリ自体を書かない。プレビュー解像度だけは読めない値でも他のフィールドを失わない（列挙型を足すときの前例、`VRES-3`）。畳みは `(type_key, group)` で覚えるのでノードを選び直しても畳み直さなくてよい。読み込み時に無いコンプの範囲は捨て、Duration の外は引き戻す。既存 v3 アーカイブと互換（format_version 据え置き、REQ-UI-013） |
| ワークスペースレイアウトの埋込 | ✅ | 任意エントリ `workspace_layout.toml`。**オプトイン（既定 OFF）**で、OFF のときは書かれない（format_version 据え置き）。詳細は下の[ワークスペース節](#ワークスペースドッキングウィンドウ) |
| Document 全体の保存 | ✅ | manifest.json + document/main.ron（Composition・レイヤー・ネットワーク（subnet 入れ子含む）・キーフレーム・予約フィールド・media_assets、決定的 RON。メディアは相対 / 変数パスで記録、公開パラメータ宣言 `exposed_parameters` を含む、format v13）+ settings.toml。保存時に前リビジョンを `.bak` 化。v4 以前のファイルはロード時にベクタパラメータを畳み、v5 以前はカーブパラメータを変換する。v6 以前は宣言ゼロとして読む。v7 以前は作者が指定した色をリニアへ読み替える。v12 以前は `layer.ref` の `layer` を Int から String（参照先 LayerId の十進表記）へ移す。v10 は `ParameterValue::IntChannel`（アニメーション可能な整数）、v11 は `ParameterValue::StringSteps`（アニメーション可能な文字列）、v12 は `Node::param_groups`（In ノードのカスタムパラメータの表示グループ）が入った版で、どれも変換は無く、旧ファイルはそのまま読める。宣言の追加・改名・並べ替え・削除は Properties の公開パラメータセクションから行える（EXPO-5） |
| 設定の適用（3 層マージ、`user` 層は未実装） | 🟡 | 起動時に `default → global → project` を解決して `AppSettings` Global に載せ、**`locale`、`[appearance]`（テーマモード / ライト・ダークのテーマ）、`playback.frame_rate` を適用**。言語と外観は環境設定ダイアログから、既定フレームレートはプロジェクト設定ダイアログから**変更でき、その場で反映される**（言語切替は開いている全ウィンドウを再描画し、メニューバーも組み直す。テーマ名が無効なときは同梱テーマへフォールバック）。未知のロケールは警告して `en` にフォールバック。既定フレームレートは新規コンポジションの初期値と `File ▸ New` の root コンプに効く（**アクティブなコンポジションがあればその書式が勝つ**ので、開いている状態では観測できない。fps 表記 / 有理数の両方を読み、解釈できない値は警告して 30 fps へフォールバック）。書き込み API は層ごとに独立（global = `<config>/ravel/settings.toml` へ即時アトミック、project = 次のプロジェクト保存で `.ravprj` に入り dirty になる）。失敗は通知。「既定に戻す」はその層の値を消す（既定値を書き戻さない）。`playback.stop_returns_to_play_start`（既定 `false`）と `startup.create_composition`（既定 `true`）も**適用済み**で、それぞれ停止の着地点と、起動時 / `File ▸ New` のドキュメントがコンポジションを 1 つ持つかを決める（既定はどちらも従来の挙動）。**環境設定 ▸ 一般**の switch 2 つで切り替えられ、`global` 層へ即時に書かれる。`[cache]` も**適用済み**（`SET-8`）で、**環境設定 ▸ キャッシュ**の 4 項目 — VRAM 上限 / RAM 上限 / sim 予約率 / 置き場 — がすべて `global` 層へ書かれる。上限と予約率は走行中の `SharedCacheBudget` へ即時に流れ（下げた分はその層で次に予約が起きたときに退避として回収される）、置き場はキャッシュを作る側が読むので**次回起動から**効く（既に書かれたファイルは移動しない）。**ディスク層の有無と上限は出していない** — `Tier::Disk` に課金する経路が無く、層の実装は `CACHE-11`。**自動保存（`SET-9`）・プロキシ（`SET-10`）・カラー管理（`SET-11`）への配線は未**で、前提機能が入るまで設定画面にも出さない。`user` 層は置き場も呼び出し元も無い |
| キーバインドのユーザー上書き | 🟡 | 起動時に `<config>/ravel/keybindings.toml` を既定アセットへ重ねる。同じコマンドを別 chord に割り当てると既定の chord は外れ、chord が既定と衝突すればユーザーが勝つ。ファイルが無いのは通常の初回起動、TOML として壊れていれば警告して既定のみ、解釈できない行はその行だけ警告して捨てる。バインドは `AppShell` 経由で登録されるので、ユーザー由来も同じ文脈述語付き（`!Input && !PopupMenu && !AppMenuBar` — テキスト入力に譲る `MED-APP-16` と、開いたメニューに譲る `MED-APP-31`）。環境設定 ▸ キーバインドに**読み取り専用の一覧**（全コマンド / 現在の chord / 由来 = 既定・ユーザー設定・パネル固有・割り当てなし）。パネル固有のバインドは `workspace.rs` の `PANEL_BINDINGS` という 1 つの表から一覧にも出るので、`P`（ペン、Viewer 限定）のようなものが「割り当てなし」に見えることはなく、どのパネル限定かも表示する。その表のコマンドは**ユーザーファイルから再割り当てできない**（受理するとコンテキストの無いグローバルバインドになるため、警告して捨てる）。**画面からの編集は未**（`SET-12`） |
| マイグレーション | ✅ | v1→v2→…→v13 連鎖（`manifest.json` が起点）。v4 はメディアアセットを相対 / 変数パスで持ち（v3 の絶対 `PathBuf` はそのまま `Absolute` として読める）、`assets/refs.json` を廃止。v2 以前（graph/main.ron のみ）は平坦 Graph を Document に包み、manifest の解像度/fps で root comp を生成。**v5 以降は manifest の版印だけを進め、ドキュメント本体の変換はロード後の型付きパスで行う**: v5 がベクタパラメータの畳み込み（`fold_component_params`）、v6 がカーブパラメータの変換（`upgrade_curve_params`）。v7 は公開パラメータ宣言の追加のみで、変換すべき既存の表現が無いため型付きパスを持たない（`#[serde(default)]` で宣言ゼロとして読む）。v8 はパイプラインがリニアになったことで作者指定の色の**意味**が変わったので型付きパスを持つ（`linearize_colors`）— ノードの `COLOR` パラメータ・コンプ背景色・公開パラメータの `color` 既定値を一度だけ `srgb → linear` に読み替え、変換できない箇所（式で駆動される色、キーフレーム間の補間のずれ）は警告として出す。**この変換は冪等ではないので、一度だけにするのは版印の仕事**。`Layer.audio` は既存 v4 への追加フィールド（欠落時 `None`）で版を上げていない。`Composition.guides`（ユーザーガイド、`SNAP-2`）も同じ扱いで、v8 への追加フィールド（欠落時は空）として入り版もマイグレーションも増やしていない。v10 は `ParameterValue::IntChannel` の追加、v11 は `ParameterValue::StringSteps` の追加、v12 は `Node::param_groups` の追加で、どれも**変換すべき既存の表現が無いので型付きパスを持たない** — 版印だけが進む（理由は下の「版を上げる判断」と `migration.rs` の `migrate_v9_to_v10` / `migrate_v10_to_v11` / `migrate_v11_to_v12`）。v13 は `layer.ref` の `layer` を Int から String（参照先 LayerId の十進表記）へ変える版で、既存の表現の**意味ではなく型**が変わるので型付きパスを持つ（`upgrade_layer_ref_targets`。旧 `-1` は `""`、公開されていた SCALAR パラメータポートはエッジごと落ちる。冪等） |
| サブグラフテンプレート (`*.ravtpl`) | 🟡 | 形式と読み書き API は入っている（`ravel-project::subgraph_template`。RON、`<config>/ravel/subgraph-templates/`、アトミック書き込み、読めないファイルは飛ばす）。サブネットの内部グラフ + そのサブネット内に束縛された公開パラメータ宣言を持ち、貼り付けは ID を振り直して宣言の束縛も追従させる（`ravel-core::subgraph_template`）。**保存・読み込みの UI は無く、アプリからは呼ばれていない**（EXPO-6 はヘッドレス。UI は REQ-PLUGIN-005 として別計画） |
| ID カウンタ前進 | ✅ | ロード時に NodeId/EdgeId/CompId/LayerId カウンタをドキュメント最大 ID 超へ（REQ-LAYER-009） |
| ロード時のドリフト修復 | ✅ | 版印に紐づかない冪等な修復を 2 つ通す。**サブネットのピン**は内部 `net.in` / `net.out` から derive し直し（`sync_subnet_pins`）、**殻バインドの循環**は外して警告する（`Document::break_shell_bind_cycles`、scene-info-nodes 計画 単位 5）。殻のパラメータはノード出力で駆動でき、そこに `layer.info` が挟まると `A.transform ← A のネットワーク ← layer.info(B)` と B 側の対が循環になる — グラフ内の循環ではないので `add_edge` の検出には掛からない。**ファイルを開けなくしない**のが方針で、外すのはグラフが正確に辿れた循環だけ、近似辺に乗った循環は報告のみで手を付けない（「外した」と言って何もしないより、読み手を無駄な捜索に送らない方が良い） |
| undo 履歴 | ✅ | ロード/New は DocumentStore ごと差し替え（undo ステップにしない） |
| ジャーナル版管理 | ✅ | bincode ジャーナルにヘッダ（magic + version）。旧形式・版不一致は破棄（クラッシュジャーナルは揮発性の方針） |
| 未保存変更ガード | ✅ | 保存完了リビジョンで dirty 判定。New/Open/Quit/メインウィンドウ Close は Save / Discard / Cancel を確認し、Save 成功後だけ続行（保存中の再編集・失敗時は維持） |
| 自動保存・ジャーナルリプレイ復元 | 🔲 | REQ-PROJ-002、別計画 |
| コンポジション管理 | ✅ | 表示対象は `ActiveComposition` Global に一元化済み（レイヤー選択は `LayerSelection` Global、不変条件 `LayerSelection.comp == ActiveComposition`）。`Document.root_comp` は「開いたとき最初に active になるコンプ」で UI 切替では書き換えない。アクティブコンプは `ui_state.json` に永続化（欠落時 `root_comp` フォールバック。この UI 状態追加時は format_version 3 を据え置き、現行は v7）。作成・切替・複写・削除・設定編集は Composition メニュー / Cmd+K / Outliner から可能。設計 = REQ-UI-013 / `docs/implementation/M5-ux/outliner-comp-management.md`（単位 1〜6 完了） |

---

## 書き出し（File ▸ Export…）

**ステータス**: `render-export-plan.md` 単位 5 完了。CLI からの同じ書き出しは
[`dev/render-cli.md`](dev/render-cli.md)、設計意図は
[`specifications/ui/render-queue.md`](specifications/ui/render-queue.md)。

| 項目 | 状態 | 備考 |
|------|------|------|
| 書き出しダイアログ | ✅ | `File ▸ Export…`（`CommandId::FileExport`）。対象コンプ（音声の有無は選び直しに追随）・フレーム範囲（画面上は両端 inclusive）・形式・PNG ビット深度・出力ディレクトリ・接頭辞 / 接尾辞 / ゼロ詰め桁数・上書き・音声の有無。OK を押すまでキューに何も届かない。空コンプと `out < in` はその場で拒否 |
| 形式一覧 | ✅ | 実行時列挙（`available_encoders`）から作る。CLI の `list codecs` / `--format` と同じ 1 経路。**使えない行も理由付きで出す** |
| 動画コンテナ | 🔲 | 一覧には出るが選べない。書き手が無いため（CLI 側の `codec-no-writer` と同じ拒否）。`render-export-plan.md` の非対象 |
| 連番書き出し | ✅ | PNG / EXR。ファイル名は絶対フレーム番号。CLI と同じワーカー・同じエンコーダを通ることを `ravel-app/tests/export_pipeline.rs` がバイト比較で確認する |
| 音声の併置 | ✅ | 音声を持つコンプは同じ範囲の WAV（48kHz ステレオ 32bit float）がフレームの横に出る。素材のデコードは `ffmpeg` フィーチャ依存 |
| 上書き拒否 | ✅ | 既定は拒否。ファイル名単位で判定し、**1 フレームも評価せずに**失敗する |
| ジョブの一時停止 / 再開・優先度変更 | 🔲 | REQ-RENDER-001 の残項目。あるのは中止のみ。引き受ける計画は未定 |

**実機確認済み**（2026-08-08）: `File ▸ Export…` から 1080p のコンポジションを
100 フレーム書き出し、**PNG 連番 100 枚と WAV が並んで出ること**を実物で確認した。
レンダーキューパネルの進捗表示も動く。

`ravel-cli render --param` で公開パラメータを差し替える往復も実機確認済み
（2026-08-07）: GUI で作った宣言を `ravel-cli list params` が読み、`--param` で
差し替えた出力が既定とバイト単位で違うことを確認した。

---

## ワークスペース・ドッキング・ウィンドウ

`crates/ravel-dock/`（描画）、`crates/ravel-app/src/{window_host,title_bar,
layout_persist,workspace_layouts}.rs`（配線）、`crates/ravel-ui/src/{layout,
layout_doc,preset,shell}.rs`（モデル）

**ステータス**: `M3-responsiveness/free-pane-docking.md`（DOCK-1〜10）完了。
gpui-component の `DockArea` 依存は撤去済み（`gpui_component::dock` への参照は
ワークスペースに 1 つも無い）。設計意図は
[`specifications/ui/workspaces.md`](specifications/ui/workspaces.md)。

| 項目 | 状態 | 備考 |
|------|------|------|
| N ウィンドウ × レイアウトツリー | ✅ | 全ウィンドウが同じホスト（`WindowHost`）。メインは `windows[0]`。論理 `WindowId` ↔ GPUI ハンドルは `WindowRegistry`（Global）1 箇所 |
| 同一パネルの多重インスタンス | ✅ | 全 17 種。タブ 1 枚 = `PanelInstance`。ビューは `PanelInstanceId` キーのレジストリ（`PanelViews`）がキャッシュ |
| 裏のタブでは更新を遅らせる | ✅ | 各エリアの手前のタブを `WindowHost::show_tree` が `panels::VisiblePanels`（Global。**書き手はここ 1 箇所**）へ置き、ドキュメントを鏡にする 5 パネル（Properties / Timeline / Outliner / MediaBin / NodeEditor）が読む。裏にいる間は sync 関数を呼ばず、**`MirrorEpoch` も記録しない** — 飛ばした更新が借りとして残るので、表に戻った瞬間の 1 回で追いつく（`panels::on_became_visible`）。エンティティは破棄しないのでスクロール位置・展開状態・進行中のジェスチャーは残る。5 パネルすべてを裏に置いたドラッグ 10 move で sync 合計 **40 → 0 回**、Properties を裏に置いた再生 30 フレームで **30 → 0 回**（`tests/panel_rebuild_gate.rs`、数字は `docs/dev/perf-baseline.md`）。**Viewer は対象外** — 裏でも評価要求を出し続けないと再生とキャッシュの先読みが止まる。スコープ 4 種はまだドキュメントを鏡にしていないので対象外 |
| 4 プリセットの表示と切替 | ✅ | `Cmd+F1`〜`F4` と Workspace メニュー。メインウィンドウのツリーだけを差し替え、分離ウィンドウは触らない |
| View トグル（既定スロット挿入） | ✅ | ツリーに無いパネルは `PanelKind::default_slot()` へ挿入。アクティブプリセットに依存しない |
| タブ切替・タブ D&D | ✅ | エリア端 1/4 = 分割、中央 = 合流、タブバーの帯 = 合流。ドロップ先はアクセント色でハイライト、結果が変わらないドロップは無効（カーソルが `OperationNotAllowed`）。4px でクリックとドラッグを分ける。Escape とボタン喪失でキャンセル |
| タブのウィンドウ間ドラッグ | ✅ | ウィンドウ外で離すと、カーソル下のワークスペースウィンドウへ移動（そのウィンドウの最初のエリアに合流）、無ければ新しい分離ウィンドウ。重なりは論理 ID の大きい方を優先（GPUI は重ね順を公開していない） |
| エリアメニュー（⋮） | ✅ | Split Right / Split Down / Duplicate into Split / Close Area。前 2 つはタブ 1 枚のエリアでは無効化 |
| スプリッタドラッグ | ✅ | 当たり幅 5px / 線 1px、比は `[0.05, 0.95]`。ドラッグ中はプレビュー、離したときに 1 回だけモデルへ書き戻す |
| 空エリアの畳み込み | ✅ | 空になったエリアは消え親 `Split` が畳まれる。最後のエリアが消えた分離ウィンドウは閉じる。メインの最後のタブは動かせない |
| detach / reattach | ✅ | View メニュー ▸ パネルを切り離す、または `Cmd+Shift+D`（フォーカス中インスタンス → 新ウィンドウ。**Timeline に focus があるあいだ chord はレイヤー分割に覆われる**ので、そのときはメニューから）/ `Cmd+Shift+R`（フォーカス窓の全パネル → メイン、ID 保持で既定スロットへ）。**`Cmd+Shift+D` の直後の `Cmd+Shift+R` は無効**（開いた窓の中のパネルがフォーカスを取っていないため。1 度クリックすれば動く） |
| 分離ウィンドウのクローズ | ✅ | クローズボタン = インスタンス破棄（メインへ自動で戻らない）。必ず `AppShell::close_window` を通るのでハンドル表と食い違わない（`MED-APP-01`） |
| 共通 TitleBar | ✅ | `RavelTitleBar` が全ウィンドウ。中央ラベル（メイン = プロジェクト名、分離 = パネル名 / 「N 個のパネル」）+ 窓種別スロット。中央寄せ補正はこの 1 箇所。**非 macOS は実機未検証** |
| アプリメニュー | ✅ | 出所は headless の `MenuBar` 1 つ。`workspace::install_menus` が唯一の出口で、macOS の OS メニューバー（`cx.set_menus`）と、**非 macOS でメインウィンドウのタイトルバーに出る `gpui_component::menu::AppMenuBar`**（`GlobalState` のスナップショット + `reload`）へ同じ `build_menus` を配る（`App::set_menus` を実装しているのは macOS だけ）。プラットフォーム分岐は `title_bar::render_main_title_bar` の `cfg!` 1 箇所。合成アプリメニュー（About / Services / 終了）はスナップショット側で落とす（終了はファイル、About はヘルプに既にある）。分離ウィンドウには出さない。**Windows / Linux は実機未検証** |
| 自前バーのキーボード操作 | 🔲 | 開閉とホバーでのトップレベル切替、メニュー内の上下移動は動く。**左右キーでのトップレベル移動は不可**（`assets/keybindings/default.toml` の `Left` / `Right` = 1 フレーム送りが `PopupMenu` コンテキストより後に登録され勝つ。ポップアップが開いている間の全ワークスペースショートカットに共通の既存問題）。**Escape で閉じない**のはパネルの `…` メニューなど既存の `PopupMenu` でも同じで、このバー固有ではない。閉じるにはクリック外しか項目選択 |
| AlwaysOnTop | ✅ | 分離ウィンドウのピンで実行時トグル、ウィンドウごとに独立。`WindowLayout.always_on_top` が正で、開くときにも適用（再起動後も固定のまま） |
| メイン窓連動 | ✅ | クローズ追従、最小化追従（復帰後はメインがキーウィンドウ）。フォーカスは連動しない |
| 分離ウィンドウのダイアログ / 通知 | ✅ | 全ウィンドウが `Root::render_dialog_layer` / `render_notification_layer` を置く |
| レイアウトの永続化 | ✅ | `<config>/ravel/layout.toml` に全ウィンドウのツリー・配置・AlwaysOnTop・名前付きレイアウトを保存。書き出しはコマンド 1 つごと（内容が変わったときだけ、バックグラウンド）と終了時。読めなければ既定レイアウトに倒す（`LOW-APP-14`） |
| 名前付きレイアウト | ✅ | Workspace ▸ Manage Layouts… で保存 / 適用 / 削除（`PresetLibrary::save_custom` への導線）。保存対象はメインウィンドウのツリーのみ |
| `.ravprj` 埋込 | ✅ | オプトイン（既定 OFF、トグルは Manage Layouts ダイアログ）。任意エントリ `workspace_layout.toml`。適用はセッション限定でアプリ既定を汚さない。埋込側にユーザーのプリセット集と埋込設定は書かない |
| ビュー状態のウィンドウ間移送 | 🔲 | detach 先は既定状態から始まり、分離窓内で作った状態は reattach で失われる（元の窓側の状態は保たれる）。GPUI のパネルフォーカス購読が窓に束縛されているため |
| ドラッグ中のタブのプレビュー | 🔲 | 運んでいるタブ自体は描かない（カーソルとドロップ先ハイライトのみ）。ウィンドウをまたぐドラッグでは落とすまで行き先が見えない |
| 新しい分離ウィンドウの位置 | 🔲 | 落とした位置ではなく画面中央 640×480 |
| Workspace メニューのプリセットチェック | 🔲 | チェックマーク自体は macOS の OS メニューにも自前バーにも出る（`convert_menu_item` が `MenuItem::checked` を立てる）。残る問題は**どれを指すか**で、手で組み替えても直前のビルトインを指したまま |
| ビューア専用全画面ウィンドウ / OCIO | 🔲 | REQ-UI-009 の残項目。全ウィンドウ同型モデルの上に載る後続機能 |

---

## 起動スプラッシュ

`crates/ravel-app/src/splash.rs`（ウィンドウとステージ）、
`crates/ravel-app/src/main.rs` の `bootstrap`（段の実行）、
`assets/splash/splash@2x.png`（意匠）

メインウィンドウが出るまでのディスク読み込みを覆い、いまどの段を走っているかを
1 行で出す。**意匠はアプリが描かない** — ロゴロックアップ・タグライン・
著作権表記は 1680×1092 の PNG（論理 840×546 の 2 倍）に焼き込み済みで、
アプリが載せるのはバージョン行と進捗行の 2 行だけ。テーマに依存しない
固定の白地なので、テーマ読み込み前に開ける。

| 項目 | 状態 | 備考 |
|------|------|------|
| スプラッシュウィンドウ | ✅ | 840×546 固定、タイトルバー無し（`titlebar: None`）、中央配置、リサイズ・最小化・移動不可。プラットフォームが窓を拒んでも起動は続く（`splash::open` が `None` を返すだけ） |
| 進捗行 | ✅ | 段は `splash::StartupStage`（テーマ → 設定 → キーバインド → レイアウト）。`ALL` が `bootstrap` のループそのもので、ラベルは `[splash]` ロケール節 |
| バージョン行 | ✅ | `splash::version_line`（`CARGO_PKG_VERSION` から `v0.1.0`）。焼き込みの著作権表記のすぐ上 |
| 段ごとのフレーム | ✅ | 各段の前に `splash::stage_break`（バックグラウンドタイマ）でメインスレッドを返す。挟まないと全段が 1 フレームに収まり進捗行は一度も描かれない。最低表示時間は 110ms |
| メインへの受け渡し | ✅ | `splash::hand_off_to_main` が「メインを開く → スプラッシュを閉じる」の順を 1 箇所で持つ。`QuitMode::LastWindowClosed` なので逆順は起動即終了になる。`open_main` が失敗した場合もスプラッシュを閉じてから `cx.quit()` |
| 非 macOS | 🔲 | **実機未検証**。`titlebar: None` の意味はプラットフォームで違う（macOS では traffic light とリサイズマスクも落ちる）。Linux の `window_decorations` は既定のまま |
| 進捗の粒度 | 🔲 | 段は 4 つで、段の中の進み具合は出さない。レイアウト復元が長いプロジェクトでも「ワークスペースを復元中…」のまま |

---

## その他パネル

| パネル | 状態 | 備考 |
|--------|------|------|
| MediaBin | ✅ | プロジェクトのメディアアセット一覧（media-import 計画 単位 4）。種別フィルタ（全て / 映像 / 静止画 / 音声）と名前検索、サムネイル（単位 5 の `ThumbnailCache`、生成前・失敗時は種別アイコン）、オフライン表示。選択は `MediaSelection` Global で Properties が `PropertiesTarget::MediaAsset` に追従（メタデータ表示・パス編集・Relink は単位 6。Properties パネルの表を参照）。行の操作: ダブルクリック / 右クリックで「レイヤーとして追加」（再生ヘッド位置）、Timeline / Viewer へのドラッグでレイヤー化（Timeline はポインタ位置のフレーム、Viewer は再生ヘッド。複数素材でも 1 undo）「素材からコンポジションを作成」（素材の解像度・fps・長さ）「名前を変更」（行内インライン編集。Enter / フォーカス外れで確定、Escape で取り消し、空文字は不採用、前後の空白は落とす。1 ジェスチャ = 1 undo）「プロジェクトから削除」（使用中なら参照コンプ・レイヤー名つきで確認）。行のラベルと素材から作るレイヤー名は `MediaAssetEntry::name`（改名できる表示名。参照は `AssetId` なので改名で切れない、`AID-3`）で、パスのファイル名は名前が空のときだけのフォールバック。`Relink…` は Properties のファイルセクションのボタン（単位 6） |
| Outliner | ✅ | Composition → Layer → Node の3階層ツリー、選択連動、active 切替、Unused グループ（単位 3）+ コンプの作成・複写・削除・設定（単位 4、Composition メニュー / ヘッダーボタン / 行の右クリック）。レイヤー操作（単位 5、D&D 並べ替え / 右クリックの Rename・Duplicate・Delete。ドラッグ中は `ResizeUpDown`）。複数選択（単位 6、Shift 範囲 / Cmd トグル、Duplicate・Delete は選択全体に 1 undo）。アクティブコンプ行の右クリックに「レイヤーを追加」サブメニュー（組み込みテンプレート 6 種。`LayerAdd*` Action を dispatch するので Layer メニューと同一経路）。オフラインのメディアを参照するレイヤー行には警告アイコン（単位 7、`OutlinerRow::offline`。判定は Timeline と共有の `media_bin::layer_is_offline`、ツールチップは `media_bin.offline`）。コンプ行とノード行には出さない — 印は再リンクの対象であるレイヤーに付ける。検索・フィルタ欄と親子付け替え D&D は非対象 |
| Render Queue | ✅ | 書き出しジョブ一覧（`render-export-plan.md` 単位 5）。行は投入時点で出て「待機中」から始まり、ワーカーのイベントで 進捗バー・n / m フレーム・状態語が動く。中止ボタンは待機中・実行中の行だけに出し、フレーム境界で止めて書きかけの出力を消す。失敗行は `RenderError` の診断を下に出す。「完了分を消す」は終わった行だけを畳む。**キューはパネルではなくセッションが持つ**ので、パネルを閉じてもレンダリングは続き、開き直すと走っているジョブが見える |
| アトリビュートスプレッドシート | ✅ | 選択ノードが評価したジオメトリの属性表（`M5-ux/attribute-spreadsheet.md` 単位 3）。ドメインタブ（ポイント / プリミティブ / インスタンス / ディテール）に要素数が出て、0 要素のタブは押せない。列は要素番号（左端固定）→ 標準属性 → 名前順の残り、値は型別書式（F32 は有効数字 4 桁、非有限値は `NaN` / `inf` / `-inf` をそのまま表示）。行は `DataTable` の仮想スクロールなので上限を切っていない（実測: `scatter.grid` 1 万インスタンスを端から端までスクロールして CPU 約 40%／1 コア、コマ落ちなし）。表示対象は Properties と同じ `SelectedPropertiesTarget` の先頭ノードで、結果は Viewer の評価要求に相乗りしたスコープターゲット（`EvalResults`、キーは `(path, node)`）から読む。**read-only**。セル編集・統計表示・複数選択の同時表示・`instance_source` の中身は非対象。ソートと列並べ替えは未実装なので UI も出していない |
| Dopesheet | 🔲 | PlaceholderPanel |
| Histogram | 🔲 | PlaceholderPanel |
