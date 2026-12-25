# UI 実装状況

各パネルの実装済み挙動・描画要素・未実装項目を記録する。

**この文書が実装状況の正**。「こう動くべき」という設計意図は
[`docs/specifications/ui-spec.md`](specifications/ui-spec.md)（索引）と
`docs/specifications/ui/<view>.md` にある。両方に同じ表を持たせない。
各行は 1 行 400 バイト以内の要約で、挙動の細部は仕様側と該当する計画書にある。

## Node Graph Editor (`panels/node_editor.rs`)

**ステータス**: TASK-014〜017 Done / layer-network Phase 3 Done
（ネットワークコンテキスト化）/ node-discoverability（ロケール化・ホバー
Popover・検索パレット・種別アイコン）Done

### 描画要素

| 要素 | 状態 | 詳細 |
|------|------|------|
| グリッドドット背景 | ✅ | ズームに応じてスペーシング変動、spacing < 5px で非表示 |
| ノード矩形 | ✅ | 角丸 6px、テーマ背景色 + ボーダー、ヘッダーラベル |
| ノードラベル・説明のロケール化 | ✅ | ラベル / 説明 / パラメータ説明は `node.<type_key>.*` ロケールキーから解決（`register_builtins` の組み込み 142 型すべて en / ja あり）。キー欠落は `type_key` フォールバック、ユーザーリネームは常に優先。 |
| ノードヘッダーアイコン | ✅ | 種別ごとのアイコンをカテゴリ色でキャンバスに直接描画（`paint_svg`）。サイズは 8〜32px の 5 段階に量子化（アトラス保護）、6px 未満では省略。未登録型はカテゴリ既定にフォールバック（カテゴリも不明なら汎用 NodeGraph）。 |
| ポートドット | ✅ | 入力=左端、出力=右端、DataTypeId ごとの Hsla カラーとシルエット（FrameBuffer=角丸四角、Geometry=菱形、Field=三角、Scene=六角、他=円）。色に頼れない場合も型の族が読み分けられる |
| ポートラベル | ✅ | 入力名=左寄せ、出力名=右寄せ |
| パラメータ表示 | ✅ | key: value 形式、セパレータ線付き。View メニューの「パラメータ値を表示」（`CommandId::ViewToggleNodeParamValues`、既定のキーバインドは無い）で消せる（PGRP-5）。**単位はキャンバス全体**で、消すと行とセパレータが高さごと落ちてノードが縮む。 |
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
| コンテキストメニュー (ポート) | ✅ | ポート上で右クリック → Rename Port / Delete Port（network-interface-editing 計画 単位 4）。**項目はどのポートでも出し、編集できないポートでは無効化する**（固定ポート・通常ノードのポート・Subnet ノードのピン）。 |
| コンテキストメニュー (エッジスタイル切替) | ✅ | Edge Style → Bezier/Straight/Step |
| エッジスタイル描画 | ✅ | Bezier(S字), Straight(直線), Step(直角折れ線) + 各ヒットテスト。**設定に永続化される**（`settings.toml` の `[node_editor] edge_style`、既定 `bezier`）。 |
| ノードエディタのツールバー | ✅ | パンくずの下の 1 行（`build_toolbar`、Ravel の `Button` + トークン）: 流れの向き / エッジスタイル / 整列 / パラメータ値 / 全体表示。 |
| 上→下フローモード | ✅ | `CommandId::ViewToggleNodeFlowDirection`（View メニュー、既定キー無し）と右クリックメニュー「流れの向き」で切替。`settings.toml` の `[node_editor] flow_direction`（既定 `horizontal`、`.ravprj` 変更なし）。 |
| Copy/Paste (Cmd+C/V) | ✅ | ノード群+内部エッジをコピー、新IDでペースト |
| Duplicate (Cmd+D) | ✅ | 即時複製 (20,20) オフセット |
| ポート型フィルタリング | ✅ | 接続ドラッグ中に非互換ポートをスナップスキップ |
| 単一入力制約 | ✅ | 既存エッジを自動置換 |
| Fit View (F key) | ✅ | 全ノードが画面に収まるようズーム+パン |
| 自動整列 (L key) | ✅ | `CommandId::NodeAutoLayout`（`NodeEditor` キーコンテキストの `L`。パネル固有なのでユーザー再割り当ての対象外）。**選択が 2 個未満ならネットワーク全体**、2 個以上あればその集合だけを DAG の深さで層に分け、層は右へ、層の中は下へ並べる。 |
| Evaluator 連携 | ✅ | ProjectState の EvalService 経由（Document-aware、バックグラウンド） |
| ネットワークコンテキスト | ✅ | 所有パス（Comp/Layer/[Subnet...]）で 1 ネットワークを編集（REQ-LAYER-011）。`LayerSelection` を observe し、**レイヤー 1 つだけ選択中**のときそのネットワークを開く。 |
| サブネットへの潜り | ✅ | サブネットノードをダブルクリックで内部 Graph へ |
| Subnet ノードの追加 | ✅ | Add Node / パレットから作った Subnet が内部 `net.in` / `net.out` ペアを持ち、そのまま評価でき（既定の出力ピンは `frame`）ダブルクリックで潜れる。 |
| Collapse / Extract | ✅ | 選択ノード群を Subnet にまとめる / Subnet を展開する（network-interface-editing 計画 単位 6）。コンテキストメニュー（対象は選択、無ければ右クリック先）と `CommandId::{NodeCollapseToSubnet, NodeExtractSubnet}`（Action 経路は選択に対して働く。既定のキーバインドは無し）。 |
| パンくずバー | ✅ | Comp / Layer / Subnet... を表示、クリックで任意の深さへ戻る |
| synthetic ノード非表示 | ✅ | `NodeMetadata.synthetic` を描画・ヒットテスト両方でフィルタ |
| ノード処理時間表示 | ✅ | ノード下に評価時間（例 12ms）。8ms 以上で黄、33ms 以上で赤 |
| ポインタフィードバック | ✅ | ポート / 空白=`Crosshair`、ノード=`OpenHand`、エッジ=`PointingHand`。接続スナップ時は `DragLink`、移動 / パン中は `ClosedHand` |
| ノード検索パレット | ✅ | Tab（トグル、最後にキャンバス上にあったポインタ位置。一度も乗っていない / キャンバスが縮んで外に出たときのみ中央）/ 空所ダブルクリック（カーソル位置）/ ワイヤーを空所にドロップ（接続可能な型のみ候補）。 |
| ホバー Popover | ✅ | ノード上に 500ms 滞留で詳細 Popover（gpui-component Popover 制御モード、フォーカスを奪わない、ゼロサイズ absolute wrapper アンカー）。ジェスチャー中（移動 / 接続 / 矩形選択 / パン）は抑制。 |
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
| `ravel-core/src/registry/` | NodeRegistry + NodeTemplate + builtin テンプレート（`register_builtins` が 142 型を登録） |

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
| パラメータグループ | ✅ | ノードのパラメータを**1 階層**のセクションに割る（PGRP-1〜PGRP-4）。宣言するのは**ノード型**（`NodeTemplate::param_groups`、グループ名 → キーの並び）なので `.ravprj` には何も入らない。 |
| パラメータグループの折り畳み | ✅ | 畳んだグループは `(type_key, group)` で `ui_state.json` に持つ（PGRP-3、ノードごとではなく**ノード型**なので選び直しても畳み直さない）。**既定は全展開**で 0 件ならエントリを書かない。 |
| ReadOnly フィールド | ✅ | key-value テキスト表示 (type, label, id) |
| ノード説明 (Node Info) | ✅ | ロケールの `node.<type_key>.description` を Node Info セクションに表示（無い型では出さない）。選択中ノードのアイコン表示は未実装（未計画） |
| Float/Int フィールド | ✅ | ラベル + ScrubInput（ドラッグスクラブ + クリックでテキスト編集）。テキスト編集中は外部からの値更新（再生）を保留し、入力した値は**編集を始めたフレーム**のキーに書く（触れずに閉じれば何も記録しない） |
| Vector フィールド | ✅ | `Channel2`〜`Channel4` パラメータを成分ごとの ScrubInput で表示・編集（ラベルの下に成分を並べ、幅が足りなければ折り返す）。 |
| Curve フィールド | ✅ | `ParameterValue::Curve`（`field.curve_remap` の `points`）が到達。折り畳み時はカーブのサムネイル、行クリックで直下にインラインエディタを展開。複数行を同時に展開でき、展開高さはハンドルドラッグで変更。 |
| Ramp フィールド | ✅ | `ParameterValue::Ramp`（`field.ramp` と `color.ramp` の `stops`）が到達。折り畳み時はグラデーションの帯、行クリックで直下にインラインエディタを展開。**展開の状態と高さはカーブ行と同じ 1 つの仕組み**なので、カーブ行とランプ行を同時に開ける。 |
| Enum フィールド | ✅ | ラベル + 値表示 + Select ドロップダウン。**選択肢は保存値そのもの**（`Normal`、`2: pcm_s16le 44100 Hz 1 ch`）だが、データではなく状態を指す選択肢（Parent の `(none)` = `properties.value.none`）はロケールキーで発行され表示境界で翻訳される。 |
| Bool/String | ✅ | key-value テキスト表示 |
| Color | ✅ | Ravel の `ColorPicker`（`ravel-widgets/src/color_picker.rs`）のコンパクト表示で編集（`PropertyField::Color`）。 |
| Ports セクション | ✅ | **2 つの形がある。** ひとつは `net.in` / `net.out` 選択時の**編集リスト**（network-interface-editing 計画 単位 3）、もうひとつはテンプレートが出力ポートの候補集合を宣言するノード（`layer.info` の 17 候補、`comp.info` の 8 候補）。 |
| 公開パラメータセクション | ✅ | `CommandId::ProjectExposedParameters`（Cmd+Shift+K / コンポジションメニュー）で開くプロジェクト対象のみに表示（exposed-parameters 計画 EXPO-5）。1 行 1 宣言で、名前 Input・型と既定値の読み取り専用表示・説明 Input・上下移動・削除ボタン。 |
| メディアアセットセクション | ✅ | `PropertiesTarget::MediaAsset` のとき表示（media-import 計画 単位 6、`ravel-ui/src/properties/media_asset.rs`）。 |
| 式エディタ | ✅ | 式が付いた成分ごとに 1 行の式エディタ（`ravel-widgets::ExpressionEditor`: 構文の色分け、`Scope::parameter_context()` の語彙の補完ポップアップ、エラー位置の下線）を行の直下に展開。 |
| 空状態プレースホルダー | ✅ | ノード未選択時に表示 |

