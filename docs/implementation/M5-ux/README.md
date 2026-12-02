# M5: 使い勝手

状態: 進行中。吸収するフェーズ: フェーズ UX / E。ワークフロー貫通の UX、ノードグラフの可読性、Viewer の検査とオーバーレイ、コンポーネント層。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M5-ux/workflow-ux.md`](workflow-ux.md)
- [`M5-ux/node-graph-readability.md`](node-graph-readability.md)
- [`M5-ux/wrangle.md`](wrangle.md)
- [`M5-ux/viewer-scopes.md`](viewer-scopes.md)
- [`M5-ux/align-panel.md`](align-panel.md)
- [`M5-ux/properties-parameter-editors.md`](properties-parameter-editors.md)
- [`M5-ux/panel-placement.md`](panel-placement.md)
- [`M5-ux/remix-icon-migration.md`](remix-icon-migration.md)
- [`docs/handoff/2026-08-08-hands-on-findings.md`](../../handoff/2026-08-08-hands-on-findings.md)

`docs/handoff/2026-08-08-hands-on-findings.md` は計画でなく引き継ぎで、`M5-ux/panel-placement.md` は置き換え済み（由来として残る）。

## シーン情報ノード（REQ-LAYER-002 / 005）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| INFO-1 | `InvalidationHint::Shell`（挙動不変で経路を通す）。判定は `ravel-ui` の `invalidation.rs` 1 箇所、3 パネルが共有 | REQ-LAYER-002 | — | ✅ | #558 |
| INFO-2 | `layer.info`（殻を読むだけで対象ネットワークは評価しない。候補ポートは `with_output_options` で宣言） | REQ-LAYER-002 | INFO-1 ✅, NETIF-2 ✅ | ✅ | #560 |
| INFO-3 | `comp.info`（他コンプも指せる。走査がリーダーの `comp` を解決する） | REQ-LAYER-002 | INFO-1 ✅ | ✅ | #562 |
| INFO-4 | 情報ノードのポート選択 UI（候補チェックリスト。分岐は `output_options` が空かどうかで、`type_key` の match は無い） | REQ-LAYER-002 | INFO-2 ✅, NETIF-3 ✅ | ✅ | #564 |
| INFO-5 | 殻バインドを含む循環検出（検出は exact / inexact を問わず報告、ロード時の修復は exact な循環のみ） | REQ-LAYER-002 | INFO-2 ✅ | ✅ | #566 |
| INFO-6 | レジストリ / ロケール / 文書（ポート名のロケールは**入れない**判断を `add-locale.md` に記録） | REQ-LAYER-002 | INFO-2〜5 ✅ | ✅ | #568 |

殻の transform / 時間配置編集は `INFO-1`（#558）まで `InvalidationHint::None`
（`panels/properties.rs:839-842`）。情報ノードは殻フィールドをグラフの入力に
するので、INFO-1 が無いと参照側が古い値のままになる。

## スコープ 4 種（波形 / ベクトル / ヒストグラム / パレード）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| MON-1 | リニアフレームの要求を数える（読み取りとスコープで 1 本のコピーを共有） | — | — | 🟡 | — |
> **スコープ 4 種は 2026-08-25 のユーザー判断で後回し**（作るコストの割に
> 入れるものがない）。`MON-1` は依存が無く技術的には着手可能だが、
> **上の「今すぐ着手できるもの」には載せていない** — 依存が解けていることと
> 「今やるべきこと」は別。再開はユーザーの指示で。
| MON-2 | 要約の計算（ヘッドレス、サンプル数上限つき） | — | MON-1 | ⬜ | — |
| MON-3 | ヒストグラムパネル（要約の共有経路をここで通す） | — | MON-2 | ⬜ | — |
| MON-4 | 波形モニタ | — | MON-2 | ⬜ | — |
| MON-5 | パレード（MON-4 の描画を 3 チャンネル分） | — | MON-4 | ⬜ | — |
| MON-6 | ベクトルスコープ | — | MON-2 | ⬜ | — |
| MON-7 | 受入条件と文書（REQ-UI-004 の 4 項目） | — | MON-3〜MON-6 | ⬜ | — |

トグルとレイアウトは既にある（`PanelKind` の 4 種、`Alt+6`、`color.toml`）。
足りないのは中身だけ。OCIO（REQ-UI-004 の「反映」）は本計画の非対象で、
色管理の計画ができてから単位を足す。

## Viewer のプレビュー解像度

計画: [`M5-ux/viewer-preview-resolution.md`](viewer-preview-resolution.md)
（**完了** — 2026-08-24）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| VRES-1 | 係数モデルと評価経路（`VIEWER_MAX_DIM` の撤去） | — | — | ✅ | #300 |
| VRES-2 | 係数の UI とコマンド | — | — | ✅ | #473 |
| VRES-3 | UI 状態の永続化（`ui_state.json`） | — | — | ✅ | #474 |
| VRES-4 | 適応解像度（入力中は落とす） | — | — | ✅ | #475 |
| VRES-5 | 文書更新と `REQ-UI-004` の受入条件 | — | — | ✅ | #476 |

隠し定数 `VIEWER_MAX_DIM = 1024` は `ViewerResolution`（`Full` / `Half` /
`Quarter`、既定 `Half`）に置き換わり、ツールバーのセレクトと `Alt+R`
（循環コマンド）で選べて `ui_state.json` に残る。操作中は 1 段落ちて
最後の入力から 120 ms で戻る。**係数ごとの実測は `docs/dev/perf-baseline.md` の
「プレビュー解像度の係数ごと」節**（1080p で `Full` 12.65 ms /
`Half` 3.74 ms / `Quarter` 1.85 ms）。実機確認済み。

## Viewer のスナップとガイド

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SNAP-1 | 既存要素へのスナップ（他レイヤー / コンプ枠 / セーフエリア）（#444。抑制キーは Alt ではなく Cmd / Ctrl、拘束修飾が効く経路では吸着しない） | — | OVL-1 | ✅ | — |
| SNAP-2 | 定規とユーザーガイド（`Composition` へ追加フィールド、format v8 据え置き）（#446。表示 / ロックはセッション状態、操作は `Select` 限定） | — | SNAP-1 | ✅ | — |
| SNAP-3 | ロケールと文書（#446） | — | SNAP-1, SNAP-2 | ✅ | — |

SNAP-2 は永続化を触ったが**追加フィールド + `serde(default)`** なので
format version もマイグレーションも増えていない（`Layer.audio` の前例）。

## Viewer ツールの拡張

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| TOOLX-1 | Hand / Zoom ツールの実装（MED-APP-15 closed、PR #484） | — | — | ✅ | — |
| TOOLX-2 | 矩形選択（PR #487） | — | OVL-1 | ✅ | — |
| TOOLX-3 | ヒット対象のフォールバックと点の挿入 / 削除 / ハンドル分離（PR #489） | — | — | ✅ | — |
| TOOLX-4 | polygon / star のドラッグ描画（PR #491） | — | — | ✅ | — |
| TOOLX-5 | ロケールと文書（ツールのラベルは TOOLX-1 / TOOLX-4 で入れたので、この単位は仕様書 / 要件 / 実装状況の散文だけ） | — | TOOLX-1〜4 ✅ | ✅ | — |

**この計画は閉じた**。TOOLX-1 は `MED-APP-15` を引き受ける単位で、
`M1-correctness/pointer-feedback.md` が見送った Hand / Zoom のカーソルもここで入った。
REQ-UI-011 が v2 に送った 3 項目（ピクセル精度のヒットテスト、殻変換が非恒等な
レイヤーでの編集、パスアニメーション）は**引受先を持たないまま**である。

## Viewer オーバーレイ機構とマニピュレータ

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVL-1 | オーバーレイ機構の抽出（挙動不変のリファクタ） | — | — | ✅ | #255 |
| OVL-2 | オーバーレイ用の評価要求（multi-target に相乗り）（#429。機構はドーマント — OVL-3 の前提を計画書に記載） | — | OVL-1, SHEET-1 | ✅ | — |
| OVL-3 | Geometry オーバーレイ + `shape_node_bounds` の廃止（#437。`MED-APP-21` を close、`EvalRequest` にスコープ付きターゲットを追加） | — | OVL-2 | ✅ | — |
| OVL-4 | Field オーバーレイ（#437） | — | OVL-2 | ✅ | — |
| OVL-5 | `ParamRole` とマニピュレータ（#435。`Position` / `Size` のみ — `Direction` / `Angle` は実装する単位が宣言と同時に足す） | — | OVL-1, VEC-5 | ✅ | — |
| OVL-7 | レイヤー殻のマニピュレータ（scale / rotation / anchor）+ HUD + 親子リンク線（#432） | — | OVL-1 | ✅ | — |
| OVL-8 | ジオメトリ属性の空間可視化（矢印 / index / group）（#439） | — | OVL-3 | ✅ | — |
| OVL-9 | モーションパス（軌跡表示 + キー位置のドラッグ。空間ベジェは持たない）（#439） | — | OVL-1, OVL-7 | ✅ | — |
| OVL-6 | ロケール / 文書（#441） | — | OVL-1〜5, OVL-7〜9 | ✅ | — |

OVL-2 は `EvalRequest` を触る 3 つ目の計画。独自経路は作らず
`M5-ux/attribute-spreadsheet.md` 単位 1 の multi-target 化に乗る。

OVL-7 は選択 bbox の 8 ハンドルを**初めて機能させる**単位（現状は描画だけで
スケール・回転のジェスチャーが存在しない）。`VEC-5` には依存しない — 殻は
最初から `[AnimationChannel; 2]`。`M1-correctness/pointer-feedback.md` が保留した
`Resize*` / 回転カーソルもこの単位で入る。

## Properties の複合パラメータエディタ

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PARAM-1 | `ParameterValue::Curve` と文字列からのマイグレーション（format v6） | — | — | ✅ | — |
| PARAM-2 | カーブエディタのインライン展開（アコーディオン） | — | PARAM-1 | ✅ | — |
| PARAM-3 | `ParameterValue::Ramp` と `field.ramp`（`STYLE-6` と同じ実装。#408 が `RampParam` と両方の完了条件を入れた） | — | PARAM-1, STYLE-6 | ✅ | — |
| PARAM-4 | グラデーションエディタのインライン展開（#414） | — | PARAM-3 | ✅ | — |
| PARAM-5 | カーブエディタの表示範囲を Timeline と共有（`widgets/curve_view.rs`。Timeline 側のホイール縦ズームは `MED-APP-17` に残る） | — | PARAM-2 | ✅ | — |
| PARAM-7 | `math.curve`（値ドメインの curve remap）（#404） | — | PARAM-2 | ✅ | — |
| PARAM-8 | `color.ramp`（値ドメインのカラーランプ。Blender ColorRamp 相当） | — | PARAM-4 | ✅ | #459 |
| PARAM-6 | ロケール / 文書 | — | PARAM-1〜5, PARAM-7〜8 | ⬜ | — |

`field.curve_remap` の制御点は `PARAM-1` で `ParameterValue::Curve` になり
（旧 `"0:0,1:1"` 文字列は `.ravprj` v5 → v6 で変換）、`PARAM-2` で
Properties のインラインカーブエディタ
（`crates/ravel-widgets/src/param_curve_editor.rs`）から編集できる。
Timeline の `crates/ravel-widgets/src/curve_editor.rs` とは座標変換と
評価関数を共有する（実装が分かれた理由は計画書 単位 2）。

**2 型に 6 つの消費者がいる**。カーブとランプがそれぞれ 3 ドメインに現れる。

|  | 値 | Field | Raster |
|---|---|---|---|---|---|
| Curve | `field.curve_remap`（実装済み） | — | トーンカーブ（FX-1） | `math.curve`（PARAM-7） | — |
| Ramp | `field.ramp`（STYLE-6） | — | グラデーション（FX-3） | `color.ramp`（PARAM-8） | — |

**FX-1 / FX-3 / STYLE-6 は PARAM-1 の型を使う。** 別表現を作ると
カーブ / ランプの表現とエディタがドメインごとに分裂する。

## UI コンポーネント層と UX 不変条件

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| UIX-0 | 不変条件 12 個を `.agents/rules/ux.md` に文書化し `ravel-review` に組み込み | — | — | ✅ | — |
| UIX-1 | **`ravel-widgets` の作成**と Ravel 独自テーマスキーマの定義。`ThemeConfig` の導出は `ravel-app`。配線しない | — | — | ✅ | — |
| UIX-2 | `ravel-widgets` に `gpui-base` を足し、既存 6189 行を移設 + `examples/gallery` | — | KIT-1 / UIX-1 | ✅ | — |
| UIX-3 | トークンの配線（`cx.theme()` → `cx.tokens()`）、色リテラルを **4 つの機能色パレット**に閉じ込め `colour-literal` lint で外を禁止（allow 4 行）、`param_curve_editor` / `param_ramp_editor` を `ravel-widgets` へ移設し `ravel-app/src/widgets/` を削除。**箇所数の記録**: 真のリテラルは 44（`hsla(` 38 + `rgb(0x` 6）で、うち階調は 8〜12。計画書の「24」も、私が実測と称した「62」も**色変換関数（`rgb_to_hsla(` 等 18 件）を数え込んだ誤り** | — | UIX-1 / UIX-2 | ✅ | — |
| UIX-4 | `Icon` / `Button` / `Tooltip` を `gpui-base` から自前で（4 状態 + Tab 順 + Enter / Space） | — | UIX-2 | ✅ | — |
| UIX-4b | **`Input`** と **`NumberInput`** を `gpui-base` に載せ替え、`scrub_input.rs` を移設。状態型（`InputState` / `InputEvent` / `Escape`）は **base からの再エクスポートなので import のパスだけ**（125 箇所）。`scrub_input`（AE 式の横ドラッグ）と `number_input`（増減ボタン）は**用途が違うので両方持つ** | — | UIX-4 ✅ | ✅ | — |
| UIX-5 | 行高を 2 段に統一（`row.compact` 20 / `row.default` 24）。**compact の `font_size` もここで決める** — `UIX-4b` で `.xsmall()` の `text_xs`(12px) が失われ、両段が `text.font_size`(14px) になった。20px の行に 14px は DCC の慣習より大きい。トークンが 1 つ増えるので `UIX-4b` では発明しなかった | — | UIX-3 | ✅ | — |
| UIX-6 | 不変条件 1〜4 の違反を潰す（`MED-APP-03` / `04` / `05` / `06` / `07` / `LOW-APP-02`）。**同じ規則の兄弟の腕も塞いだ** — `MoveKeyframe` / `GraphKeyframes` の「動いて戻った」ジェスチャ（`ux.md` が「名指しの 1 経路だけ直すと兄弟は壊れたまま」と言う形）。**残った隙間は `LOW-APP-29` / `LOW-APP-30` に切り出した**（デルタでは検出できない no-op。修正方針は押下時スナップショットと `drag_ended` 時点の文書の比較） | — | UIX-0 ✅ | ✅ | — |
| UIX-7 | 不変条件 5〜9 の違反を潰す。**2 PR に割った** — 局所の 3 件（`MED-UI-07` 狭い幅で Vector 行が到達不能 / `MED-APP-17` 効かない Fit ボタン = 縦ズーム未実装 / `MED-APP-08` identity の合わないサムネイルを捨てていない）と、不変条件 7 の 3 件（`MED-APP-19` / `MED-APP-20` / `MED-APP-44`。根は 1 つで、レジストリに「色かベクタか」の宣言が無いこと）。**`MED-APP-29` はこの単位では閉じない** — 2026-08-09 に `contextual-parameter-options-plan.md`（`CPO-1`〜`CPO-7`）へ移した票で、個票が「その単位が入った時点で閉じる」と言っている | — | UIX-0 ✅ | ✅ | — |
| UIX-8 | ユーザーテーマディレクトリ（`themes_dir()` を複数候補に、ユーザー側が勝つ、**watch を自前に持つ** — 借りた `watch_dir` は導出を挟めない、**`ravel.schema.json` の同梱**、書き方の文書）。**`RavelThemes` の陳腐化もここで閉じる** — `UIX-4` が入れた `register_ravel_themes` は起動時に 1 度しか挿さないので、テーマファイルを編集すると gpui-component 側だけ再読み込みされ、Ravel のトークンが古いまま残る（削除されたテーマの行も残る） | — | UIX-1 ✅ | ✅ | — |
| UIX-9 | 文書更新（`ui-impl-status.md` の古い 4 箇所、`gpui-ui-guide.md` の「部品を追加する」節 7 手順、**`docs/dev/add-widget.md` 新設**）と、**その手順で `Checkbox` を実際に足して確かめる**（完了条件が「手順書は使わないと腐る」なので実証が単位の半分）。`gpui_component::Checkbox` の借用 4 箇所を返却。**手順書の穴が 6 件出て直した** — うち 1 件は設計上の罠で、マークの色は計画書が「`background` で抜く」と名指ししているのに `readable_on(primary)` はライトパレットで `foreground` を選ぶ（黒 4.8:1 対 白 4.4:1）ため、導出に任せるとライトだけ黒いチェックになる | — | UIX-4〜UIX-8 ✅ | ✅ | — |
| UIX-11 | `color_picker` を自前で作る（2D 彩度面 + 色相帯 + A + hex、`pattern_slash` のスウォッチ）。**既存の undo の契約を壊さない** — 即時適用 + 静穏期間後に 1 段（`color_picker_gesture_commits_one_undo_step` が固定）。**矢印キーを所有するキー文脈もここ**（旧 `UIX-10`。`←`/`→` を取る要素が今 1 つも無く、文脈だけ作ると消費者の無い場になるので 2026-09-09 に畳んだ） | — | UIX-4b ✅ | ✅ | — |

**`UIX-0` / `UIX-1` は `KIT-1` と並行できる**（文書と型定義だけでパネルを
触らない）。`UIX-2` 以降は `gpui-base` がツリーに入るまで書けない。

`UIX-6` / `UIX-7` は**既存 issue を潰す単位**で、記述は `issues/` が正。
対応表は計画書の「UX の不変条件」節にある。

**2026-09-04 に書いた「エラー 4 個」は誤り**だった — 未解決 import が
残る間は型検査のエラーが 1 個も出ないため、名前解決段の数字を残差と
読んでいた。前送り後の実際の残差は `gpui-base` が 13、`gpui-component` が
38（しかも 38 は下限）。詳細は計画書の「`KIT-0` の実測」節。

## ワークフロー貫通の UX（`M5-ux/workflow-ux.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| UX-1 | 情報の所在表と往復候補の列挙 | — | — | 🟡 | — |
| UX-2 | シナリオ 2 本の台本と集計表 | — | UX-1 | ⬜ | — |
| UX-3 | 測定結果の取り込みと単位化 | — | UX-2（測定の実施） | ❓ | — |
| UX-4 | ノード検索を `type_key` でも引く | — | — | ✅ | #351 |
| UX-5 | Timeline のプロパティ行の絞り込み（AE の reveal 一式: U / P / S / R / T / A / L + Alt+U / Alt+E、Shift で追加） | — | — | ✅ | #355 |
| UX-6 | Timeline 上での値スクラブ | — | — | ✅ | #356 |
| UX-7 | プレイヘッド操作（キーへのスナップ、AE 相当のショートカット） | — | — | ✅ | #357 |
| UX-8 | 時間ルーラ（コンポ終端の可視化と BPM グリッド） | — | — | ✅ | #353 |
| UX-9 | ループ範囲とループ再生 | — | — | ✅ | #362 |
| UX-10 | 素材からレイヤーへの経路（自動配置の廃止 / ドラッグ / Outliner） | — | — | ✅ | #360 |
| UX-11 | 再生停止位置と起動時コンポの設定 2 つ | — | — | ✅ | #352 |
| UX-12 | ロケール / 文書（**各単位の PR が自分の分を運んだので新規作業なし**。ja/en のキー集合が一致し、Timeline / MediaBin / Outliner の仕様と `ui-impl-status.md` が追随済みであることを実測で確認） | — | UX-4〜11 ✅ | ✅ | — |

**`UX-4` 以降は `UX-1`〜`UX-3` に依存しない。** 測定は優先順位付けと
見落としの発見に使うもので、実装の前提条件ではない（計画書の決定事項）。

## ノードグラフの可読性（`M5-ux/node-graph-readability.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| NGR-1 | 自動整列の計算（ヘッドレス） | — | — | ✅ | #347 |
| NGR-2 | 整列コマンドと undo | — | NGR-1 | ✅ | #347 |
| NGR-3 | `SettingsLayer` の `node_editor` 節と `edge_style` の永続化 | — | — | ✅ | #347 |
| NGR-4 | 型によるエッジ配色 | — | — | 🟡 | — |
| NGR-5 | 上→下フローモード（描画・整列軸・`flow_direction`） | — | NGR-1, NGR-3 | ✅ | #637 |
| NGR-6 | Reroute ノード | — | — | 🟡 | — |
| NGR-7 | エッジへのドロップでノードを挟む | — | — | 🟡 | — |
| NGR-8 | ロケール / 文書 | — | NGR-2〜7 | ⬜ | — |
| NGR-9 | ノードエディタのツールバー（フロー方向・エッジスタイル・整列・パラメータ値表示・全体表示） | — | NGR-5 | ✅ | #637 |

**リリース前は `NGR-1`〜`NGR-3` だけ**、`NGR-4` 以降はリリース後
（`roadmap.md` のフェーズ UX）。

## インスタンスをピースとして配り分ける（`M5-ux/instance-pieces.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PIECE-1 | インスタンスをピースへ分解するコアの操作（#553） | — | — | ✅ | — |
| PIECE-2 | `scatter.*` のモードと既存の配り分け経路への接続（#553） | — | PIECE-1 | ✅ | — |
| PIECE-3 | ピースの属性を出力インスタンスへ写す（#553） | — | PIECE-2 | ✅ | — |
| PIECE-4 | ロケール / 文書（#553） | — | PIECE-1〜3 | ✅ | — |

`text.layout` を `scatter.*` に繋ぐとテキスト全体が各点にクローンされる。
配り分けの機構（`set_instance_sources` + `source_index` を `index % count` か
`hash(seed, index)` で振る）は**既にあり**、2 本以上のワイヤでしか起動しない
のが原因。1 本のソースが持つインスタンスをピースとして扱うモードを足す。
パラメータは **`piece_mode`**（`whole` 既定 / `instances`）で、`source_mode`
（配る順）とは別の軸。ピースは**インスタンスごと**（`sources()` は重複排除
されているので "aa" が潰れる）、ソースの `P` は捨てて `rot` / `scale` は
焼き込む、`instances` は全ワイヤを 1 本のピース列に平らにする。
**per-character 属性を出力へ写すのが眼目** — 写さないと配れてもスタガーが
掛けられない（`MOD-*` が読む属性）。既定は今の挙動なので既存プロジェクトは
1 つも動かない。

## bbox が測るものを 1 箇所にする（`M5-ux/geometry-drawn-bounds.md`）**完了**

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| BBOX-1 | コアの `drawn_bounds`（インスタンスの source を `InstanceTransform` で置いて測る） | — | — | ✅ | #547 |
| BBOX-2 | ストロークの張り出しをラスタライザと共有する（`stroke_reach` をコアへ） | — | BBOX-1 | ✅ | #547 |
| BBOX-3 | Viewer の `geometry_bounds` が委譲する。issue 2 件のクローズと文書 | — | BBOX-1, BBOX-2 | ✅ | #547 |

**bbox は「置かれた位置」しか測っていない**という 1 つの欠陥の症状が 4 つ。
`MED-APP-45`（画像インスタンスの矩形）/ `MED-CORE-11`（コアと Viewer で定義が
違う）/ `LOW-APP-33`（線幅）と、**`text.to_path` 前の Text の bbox が高さ 0 の
線になる**こと（実測: `"Ravel"` size 72 で Viewer が `(0, 0, 162.79, 0)`、真値は
`(6.62, -51.12, 173.66, 51.98)` ＝ `text.to_path` 出力と同値）。4 つ目は直す箇所が
`MED-APP-45` と同一行なので別起票しない。測る関数をコアに 1 つ置き、
`GeometricData::bounds()` と Viewer の両方がそれに委譲する。曲線はアンカーだけでは
測れない（制御点の凸包で測る — cubic はアンカーの外へ膨らむ）。`ops::bounds_center`
（散布のピボット）は**触らない** — ユーザーに見える挙動が動く。
**`LOW-APP-33` は半分だけ閉じた**: `stroke_width` **属性**由来の張り出しは入るが、
`rasterize` ノードパラメータの基底値はジオメトリから見えないので issue は open のまま
（筋は `M6-expression/style-attributes.md` に合流）。

## ノードの Transform セクション（`node-transform-section-plan.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| TFORM-1 | 宣言（`with_transform_section`）と共有適用（`processor_for_node` の 1 箇所でラップ） | — | — | ✅ | #555 |
| TFORM-2 | どのノードに宣言するか。Position ロールの衝突規則 | — | TFORM-1, `text.layout` の `position` | ✅ | #555 |
| TFORM-3 | Viewer のハンドルと Properties のフォルダ | — | TFORM-2 | ✅ | #555 |
| TFORM-4 | ロケール / 文書 / `REQ-UI-011` の更新 | — | TFORM-1〜3 | ✅ | #555 |

**きっかけは「ジオメトリ系ノードに `geometry.transform` をわざわざ挿すのがだるい。
それこそ Text とか」**。`REQ-UI-011` は暗黙のノード自動挿入を明示的に禁じている
（ノードグラフが正）ので、残る道は「ノードが自分で持つ」。`shape.*` と `scatter.*` は
`center` を持っていて掴めるが、**回す・縮めるには結局 transform ノードが要る**。
合成ノードは作らない（ノード id の導出に空きが無い / ネットワークにコンパイル段が
無い / 隠れたノードを増やさない）。適用の中身は `geometry.transform` の実装を
切り出して共有する（`ops::stroke_reach` を `rasterize` と `drawn_bounds` で
共有したのと同じ形）。`text.layout` の `position` は内在的な位置なので
**先に単独で入れる**（`feat/text-layout-position`）。

## Wrangle とユーザー定義パラメータ（`M5-ux/wrangle.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| WRG-1 | 式言語の複数文とローカル変数（`;` と代入） | — | — | 🟡 | — |
| WRG-2 | 属性への書き戻し（`@attr = …` の左辺） | — | WRG-1 | ⬜ | — |
| WRG-3 | `attribute.wrangle` ノード | — | WRG-2 | ⬜ | — |
| WRG-4 | spare parameter の機構（任意ノードのユーザー定義パラメータ） | — | — | ⬜ | — |
| WRG-5 | spare parameter の編集 UI | — | WRG-4 | ⬜ | — |
| WRG-6 | spare parameter を式から名前で引く | — | WRG-3, WRG-4 | ⬜ | — |
| WRG-7 | ロケール / 文書 | — | WRG-1〜6 | ⬜ | — |

**この計画書は丸ごとリリース後。** リリース前に要った前提の `HIGH-30` は
#346 で解消し、`WRG-4` の分岐（spare parameter が既存の露出モデルに乗るか）は
**案 A（2 段）で決着**した（2026-08-09）。着手条件は残っていない。

## 式エディタの補完とハイライト（`M5-ux/expression-editor-assist.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| EXED-1 | スパイク: `EditorState` を 1 行の式の欄にできるか・補完のキーを取れるか（失敗時の退路は利用者判断） | — | — | ✅ | #631 |
| EXED-2 | コア: エラー許容のトークン分類 `highlight_tokens` と `vocabulary(scope)`、MCP 語彙のドリフトテスト | — | — | ✅ | #631 |
| EXED-3 | `ravel-widgets` の式エディタとハイライト（gallery 登録） | — | EXED-1, EXED-2 | ✅ | #632 |
| EXED-4 | 補完ポップアップとキー処理 | — | EXED-3 | ✅ | #635 |
| EXED-5 | `Span` によるエラー位置の下線 | — | EXED-3 | ✅ | #635 |
| EXED-6 | Properties と `field.expression` への展開、補完のマウス操作、文書（`SHELL-6` が再利用） | — | EXED-4, EXED-5 | ✅ | #636 |

## Align パネル

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| ALIGN-1 | 整列・分布の計算（ヘッドレス） | — | — | 🟡 | — |
| ALIGN-2 | パネルと配線 | — | ALIGN-1, DOCK-8 | ⬜ | — |
| ALIGN-3 | 文書更新 | — | ALIGN-2 | ⬜ | — |

OPS-1（削除）と OPS-2（並べ替え）は group 規約と対になる。
group で絞れても消せない・並べ替えられないと group は半端に終わる。

**OPS-2 は MOD-5 より前に通すこと。** `index` は生成順固定なので、OPS-2 が
無いと stagger は「行優先で順に」しか出せず、MOD-5 のゴールデンテストが
stagger の実用性を示せない。OPS-2 は依存が無く MOD とも独立なので
MOD-1〜3 と並行できる。

## 属性スプレッドシート

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SHEET-1 | `EvalRequest` の複数ターゲット化（#302） | — | — | ✅ | — |
| SHEET-2 | 選択ノードの評価（#448。`SelectedGeometry` グローバルは作らず、既存の scoped ターゲット経路を非オーバーレイへ開いた） | — | SHEET-1 | ✅ | — |
| SHEET-3 | パネル本体（`DataTable`）（#450。ソートと列移動は実装せず — delegate の既定実装が空本体なので動かない UI になる） | — | SHEET-2, DOCK-8 | ✅ | — |
| SHEET-4 | 実機確認と文書更新（#450。1 万インスタンスのスクロールを実機で計測） | — | SHEET-3 | ✅ | — |

SHEET-1 と SIM-3 と OVL-2 は同じ型（`EvalRequest` / `EvalUpdate`）を触る。
**順序は SHEET-1 が先で決着した**（2026-08-06、#302）。複数ターゲット化が入った
ので、OVL-2 と SIM-3 は新しい形に**相乗りするだけ**になり、同じ概念が 3 回
実装される事態は消えた。`results` は `nodes` と同じ長さ・同じ順序で埋まり、
失敗したターゲットも `Err` としてスロットを保つ（位置引きが成り立つ）。

## Remix Icon への移行（`M5-ux/remix-icon-migration.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| ICON-1 | 全アイコンの見直しと Remix の対応表（line / fill の規則、独自グリフ、ライセンス）。表は利用者の承認で完了 | — | — | ✅ | — |
| ICON-2 | 表どおりに SVG・LICENSE・vendoring 手順・Lucide への言及を置き換え。独自グリフを描く | — | ICON-1 ✅ | ✅ | #662 |

## 完了した計画

単位表を持たない完了計画。

| 計画 | 題名 | 状態 | PR |
|---|---|---|---|
| [`viewer-comp-coordinate-scale.md`](viewer-comp-coordinate-scale.md) | Viewer コンプ座標スケール修正計画 | ✅ | #129 |
| [`tool-system.md`](tool-system.md) | ツールシステム実装計画（REQ-UI-011） | ✅ | #138〜#151 |
| [`outliner-comp-management.md`](outliner-comp-management.md) | Outliner + コンポジション管理実装計画（REQ-UI-013） | ✅ | — |
| [`curve-editor.md`](curve-editor.md) | カーブエディタ実装計画（REQ-UI-012） | ✅ | #146 |
| [`ui-spec-restructure.md`](ui-spec-restructure.md) | UI 仕様書の分割と現状合わせ 実装計画 | ✅ | #213 |

単位は上の表にある。計画書:

- [`attribute-spreadsheet.md`](attribute-spreadsheet.md)
- [`expression-editor-assist.md`](expression-editor-assist.md)
- [`geometry-drawn-bounds.md`](geometry-drawn-bounds.md)
- [`instance-pieces.md`](instance-pieces.md)
- [`node-transform-section.md`](node-transform-section.md)
- [`viewer-overlay-manipulator.md`](viewer-overlay-manipulator.md)
- [`viewer-preview-resolution.md`](viewer-preview-resolution.md)
- [`viewer-snap-guides.md`](viewer-snap-guides.md)
- [`viewer-tool-extensions.md`](viewer-tool-extensions.md)
- [`ui-component-layer.md`](ui-component-layer.md)
- [`scene-info-nodes.md`](scene-info-nodes.md)
