# ジオメトリ操作ノード拡充 実装計画

> **Status**: Planned — 2026-07-27

対象: プロシージャルなジオメトリ操作の語彙を、Houdini の中核 SOP に相当する
範囲まで埋める。関連要件: REQ-CORE-010、REQ-CORE-012、REQ-MOGRAPH-001。

**前提**: `M6-expression/evaluation-scope.md`（group 規約と反復）。本計画のノードは
その規約の上に載る。

## 問題

現在のジオメトリ操作は「作る」と「変える」に偏っていて、
**「減らす」「並べ替える」「測る」が丸ごと無い**。

| 分類 | Houdini の中核 SOP | Ravel の現状 |
|---|---|---|
| 生成 | Grid / Circle / Line / Box | `shape.*` 7 種（rect / ellipse / polygon / star / line / grid / custom_path）✅（単位 11。`scatter.grid` は点を配るだけなので `shape.grid` とは別物） |
| 複製 | Copy to Points | `scatter.*` 4 種 ✅ |
| 変形 | Transform | `geometry.transform` ✅ |
| 結合 | Merge | `geometry.merge` ✅ |
| 属性 | AttribCreate / Promote / Transfer | `attribute.*` ✅（`attribute.curveu` はパスパラメータ `u` を書く。単位 13） |
| **削除** | **Blast / Delete** | `geometry.blast` ✅（Delete は Blast に統一） |
| **並べ替え** | **Sort** | `geometry.sort` ✅ |
| **再分割** | **Resample / Divide** | `geometry.resample` ✅（Divide はメッシュ前提で非対象） |
| **統合** | **Fuse** | 無し（非対象） |
| **計測** | **Measure** | `geometry.measure` ✅ |
| **分岐** | **Switch** | `geometry.switch` ✅ |
| 整理 | Null | `geometry.null` ✅ |
| **反復複製** | **Copy Stamp / Transform 累積** | `geometry.repeat` ✅（`scatter` は位置を配るだけ） |
| **デフォーマ** | **Bend / Twist / Taper** | `geometry.bend` / `twist` / `taper` ✅ |
| **group 生成** | **Group / Group Expression** | `geometry.group_index` ✅（AND / OR / NOT の合成は非対象） |
| **整列・分布** | — | `geometry.distribute` ✅ |

### group と反復が半端になる

`M6-expression/evaluation-scope.md` は group 規約（Bool 属性で要素を絞る）と
ピース単位反復を入れる。だが **group で絞れても消せない**。

Houdini で group が効くのは Blast とセットだから。「この group を消す」
「この group だけ残す」ができないと、group はパラメータのフィルタにしか
ならず、構造を作る道具にならない。反復も同じで、ピースごとに処理しても
不要なピースを落とせない。

**`attribute.delete`（`M6-expression/per-instance-modulation.md` MOD-4）は
属性列の削除であって、要素の削除ではない。** 全くの別物。

### stagger の質が `index` の生成順に縛られる

`index` は生成順に振られる固定値。`scatter.grid` なら行優先の順序に
なる。したがって index 駆動の stagger は「行優先で順に」しかできない。

モーショングラフィックスで実際に欲しいのは「左から」「中心から外へ」
「ランダムに」「パス沿いに」。Houdini の Sort SOP に相当するものが要る。

`M6-expression/per-instance-modulation.md` が stagger を主要ユースケースに
挙げているのに、**その表現力の上限を `index` の生成順が決めてしまう**。

## 決定事項

### 削除は Blast 1 ノードに統一する

Houdini は Blast（group を消す/残す）と Delete（式で消す）に分かれるが、
Ravel は group 規約が Bool 属性なので 1 つで足りる。

`geometry.blast`: `group` / `domain` / `invert`。
`invert` で「消す」と「残す」を切り替える。

削除に伴う整合は明示的に扱う。ポイントを消せばそれを参照する
プリミティブが壊れるので、**プリミティブは参照点が 1 つでも消えたら
消える**（Houdini と同じ規則）。`index` は詰め直し、`id` は保存する。

### Sort は「並べ替え」であって「値の書き換え」

`geometry.sort` は要素の**格納順**を並べ替え、`index` を振り直す。
`id` は保存する。属性列は全て同じ置換で並べ替える。

モード: `x` / `y` / `radial`（指定中心からの距離）/ `along_path`
（パス入力への射影距離）/ `random`（seed）/ `attribute`（指定属性の値）/
`reverse`。

