# M6: 表現力

状態: 進行中。吸収するフェーズ: フェーズ D / F。ジオメトリ操作、スタイル属性、ベクタ場、パス操作、タイポグラフィ、パーティクル、エフェクト、3D、破砕。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M6-expression/evaluation-scope.md`](evaluation-scope.md)
- [`M6-expression/geometry-ops.md`](geometry-ops.md)
- [`M6-expression/style-attributes.md`](style-attributes.md)
- [`M6-expression/path-shading.md`](path-shading.md)
- [`M6-expression/vector-field.md`](vector-field.md)
- [`M6-expression/path-ops.md`](path-ops.md)
- [`M6-expression/typography.md`](typography.md)
- [`M6-expression/particle.md`](particle.md)
- [`M6-expression/effects-library.md`](effects-library.md)
- [`M6-expression/3d-scene.md`](3d-scene.md)
- [`M6-expression/geometry-fracture.md`](geometry-fracture.md)
- [`M6-expression/svg-import.md`](svg-import.md)
- [`docs/specifications/path-channel.md`](../../specifications/path-channel.md)

`docs/specifications/path-channel.md` は計画でなく設計文書。

## 評価スコープ軸とグラフ内反復（REQ-CORE-013）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SCOPE-1 | `PathSegment` のスコープ次元（挙動不変） | REQ-CORE-013 | — | ✅ | #186 |
| SCOPE-2 | 時間シフト経路（FX-5 の土台） | REQ-CORE-013 | SCOPE-1 | ✅ | #603 |
| SCOPE-3 | `geometry.iterate`（ピース単位反復） | REQ-CORE-013 | SCOPE-1 | ✅ | #606 |
| SCOPE-4 | 要素スコープ（group）規約の適用（`field.apply` は MOD-1 が担当） | REQ-CORE-013 | SCOPE-3 | ✅ | #610 |
| SCOPE-5 | 文書更新 | REQ-CORE-013 | SCOPE-4 | ✅ | #610 |

## ジオメトリ操作ノード拡充

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OPS-1 | `geometry.blast`（要素削除） | — | — | ✅ | #605 |
| OPS-2 | `geometry.sort`（並べ替え。PR #503） | — | — | ✅ | — |
| OPS-3 | `geometry.resample` | — | — | ✅ | #605 |
| OPS-4 | `geometry.measure`（bounds / size 含む） | — | — | ✅ | #605 |
| OPS-5 | `geometry.switch` / `geometry.null` | — | — | ✅ | #605 |
| OPS-6 | `geometry.group_index`（index で要素指定） | — | — | ✅ | #604 |
| OPS-7 | `geometry.repeat`（トランスフォームリピータ） | — | — | ✅ | #604 |
| OPS-8 | デフォーマ（bend / twist / taper） | — | — | ✅ | #604 |
| OPS-9 | `geometry.distribute`（要素サイズ考慮の分布） | — | OPS-4 | ✅ | #609 |
| OPS-11 | `shape.line` / `shape.grid`（表の「生成 ✅」は誤りだった）（#406） | — | — | ✅ | — |
| OPS-12 | `geometry.connect`（要素をベジエ/直線で結ぶ。Add SOP 相当）（#406） | — | — | ✅ | — |
| OPS-13 | `attribute.curveu`（パスパラメータ `u` の予約と書き込み）（#406） | — | — | ✅ | — |
| OPS-10 | レジストリ / ロケール / 文書 | — | OPS-1〜9, OPS-11〜13 | ✅ | #611 |

## 塗り・線のスタイル属性化

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| STYLE-1 | スタイル属性の読み出し（CPU / GPU）（#403） | — | — | ✅ | — |
| STYLE-2 | `style.fill` / `style.stroke` ノード（#417） | — | STYLE-1 | ✅ | — |
| STYLE-3 | ダッシュ・キャップ・ジョイン（#417。`stroke_align` は `PSHADE-3` へ移動） | — | STYLE-1 | ✅ | — |
| STYLE-4 | 変調との結合検証と文書 | — | STYLE-2 ✅, MOD-1 | 🟡 | — |
| STYLE-5 | `field.apply` の属性自動作成 + Color 既定マスクを `rgb` へ（#403） | — | — | ✅ | — |
| STYLE-6 | `field.ramp`（位置 → 色のランプ）（#408） | — | STYLE-5, VEC-1 | ✅ | — |

## パスのシェーディング（頂点色補間と `stroke_align`）

`M6-expression/path-shading.md`。CPU 経路が per-pixel の幾何情報を持たない
（zeno が被覆マスクしか返さない）ことで止まっている 3 つを 1 本にまとめる。

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PSHADE-1 | #587 `path_sample()`（CPU の per-pixel 評価器）と WGSL 側の情報追加（挙動不変） | — | — | ✅ | — |
| PSHADE-2 | #587 線の頂点色補間（CPU / GPU）。`MED-GPU-08` の本体 | — | PSHADE-1 | ✅ | — |
| PSHADE-3 | #588 `stroke_align`（`M6-expression/style-attributes.md` 単位 1 からの繰り延べ） | — | PSHADE-1 | ✅ | — |
| PSHADE-5 | #588 ゴールデンの拡張と文書、`MED-GPU-08` を閉じる | — | PSHADE-2, PSHADE-3 | ✅ | — |
| PSHADE-6 | **要素ごとのグラデーション塗り**（位置由来。軸は Primitive の Vec2 属性、評価はジオメトリ空間） | — | FX-3, STYLE-2 | 🟡 | — |

`PSHADE-4`（塗りの頂点色）は案 A の採用により欠番。

塗りの方式は案 A（線だけ。塗りはプリミティブ色のまま）に確定した。塗りに
Point ドメインの `Cd` を書いた場合は無視する。現状もプリミティブ値 1 色で描いて
おり、平均や先頭を採ると既存の絵が黙って変わるためで、この扱いは `PSHADE-5` の
文書更新で利用者向けに明記する。

STYLE-5 の「Color 既定マスクを `rgb`」は**既定値の変更**。現状スカラー
フィールドは Color の全 4 成分に broadcast され、明度と同時にアルファも動く
（`crates/ravel-core/src/geometry/field.rs:686-688`）。

## ベクタ場

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| VEC-1 | 二項合成の多相化（**Color / Vec4 を含む**）（#405） | — | MOD-2 | ✅ | — |
| VEC-2 | 変換ノード（length / component / compose / angle）（#415） | — | VEC-1 | ✅ | — |
| VEC-3 | ベクタ場（direction_to / curl_noise / gradient / radial）（#420） | — | VEC-2 | ✅ | — |
| VEC-7a | `vector.construct.vec2` / `vec3` / `vec4`（値ドメイン。VEC-5 の移行が挿入する） | — | — | ✅ | — |
| VEC-5 | Vec パラメータの正規化（`_x`/`_y` → `Channel2` / `Channel3`、`Channel3`→VEC3 ポート、`attribute.set` の型駆動 `value` と再型付け、format v5 マイグレーション） | — | VEC-7a | ✅ | — |
| VEC-6 | `constant.vec2` / `vec3` / `vec4`（#402） | — | VEC-5 | ✅ | — |
| VEC-7b | `vector.split` / `swizzle`（値ドメイン）（#412） | — | VEC-6, NETIF-1 | ✅ | — |
| VEC-8 | `vector.length` / `normalize` / `dot` / `cross`（値ドメイン）（#412） | — | VEC-6 | ✅ | — |
| VEC-4 | look-at・フロー場のゴールデン検証と文書 | — | VEC-3, VEC-5〜8 | 🟡 | — |

**VEC-7a を VEC-5 より先に置いているのは循環を切るため**。VEC-5 の移行は
「`center_x` と `center_y` の両方に別ノードが繋がっている旧ファイル」で
`vector.construct` を挿入する必要がある。`construct` は Scalar 入力と Vec
出力だけで成立し `constant.vec*` を要らないので、単位 7 から切り出せる。
アリティは `type` パラメータではなく `type_key` で分けた（ポート型が
ノードインスタンスに保存されるため。計画書の単位 7 に根拠を記載）。

**VEC-5 は 2 つの計画のゲート**で、両方の前提が満たされた。組み込みノードの
Vec は `Channel2` / `Channel3` の 1 パラメータになったので、
`M5-ux/viewer-overlay-manipulator.md` の `ParamRole`（1 パラメータ = 1 つの意味）
は OVL-5 で宣言できる。Properties の Vector 行（横並び）も実際に到達する
ようになった。`attribute.set` の `value` も `type` に従うアリティで畳み、
`type` 変更時の再型付け（値・ポート型・不整合エッジの破棄を 1 コマンドで）を
同じ単位に入れた。畳まないのは `Int` の成分対（`scatter.grid` の
`count_x` / `count_y`）だけ。

## パス操作

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PATH-0a | **ブーリアンの実装方針評価**（依存追加の可否含む） | — | — | 🟡 | — |
| PATH-0b | **三角形分割器の採用判断**（#301 — `earcut` 採用、依存追加は承認済み） | — | — | ✅ | — |
| PATH-1 | `path.boolean` | — | PATH-0a = クレート採用 | ❓ | — |
| PATH-2 | `path.offset` | — | — | ⬜ | — |
| PATH-3 | `path.round_corners` | — | — | ⬜ | — |
| PATH-4 | `path.simplify` | — | — | ⬜ | — |
| PATH-5 | `path.trim` | — | OPS-3 | ⬜ | — |
| PATH-6 | レジストリ / ロケール / 文書 | — | PATH-1〜5 | ⬜ | — |

## per-instance 変調（REQ-MOGRAPH-001 残件）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| MOD-1 | 合成モードと成分マスクと `group` | REQ-MOGRAPH-001 | — | ✅ | #188 |
| MOD-2 | `FieldSample` 構造体化 + `field.attribute` | REQ-MOGRAPH-001 | — | ✅ | #189 |
| MOD-3 | 駆動ソース `field.time` / `field.constant`（PR #499） | REQ-MOGRAPH-001 | MOD-2 | ✅ | — |
| MOD-4 | `attribute.delete`（アトリビュート**列**の削除。要素削除は OPS-1。PR #502） | REQ-MOGRAPH-001 | — | ✅ | — |
| MOD-5 | ゴールデン検証と文書更新（PR #504。REQ-MOGRAPH-001 の受入条件が 7/7 に） | REQ-MOGRAPH-001 | MOD-1〜4, OPS-2 | ✅ | — |

**この計画は閉じた**。REQ-MOGRAPH-001 の受入条件は 7/7 で、
残っていた「パラメータに式を設定できる」は REQ-CORE-014 の専用式言語で
達成済み（Lua ではない。Lua は REQ-CODE-001 のコード Layer 専用で未達だが、
per-instance 変調はそれに依存しない）。

## タイポグラフィ（REQ-MOGRAPH-004）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| TYPE-1 | フォント解決（PR #506。`font-kit` は採らず `ttf-parser` で走査 — 計画書の実装メモ参照） | REQ-MOGRAPH-004 | — | ✅ | — |
| TYPE-2 | シェーピングとレイアウト → インスタンスジオメトリ（PR #508。**初めてテキストが出た**） | REQ-MOGRAPH-004 | TYPE-1 | ✅ | — |
| TYPE-3 | レイヤーテンプレートと Properties | REQ-MOGRAPH-004 | TYPE-2 | 🟡 | — |
| TYPE-4 | パス沿い配置（PR #523。弧長は `advance` の累積なので縦組みも流れる。`PathArcTable` を `ops.rs` に公開） | REQ-MOGRAPH-004 | TYPE-2 | ✅ | — |
| TYPE-5 | `text.to_path` とフィールド被変調（PR #511。配置の式を `InstanceTransform` としてコアに集約） | REQ-MOGRAPH-004 | TYPE-2, MOD-5 | ✅ | — |
| TYPE-6 | 縦書きと禁則処理（PR #518。`vert` / `vrt2` + `vhea` / `vmtx` で `vertical-rl`、禁則は追い出しのみ） | REQ-MOGRAPH-004 | TYPE-2 | ✅ | — |
| TYPE-7 | ノードプリセットと文書更新（`TYPE-3` 待ち） | REQ-MOGRAPH-004 | TYPE-3, TYPE-5 ✅, MOD-5 ✅ | ⬜ | — |

`TYPE-1` / `TYPE-2` / `TYPE-4` / `TYPE-5` / `TYPE-6` は済み
（#506 / #508 / #523 / #511 / #518）。**残るのは `TYPE-3` と `TYPE-7` の 2 つで、
どちらも `KIT-1` 待ち**（`TYPE-3` は UI を書いてから土台を移すと二度手間、
`TYPE-7` は `TYPE-3` 待ち）。

**`TYPE-2` の天井 2 つはまだ残っている** — 双方向の並べ替えが段落単位
（行単位ではない）で、段落は 1 回だけシェイプして行を切り出すこと。
`TYPE-6` が直すと見込んでいたが、**縦書きは行走査を作り直さずに軸を
入れ替えるだけで済んだ**ので手が入らなかった。直すなら独立した単位になる。

**`TYPE-6` で分かったこと**: 禁則の大半は **UAX #14 が既に実装している**。
`unicode-linebreak` が `× CL` / `OP ×` / `× NS` を守るので、行分割候補が
ある限り禁則は自動的に満たされる。`kinsoku_cut` が埋めたのは
`wrap_paragraph` の**緊急切り出し**（`last_break.unwrap_or(index)`）だけ。

**`rasterize` の穴が塗り潰される問題は解決済み**（PR #510。巻き数を
run 単位にして、同じスタイルの連続する閉じたパスを 1 領域として塗る。
CPU / GPU 両方）。グリフが穴を持つ最初の図形だったので、`TYPE-2` の
実機確認まで踏まれていなかった。

## ステートフル評価（REQ-CORE-011）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SIM-1 | `StatefulProcessor` と sim キャッシュの骨格 | REQ-CORE-011 | SCOPE-1 | ✅ | #639 |
| SIM-2 | 無効化 | REQ-CORE-011 | SIM-1 | ✅ | #639 |
| SIM-3 | 暫定表示とバックグラウンド充填 | REQ-CORE-011 | SIM-2 | ✅ | #639 |
| SIM-4 | 文書更新 | REQ-CORE-011 | SIM-3 | ✅ | #639 |
| SIM-5 | スコープの外から来る入力（時刻ごとの束縛と外部前提） | REQ-CORE-011 | SIM-4 | ✅ | #644 |

## パーティクル（REQ-MOGRAPH-002）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PART-1 | `particle.simulate` の骨格 | REQ-MOGRAPH-002 | SIM-3 | ✅ | #645 |
| PART-2 | エミッタジオメトリからの発生 | REQ-MOGRAPH-002 | PART-1 | ✅ | #645 |
| PART-3 | フィールドフォース | REQ-MOGRAPH-002 | PART-1, MOD-3 | ✅ | #645 |
| PART-4 | スクラブ耐性と他ノードへの流用 | REQ-MOGRAPH-002 | PART-2, PART-3 | ✅ | #645 |
| PART-5 | 文書更新 | REQ-MOGRAPH-002 | PART-4, SIM-5 | ✅ | #645 |
| PART-6 | GPU シミュレーション（**実施と決定**。VRAM はチェックポイント方式で決着） | REQ-MOGRAPH-002 | PART-5, GPU-1, GPU-5 | ⬜ | — |

**PART-6 は「実施」と決定した**（2026-07-29）。ただし測定
（`docs/dev/perf-baseline.md`）は**当初の想定と違う根拠**を示している。

- **CPU ステップは 10 万点で rayon 0.2 ms 前後**（60fps 予算の 1〜2%）。
  つまり PART-1〜5 の CPU 経路だけで 10 万点は成立する。
  **PART-6 の価値はステップの高速化ではない。**
- 実際の律速は描画側（10 万点で `flatten` + `upload` = 3.28 ms、
  100 万点で 27.2 ms）。これを消すのは `GPU-1` + `GPU-5` で、
  PART-6 が意味を持つのはその後。
- **VRAM キャッシュ方式は決着した**（2026-11-10。SIM の疎なチェックポイントを
  そのまま使い、課金先だけ VRAM にする。`M6-expression/particle.md` の該当節）。
  以下は決着前の材料。
  測定はこの問題を解いていない。GPU 状態の読み戻しが
  10 万点で ≈1.35 ms（固定レイテンシ律速）だと分かったので
  「スクラブは CPU / 再生は GPU」は
  帯域面では成立する、という材料が増えただけ。

**3D（`3D-4` 以降）は最初から GPU 実装**（三角形レンダラ + CPU 参照経路）で、
今回の測定で変わったのは `GPU-1` を待たないという判断の裏付けだけ。

## エフェクトライブラリ（REQ-MOGRAPH-005）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| FX-1 | カラー調整とカラーグレーディング（トーンカーブは PARAM-1 の型を使う。LUT は FX-1b へ分離） | REQ-MOGRAPH-005 | PARAM-1（トーンカーブのみ） | ✅ | #597 |
| FX-1b | LUT 適用（`.cube`。FX-1 から分離。ファイル参照をパス文字列にするか素材にするかの設計待ち） | REQ-MOGRAPH-005 | FX-1 | ❓ | — |
| FX-1c | `color_correct` を総合グレーディングノード（Lumetri 相当）にする。単位 1 の段を再利用、既存パラメータは不変 | REQ-MOGRAPH-005 | FX-1 | ✅ | #602 |
| FX-2 | ブラー / シャープ / ディストーション | REQ-MOGRAPH-005 | — | ✅ | #598 |
| FX-3 | 生成とスタイライズ（グラデーションは PARAM-1 の `Ramp` を使う） | REQ-MOGRAPH-005 | PARAM-1（グラデーションのみ） | ✅ | #600 |
| FX-3b | `comp.solid` / `comp.fill` / `comp.tint` / `comp.alpha` | REQ-MOGRAPH-005 | — | ✅ | #596 |
| FX-4 | トランスフォーム拡張と合成 | REQ-MOGRAPH-005 | — | ✅ | #598 |
| FX-5 | 時間系（`SCOPE-2` の時間シフト経路に載る） | REQ-MOGRAPH-005 | FX-1〜4, SCOPE-2 | ✅ | #608 |
| FX-6 | 文書と実機確認（登録・ロケールは各単位が持つ） | REQ-MOGRAPH-005 | FX-1〜5, FX-3b | 🟡 | — |

FX-3b は raster 側に**生成ノードが 1 つも無い**ことへの対応
（`crates/ravel-nodes/src/comp/` は merge / opacity / transform のみ、
`rasterize` は Geometry 入力が必須なので単色平面すら作れない）。
`comp.fill` はアルファを保った RGB 置換で、ジオメトリ側の `style.fill`
（属性を書くノード）とは別概念。

## 3D シーン（REQ-3D）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| 3D-1a | **`P` の次元許容**（Vec2 \| Vec3。`as_vec2` 58 箇所の規約） | — | — | ✅ | — |
| 3D-1b | **`Primitive::Mesh` の追加と網羅規約**（match 53 箇所。レンダラなし） | — | — | ✅ | — |
| 3D-2 | `orient` / `scale3` / `N` 標準属性と回転ユーティリティ | — | 3D-1a | ✅ | — |
| 3D-3 | `Scene` データ型とカメラ | — | 3D-1a, 3D-1b | ✅ | — |
| 3D-4 | 三角形レンダラと `scene.render` | — | 3D-3 | ✅ | #640 |
| 3D-5 | 基本プリミティブ（box / sphere / cylinder / plane） | — | 3D-4 | ✅ | #647 |
| 3D-6 | 3D 複製（`scatter.*` の 3D 対応） | — | 3D-2, 3D-5 | ✅ | #647 |
| 3D-7 | ライティング | — | 3D-4 | ✅ | #642 |
| 3D-8 | 押し出しとベベル | — | 3D-4, TYPE-*, PATH-0b | 🟡 | — |
| 3D-9 | モデル読み込み（glTF / OBJ） | — | 3D-4 | ✅ | #643 |
| 3D-10 | レジストリ / ロケール / 文書 | — | 3D-1〜9 | ⬜ | — |

**3D-1a / 3D-1b は早く入れるほど安い**。`as_vec2` 呼び出しが 58 箇所 /
12 ファイル、`Primitive::Path` の match が 53 箇所 / 7 ファイルで、
OPS-1〜13 / PATH-1〜6 / TYPE-* が入ると合わせて 100 箇所を大きく超える。
レンダラ（3D-4）は後から足しても既存ノードに影響しない。3D-1a は
`Positions` で `P` の読み出しを一本化し、分類表を仕様書に確定させた
（`docs/specifications/procedural-geometry.md`）ので、以降のノードは
その表を引くだけで済む。

**1a と 1b は独立した軸**なので分けてある。組み合わせは 4 通りすべて意味を
持つ（Vec3 の `P` + Path = 3D の折れ線、Vec2 の `P` + Mesh = 平面の
三角形分割）。1 単位にまとめるとレビューできない大きさになる。

**主要ユースケースはプリミティブ + 複製**（C4D の MoGraph 相当）なので、
3D-5 / 3D-6 が実用性の中心。押し出し（3D-8）は TYPE-* 依存で後回しでよい。

`GPU-1`（GPU 常駐ジオメトリ）には**依存しない**。判断ゲートに 3D を人質に
取らせないためで、`GPU-0` が「実施」で確定した後もこの判断は変えない。
毎フレームの頂点アップロードは数十万頂点まで成立する（6.5〜7.9 GB/s 実測、
`docs/dev/perf-baseline.md`）。条件は**静的メッシュを毎フレーム上げ直さない**こと。

## ジオメトリ破砕（Cell Fracture）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| FRAC-1 | 多角形の三角形分割器（`earcut` を採用、#306） | — | PATH-0b | ✅ | — |
| FRAC-2 | `geometry.cell_fracture`（2D。三角形分割 + 半平面クリップ） | — | FRAC-1 | 🟡 | — |
| FRAC-3 | `geometry.cell_fracture_3d`（Mesh を平面で bisect） | — | FRAC-1, 3D-1a, 3D-1b | 🟡 | — |
| FRAC-4 | アルゴリズム選択式と実行時列挙（boolean 経路） | — | FRAC-2, PATH-1 | ⬜ | — |
| FRAC-5 | レジストリ / ロケール / 文書 | — | FRAC-2〜4 | ⬜ | — |

**boolean には依存しない。** Voronoi セルは凸なので、三角形分割 + 半平面
クリップで厳密に実装できる。boolean は FRAC-4 で**任意選択のアルゴリズム**
として足す。ただし三角形分割器は必要なので **FRAC-1 は `PATH-0b`
（三角形分割器の採用判断）に依存する** — `PATH-0a`（boolean の方針）とは独立。既定は依存なしの経路で固定し、使えない選択は明示エラーにする
（ビルド差で絵が変わる事故を防ぐ）。

## 完了した計画

単位は上の表にある。計画書:

- [`per-instance-modulation.md`](per-instance-modulation.md)
- [`stateful-eval.md`](stateful-eval.md)
