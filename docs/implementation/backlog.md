# バックログ（予定の決まっていない項目）

**実装単位の一覧ではない。** 計画に載った単位の状態・依存は、各マイルストーンの
`README.md` の表だけで管理する（[`roadmap.md`](roadmap.md)、
[ADR-0001](../adr/0001-docs-structure.md)）。ここに置くのは、まだ計画が付いて
いない項目だけ。着手が決まったら、該当マイルストーンの表へ単位として移す。

- `issues/` の項目はここに載せない。issue は実装単位ではない（完了条件を持たない）。
- 単位の内容・完了条件は計画書が正。

## 計画外の課題

| 項目 | 内容 |
|---|---|
| AddNode の検索 UI | ノード追加を Blender 風の検索パレットにする。fork の gpui-component に `searchable_list`（`SearchableListDelegate` / `SearchableGroup`）があり、`NodeCategory` 別のグルーピングもそのまま乗る。**副作用として `add_node_menu_model` の毎 render 再構築が消える**（`issues/high/` の再描画問題の一因）。単一パネルの機能追加なので設計ゲート対象外 |
| #181 | View トグルがプリセット配置依存 → `free-pane-docking-plan.md`（DOCK-2）で対応 |
| グローバル設定層の配線 | `settings.rs` の 4 層マージと TOML 入出力は実装済みだが、global 層が `global_settings_path()` から読み書きされていない（`resolved_settings` の呼び出し元がテストのみ）。レイアウト永続化の前提だったが、`free-pane-docking-plan.md`（DOCK-9）はレイアウトを専用 TOML に分離して保存するため、この配線には依存しない |
| `decode_full_audio` の確保量 | 常に 128MB 相当の `Vec::with_capacity` |
| 実コーデック音声テスト | `ffmpeg` feature が既定オフのため **CI で走らない** |
| Lua / 式 | REQ-CODE-001 / REQ-PLUGIN-003。REQ-MOGRAPH-001 と REQ-CORE-010 の受入条件が 1 つずつこれ待ちで残る |
| トランジション | REQ-MOGRAPH-005 の受入条件だがタイムライン側の仕事。計画なし |
| REQ-DATA 全体 | CSV/JSON → Table → 属性バインディング。データ駆動インフォグラフィックスの柱ごと欠落。計画なし |
| REQ-RENDER-002 Write ノード | 評価純粋性とディスクキャッシュ設計の問題。`M3-responsiveness/render-export.md` の非対象 |
| Fuse / パス自己交差解消 | 空間分割構造が要る |
| ビート検出 | FFT 見送りの延長 |
| レイヤー制約（look-at / パス追従） | ジオメトリ側は VEC-3 で解決するが、レイヤー殻には無い |

### 実機フィードバック由来の機能要望（2026-08-08）

実機を触って挙がった要望のうち、**バグではなく機能追加**のもの。`issues/` は
実装単位でない項目を持たない規約なので、計画が付くまでここに置く。
（バグとして起票したものは `issues/` 側にある — `HIGH-27`〜`HIGH-29`、
`MED-APP-26`〜`MED-APP-30`、`LOW-APP-23`）

**2026-08-08 の grill で 18 件に計画が付いた。** 下の第 1 表がその行き先で、
中身は各計画書が正（ここには単位 ID だけを残す）。第 2 表がまだ計画の
無い残り 5 件。

#### 計画書が引き受けたもの

| 項目 | 担当計画 | 単位 |
|---|---|---|
| ノード検索を type 名でも引く | `M5-ux/workflow-ux.md` | UX-4 |
| AE の reveal ショートカット一式 | `M5-ux/workflow-ux.md` | UX-5 |
| Timeline に値のスクラブ | `M5-ux/workflow-ux.md` | UX-6 |
| Shift + プレイヘッド移動でキーへスナップ | `M5-ux/workflow-ux.md` | UX-7 |
| AE 相当の Timeline ショートカット | `M5-ux/workflow-ux.md` | UX-7 |
| コンポの Duration を可視化 | `M5-ux/workflow-ux.md` | UX-8 |
| Timeline の BPM グリッド | `M5-ux/workflow-ux.md` | UX-8 |
| ループ範囲の指定とループ再生 | `M5-ux/workflow-ux.md` | UX-9 |
| AssetImport 時の自動配置をやめる | `M5-ux/workflow-ux.md` | UX-10 |
| Outliner からのレイヤー追加 | `M5-ux/workflow-ux.md` | UX-10 |
| 停止したら再生開始位置へ戻す | `M5-ux/workflow-ux.md` | UX-11 |
| 起動時にコンポを作るかの on/off | `M5-ux/workflow-ux.md` | UX-11 |
| ノードの自動整列 | `M5-ux/node-graph-readability.md` | NGR-1, NGR-2 |
| 型でエッジの色を変える | `M5-ux/node-graph-readability.md` | NGR-4 |
| NodeEditor の上→下フローモード | `M5-ux/node-graph-readability.md` | NGR-5 |
| Reroute ノード | `M5-ux/node-graph-readability.md` | NGR-6 |
| エッジの間にノードを挟む | `M5-ux/node-graph-readability.md` | NGR-7 |
| Wrangle 相当 | `M5-ux/wrangle.md` | WRG-1〜7 |

`Wrangle 相当` の元の記述は「式言語（`EXPR-*`）と WGSL シェーダノード
（`PLUG-3`）の交差点」だったが、**`PLUG-3` は要らない**というのが調査の
結論。根拠は `M5-ux/wrangle.md` の「調査で分かったこと」。

#### まだ計画の無いもの

| 項目 | 内容 |
|---|---|
| スカラ → 全成分同値の Vec | broadcast。`VEC-6`（`constant.vec2/3/4`）の隣 |
| Vec の全軸同時操作 | Shift 押下で全成分を一緒に動かす。`MED-APP-20`（成分ラベルとリンクトグル）と同じ範囲 |
| `field.apply` の target 補完 | 自由文字列なので候補を出す（domain は `MED-CORE-12` で選択肢を宣言済み）。`MED-APP-29` の Select 化と同型 |
| Noise フィールドの evolution / flow | 時間で連続変化させるシード軸 |
| ベジエ Ellipse と Arc | 内半径を持つ Arc（ドーナツ）を含む |

## 要件の残り（Must のみ）

| 要件 | 未達の受入条件 | 担当計画 |
|---|---|---|
| REQ-CORE-010 | 属性の削除 / Lua 式からの参照 | MOD-4 / なし |
| REQ-CORE-011 | 全部 | `M6-expression/stateful-eval.md` |
| REQ-MOGRAPH-001 | フィールド変調 / 変調結果 / Lua 式 | MOD-1〜5 / なし |
| REQ-MOGRAPH-004 | 全部 | `M6-expression/typography.md` |
| REQ-MOGRAPH-005 | ほぼ全部 | `M6-expression/effects-library.md`（トランジション除く） |

Should 以下で状態が変わったもの:

| 要件 | 変更 |
|---|---|
| REQ-CORE-013 | Could → **Should**。「v1 では採用しない」を撤回（`M6-expression/evaluation-scope.md`） |