これで stagger が「左から」「中心から」「ランダムに」になる。
**`M6-expression/per-instance-modulation.md` の stagger はこのノードとセットで
初めて実用になる。**

### Resample はパス専用

`geometry.resample`: パスプリミティブ上に等間隔（または指定分割数）で
点を打ち直す。`length` / `segments` / `keep_corners`。

タイポグラフィのパス沿い配置（TYPE-4）とパーティクルのエミッタ
（PART-2）が両方これを要求する。既存の `path_sample`（1 点だけ取る）
とは別物。

### Measure は属性を書くノード

`geometry.measure`: `perimeter` / `area` / `curvature` /
`segment_length` を指定ドメインの属性として書く。

フィールドの駆動源として効く（`field.attribute` で読める）。
「長い辺だけ太くする」のような変調がこれで書ける。

### Switch と Null は安いので同じ計画に入れる

`geometry.switch`: 可変入力から `index` パラメータで 1 つ選ぶ。
`geometry.null`: 恒等。グラフの整理とリンク先の固定用。

いずれも数十行だが、無いとグラフが組みにくい。

### Fuse は本計画に入れない

近接点の統合は空間分割構造（グリッドハッシュ）が要り、他のノードと
実装コストの桁が違う。パス編集の後始末が主用途で、`shape.custom_path` と
pen ツールが現状の主な生成源であることを踏まえると優先度は低い。

## 実装単位

各単位は独立。並列委譲しやすいよう分けてある。

### ✅ 単位 1: `geometry.blast`（要素削除）

- `group` / `domain` / `invert`。
- ポイント削除時、参照点を失ったプリミティブも削除。
- `index` の詰め直し、`id` の保存。
- インスタンスドメインの削除では `instance_sources` の参照も整理。

**完了条件**

- group 内が消え、group 外が**属性値ごと不変**であるテスト。
- `invert` で補集合が消えるテスト。
- ポイント削除でプリミティブの `verts` 範囲が正しく詰まるテスト。
- 全要素削除で空ジオメトリになり `validate()` が通るテスト。
- 削除後に `index` が 0..n-1 に詰まり `id` が保存されるテスト。

**実装時の決定**:

- **空の `group` / 解決できない `group` は何も消さない。** 他のノードでは
  「全要素」に倒すが、削除でそれをやると半端な名前入力やノード作成直後に
  ジオメトリが空になる。全削除は「全要素を指す group」か、空の選択を
  `invert` で表す
- プリミティブドメインの削除はポイントを残す（他のプリミティブや点群が
  使うかもしれない）。削除したメッシュの三角形は共有インデックスバッファに
  読まれないまま残る
- インスタンスの削除は、どの生存インスタンスも指さないソースを落として
  `source_index` を振り直す。`source_index` が無いときは全インスタンスが
  先頭ソースを描くので、インスタンスが 0 になったときだけ落とす
- ディテールドメインは削除する要素が無いので素通し
- アイコンは `eraser.svg`

### ✅ 単位 2: `geometry.sort`（並べ替え）

- 上記 7 モード。`index` 振り直し、`id` 保存。
- 全属性列に同じ置換を適用。
- `random` は seed 決定的（`scatter.scatter` と同じハッシュ規約）。

**完了条件**

- 各モードで期待順になるテスト。
- 属性列が**すべて**同じ置換で並ぶテスト（1 列でも取り残すとデータが
  ずれるので網羅する）。
- 同一 seed で `random` が再現するテスト。
- プリミティブの `verts` 参照がポイント並べ替え後も正しいテスト。
- `field.attribute(index) → apply` と組んで stagger の順序が変わる
  結合テスト。

**実装時の決定（`Primitive::Path` が連続範囲であることの帰結）**:
`geometry.connect`（単位 12）と同じ制約に当たる。`Primitive::Path` は
`verts: Range<usize>` で連続した点の並びしか張れないため、ポイントドメインの
置換がプリミティブを跨ぐと `verts` はそのままで形が変わる。よって
`geometry.sort` は次の形にした。

- **ポイントドメインの置換は各プリミティブの頂点範囲の内側に閉じる**
  （範囲の外の点はまとめて 1 つの範囲として扱う）。プリミティブが無い点群は
  全体が 1 範囲なので自由に並ぶ ＝ stagger が要求する経路はそのまま通る。
  複数パスを持つジオメトリは各パスの頂点だけが並び替わる