### インタラクション

| 操作 | 状態 | 詳細 |
|------|------|------|
| ノード選択連動 | ✅ | SelectedPropertiesTarget Global で自動切替 |
| レイヤー選択連動 | ✅ | Timeline / Outliner のレイヤー選択で Layer セクションを表示・編集（殻属性、Audio セクション）。複数選択は読み取り専用の Layers ターゲット。 |
| In カスタムパラメータ | ✅ | `custom.<name>` フィールドとして表示・編集（REQ-LAYER-002）。編集は In ノードのパラメータへ書き戻し |
| Bool 編集（レイヤー） | ✅ | solo/muted/locked/adjustment を Ravel 自前の `Checkbox`（`ravel-widgets/src/checkbox.rs`、`UIX-9`）で編集。14px の四角、未チェックは枠だけ、チェック済みは `primary` の面に `background` でマークを抜く。 |
| Parent（親レイヤー）の設定 | ✅ | Transform セクション先頭の Parent ドロップダウン（layer-shell-wiring 計画 単位 5、REQ-LAYER-001）。候補は同一コンプの他レイヤー + `(none)`。**自身と自身の子孫は列挙しない**ので UI から親子循環を作れない（評価側の停止保証は残っている）。 |
| Track Matte / Time Remap の設定 | ✅ | Compositing セクションの Track Matte（`(none)` + 同一コンプの他レイヤー）と Matte Type、Timing セクションの Time Remap スイッチ。1 操作 1 undo。**音声はタイムリマップしない**。 |
| スクラブでパラメータ変更 | ✅ | 感度=UI レンジ由来、clamp=hard レンジ。Shift=10x / Cmd=0.1x。NodeEditorHandle 経由の deferred direct call で Graph 更新。**式で駆動された成分はスクラブしても変わらない**（値の出どころは式なので、ドラッグ中に動いた表示は離すと戻る）。 |
| クリックでテキスト入力 | ✅ | Ravel の `Input`（`ravel-widgets`。テキスト編集の状態は `gpui_base::InputState` で、`ravel_widgets` が再エクスポートしている）。全選択で開始、Enter/blur で確定・clamp、パース不能は復元。IME 実機確認は未 (#41) |
| Select でパラメータ変更 | ✅ | Enum パラメータ (merge operation、`attribute.set` の `type` 等)。`type` の変更は `value` のアリティも変え、露出済みパラメータポートの型を追随させる（合わなくなったエッジは破棄。値・ポート・エッジで 1 undo）。 |
| ノードが決めるパラメータの行 | ✅ | レジストリが「このキーは別のパラメータの値によってノード自身が解決する」と宣言した行は read-only になり、**解決済みの値と解決した理由**を出す（`1920 ← auto`）。 |
| カスタムポートの編集 | ✅ | Ports セクションからの追加・改名・型変更・並び替え・削除。いずれも `NodeEditorHandle` 経由の deferred direct call → `commit_graph` で **1 操作 1 undo**（ポート・同名パラメータ・巻き添えのエッジが 1 スナップショット）。 |
| undo/redo | ✅ | Document 単位 undo（ProjectState）。**undo 単位=ジェスチャ**（スクラブ中の Change は undo を積まず、ドラッグ終了の Commit で 1 スナップショット） |
| キーフレームトグル (◆/◇) | ✅ | アニメート可能フィールド左のダイヤボタンで現在フレームにキー追加/削除（1 undo）。殻 Transform/Opacity/Audio Gain・custom.*（Float / Int）・ノード Float/Channel*/Int/String 対象。 |
| 式トグル (Σ) | ✅ | チャネルを持てるノードパラメータ（`Float` / `Channel` / `Channel2-4`）の左、キーフレーム ◇ の隣。押すと**定数の成分にだけ**式が付き、**その成分はいま表示されている値を数値リテラルとして持つ**ので絵は動かない。 |
| 式駆動パラメータの値表示 | ✅ | 式で駆動された行はコンプの設定から作った `EvalContext` で評価した値を出す（`fps` / `res.*` / `comp.*` を読む式のため）。ノードグラフのノード本体は評価コンテキストを持たないので、そこでは数値ではなく**ソース文字列**が出る |
| アニメーションチャネル保持 | ✅ | キーフレーム付きチャネルのスクラブは平坦化せず現在フレームにキー挿入/更新（殻・custom.*・ノードパラメータ共通） |
| カーブ点の編集 | ✅ | インライン展開したカーブエディタで点をドラッグ移動、空所ダブルクリックで追加、点のダブルクリックで削除、クリックで選択。**両端 2 点は x 固定（y のみ編集可）** — 両端はカーブの定義域そのもの。 |
| パラメータの公開トグル (□/■) | ✅ | ノードのパラメータ行左の四角ボタンで、そのパラメータをプロジェクトの公開パラメータ宣言にする（REQ-PROJ-006、1 undo）。 |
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
| `ravel-widgets/src/param_ramp_editor.rs` | ParamRampEditor（`RampParam` のインラインエディタ。ドラッグのクランプ規則は `param_curve_editor` と共有）。 |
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
| オフラインメディアの印 | ✅ | レイヤーのネットワーク（入れ子のサブネット含む）または殻の音声ソースがオフラインのアセットを参照している行に、名前と S/M/L の間に警告アイコンを出す（media-import 計画 単位 7）。ツールチップは MediaBin のバッジと同じ `media_bin.offline`。 |
| レイヤーバー | ✅ | 角丸 4px、start_frame/duration 反映、名前テキスト |
| プロパティ展開行 | ✅ | 殻の AnchorPoint/Position/Scale/Rotation/Opacity（AE の並び。音声を持つレイヤーは Gain も）+ キーフレームを持つネットワーク内パラメータ（In カスタム・サブネット露出含む、REQ-LAYER-004）。 |
| チャンネル行の値 | ✅ | 行の右端に再生ヘッド時点の値を出す（`ScrubInput`）。単位は Properties と同じでスケール・不透明度はパーセント、ネットワークパラメータは生値。式・ブレンド・ノード出力に駆動された成分には出さない |
| キーフレームダイヤ | ✅ | 行のキーをレイヤーローカル→Comp 時間へ変換して描画（`comp_frame_for_key`、in_frame 考慮）。選択中は描き分け。列挙は行種別に依らず `keyframes::row_key_frames` の 1 経路（`Keyframes` チャンネルと `StepCurve` の両方） |
| 再生ヘッド | ✅ | 赤色 2px 縦線 |
| コンポ終端の帯 | ✅ | Duration の外をルーラーとレーンで落とす（背景ウォッシュ + tint + 終端 1px 線）。ズームは終端で止めない。グラフモードには敷かない |
| グラフモードのカーブ描画 | ✅ | 選択チャンネルの `KeyframeCurve` を整数フレームでサンプリングした折れ線（ベジエ評価は `KeyframeCurve::sample` の 1 経路）。 |
| BPM グリッド | ✅ | フレームグリッドと独立で同時表示。拍 = `offset + n × (fps × 60 / BPM)` をフレームに丸めずに描く。間隔 4px 未満なら描かない。テンポは 1〜999 に丸め込み。状態は `ui_state.json`（`BpmGrid`）で、保存したプロジェクトに残る |
| ループ範囲 | ✅ | コンポジション単位のイン / アウト（`B` / `N` / `Alt+B`、ルーラーの `Alt`+ドラッグ）。ルーラーに帯を描き、終了点を再生してから折り返す。範囲外へのシークでループが外れる。音声はミキサーの読み出し位置を折り返すので折り返しで途切れない。 |
| キャッシュ帯 | ✅ | ルーラー下端に 3px の緑の帯で、出力段フレームキャッシュが持つフレームを描く（`CACHE-6`）。範囲は `cached_ranges(comp, &EvalContext)` そのままで、**ビューアが次に投げる文脈と同じ**もの（解像度・精度・品質・fps・コンプ解像度の全軸）で引く。 |
| タイムコード表示 | ✅ | ヘッダー左上コーナーに M:SS:FF（再生ヘッド位置、固定幅表示） |
| 選択ハイライト | ✅ | レイヤーヘッダー背景色変更 |

### インタラクション

| 操作 | 状態 | 詳細 |
|------|------|------|
| 再生ヘッド移動 (ルーラークリック) | ✅ | クリック位置のフレームに移動 + PlaybackClock を seek |
| 再生ヘッドスクラブ (ルーラードラッグ) | ✅ | ドラッグで連続追従 + PlaybackClock を seek（再生位置・評価フレームに反映） |
| キーフレームへのスナップ | ✅ | ルーラーの押下・ドラッグ中に `Shift` を押していると、**画面に出ているキーフレーム**へ 8px のピクセル半径で吸着する（ズームに依らず同じ操作感）。 |
| 水平スクロール | ✅ | マウスホイール dx、scroll_offset 更新 |
| 垂直スクロール | ✅ | レイヤーリスト領域 overflow_y_scroll |
| ズーム (Cmd/Ctrl+スクロール) | ✅ | カーソル位置アンカー、pixels_per_frame [0.1, 50.0] |
| 値ズーム (Cmd/Ctrl+Shift+スクロール) | ✅ | グラフモードのみ。ポインタ下の値をアンカーに表示範囲を固定（`CurveValueRange`、Properties のカーブエディタと同じ型）。Fit でデータ追従へ戻り、追従中の Fit ボタンは無効 |
| レイヤー選択 (ヘッダー/バークリック) | ✅ | `LayerSelection` Global へ書き込み → Properties / ノードエディタが observe。Shift で範囲選択、Cmd（platform 修飾）でトグル（REQ-UI-013 単位 6、修飾クリックはバー移動・並べ替えを開始しない）。選択中の全レイヤーをハイライト。 |
| ネットワークを開く | ✅ | レイヤーを 1 つ選択するとノードエディタが `LayerSelection` を observe して開く。ダブルクリック（ヘッダー/バー）は加えてビューを fit する。0 個・複数個選択時は閉じた状態 |
| レイヤー展開 (▶/▼) | ✅ | プロパティグループ・チャンネル行の開閉 |
| プロパティ行の絞り込み | ✅ | AE の reveal 一式（`U` / `A` / `P` / `S` / `R` / `T` / `L`、`Alt+U` = 変更済み、`Alt+E` = 式を持つ行）。**修飾なしは置換、`Shift` 併用は追加**、同じキーの二度目で全表示に戻る。 |
| Solo/Mute/Lock トグル | ✅ | Document 更新（solo/mute は Structural 再評価） |
| レイヤー作成 | ✅ | Layer メニュー（Solid/Shape/Video/Audio/Null/Adjustment、テンプレートから生成）。**Adjustment は `source → frame` の素通し**で作り、間にエフェクトノードを挟むと下のスタックに効く。 |
| レイヤー削除 | ✅ | Delete/Backspace（locked は保護）、Document undo で復元 |
| レイヤー複製 | ✅ | Cmd+D、または行の右クリック → Duplicate。複数選択なら選択全体を 1 undo で複製し、コピーは各元の直上に入る |
| Document/undo 統合 | ✅ | 追加・削除・並べ替え・トリム・移動すべて Document 単位 undo |
| レイヤーバードラッグ移動 | ✅ | バー本体ドラッグ = start_frame 移動、端 6px = in/out トリム。1 ジェスチャ = 1 undo。**移動もトリムも選択全体に効く**（`MED-APP-28`。ロック済みは対象外、トリムの制限はレイヤーごとに自分の表示区間で掛かる）。 |
| レイヤー並べ替え | ✅ | ヘッダー縦ドラッグ |
| ポインタフィードバック | ✅ | ルーラー / トリム端、バー、ロック、キー / グラフアンカー / 接線を既存ヒット境界で区別。ドラッグ中も操作別カーソルを維持 |
| キーフレーム選択・移動 | ✅ | ダイヤクリックで選択+ドラッグ移動（live apply、mouse-up で 1 undo）。空所クリックで選択解除。 |
| チャンネル値のスクラブ | ✅ | チャンネル行の値をドラッグして変更（Properties と同じ `ScrubInput` の挙動、クリックで数値入力、入力値は編集を始めた時点のレイヤーローカルフレームに書く）。**1 ジェスチャ 1 undo**（ドラッグ中は `apply_document`、終端で `commit_document`）。 |
| レイヤーの分割 | ✅ | `Cmd+Shift+D`（Timeline のキーコンテキスト。focus 中は `panel.detach` を覆う）。プレイヘッドで選択レイヤーを 2 枚に割り、後半は真上に入る。 |
| 始端 / 終端をプレイヘッドへ | ✅ | `[` / `]` で選択レイヤーを尺を変えずに動かす（`]` は半開区間の終端を合わせるので次を `[` で繋ぐと隙間ができない）。ロック済みは動かさない（判定は Document 側。パネルの鏡は 1 flush 遅れる）。選択全体で 1 undo |
| 始端 / 終端へ移動 | ✅ | `I` / `O` で選択の最も早い始端 / 最も遅い終端へプレイヘッドを飛ばす。Document を触らないので undo に積まず、進行中の値スクラブも止めない |
| キーフレーム追加 | ✅ | チャンネル行の空所ダブルクリックでそのフレームに追加（現在値、1 undo） |
| キーフレーム削除 | ✅ | ダイヤ選択中の Delete/Backspace はキーフレームのみ削除（未選択時は従来通りレイヤー削除）。locked 保護あり |
| 再生/停止連携 | ✅ | PlaybackController（Space/K/←/→、メニュー）が playhead を駆動。follow トグル（コーナーの F）で表示範囲がページ追従。停止の着地点は設定（`settings.toml` の `[playback] stop_returns_to_play_start`、既定 `false` = 従来どおりフレーム 0 へ巻き戻し）。 |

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
| FrameBuffer 表示 | ✅ | `ViewerFrame` Global 経由。**macOS は GPU テクスチャを GPUI の surface としてそのまま描き**（`ZC-2`〜`ZC-4`）、Linux / Windows も wgpu surface 経路（`ZC-7` / `ZC-8`）でフレームを CPU に降ろさず描く — いずれもリードバック 0 回。 |
| 表示変換（リニア → sRGB） | ✅ | 評価バッファはリニア光なので、リードバック前に GPU で 1 パス掛ける（`ravel_nodes::DisplayTransform`、`CM-7`）。**変換点はこの 1 箇所**で、CPU 側に画素ごとの色計算は無い。`scripts/lint-patterns.sh` の `raw-pixel-quantisation` が自前の量子化を禁じる。 |
| プレビュー解像度の選択 | ✅ | ツールバーのセレクトと `View ▸ プレビュー解像度を切り替え`（`Alt+R`）で フル / 1/2 / 1/4 を選ぶ（`VRES-2`、REQ-UI-004）。係数はコンプ解像度に掛かるので 1080p でも 8K でも意味が同じで、`Full` は等倍で結果を確認するための選択。 |
| チャンネル単独表示 | ✅ | ツールバーのセレクトとコマンド（`viewer.channel_*`、`Alt+Shift+P` / `R` / `G` / `B` / `A`）で RGB / R / G / B / アルファ / アルファマットを選ぶ（`INSP-2`、REQ-UI-004）。 |
| ピクセル値の読み取り | ✅ | ツールバーのボタンとコマンド（`viewer.pixel_readout` / `viewer.pixel_readout_format`、`Alt+Shift+I` / `Alt+Shift+F`）で、ポインタ位置のコンプ座標とその点の RGBA を画面左下に出す（`INSP-3`、REQ-UI-004）。 |
| 再生とキャッシュの状態表示 | ✅ | 画面右上に 1 行（`·` 区切り）で 「今見えている絵は真実ではない」だけを出す（`INSP-4`、REQ-UI-004）。 |
| root comp 常時評価 | ✅ | ProjectState が Document 変更・再生位置ごとに root comp 出力（殻コンパイル + Document-aware 評価）を要求（REQ-LAYER-007）。選択ノードの単独プレビューは不採用（ユーザー判断で削除） |
| Geometry 自動ラスタライズ | ✅ | 評価ワーカーの `GpuEvalHooks::finalize` で CPU reference により rasterize（GPU texture Viewer は後続） |
| 画像インスタンスの描画 | ✅ | `geometry.from_image` で包んだ FrameBuffer を `scatter.*` / `geometry.repeat` などで並べた結果が Viewer に出る。CPU 参照経路と GPU 経路の両方が描き、`source_index` でコピーごとに別の画像を選べる。 |
| コンプ背景と透過確認 | ✅ | `Composition.background_color` は `comp.background` として評価結果へ合成。表示下地をコンプ背景 / 固定セルのチェッカーボード / 黒単色からセッション内で切替 |
| 未選択時プレースホルダ | ✅ | `viewer.no_output` locale キー |
| 再生・スクラブ・タイム同期 | ✅ | PlaybackController が再生/シーク毎に ProjectState へ root comp 評価を要求（latest-wins、ドロップ数カウント）。 |
| GPU テクスチャ共有（ゼロコピー） | ⚠️ | **macOS / Linux / Windows で実装済み**（`ZC-2`〜`ZC-5`、`ZC-7`、`ZC-8`）。macOS は Metal、Linux / Windows は wgpu の出力テクスチャを surface としてそのまま描き、完了通知の後にプールへ返す。Windows は Ravel が GPUI の wgpu/DX12 renderer feature を有効化する。可否はセッション全体で 1 つ（マルチ GPU 環境で別 GPU 上の分離窓を開くとメイン窓を含めセッション全体が CPU フレームへフォールバックする）。 |
| ツールバー（選択/ペン等） | ✅ | 選択 / ペン / 矩形 / 楕円 / 多角形 / 星形 / ハンド / ズーム（`ToolState` Global、REQ-UI-011、`tool-system-plan.md`）。多角形 / 星形は押下点を中心にドラッグ距離を外半径として引く（`TOOLX-4`） |
| Hand / Zoom ツール | ✅ | Hand は左ドラッグでパン。**一時ハンド（`H` ホールド）と常時ハンド（ツールバー選択）は同じ経路**で、中ボタンドラッグ（どのツール中でも有効）と同じ 1 つの `PanDrag` を使う。Zoom はクリックで拡大 / `Alt`+クリックで縮小 / ドラッグで矩形ズーム。 |
| 矩形選択 | ✅ | **Select ツールで何も無い場所からドラッグ**すると矩形選択（`TOOLX-2`）。対象はクリック選択と同じ規約で、**ネットワークが開いていればそのノード、開いていなければアクティブコンプのレイヤー**。 |
| ヒット対象のフォールバック | ✅ | **掴めるものが無かったクリック**（矩形選択が始まった押下を距離 0 で離したとき）が、コンプの**他レイヤーの shape ノード**を上から順に探す（`TOOLX-3`、REQ-UI-011 の v1.5）。 |
| パスの点の挿入 / 削除 | ✅ | **ペンツールのときだけ**、選択中の `shape.custom_path` に対してセグメント上のクリックで点を挿入、既存点のクリックでその点を削除する（`TOOLX-3`）。 |
| 接線の対称連動と `Alt` 分離 | ✅ | 滑らかな点の接線をドラッグすると**反対側が鏡像で追従**し、**`Alt` ドラッグは片方だけ**動かす（`TOOLX-3`）。 |
| 選択 bbox とハンドル | ⚠️ | ノード選択（`CanvasSelection`）は評価済みジオメトリから bbox を描く。8 個の印は飾りのままで、ノードのサイズを書く操作は `ParamRole` のマニピュレータが担う。 |
| レイヤー殻のマニピュレータ | ✅ | **Select ツールで、ジオメトリを持つレイヤーを 1 枚だけ選んでいるとき**、`ShellManipulator` が殻 bbox に自前の 8 個のスケールハンドル（角は 2 軸、辺の中点は 1 軸）、角の周りに回転リング（描画・当たり判定とも 18px 固定）。 |
| 親子リンク線 | ✅ | 親を持つレイヤーを 1 枚選ぶと、子のアンカーから親のアンカーへ線を引く（OVL-7）。親の**設定**は Properties の Parent ドロップダウン（`SHELL-5`） |
| 複数レイヤーの同時ドラッグ | ✅ | レイヤー bbox の内側からドラッグで選択レイヤー全体を移動。`center` ベクタ再構築方式（REQ-UI-011）を全 target 分 1 つの Document に適用 → 1 undo。シェル変換が単位行列でないレイヤーは対象外 |
| ノードパラメータのマニピュレータ | ✅ | `ParamRole` は `Position` / `Size` の 2 種だけ。選択ノードの評価済みジオメトリにハンドルを出し、アニメーション付きでも現在のローカルフレームへ書く。接続で駆動されるパラメータにはハンドルを出さない。 |
| ジオメトリのアトリビュートオーバーレイ | ✅ | 評価済みジオメトリの bbox / points / instances / paths と属性の矢印・インデックス・グループを表示。矢印は実際の `Vec2` / `Vec3` / `Vec4` 属性から作り、picker で選ぶ。 |
| Field オーバーレイ | ✅ | 選択した field ノードを対象に、heatmap / 等値線 / ベクトル矢印を表示。等値線は marching squares ではなくセル解像度の階段。ツールバーから表示モード、カラーマップ、opacity を切り替える |
| モーションパス | ✅ | トグルは無く、Select ツールでレイヤーを 1 枚だけ選び、`position` に 2 個以上のキーがあるときに表示。サンプリングした折れ線とキー点を描き、キー点のドラッグはそのローカルキーフレームの両成分を書き換える。空間 Bezier は未実装 |
| ドラッグ中の吸着 | ✅ | レイヤー移動・シェイプ描画・殻のグリップが、コンプ枠の端と中心 / セーフエリア（表示中のみ）/ ユーザーガイド（表示中のみ）/ 動かしていないレイヤーの bbox の端と中心へ吸着する（`SNAP-1`、`SNAP-2`）。 |
| 定規とユーザーガイド | ✅ | キャンバス上端・左端の 16px の帯（既定は非表示、ツールバーのメニューで切替）。目盛りは 1-2-5 系列で、画面上の間隔が 6px 以上 15px 未満に収まるようズームに追従し、5 本ごとに長い目盛りを描く。**数値ラベルは無い**。 |
| ポインタフィードバック | ✅ | 描画、選択本体、パスアンカー / 接線、ペン閉路位置、**殻のスケール（4 方向の `Resize*`）/ 回転 / アンカー**、定規の帯とガイド線（`ResizeLeftRight` / `ResizeUpDown`）を区別。 |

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
| メディアインポート | ✅ | File ▸ Import…（`CommandId::FileImport`、Cmd+I、複数選択）と OS からのファイル D&D（REQ-UI-010）。probe は background executor、成功分だけ `media_assets` に相対化して登録するだけで、レイヤーは作らない（配置は別操作）。バッチ全体で 1 undo。 |
| UI 状態の保存 | ✅ | `ui_state.json`（アクティブコンプ、Timeline の BPM グリッド、コンポジションごとのループ範囲、Properties で畳んだパラメータグループ、ノードエディタのパラメータ値表示、ビューアのプレビュー解像度係数）。 |
| ワークスペースレイアウトの埋込 | ✅ | 任意エントリ `workspace_layout.toml`。**オプトイン（既定 OFF）**で、OFF のときは書かれない（format_version 据え置き）。詳細は下の[ワークスペース節](#ワークスペースドッキングウィンドウ) |
| Document 全体の保存 | ✅ | manifest.json + document/main.ron（Composition・レイヤー・ネットワーク（subnet 入れ子含む）・キーフレーム・予約フィールド・media_assets、決定的 RON。メディアは相対 / 変数パスで記録、公開パラメータ宣言 `exposed_parameters` を含む、format v13）+ settings.toml。 |
| 設定の適用（3 層マージ、`user` 層は未実装） | 🟡 | 起動時に `default → global → project` を解決して `AppSettings` Global に載せ、**`locale`、`[appearance]`（テーマモード / ライト・ダークのテーマ）、`playback.frame_rate` を適用**。 |
| キーバインドのユーザー上書き | 🟡 | 起動時に `<config>/ravel/keybindings.toml` を既定アセットへ重ねる。同じコマンドを別 chord に割り当てると既定の chord は外れ、chord が既定と衝突すればユーザーが勝つ。 |
| マイグレーション | ✅ | v1→v2→…→v13 連鎖（`manifest.json` が起点）。v4 はメディアアセットを相対 / 変数パスで持ち（v3 の絶対 `PathBuf` はそのまま `Absolute` として読める）、`assets/refs.json` を廃止。 |
| サブグラフテンプレート (`*.ravtpl`) | 🟡 | 形式と読み書き API は入っている（`ravel-project::subgraph_template`。RON、`<config>/ravel/subgraph-templates/`、アトミック書き込み、読めないファイルは飛ばす）。 |
| ID カウンタ前進 | ✅ | ロード時に NodeId/EdgeId/CompId/LayerId カウンタをドキュメント最大 ID 超へ（REQ-LAYER-009） |
| ロード時のドリフト修復 | ✅ | 版印に紐づかない冪等な修復を 2 つ通す。**サブネットのピン**は内部 `net.in` / `net.out` から derive し直し（`sync_subnet_pins`）、**殻バインドの循環**は外して警告する（`Document::break_shell_bind_cycles`、scene-info-nodes 計画 単位 5）。 |
| undo 履歴 | ✅ | ロード/New は DocumentStore ごと差し替え（undo ステップにしない） |
| 未保存変更ガード | ✅ | 保存完了リビジョンで dirty 判定。New/Open/Quit/メインウィンドウ Close は Save / Discard / Cancel を確認し、Save 成功後だけ続行（保存中の再編集・失敗時は維持） |
| 自動保存・クラッシュ後の復元 | 🔲 | REQ-PROJ-002、別計画（ジャーナルは持たない: ADR-0002） |
| コンポジション管理 | ✅ | 表示対象は `ActiveComposition` Global に一元化済み（レイヤー選択は `LayerSelection` Global、不変条件 `LayerSelection.comp == ActiveComposition`）。`Document.root_comp` は「開いたとき最初に active になるコンプ」で UI 切替では書き換えない。 |

---

## 書き出し（File ▸ Export…）

**ステータス**: `render-export-plan.md` 単位 5 完了。CLI からの同じ書き出しは
[`dev/render-cli.md`](dev/render-cli.md)、設計意図は
[`specifications/ui/render-queue.md`](specifications/ui/render-queue.md)。

| 項目 | 状態 | 備考 |
|------|------|------|
| 書き出しダイアログ | ✅ | `File ▸ Export…`（`CommandId::FileExport`）。対象コンプ（音声の有無は選び直しに追随）・フレーム範囲（画面上は両端 inclusive）・形式・PNG ビット深度・出力ディレクトリ・接頭辞 / 接尾辞 / ゼロ詰め桁数・上書き・音声の有無。 |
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
| 裏のタブでは更新を遅らせる | ✅ | 各エリアの手前のタブを `WindowHost::show_tree` が `panels::VisiblePanels`（Global。**書き手はここ 1 箇所**）へ置き、ドキュメントを鏡にする 5 パネル（Properties / Timeline / Outliner / MediaBin / NodeEditor）が読む。 |
| 4 プリセットの表示と切替 | ✅ | `Cmd+F1`〜`F4` と Workspace メニュー。メインウィンドウのツリーだけを差し替え、分離ウィンドウは触らない |
| View トグル（既定スロット挿入） | ✅ | ツリーに無いパネルは `PanelKind::default_slot()` へ挿入。アクティブプリセットに依存しない |
| タブ切替・タブ D&D | ✅ | エリア端 1/4 = 分割、中央 = 合流、タブバーの帯 = 合流。ドロップ先はアクセント色でハイライト、結果が変わらないドロップは無効（カーソルが `OperationNotAllowed`）。4px でクリックとドラッグを分ける。Escape とボタン喪失でキャンセル |
| タブのウィンドウ間ドラッグ | ✅ | ウィンドウ外で離すと、カーソル下のワークスペースウィンドウへ移動（そのウィンドウの最初のエリアに合流）、無ければ新しい分離ウィンドウ。重なりは論理 ID の大きい方を優先（GPUI は重ね順を公開していない） |
| エリアメニュー（⋮） | ✅ | Split Right / Split Down / Duplicate into Split / Close Area。前 2 つはタブ 1 枚のエリアでは無効化 |
| スプリッタドラッグ | ✅ | 当たり幅 5px / 線 1px、比は `[0.05, 0.95]`。ドラッグ中はプレビュー、離したときに 1 回だけモデルへ書き戻す |
| 空エリアの畳み込み | ✅ | 空になったエリアは消え親 `Split` が畳まれる。最後のエリアが消えた分離ウィンドウは閉じる。メインの最後のタブは動かせない |
| detach / reattach | ✅ | View メニュー ▸ パネルを切り離す、または `Cmd+Shift+D`（フォーカス中インスタンス → 新ウィンドウ。**Timeline に focus があるあいだ chord はレイヤー分割に覆われる**ので、そのときはメニューから）。 |
| 分離ウィンドウのクローズ | ✅ | クローズボタン = インスタンス破棄（メインへ自動で戻らない）。必ず `AppShell::close_window` を通るのでハンドル表と食い違わない（`MED-APP-01`） |
| 共通 TitleBar | ✅ | `RavelTitleBar` が全ウィンドウ。中央ラベル（メイン = プロジェクト名、分離 = パネル名 / 「N 個のパネル」）+ 窓種別スロット。中央寄せ補正はこの 1 箇所。**非 macOS は実機未検証** |
| アプリメニュー | ✅ | 出所は headless の `MenuBar` 1 つ。`workspace::install_menus` が唯一の出口で、macOS の OS メニューバー（`cx.set_menus`）と、**非 macOS でメインウィンドウのタイトルバーに出る `gpui_component::menu::AppMenuBar`**（`GlobalState` のスナップショット + `reload`）。 |
| 自前バーのキーボード操作 | 🔲 | 開閉とホバーでのトップレベル切替。 |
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
| MediaBin | ✅ | プロジェクトのメディアアセット一覧（media-import 計画 単位 4）。種別フィルタ（全て / 映像 / 静止画 / 音声）と名前検索、サムネイル（単位 5 の `ThumbnailCache`、生成前・失敗時は種別アイコン）、オフライン表示。 |
| Outliner | ✅ | Composition → Layer → Node の3階層ツリー、選択連動、active 切替、Unused グループ（単位 3）+ コンプの作成・複写・削除・設定（単位 4、Composition メニュー / ヘッダーボタン / 行の右クリック）。 |
| Render Queue | ✅ | 書き出しジョブ一覧（`render-export-plan.md` 単位 5）。行は投入時点で出て「待機中」から始まり、ワーカーのイベントで 進捗バー・n / m フレーム・状態語が動く。中止ボタンは待機中・実行中の行だけに出し、フレーム境界で止めて書きかけの出力を消す。 |
| アトリビュートスプレッドシート | ✅ | 選択ノードが評価したジオメトリの属性表（`M5-ux/attribute-spreadsheet.md` 単位 3）。ドメインタブ（ポイント / プリミティブ / インスタンス / ディテール）に要素数が出て、0 要素のタブは押せない。 |
| Dopesheet | 🔲 | PlaceholderPanel |
| Histogram | 🔲 | PlaceholderPanel |