- `Primitive::Mesh` は三角形インデックスが `verts.start` 相対なので、
  ポイントドメインの並べ替えは明示エラー（`RequiresPathPrimitives`）。
  プリミティブドメインの並べ替えは `Primitive` 値ごと動くので mesh も安全
- プリミティブドメインは `P` を持たないので、位置モードの基準は
  **そのプリミティブの点の重心**。単位 4 の `measure` が bounds を書けば
  そちらからも参照できる
- 属性モードのキーは F32 / I32 / Bool / Str はその値、ベクタと色は
  **第 1 成分**（Houdini の Sort と同じ既定）
- **降順パラメータは持たない。** `reverse` モードでもう 1 回並べれば済む
- `random` のハッシュは `scatter.*` と同一の実装を共有する
  （`geometry::ops::element_hash` に移し、`scatter` が import する）
- ノードのアイコンは `assets/icons/arrow-down-up.svg`（Lucide v0.462.0）

### ✅ 単位 3: `geometry.resample`

- `length` / `segments` / `keep_corners`。
- 既存の弧長計算（`geometry/ops.rs` の `path_sample`）を共有する。
- 属性は元の点から線形補間。

**完了条件**

- 直線パスで等間隔になるテスト。
- 閉パスの周回が正しいテスト。
- `keep_corners` で角が保存されるテスト。
- 属性の補間テスト。
- 退化パス（点が 1 つ、長さ 0）でエラーにならないテスト。

**実装時の決定**:

- **`length` が正ならそれが優先**で、`round(弧長 / length)` 個（最低 1）の
  等分割にする（端点がずれない最近傍の等間隔）。0 のとき `segments`
- `keep_corners` は約 1 度より鋭く曲がる頂点を残し、区間ごとに分割する。
  `segments` モードの区間は `round(segments × 区間の弧長比)` 個（最低 1）
- 補間は F32 / ベクタ / 色が線形、I32 / Bool / Str は近い側の点
  （`id` が実在の id のまま残る）。`index` は振り直し。`in_tan` / `out_tan` は
  旧曲線のハンドルなので捨てる（リサンプル後はポリライン）
- 全パスプリミティブが対象。どのパスも使わないポイントは捨てる。パスが
  無いジオメトリは素通し。メッシュと 3D 位置は `path_sample` と同じ理由で
  明示エラー
- 弧長は `path_parameters` と共有する `vertex_arc_lengths`
  （`path_sample` と同じ `push_segment`）から取る
- 分割数は**パス 1 本あたり**合計 2^20 で頭打ち（`length` の入力ミスで無制限に
  確保しない）。`keep_corners` の区間には要求数に比例して配り、最低 1
- アイコンは `waypoints.svg`

### ✅ 単位 4: `geometry.measure`

- `perimeter` / `area` / `curvature` / `segment_length` / `bounds` / `size`。
- 出力ドメインは計測対象に応じて Primitive / Point / Detail。
- `bounds`（Detail、Vec4）と `size`（要素ごと、Vec2）は単位 9 が使う。

**完了条件**

- 既知の形状（矩形・円）で解析解と一致するテスト。
- 自己交差パスでの面積の定義（符号付き）を明示したテスト。
- 開パスの `area` の扱い（閉じたとみなす）のテスト。

**実装時の決定**:

- 出力ドメインは計測値に固定（`perimeter` / `area` / `size` は
  Primitive、`curvature` / `segment_length` は Point、`bounds` は Detail）。
  `domain` パラメータは持たず、`name`（空なら計測値の名前）で書き込み先を
  変えられる
- `area` は符号付きシューレース和。反時計回りが正、自己交差は巻き数で
  足し合わされて打ち消す（8 の字は 0 にもなる）。開パスは最後の点から最初の
  点への弦で閉じたとみなす。`perimeter` は開パスなら道のりだけ
- `curvature` は符号付き Menger 曲率 `1/R`（円周上で厳密、左折が正）。
  開パスの両端と、隣と重なる点は 0。`segment_length` は「その点から次の点への
  線分」の長さで、開パスの最後の点は 0、閉パスの最後の点が閉じる線分を持つ
- **`bounds` は `Vec4(min x, min y, max x, max y)`**（`Rect` の x/y/幅/高さでは
  ない）。ポイント位置の外接矩形で、ポイントが無ければインスタンス位置、
  何も無ければ 0。**`size` は `Vec2(幅, 高さ)` をプリミティブごとに**。
  3D 位置は xy へ射影する。インスタンスのソースサイズは含まない — 単位 9 が
  インスタンス単位のサイズを要するなら、そこで拡張する
- パス系の計測は平面 P のみ（3D は `RequiresPlanarP`）、メッシュは明示エラー。
  `bounds` / `size` はメッシュでも測れる
- アイコンは `ruler.svg`

### ✅ 単位 5: `geometry.switch` / `geometry.null`

- `switch`: 可変入力 + `index`。範囲外はクランプ。
- `null`: 恒等（入力の `Arc` をそのまま返す）。

**完了条件**

- `switch` の選択と範囲外クランプのテスト。
- `null` が入力と `Arc::ptr_eq` になるテスト（コピーしない）。

**実装時の決定**: `switch` の範囲外は「**接続済みの最後の入力**」へクランプ
する（可変入力群は末尾に空きスロットを持つので、スロット数でクランプすると
空スロットを選んでしまう）。負の `index` は 0。途中の未接続スロットを選ぶと
空ジオメトリ。入力が 1 つも無ければ空ジオメトリ。選んだ入力は `Arc` のまま
返す。アイコンは `arrow-right-left.svg` / `circle-dashed.svg`。

### ✅ 単位 6: `geometry.group_index`（index による要素指定）

group 規約（`M6-expression/evaluation-scope.md`）は Bool 属性を group として扱うが、
**その Bool 列を作る手段が `attribute.set`（全要素ブロードキャスト）しか
無い**。「5 文字目だけ」「偶数番だけ」を指定できない。

- `range`（`"3"` / `"3-7"` / `"3,5,9"` / `"0-20:2"` のストライド記法）
- `domain` / `name`（出力する Bool 属性名）/ `invert`
- 範囲外の指定は警告して無視（エラーにしない）

`geometry.transform`（単位 7 で group 対応）と組めば
「文字 5 だけ 30° 回す」が書ける。

**完了条件**

- 各記法のパーステスト。
- 範囲外指定が警告 + 無視になるテスト。
- 生成した group で `transform` が対象要素のみに効く結合テスト。

**実装時の決定**:

- `range` の構文はカンマ区切りのトークン列で、各トークンは `3` / `3-7`（両端を
  含む）/ `0-20:2`（ストライド）。パースできないトークン（降順・ストライド 0・
  負数・数字でない文字）はドメイン末尾を超えた指定と同じく警告して無視する。
  複数トークンは和集合
- 結合テストの 3 つ目は **`geometry.transform` に `group` が無い**（`SCOPE-4`）ため、
  `group` を既に解釈する `field.apply` で代替した
  （`group_index_group_confines_field_apply_in_place_of_transform`）。
  `SCOPE-4` で `transform` が `group` を持ったら、同じ形のテストを足す

### ✅ 単位 7: `geometry.repeat`（トランスフォームリピータ）

`scatter.*` は位置を配るだけで**変換が累積しない**。螺旋・入れ子・
フラクタル的な反復は現状表現できない。

- `count` / 1 コピーあたりの `translate` / `rotate` / `scale`。
- コピー i の変換は「1 コピー分の変換を i 回合成」（累積）。
- 出力はインスタンスドメイン。`index` / `P` / `rot` / `scale` を付与し、
  `scatter.*` と同じ形にする（下流が区別しなくてよい）。
- 元ジオメトリを `instance_source` に置く。

**完了条件**

- `count = 1` で元と同じ位置に 1 つだけ出るテスト。
- 変換が累積することのテスト（i 番目 = 変換^i）。
- スケール累積で 0 に潰れる場合の扱いのテスト。
- 螺旋配置のゴールデンテスト。

**実装時の決定**:

- 1 コピー分の変換は `InstanceTransform::compose` を `i` 回繰り返す。合成は
  厳密（特異な行列も含む）なので、非一様スケールと回転の組で必要になる `shear`
  列は**必要なときだけ**書く。`rotate` は度
- スケールが 0 に潰れる場合は**コピーを落とさない**。`count` と `index` は
  指定どおりのまま、潰れたコピーは `scale = (0, 0)` で有限値のまま残る
  （下流の stagger が数える個数が変わらないほうがよいため）
- 変換はソースの**原点まわり**。`scatter.*` の `center_input`（ソースの重心を
  原点に寄せる）は持たない — コピー 0 が「元と同じ位置」であることを優先した。
  螺旋の中心を動かしたいときは後段に `geometry.transform` を置く
- 変換セクション（`with_transform_section`）は宣言しない。1 コピーあたりの
  変換がこのノードの配置そのもの
- ソース入力は任意。無ければ `scatter.*` と同様にインスタンス点だけを出す
- `count` は 100000 で頭打ち（ユーザーが入力する値が無制限の確保にならないように）
- ゴールデンは `crates/ravel-nodes/tests/geometry_repeat_golden.rs`。既存の
  ゴールデンと同じく画素値を書き写さず、螺旋の閉じた形（複素数の等比和）から
  求めた各コピーの中心が塗られていること、直線配置の位置が空であることを見る

### ✅ 単位 8: デフォーマ（`geometry.bend` / `twist` / `taper`）

ノイズで `P` を歪めることはできるが、**制御された変形**が無い。

- 共通: 軸（`axis`）、範囲（`start` / `end`）、`amount`、`group`。
- `bend`: 軸に沿って円弧状に曲げる。
- `twist`: 軸周りに位置に比例して回す。
- `taper`: 軸に沿って幅を変える。
- いずれも**点位置の純関数**として実装し、接線（`in_tan` / `out_tan`）も
  同じ変換で移す（曲線が壊れないように）。

**完了条件**

- `amount = 0` で入力と一致するテスト。
- 各デフォーマの既知形状での値検証。
- **接線が追随することのテスト**（これを落とすと曲線が折れる）。
- `group` 指定で対象外要素が不変であるテスト。

**実装時の決定**:

- 3 つとも `ravel_core::geometry::deform` の 1 つの写像（軸座標 `(a, b)`、
  範囲 `start..end`）で、位置は `deform_point`、接線は同じ点でのヤコビアン
  （`deform_vector`）。範囲の手前は不動、先は `bend` なら終端の接線方向へ剛体的に
  延長、`twist` / `taper` なら終端の値を保つ（範囲の縁で裂けない）
- `amount`: `bend` / `twist` は範囲全体での角度（度）、`taper` は終端での幅の
  減り具合（`1` で一点、負で拡大）。`amount = 0` は入力を共有したまま返す
- **平面専用**（3D の `P` は明示エラー）、**ポイントドメインのみ**（インスタンスの
  配置は変形しない）。平面での `twist` は軸まわりの 3D 回転の正射影、つまり
  垂直成分が `cos(角度)` 倍になる
- 接線テストは各デフォーマの位置関数の有限差分と照合する
  （`tangents_follow_the_deformation_of_the_curve`）。接線を動かさない実装も、
  `bend` のヤコビアンの伸縮項を落とした実装も、このテストが落とす

### ✅ 単位 9: `geometry.distribute`（要素サイズを考慮した分布）

素朴な整列・等間隔は既存の変調で半分書ける（`field.constant → apply(P, set, x)` /
`field.attribute(index, normalize) → apply(P, set, x)`）。ノードにする
価値があるのは**それだけでは届かない部分**。

- **バウンディングボックス基準**の整列（左端 / 中央 / 右端）。
  単位 4 の `measure` が bounds を Detail 属性に書けば、
  フィールド側からも参照できるようになる。
- **エッジ間隔での分布** — 要素ごとの**サイズ**が要る。中心間の等間隔と
  隙間の等間隔は別物で、後者は変調では書けない。
- インスタンスソースのサイズを考慮した配置。

`measure` に `bounds` / `size` の出力を追加する（単位 4 の拡張）。

**完了条件**

- 中心間等間隔と隙間等間隔が異なる結果になるテスト。
- 幅の異なる要素での隙間等間隔の値検証。
- バウンディングボックス基準の整列 6 種のテスト。
- 要素 1 個 / 2 個での退化ケース。

**実装時の決定**:

- `ravel_core::geometry::distribute` の 1 関数。`axis`（`x` / `y`）と
  `mode`（`min` / `center` / `max` = 整列 3 種 × 軸 2 本 = 6 種、`centers` =
  中心間等間隔、`gaps` = 隙間等間隔）
- **要素**: プリミティブがあればそれ（点を平行移動。サイズは点の bounds で
  `measure` の `size` と同じ）、なければインスタンス（`P` を動かす）。両方
  あるときはプリミティブだけが動く。点を共有するプリミティブは先のものと動く
- **インスタンスのサイズ** = ソースの描画範囲に拡大・回転・シアを掛けたもの。
  `ops::instance_extents` を追加した（`drawn_bounds` と同じ歩行なので
  ストローク幅も入る）。`measure` には出していない: インスタンスを測る単位は
  この関数だけが要る
- **整列**は全要素の bounds に対して揃える。**等間隔**は軸上の中心で並べた
  最初と最後を固定し（デザインツールと同じ）、`gaps` は最初の下端〜最後の
  上端を固定長として、収まらなければ隙間が負（重なり）になる。3 個未満は
  何も変えない（整列は 1 個なら不変）
- `group` は付けていない（単位 9 の完了条件になく、SCOPE 系の範囲）

### ✅ 単位 11: `shape.line` / `shape.grid`

問題の表にある「生成」の欠落分。`shape.custom_path` はペンツール専用で
メニューから追加できない（`node_editor.rs` の `CUSTOM_PATH_TYPE_KEY` フィルタ）
ため、**2 点を結ぶ線をノードで作る手段が無い**。

- `shape.line`: 始点 / 終点（Vec2）、分割数。開パスを 1 本出す。
  分割数 > 1 のとき中間点を等間隔に置く（`field.apply` の変調対象になる）
- `shape.grid`: 行数 / 列数 / サイズ。格子状の**パス**（行と列の線）を出す。
  点だけが欲しい場合は `scatter.grid` を使う、という住み分けを文書化する

**完了条件**

- `shape.line`: 分割数 1 で 2 点、n で n+1 点になるテスト。
- `shape.line`: 始点 = 終点（退化）でエラーにならないテスト。
- `shape.grid`: 行数 × 列数 に対する primitive 数が定義どおりであるテスト。
- 両ノードが `ParamRole`（`M5-ux/viewer-overlay-manipulator.md` 単位 5）を
  宣言していることのテスト。
  **この条件は `OVL-5` が `ParamRole` を入れるまで満たせない。** 型そのものが
  まだ存在せず（`registry/builtin.rs` の doc コメントに名前が出るだけ）、
  `OVL-5` は未着手。**回収は `OVL-5` 側で行う**ので、この単位は残りの条件で
  完了とし、宣言とそのテストは `OVL-5` の完了条件に持たせる。

### ✅ 単位 12: `geometry.connect`（要素を結ぶ）

Houdini の Add SOP に相当する。点群を線で結ぶ手段が無いため、
`scatter.*` で配った点をワイヤーフレームとして見せられない。

- 結び方: `order`（`index` 順）/ `nearest`（近傍 k 個）/ `group`（同一
  group 内のみ）
- 補間: `linear` / `bezier`。`bezier` は結ぶ点の `in_tan` / `out_tan`
  （`geometry/names.rs:36-40`）を書き、隣接点の方向から接線を推定する
- 閉じるかどうかのフラグ
- **点は増やさない**。primitive（パス）を追加するだけ。属性は元の点のまま

**完了条件**

- `order` で index 順に 1 本のパスができるテスト。
- `nearest` の決定性テスト（同一入力で 2 回評価して一致）。
- `bezier` で `in_tan` / `out_tan` が書かれ、`rasterize` が曲線として
  描くテスト。
- 点が 1 つ以下のときエラーにならないテスト。
- 結んだ後も元の点属性（`Cd` / `pscale` 等）が保存されるテスト。

**実装時の決定（`Primitive::Path` が連続範囲であることの帰結）**:
`Primitive::Path` は `verts: Range<usize>` で**連続した点の並び**しか張れない
（`geometry/container.rs`）ため、任意の 2 点を結ぶ辺の集合は点を複製しないと
表現できない。「点を増やさない」を守るため、`geometry.connect` は次の形にした。

- 3 モードとも**パスは 1 本**で、点を**並べ替える**（増やさない・減らさない）。
  `order` は恒等置換、`nearest` は先頭からの貪欲近傍チェーン（k 個の辺を張る
  グラフではない）、`group` はメンバーを先頭に集める
- 属性列は同じ置換で並べ替えるので、値は点に付いたまま。**`index` は振り直さない**
- 入力のプリミティブは**置き換える**（Houdini Add SOP の
  「Delete Geometry But Keep The Points」と同じ扱い）。Mesh 入力は明示エラー
- 近傍探索は `geometry/ops.rs` の `PointGrid`（`MED-CORE-05`）を使う。
  訪問済みが k 個の候補を埋めたら線形走査に落ちるので、長い鎖の末尾は O(n²)

### ✅ 単位 13: `attribute.curveu`（パスパラメータ）

パスに沿った変調ができない原因。標準属性にパスパラメータが無く
（`geometry/names.rs` は P / anchor / index / rot / scale / Cd / alpha /
pscale / age / life / velocity / in_tan / out_tan のみ）、それを書くノードも
無い。`attribute.path_sample` は `distance` を 1 つ受けて**単一点**を返すだけ
（`crates/ravel-nodes/src/attribute/mod.rs:139-146`）。

- `geometry/names.rs` に `U` を予約（F32、Point ドメイン。Houdini の
  `curveu` 相当）
- `attribute.curveu`: 各点に primitive 内の弧長比 0..1 を書く。
  `by_arc_length`（既定）と `by_vertex_order` を切り替えられる
- 弧長計算は単位 3（`geometry.resample`）と単位 4（`geometry.measure`）と
  同じ `geometry/ops.rs` の実装を共有する
- 複数 primitive があるとき、`u` は**primitive ごとに** 0..1 で正規化する
  （ジオメトリ全体で通し番号にしない）

これで「線に沿ったグラデーション」が既存ノードだけで繋がる:

```text
shape.line → attribute.curveu → field.attribute("u") → field.ramp
  → field.apply(target = "Cd") → rasterize
```

`field.attribute` は任意の属性列を読める（`geometry/field.rs:307`）ので既存で
足り、`field.ramp` は `M6-expression/style-attributes.md` が追加する。

**完了条件**

- 直線パスで `u` が等間隔になるテスト。
- 不均等な点間隔のパスで `by_arc_length` と `by_vertex_order` が異なる値を
  返すテスト。
- 複数 primitive でそれぞれ 0..1 に正規化されるテスト。
- 閉パスで終点の `u` が定義どおり（1 か 0 か）であることのテスト。
- 上記の「線に沿ったグラデーション」経路が通ることの結合テスト
  （`field.ramp` 到着後に有効化）。

### 単位 10: レジストリ / ロケール / 文書 ✅ 実装済み

**単位 1〜9 と 11〜13 のすべてを対象にする**（最後に実施する）。

- registry テンプレート、パラメータ範囲、列挙ドロップダウン。
  カテゴリ集計テストの更新。
- `assets/locales/{en,ja}.toml`。
- `docs/specifications/procedural-geometry.md` に標準属性 `piece` と `u`、
  本計画のノード一覧を追記。
- 本計画冒頭の「生成」行の現状を、単位 11 の実装後に更新する。

## 検証

- 全てヘッドレス（`ravel-core` / `ravel-nodes`）。GPU 不要。
- **削除と並べ替えは属性列の取り残しが最も起きやすい**バグなので、
  「全ドメイン × 全属性型」を回すテーブル駆動テストを単位 1・2 に入れる。
- 決定性: `sort(random)` と `blast` は同一入力で 2 回評価して一致を確認。

## 非対象

- **Fuse**（近接点統合）。空間分割構造が要る。
- **`shape.box`**（矩形の枠線）。`shape.rect` + `style.stroke`
  （`M6-expression/style-attributes.md`）で足りるため、単位 11 には含めない。
- **Divide / Subdivide / PolyBevel / PolyExtrude**。メッシュ前提なので
  `M6-expression/3d-scene.md` の `Primitive::Mesh` が入ってから（表現は決着済みで、
  メッシュ操作としての設計が残っている）。
- **group の合成ノード**（AND / OR / NOT）。単位 6 は index からの生成のみ。
- **レイヤーの整列**。`M5-ux/align-panel.md`（レイヤー Transform の x/y を
  書き換える UI）。単位 9 はジオメトリ内の要素が対象。
- **AttribWrangle 相当**（式で属性を書く）。REQ-CODE-001 待ち。
- **Ray / Intersect**（他ジオメトリへの投影）。空間分割構造が要る。
- **Edit SOP 相当の直接編集**。Viewer 側の仕事で、pen ツール
  （`M5-ux/tool-system.md`）が部分的に担っている。
