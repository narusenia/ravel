# プロシージャルジオメトリ仕様

Houdini / Cavalry / Blender Geometry Nodes 的なプロシージャル自由度を Ravel の
DAG + Hybrid Pull 評価の上に実現するための、ジオメトリ・属性・フィールド・
ステートフル評価のデータモデルと評価規約。

対応要件: REQ-CORE-010 / 011 / 012 / 013、REQ-MOGRAPH-001 / 002 / 004（v2）、
REQ-DATA-001 / 002 / 003。

## 設計原則

1. **属性がすべての中心**。複製・散布・変形・シミュレーションは「要素列 +
   任意名の属性列」への操作として統一する。固定機能のリピーターを作らない。
2. **フィールドは機能横断の変調機構**。パーティクルフォース・per-instance
   変調・属性変形はすべて同一の Field インターフェースを通す。
3. **評価は原則純関数**（time → 値）。状態を持つのはステートフルノードだけで、
   状態は評価エンジン管理の sim キャッシュに閉じ込める。ノード実装が独自に
   内部状態を抱えることを禁じる（イミュータブルグラフ / undo と両立させる）。
4. **2D を既定とし、次元はジオメトリごとに持つ**。位置 `P` の列型は `Vec2`
   （2D）と `Vec3`（3D、REQ-3D-003）のどちらも許す。コンテナ構造は次元で
   分岐させない。2026-07-29 に「位置は `Vec2` を基本とし 3D 拡張時に `Vec3`
   ドメインを追加する」という当初の原則を改めた（下記「位置の次元」）。

## データモデル

### Geometry コンテナ

`ravel-core::geometry`（新モジュール）に定義。

```text
Geometry
├── points:      AttributeSet   (domain = Point)      — P: Vec2 | Vec3 必須
├── primitives:  Vec<Primitive> + AttributeSet (domain = Primitive)
│     Primitive = Path { verts: Range, closed }
│               | Mesh { verts: Range, indices: Range }
├── instances:   AttributeSet   (domain = Instance)   — source: GeometryRef,
│                                                       P / rot / scale / shear / index
└── detail:      AttributeSet   (domain = Detail)     — ジオメトリ全体で1値
```

- 列指向（SoA）。`AttributeArray` は型付き列
  （`F32 | Vec2 | Vec3 | Vec4 | Color | I32 | Bool | Str`）。
- `AttributeSet = HashMap<SmolStr, Arc<AttributeArray>>`。`Arc` により
  構造共有し、変更はコピーオンライト（REQ-CORE-004 の undo モデルと整合）。
- `Geometry` は `NodeData` + `GeometricData`（REQ-CORE-003）を実装し、
  ノード間を `Arc<Geometry>` で流れる。

### インスタンスソース（ジオメトリ / 画像）

instance ドメインがスタンプする対象は `InstanceSource` の 2 種で、
`source_index`（I32）が**画像を含む全ソースの列**を指す。

| 種別 | 中身 | 生成元 |
|------|------|--------|
| `Geometry` | `Arc<Geometry>` | `scatter.*` / `geometry.repeat` ほか |
| `Image` | FrameBuffer（CPU / GPU 常駐のいずれか）+ ピクセル寸法 | `geometry.from_image` |

画像ソースの規約（`done/image-instancing-plan.md` 決定 1 / 5 / 7）:

- **ソースのピクセル寸法がそのままコンポ単位**。矩形は原点中心で、
  アスペクト比は構造上保たれる。
- **コピーごとにネットワークを再評価しない。** 評価は 1 回で、得られた
  FrameBuffer を N 箇所にスタンプする。したがって
  **`scale > 1` のコピーは拡大されてボケる**（標本化はバイリニア）。
  これは既知の仕様であって、副作用でも劣化でもない。
- 矩形の縁は**アンチエイリアスしない**。ピクセル中心が矩形の内側
  （半開区間）なら描き、そうでなければ描かない。
- 重なりは index 順のペインタ方式、tint は `Cd` × `alpha` の乗算で、
  ジオメトリソースと同じ規則に従う。

`rasterize` は画像インスタンスを **CPU 経路でも GPU 経路でも描く**
（Mesh の拒否は従来どおり）。GPU 経路は**サンプルするソースが変わる境目で
描画を分割し**、連続する塊ごとに 1 ドローコールを 1 つのレンダーパスへ積む。
index 順は分割をまたいでも構造的に保たれるので、重なり順は上記の規則の
ままである。

CPU 経路は texel を読むので、GPU 常駐フレームで来た画像はノード入口で
**ソースごとに 1 回だけ**読み戻す（コピー数には比例しない）。**GPU 経路は
読み戻さない** — 常駐フレームはそのままテクスチャとして束ねられ、CPU
フレームだけがアップロードされる。この非対称は意図的な制約である。

#### インスタンスを分解する（ピース）

インスタンスジオメトリには**平らにする**（`ops::expand_instances`）ほかに
**割る**（`ops::instance_pieces`）操作がある。後者は
「インスタンス 1 つ = 1 ピース」で、`sources()` の要素単位ではない
（あの列は重複排除されるので、そちらを割ると "aa" が 1 ピースに潰れ
文字順も消える）。

規約:

- **ピースは `rot` / `scale` / `shear` を焼き込み、`P` を捨てる。** 配置を決め直すのが
  分解する側の目的なので、レイアウト位置は持ち越さない。式は
  `InstanceTransform` の 1 本だけで、平行移動を外した形で使う
- **ピースは自分の出自（元のインスタンス行の非配置属性）を持つ。**
  `char_index` / `char_progress` / ユーザーが付けた任意の列が、配り先の
  出力インスタンスへ `source_index` の対応で配られる
  （`ops::attach_piece_attributes`）。**出力が既に持っている列は上書きしない** —
  `index` / `P` / `rot` / `scale` / `shear` / `source_index` は配る側の答えである
- **画像インスタンスもピースになる。** ここは `expand_instances` と意図的に
  違う（あちらは輪郭に変換できないので落とす）。ただし絵には何も焼き込めない
  ので、画像ピースは元のインスタンスの向きと大きさを持たない
- **入れ子は内側の配置が先。** 外側の配置を各行へ**厳密に**合成する
  （`InstanceTransform::compose`。線形部分は 2×2 の積で、`rot` / `scale` /
  `shear` へ戻す分解は 1 箇所）。外側が非一様スケールで内側が回転していれば
  結果はせん断を含み、`rot` / `scale` の 2 列だけでは表せないので `shear` が
  それを持つ。`expand_instances`・`rasterize`・`drawn_bounds`・`geometry.transform`
  は同じ配置を使い、**深さは増えず**、
  `MAX_INSTANCE_DEPTH` の意味は分解の前後で変わらない

利用側は `scatter.*` の `piece_mode`（`whole` / `instances`）で、
`source_mode`（配る順）とは別の軸である。

### 標準属性名（予約）

| 名前 | ドメイン | 型 | 意味 | 無いとき |
|------|---------|-----|------|------|
| `P` | Point/Instance | **Vec2 または Vec3** | 位置（必須）。下記「位置の次元」参照 | —（要素があれば必須） |
| `index` | Point/Instance | I32 | 生成順の安定インデックス | —（`sort` / 展開が振り直す） |
| `id` | Point/Instance | I32 | 寿命を通じ安定な識別子（sim 用。`particle.simulate` は発生順に振る） | — |
| `rot` | Instance | F32 | 回転（rad）。**2D のみ** | 0 |
| `scale` | Instance | Vec2 | スケール。**2D のみ** | `(1, 1)` |
| `shear` | Instance | F32 | 水平せん断（`x' = x + shear · y`、スケール前の形に対する係数）。**2D のみ**。**無ければ 0**。`rot` / `scale` と合わせて線形部分 `R(rot) · S(scale) · H(shear)` を表す。入れ子の合成が書く（下記）ので、組み込みノードは普段は作らず、列があるとき・非 0 のときだけ書かれる | 0 |
| `orient` | Instance | Vec4 | 姿勢（クォータニオン）。**3D のみ**（REQ-3D-003）。`scatter.*` の 3D 配置が書く。読み出しは正規化し、零クォータニオンは恒等 | 恒等（下記「3D 複製」の合成規則） |
| `scale3` | Instance | Vec3 | スケール。**3D のみ**。`scatter.*` の 3D 配置が書く | `(1, 1, 1)` |
| `N` | Point/Primitive | Vec3 | 法線。**3D のみ**。`scene.render` のライティングが読む。**Point 列の `N` を持つ Mesh だけが陰影を受け**、`N` の無い Mesh と Path は光の影響を受けず自分の色のまま描かれる（捏造した法線で恣意的に陰影が付くのを避ける）。シーン空間へはオブジェクト行列の逆転置で運ぶ（非一様スケール・ミラーで面に垂直なまま） | —（列が無ければ陰影なし） |
| `uv` | Point | Vec2 | テクスチャ座標。**3D のみ**。`(0, 0)` が画像の左上で `v` は下向きに増える（FrameBuffer の行と同じ向き）。`scene.render` は画像を**この列で**サンプルし、暗黙の矩形 UV を持たない | —（列が無ければ `(0, 0)`） |
| `Cd` | Point/Instance | Color | 色（＝塗り色。`style.fill` が書く）。**Point ドメインの `Cd` は、パスの頂点に書くと線の頂点色になる**（塗りには効かない。下記） | Instance: 白（色味）。Primitive: `rasterize` の `color`。Point: パスの頂点なら所属プリミティブの線色、それ以外は `color` |
| `alpha` | Point/Instance | F32 | 不透明度 | 1 |
| `pscale` | Point | F32 | ポイント描画径 | 2（`DEFAULT_PSCALE`） |
| `fill` | Primitive/Instance | Bool | 塗りの有無。`rasterize` の `fill` パラメータが既定（`style.fill` が書く） | `rasterize` の `fill`（囲むインスタンスの `fill`） |
| `stroke_width` | Primitive/Instance | F32 | 線幅（0 = 線なし）。`rasterize` の `stroke_width` パラメータが既定（`style.stroke` が書く） | `rasterize` の `stroke_width`（囲むインスタンスの値） |
| `stroke_color` | Primitive/Instance/Point | Color | 線色。未設定なら `Cd`（＝塗り色）にフォールバック（`style.stroke` が書く）。**Point ドメインの列はパスの頂点ごとの線色になる**（下記） | 囲むインスタンスの `stroke_color`、無ければ自分の塗り色。Point: Point の `Cd`、無ければ所属プリミティブの線色 |
| `stroke_align` | Primitive | I32 | 線の位置。0=中央 / 1=内側 / 2=外側。未設定は中央。開いたパスには内側・外側が無いので常に中央（下記）。`style.stroke` の `stroke_align` パラメータ（center / inside / outside）が書く。中央かつ列が無いときは列を作らない | 0（中央） |
| `dash` | Detail | Str | 破線パターン（`"4,2"` 形式。空なら実線。`style.dash` が書く） | —（Detail。連結しない） |
| `dash_offset` | Detail | F32 | 破線の開始位置（`style.dash` が書く） | —（同上） |
| `cap` | Detail | I32 | 端点の形。0=butt / 1=round / 2=square。未設定は round（`style.stroke` が書く） | round（Detail。連結しない） |
| `join` | Detail | I32 | 角の形。0=miter / 1=round / 2=bevel。未設定は round（`style.stroke` が書く） | round（同上） |
| `age` / `life` | Point | F32 | パーティクル経過/寿命（フレーム。`particle.simulate` が書く） | —（`field.attribute` の `default`） |
| `velocity` | Point | Vec2 | 速度（px/秒。`particle.simulate` が書く） | —（同上） |
| `piece` | Primitive | I32 | ピース番号（どの破片に属するか）。`geometry.iterate` が既定でこの列の値ごとにジオメトリを割る（REQ-CORE-013）。fracture が書く | —（`geometry.iterate` は列が無いとエラー） |
| `u` | Point | F32 | パスパラメータ 0..1。**primitive ごとに正規化**する（`attribute.curveu` が書く。閉パスは閉じる区間の分だけ終点が 1 に届かない） | —（同上） |

### 欠けた列の埋め方（無いときの値）

予約属性の列が**無い**ことを、読み手は型のゼロと別の値として読む（上の表の
「無いとき」列）。`ravel_core::geometry::absent`（`absent` / `absent_column`）が
その**正**で、列を埋める箇所は型ゼロでなくここから値を取る。

- 埋める箇所は、`geometry.merge`（Point / Primitive / Instance）、`expand_instances`
  （ホストと各インスタンスのソースのブロック）、`attach_piece_attributes`（ピースの
  行をインスタンスへ配る）、`field.apply` の `create_if_missing`（対象列が無いとき作る
  列）、`style.*` の group 外の行（`style.rs` の既定は `absent` の `DEFAULT_*`）。
  `rasterize` の既定（`alpha` 1、点の半径 2、色味の白）も同じ定数を読む
- **予約されていない列と、予約名に予約外の型が載った列（`Cd` が `Vec3` など）は
  型ゼロのまま**。`absent` は予約型と一致する列にだけ予約の意味を当てる
- **定数で表せる属性**（`alpha` 1、Instance の `scale` `(1, 1)`、`pscale` 2、
  Instance の `Cd` 白、`rot` / `shear` / `source_index` / `stroke_align` / `in_tan` /
  `out_tan` の 0）は厳密に埋める。欠けていた側は欠けていたときと同じに描かれる
- **継承する属性**（`fill`、`stroke_width`、Primitive / Point の `Cd`、`stroke_color`）の
  「無い」は、`rasterize` のパラメータや囲むインスタンスから継承するという意味で、
  密な列は「意見なし」を持てない。そこで**`rasterize` テンプレートの既定で実体化する**
  （`fill = true`、`stroke_width = 0`、色は白）。`style` の group 外の行と同じ方針
- **他の属性へのフォールバック**は、埋める時点で**同じ側**の参照先の値を行ごとに
  写す。Primitive / Instance の `stroke_color` はその側の `Cd`（無ければ白）、Point の
  `Cd` / `stroke_color` はパスの頂点なら所属プリミティブの線色（Primitive の
  `stroke_color` > Primitive の `Cd` > 白）、パスに属さない点は白（`stroke_color` は
  先に Point 自身の `Cd`）。`attach_piece_attributes` は、欠けた Instance の
  `stroke_color` を同じ出力行の `Cd` から解決し、既にある出力列は上書きしない
- **既知の限界**: 写した後の値は、下流で `Cd` を変調しても追随しない（「無い」なら
  追随した）。`rasterize` のパラメータを既定から変えた・`color` ピンを繋いだ・囲む
  インスタンスが `fill` / `stroke_*` を持つときも、埋めた側はテンプレート既定で描かれる。
  「消える」よりは常に近い
- `index` は対象外（`geometry.merge` は両側の `index` をそのまま連結し、片側が欠ければ 0。
  `sort` / 展開は振り直す）。Detail は連結しない（A の勝ち）

### パスの頂点色と線の整列

`rasterize` が線を引くときの規則。実装は CPU / GPU とも同じ per-pixel 評価
（`docs/implementation/M6-expression/path-shading.md`）。

**頂点色**（線だけ。塗りは常にプリミティブの 1 色）:

- 線の色は**最近傍セグメントの両端の頂点色を、その上の位置 `t` で線形補間**したもの。
  ベジェ（`in_tan` / `out_tan`）は平坦化後の各頂点に制御多角形上のパラメータ
  （`i + t`）で色を振るので、曲線に沿って連続に変わる
- 色の優先順位: **Point の `stroke_color` > Point の `Cd` > プリミティブの
  `stroke_color` > プリミティブの `Cd` > `rasterize` の `color`**。より細かい
  ドメインを先に引く。Point の `alpha` とプリミティブの `alpha`、囲むインスタンスの
  色味は掛かる
- **塗りは Point の `Cd` を無視する**（案 A）。塗りの内部には頂点色から補間する自然な
  規則が無く、平均や先頭を採ると既存の絵が黙って変わるため。塗りの色は従来どおり
  プリミティブの `Cd`、無ければ `rasterize` の色
- `stroke_width = 0`（線なし）なら頂点色があっても何も描かれない
- 頂点色を持たないパスは per-pixel 走査をしない（従来の 1 色の経路）。CPU の被覆
  （どれだけ濃いか）は引き続き zeno が決めるので、破線・端点・角の形は頂点色でも効く

**`stroke_align`**（閉じたパスの線だけ）:

- 線は符号付き距離（内側が負）の帯: 中央 `-w/2..w/2`、内側 `-w..0`、外側 `0..w`
  （`w` は線幅）。境界は 1 画素でぼかす
- **内側・外側のとき CPU も zeno を使わず**この帯で被覆を作る（整列は被覆そのものを
  変えるため）。したがって**`cap` / `join` / `dash` は効かず、丸端・丸角の実線**になる。
  GPU も同じ式なので、`dash` などで CPU へ落ちても同じ絵になる
- **開いたパスに内側・外側は無い**ので、`stroke_align` が 1 / 2 でも中央として描く
- 複数の閉じたパスは 1 つの塊として巻き数を数える（穴は外側として扱う）
- 外側は線幅いっぱいまで外へ出るので、`ops::drawn_bounds` の外接は
  `stroke_align` に 2（外側）が 1 つでもあれば線幅を 2 倍にして伸ばす

`ravel_core::geometry::path_sample`（弧長でパスを引く関数）と、`rasterize` の
非公開の per-pixel `path_sample`（画素から見たポリラインの距離・巻き数・最近傍セグメント）は
名前が同じだけの別物。

### 位置の次元（REQ-3D-003）

`P` の列型は**ジオメトリごとに Vec2 と Vec3 のどちらも許す**。3D 位置を
別属性（`Pw` 等）に分けて `P` を投影後の値にする設計は**採らない** —
位置の情報源が 2 つになり、どちらが新しいかをノードごとに意識する必要が
生じて同期漏れのバグを招く。

投影は `scene.render` の内部で行い、**ジオメトリの `P` を書き換えない**。

**次元はドメインごとに独立**。`Geometry::validate` は Point / Instance
ドメインの `P` が Vec2 か Vec3 であることだけを課す。列は同種なので
ドメイン内の型一致は自動的に保たれ、Point が Vec2 で Instance が Vec3 と
いった組み合わせは許す（複製の実体が 2D、配置が 3D という形が成立する）。

2D 前提のノードが Vec3 の `P` を受けたときの挙動は種別ごとに決める。

| 分類 | 挙動 |
|---|---|
| 変換系（`geometry.transform`） | 成分数で分岐して対応する |
| 境界系（`Geometry::bounds` / `ops::drawn_bounds` / `bounds_center`） | 対応する。`bounds` は 2D の `Rect` なので xy 範囲を返す |
| 属性系（`attribute.set` / `.promote` / `.transfer`、`field.apply`） | 次元非依存で素通しする |
| 要素操作系（`geometry.merge`、`geometry.blast` / `sort` / `switch`） | 次元非依存 |
| 複製系（`scatter.*`） | 対応する（3D-6）。3D のソースまたは 3 次元目の指定で `P` が Vec3 の配置を出す。`center_input` は 3D ソースを 3 軸の bbox 中心で再センタリングし、`path_array` は Vec3 のパスを 3D の弧長で歩く。下記「3D 複製」 |
| 弧長・パス前提（`attribute.path_sample`、`geometry.resample` / `measure` の path 系、`attribute.curveu`） | **明示エラー**。黙って xy に射影しない |
| ラスタライズ（`rasterize`） | **明示エラー**。3D は `scene.render` で描く |

**明示エラーは `GeometryError::RequiresPlanarP`**（`{操作名} requires 2D
positions: `P` is Vec3 …`）。「この操作は 2D の `P` を要求する」ことが
メッセージだけで分かる形にし、上流で `anyhow` へそのまま載せる。

#### `as_vec2` 呼び出しの棚卸し（3D-1a 着手時点: 58 箇所 / 12 ファイル）

`P` を読むのは 58 箇所のうち **35 箇所**（残り 23 箇所は `anchor` / `scale` /
`in_tan` / `out_tan` / `resolution` など**恒久的に Vec2 の列**を読むか、
`typed_accessors!` マクロの定義そのものなので次元の影響を受けない）。
35 箇所の内訳は**製品コード 13 箇所・テスト 20 箇所・例 2 箇所**。

製品コード 13 箇所の分類:

| 箇所 | 分類 | 挙動 |
|---|---|---|
| `geometry/container.rs` `positions_bounds`（`ops::drawn_bounds` の Point 域の部品） | 3D 対応 | Vec2 / Vec3 の xy 範囲から `Rect` |
| `geometry/ops.rs` `drawn_bounds` のインスタンス走査 | 明示スキップ | インスタンスの `P` が Vec3 なら何も置かない。`rasterize` は `as_vec2` で読み、`expand_instances` は `require_planar` で落とすので、**描かれないものを測らない**ため |
| `geometry/ops.rs` `bounds_center`（2 箇所: point → instance フォールバック） | 3D 対応 | `Vec3` を返す。2D は z = 0 |
| `geometry/ops.rs` `positions`（`attribute.transfer` が使う） | 3D 対応 | 3 成分距離。2D は z = 0 なので算術が一致する |
| 同上（`path_sample` が使う） | 明示エラー | 弧長は 3D で未定義 |
| `nodes/geometry.rs` transform: point `P` | 3D 対応 | Vec3 は 3 成分（スケール → ZYX オイラー → 平行移動） |
| `nodes/geometry.rs` transform: instance `P` | 3D 対応 | 同上。`rot` / `scale` / `shear` は 2D 専用属性のまま。node の変換は各インスタンスの配置へ `InstanceTransform::compose` で厳密に合成する |
| `geometry/field.rs` `apply_field` | 次元非依存 | `P` は書き換えない。フィールドのサンプル位置は xy 射影（3D フィールドは将来拡張） |
| `nodes/rasterize/mod.rs` × 4（GPU flatten / CPU raster、各 point + instance） | 明示エラー | 入口で検証し、インスタンスソースも再帰的に見る |
| `nodes/scatter/mod.rs` `instance_source`（`center_input`） | 当初は明示エラー → **3D-6 で対応に変更** | `anchor` は Vec2 のみで 3D の基準点を持てないので、3D ソースは anchor を読み書きせず 3 軸の bbox 中心で再センタリングする |
| `nodes/scatter/mod.rs` `path_array` | 当初は明示エラー → **3D-6 で対応に変更** | Vec3 のパスを 3D の弧長で歩く（Mesh は引き続き明示エラー） |

テスト 20 箇所と例 2 箇所は**既存の 2D ケースをそのまま検証し続ける**ので
変更しない（`P` が Vec2 のままなら `as_vec2` は今までどおり通る）。3D の
挙動は新しいテストで追加する。

### プリミティブ種別（REQ-3D-003）

`Primitive` は `Path`（折れ線）と `Mesh`（三角形メッシュ）の 2 種別。
**種別と `P` の次元は独立した軸**で、Vec2 の `P` を持つ平面の三角形分割も、
Vec3 の `P` を持つ 3D 折れ線も、どちらも成立する。

```text
Primitive = Path { verts: Range, closed }
          | Mesh { verts: Range, indices: Range }
```

`Mesh` の `indices` は `Geometry` が 1 本だけ持つ**共有インデックス列**
（`Vec<u32>`）への範囲で、3 個ずつ 1 三角形として読む。`AttributeSet` の
列と同じく `Arc` で構造共有し、点だけを編集したコピーがインデックス列を
複製しないようにする（REQ-CORE-004）。

**インデックスの値は `verts.start` からの相対オフセット**とする。絶対の点
インデックスにすると `geometry.merge` が連結のたびに全三角形を書き換える
ことになるが、相対なら `verts` と `indices` の 2 つの範囲をずらすだけで
済み、インデックス列は追記のみで動く。`Geometry::validate` は
`indices` 範囲が共有列に収まること・3 の倍数であること・各値が
`verts.len()` 未満であることを検査する。

Path 前提のノードが `Mesh` を受けたときの挙動は種別ごとに決める。

| 分類 | 挙動 |
|---|---|
| 構造検査（`Geometry::validate`） | 対応する。`verts` の範囲検査に加え、インデックス列の範囲・3 の倍数・頂点数未満を検査 |
| 要素操作系（`geometry.merge`、`geometry.blast` / `switch`） | 種別非依存で素通しする。`Primitive::shifted` が両 variant を同じ 2 オフセットで再配置する |
| `geometry.sort` | Primitive / Instance ドメインは種別非依存。**Point ドメインの並べ替えは Mesh で明示エラー**（`RequiresPathPrimitives`） |
| 属性系（`attribute.set` / `.promote` / `.transfer`、`field.apply`） | 種別非依存で素通しする。列だけを触りトポロジを見ない |
| 弧長・パス前提（`attribute.path_sample` / `scatter.path_array`、`geometry.resample` / `measure` の path 系、`attribute.curveu`） | **明示エラー**。Mesh に弧長は定義されない。黙って読み飛ばさない |
| ラスタライズ（`rasterize`） | **明示エラー**。三角形は `scene.render` が描く |

**明示エラーは `GeometryError::RequiresPathPrimitives`**（`{操作名}
requires path primitives: …`）。`RequiresPlanarP` と同じ粒度で、「この操作は
Path を要求する」ことがメッセージだけで分かる形にする。

**読み飛ばしを禁じる理由**: 弧長・ラスタライズ系のループはプリミティブを
走査して `Path` にだけ反応するので、Mesh を単に無視すると mesh のみの
ジオメトリは空の結果（空フレーム / 0 コピー）になり、混在ジオメトリは
面だけが黙って消える。どちらも原因の手がかりが残らないため、入口で拒否する。

#### `Primitive::Path` 参照の棚卸し（3D-1b 着手時点: 53 箇所 / 7 ファイル）

53 箇所のうち**挙動の判断が要るのは 8 箇所**（残り 45 箇所は Path を
構築するだけの箇所 6・文書コメント 3・既存テスト 36 で、種別が増えても
判断が生じない）。

挙動の判断が要る 8 箇所の分類:

| 箇所 | 分類 | 挙動 |
|---|---|---|
| `geometry/container.rs` `validate` | 対応 | `verts` 検査に加えインデックス列を検査 |
| `nodes/geometry.rs` `merge`（destructure + 再構築の 2 箇所） | 種別非依存 | `Primitive::shifted` で両 variant を再配置し、インデックス列を連結 |
| `nodes/rasterize/mod.rs` `path_vertex_mask` | 種別非依存 | `Primitive::verts()` で参照点を覆う |
| `geometry/ops.rs` `path_sample` | 明示エラー | 弧長は Mesh で未定義 |
| `nodes/rasterize/mod.rs` × 2（GPU flatten / CPU raster の走査） | 明示エラー | 入口の `ensure_planar_paths` で検証し、インスタンスソースも再帰的に見る |
| `nodes/scatter/mod.rs` `collect_path_segments` | 明示エラー | 弧長前提。`path_array` の入口で検証 |

構築 6 箇所・テスト 36 箇所は**既存の 2D ケースをそのまま検証し続ける**ので
変更しない（Path を作る側は種別が増えても影響を受けない）。Mesh の挙動は
新しいテストで追加する。

#### 基本プリミティブ（`mesh.box` / `sphere` / `cylinder` / `plane`、REQ-3D-005）

どれも `Primitive::Mesh` を 1 つ出し、点属性に `P`（Vec3）・`N`（単位ベクトル、
立体の外向き）・`uv` を書く。`center`（Vec3、`ParamRole::Position` で Viewer の
X / Y から掴める）と分割数を持つ。

- **軸**: 円柱・球の軸は Y。平面は XY 平面でカメラに向く（`N = (0, 0, -1)`、
  `scene.render` が画像を貼る単位 quad と同じ向き）。シーン空間は +Y 下なので
  「上」は −Y で、球の第 1 極は `y = -radius`、`uv.v = 0` もそこ
- **巻き**: `(b - a) × (c - a)` が頂点法線の向き（外向き）。ビルダーが法線と
  突き合わせて決めるので、面ごとの手書きの巻きは無い。レンダラは面を
  カリングしない（巻きは押し出し・読み込みが合わせるための約束）
- **硬い辺は頂点を共有しない**: 頂点は法線と `uv` を 1 つずつしか持てないので、
  ボックスは面ごとに頂点を持つ（分割 1 で 24 頂点 / 12 三角形）
- **球の極**: 極は 1 点でなく **セグメント数個の頂点**（位置は軸上で一致、法線は
  ±Y ちょうど、`uv.u` はセグメントの中央、`v` は 0 / 1）で、極の帯は
  セグメントごとに 1 三角形（扇）。縮退した（面積 0 の）三角形は作らない。
  継ぎ目は各リングの先頭頂点の複製で閉じる（`u = 0` と `u = 1`）
- **`uv`**: 原点は左上、`v` は下向き。ボックスの各面は外から見て鏡像にならない向き
- **分割数**: 球 `segments ≥ 3` / `rings ≥ 2`、円柱 `segments ≥ 3`、他は ≥ 1。
  下回る値は最小値へ丸める。頂点数が 4,000,000 を超える指定は評価エラー
  （`MAX_MESH_VERTICES`。除算の積で膨らむので、打ち間違いが確保失敗にならないため）
- **トランスフォームセクションを持つ**: `geometry.transform` が `N` を逆転置で回し、
  ミラーでは巻きを反転するので、回転・拡大・ミラーしたプリミティブも法線が正しい
  （下記「変換と法線」）。`center` が掴める点で、セクションは追加の移動

### 3D 複製（REQ-3D-009）

`scatter.*` は次のとき **3D で配置**する。それ以外は今までどおり 2D の列
（`P`: Vec2、`rot`、`scale`）を、列の種類も数値も変えずに出す。

- **3D のソースがつながっている**（Mesh を持つ、または点 / インスタンスの `P` が
  Vec3）。3D カメラが見るものを平面の配置に載せても行き場が無いので、
  ノードのパラメータに依らずソースが決める
- **ノード自身が 3 次元目を求められている**: `scatter.grid` の `count_z > 1`、
  `scatter.circular` の `axis` が `z` 以外、`scatter.scatter` の `area_z > 0`、
  `scatter.path_array` の入力パスが Vec3

3D 配置の出力は `index` / `P`（Vec3）/ `orient`（Vec4）/ `scale3`（Vec3）。
`rot` / `scale` は書かない（無い列は恒等なので、書く意味が無い）。

| ノード | 3D の配置 |
|---|---|
| `scatter.grid` | `count_x × count_y × count_z`、x → y → z の順（x が最速）、**z も原点を中心**にする。`spacing_z` が z の間隔。z の位置は `translate`（トランスフォームセクション）で動かす |
| `scatter.circular` | `axis`（`z` / `x` / `y`）まわりの輪。`z` は XY 平面（2D の輪）、`y` は XZ 平面、`x` は YZ 平面。`align_rotation` が有効なら**どの軸でもコピーのローカル +X が外向き**になる（2D の `rot = angle` と同じ意味）。`y` の輪は +X から始まり右手系で −Z へ進む。`x` の輪は軸が +X なので +Y から始まる |
| `scatter.scatter` | `area_z` の奥行きの体積（z は 0 中心）。x / y は同じ seed の 2D の散布と**同じ値**。各コピーの姿勢は一様ランダムなクォータニオン（Z まわりだけではない） |
| `scatter.points` | 点の `P` が Vec3 なら 3D。姿勢は点の `orient`、スケールは点の `scale3` × `pscale`。`rot` / `scale` は書かずに点から引き継ぐ（「パーティクル」節） |
| `scatter.path_array` | Vec3 のパスを 3D の弧長で歩く。コピーの姿勢は +X を接線へ向ける最短回転（平面の接線では 2D の `rot = atan2` と同じ Z まわりの回転。真後ろの接線は Z まわり半回転） |

**`center_input`**: 3D のソースは `anchor`（Vec2）を読み書きせず、**3 軸の bbox 中心**で
再センタリングする。`anchor` に z を持たせる余地が無いため。

**複製数の上限**: 1 ノードが置けるコピーは `MAX_INSTANCES`（1,000,000）まで。
超える指定は評価エラー。個数は整数の積（1000³ は 10 億）なので、桁の打ち間違いが
確保の失敗ではなく読めるエラーになるため。2D の最大（1000 × 1000）はちょうど上限で、
今までどおり通る。

#### `rot` / `orient`、`scale` / `scale3` の優先関係

インスタンスの次元は `P` で分かれる。**`P` が Vec2 なら 2D の配置**（`InstanceColumns`、
`rot` / `scale` / `shear` だけを読み、`orient` / `scale3` は見ない）、**Vec3 なら 3D の
配置**（`InstanceColumns3`）。3D では 2D の列が `orient` / `scale3` に**負けず合成される**:

```text
回転   = orient · Rz(rot)            （rot は orient より先、ソースのローカルで効く）
スケール = scale3 ⊙ (scale.x, scale.y, 1)
配置   = offset + 回転 · (スケール ⊙ p)
```

無い列は恒等なので「両方あるのに片方が死ぬ」場合が無い。`orient` が `rot` を上書きする
規則にしなかった理由は、**3D の複製に対しても `rot`（スカラー 1 本）をフィールドで
変調できる**ようにするため。上書きにすると、`scatter.*` が `orient` を書いた瞬間に
`field.apply` で `rot` を動かしても何も起きなくなる。`orient` は読むときに正規化する
（フィールドが非正規化のクォータニオンを書いても姿勢になる）。`shear` は 3D では読まない。

実装は `Geometry` の `InstanceColumns3::placement` / `InstancePlacement3::apply`。

#### 3D 配置の展開と法線

`expand_instances` は、インスタンスの `P` が Vec3 のとき 3D の規則で展開する
（`scene.render` はこれを通すので描ける。2D の経路は列も数値も従来のまま）:

- **Vec2 のソースは z = 0 の Vec3 へ昇格**してから配置する
- 点の `P` は配置全体（`offset + 回転 · (スケール ⊙ p)`）を受ける
- **`N` は線形部分の逆転置**（`R · S⁻¹`、余因子で書くのでスケール 0 でも割らない）
  を掛けて**正規化**する。非一様スケールで法線が回転しただけの値にならないのはこのため
- **ミラー**（スケールの負成分が奇数個）は、法線を外向きに保ったまま、三角形の
  巻きを反転して法線と一致させる。行列式の符号で判定する
- ベジェ接線（`in_tan` / `out_tan`）を持つソースは明示エラー（`TangentsIn3D`）。列が
  Vec2 で、3D 配置は接線を平面から出してしまい、平面成分だけを残すと黙って曲線が崩れる
- `N` は Point ドメインだけ（Primitive ドメインの `N` は持つノードが無い）
- 接線の拒否は配置の値に依らない（恒等の配置でも同じ）。`geometry.transform` も同じ規則で、
  Vec3 のジオメトリが Vec2 の接線を持つとき、XY 平面を出る回転（X / Y まわり）は
  `TangentsIn3D`、平面を保つ変換（Z まわりの回転・xy スケール・z の移動やスケール）は
  接線を 2D のまま変換する

### 変換と法線

`geometry.transform`（とトランスフォームセクション）も同じ規則を使う。

- Point の `N`（Vec3）は線形部分の逆転置で回し、正規化する。ミラーでは Mesh の
  巻きを反転する（グループ指定のときは頂点が全部対象の Mesh だけ）
- **Vec3 のインスタンス**は、ノードの変換を配置へ合成する: 回転は `orient` に
  `R · orient` として畳み（`rot` は `orient` より前に効くので触らない）、スケールは
  `scale3` に `S ⊙ scale3` として掛ける。**一様スケール、または回っていない
  インスタンス**では厳密。**非一様スケールを回ったインスタンスに掛けると
  せん断が要り、3D の配置にはその列が無い**ので、近似せず明示エラーにする
- Vec2 の `P`（2D）は従来どおり（`rot` / `scale` / `shear` へ `InstanceTransform::compose`）

### 回転の表現（REQ-3D-003）

**オーサリングと要素で分ける。**

| 用途 | 表現 | 理由 |
|---|---|---|
| 人がキーフレームを打つ回転（Scene オブジェクト、レイヤー殻、ノードパラメータ） | オイラー角の成分別チャンネル（`Channel3`） | 統一アニメーションチャネル（REQ-CORE-007）は**成分ごとに独立補間する**ため、クォータニオンをキーフレーム対象にできない（成分別補間は回転にならない） |
| 要素ごとの回転（Instance / Point 属性） | クォータニオン（`orient`: Vec4） | ノードが計算する値でチャンネルを通らない。slerp や look-at をノード内で正しく書ける |

**回転順は ZYX（外因性 = 固定軸まわり、Z → Y → X の順に適用）に固定する。**
列ベクタへの行列積では `Rx * Ry * Rz`。等価な内因性の順序は X → Y' → Z''。
実装とテストで pin し、後から変えない（既存プロジェクトの姿勢が変わるため）。

変換は内部で行列に畳んで適用するが、**行列を属性として持たない**
（16 float / 要素になり、position / rotation / scale を別々に変調できなくなる）。

回転の数学（オイラー ⇄ クォータニオン、合成、slerp、3x3 行列）は
`geometry::rotation` が単独で持つ。各ノードで三角関数を書き下ろさない。
クォータニオンの成分順は `(x, y, z, w)` で、`orient` 列の要素と一致させる。

**Y が ±90°（ジンバルロック）の姿勢からオイラー角へ戻すときは、X を 0 とし、
結合した回転量を Z に載せる。** この縮退では行列から復元できるのは X と Z の
和（+90°）か差（−90°）だけで、分配の仕方を選ぶ必要がある。復元した 3 値を
再度行列に畳めば同じ姿勢になる（変わるのはオイラー角の組であって姿勢ではない）。

### Primitive の種別と 2D/3D 命名規約

`Primitive` は `Path` と `Mesh` の 2 種別を持つ。**各ノードは種別を網羅して
扱い、未対応の種別で panic しない**（明示エラーか素通しかをノードごとに宣言し、
この仕様書に記載する）。

2D と 3D で**アルゴリズムが本質的に分岐する**ノードだけ variant を作る。
位置の次元で分岐すれば済むものは 1 ノードで両方を扱う。

| | ラベル | type_key |
|---|---|---|
| 次元非依存 | `Transform` | `geometry.transform` |
| 2D 専用（3D 兄弟あり） | `Cell Fracture` | `geometry.cell_fracture` |
| 3D 版 | `Cell Fracture 3D` | `geometry.cell_fracture_3d` |

- **3D だけ `_3d` を付ける。** 2D は素の id にする。既存プロジェクトの
  type_key が変わらないので、3D 版を後から足してもマイグレーションが不要
- **ラベルも 3D だけ明示する。** 既定（2D / 次元非依存）に印を付けない。
  `3D` 兄弟の存在そのものが素の側を 2D 専用だと示す
- variant を作る例: `cell_fracture` / `path.boolean` 対 `mesh.boolean` /
  `shape.*` 対プリミティブ生成
- variant を作らない例: `geometry.transform`、`field.apply`、`attribute.*`、
  `geometry.blast` / `sort`、`scatter.*`

### 型変換規約

- Shape 系ノードは FrameBuffer 直描きを廃止し `Geometry` を出力する。
- `Geometry → FrameBuffer` は明示の Rasterize ノードのみが行う
  （パス塗り/ストローク: zeno、ポイント: スプライト描画）。
- **`Scene → FrameBuffer` は `scene.render` のみが行う**（REQ-3D-001）。
  Mesh を含むジオメトリは `rasterize` ではなく Scene 経由で描く。
  `Geometry → Scene` は `scene.add` が 3D 変換と組にして行う。
  描画は不透明 Mesh の深度パスと、半透明 Mesh・画像インスタンス・Path を
  オブジェクト単位の view 空間重心 `z` で back-to-front に並べる第 2 パスの
  2 段で、第 2 パスは深度を**読むが書かない**。**交差する半透明同士は
  保証しない**（オブジェクト単位のソートの帰結）。面は両面描画（カリング
  しない）。Path オブジェクトは `P` をカメラで画素へ投影してから `rasterize`
  と同じ解析的な経路で描く — 曲線（`in_tan` / `out_tan`）は投影の前にシーン空間で `rasterize` と同じ平坦化器で折れ線にする（許容誤差は最も近い点の画素 / 単位で 0.25 画素以下。`z` は両端の `z` を制御点とする 3 次）。線幅・スプライト半径は
  オブジェクトの重心位置での画素 / 単位で一律に拡縮し、cap / join / dash は
  効かない。投影前に近クリップ面で切り、カメラの手前側だけを描く（閉じたパスは
  見える部分ごとの閉じた多角形で塗り、線は近クリップ面に沿う辺を除いた折れ線で引く。曲線は平坦化が先なので折れ線として切れる）。画像インスタンスは `uv` 付きの単位正方形に貼った Mesh として
  描かれ、サンプラは Mesh の `uv` 列だけを読む。
- 既存 Layer ソース `Shape` はコンパイル時（composition/compile.rs）に
  `ShapeGeometry → Rasterize` チェーンへ展開する。
- `Table`（REQ-DATA-001）は行×型付き列。`Table → Geometry` はバインディング
  ノード（REQ-DATA-002）が行う。

## フィールド

```rust
/// 位置（と任意の入力属性）から値への純関数。バッチ評価が基本。
pub trait Field: Send + Sync {
    fn sample(&self, input: &FieldSample<'_>) -> AttributeArray;

    /// 自身とラップしているフィールドを含むおおよそのバイト数。
    /// `FieldValue` の `NodeData::byte_size` を通じてキャッシュ予算に載る。
    /// **既定実装は置かない**（`0` は黙った過少計上になる）。
    fn byte_size(&self) -> u64;
}

/// フィールドが読める入力。追加してもシグネチャを壊さないよう構造体で渡す。
pub struct FieldSample<'a> {
    pub positions: &'a [Vec2],
    /// サンプル対象ドメインの全属性。`index` / `id` / 任意のユーザ列を
    /// 駆動値にできる。
    pub attributes: &'a AttributeSet,
    pub ctx: &'a EvalContext,
}
```

- `Field` はノード間を流れる型（`Arc<dyn Field>` を包む `FieldValue`）。
  遅延評価であり、サンプリングは消費側ノードが行う。
- ビルトイン: ノイズ（simplex/fbm）、フォールオフ（球/線形/パス距離）、
  属性読み出し（`field.attribute`。`index` 等を駆動値にする。列の
  `[min, max]` を `[0, 1]` へ写す `normalize` 付き）、
  カーブリマップ、カラーランプ（`field.ramp`。スカラーを `in_min` /
  `in_max` で正規化しストップ列で色を引く。**数値から色を作れる唯一の
  フィールド**で、スカラーフィールドではグレースケールにしかならない
  `Cd` / `stroke_color` の変調に色相を与える）、
  画像サンプラ（FrameBuffer を UV 参照、未実装）、
  式（`field.expression`。要素ごとに評価する REQ-CORE-015 で、言語は
  REQ-CORE-014 と共通の専用スカラー式言語。**Lua ではない** —
  Lua は REQ-CODE-001 のコード Layer 専用）、
  時刻（`field.time`。`frame` / `seconds` / `normalized` を `scale` /
  `offset` 付きで返す。変調をアニメーションさせる駆動源）、
  定数（`field.constant`。`multiply` と組んで減算・除算を表す）、
  オーディオ由来スカラー（REQ-MEDIA-003 と接続）。
- 合成: Add / Multiply / Max / Blend ノードで `Field` 同士を結合。
- 消費地点: 属性変調ノード（`attr = field(P)`）、パーティクルフォース、
  per-instance パラメータ変調、統一チャネル値ソース（REQ-CORE-007）。

### 変調の書き戻し（`field.apply`）

サンプルした値を既存の属性列へ書き戻す規約。`apply_field` と
`FieldApply` が実装する。

**合成モード**は `Set` / `Add` / `Multiply` / `Min` / `Max` の 5 種。
`amount` は合成結果への補間率として全モード共通に作用する。

```text
result = existing + (combine(existing, sampled) - existing) * amount
```

- 既定は `Set`。この式に入れると `existing + (sampled - existing) * amount`
  となり、単純なブレンドと項まで一致する。独立した `Blend` モードは
  持たない（`Set` + `amount` と同じものになる）。
- `amount` は `0..=1` にクランプする。**`amount = 0` は入力列をそのまま
  返す**（ビット等価）。ゼロ補間でも合成演算を先に評価すると `-0.0` が
  `+0.0` に化け、中間値が溢れた場合は `inf * 0 = NaN` になるため。

**成分マスク**（`components`）は、スカラーフィールドを多成分属性へ適用する
ときに書き換える成分を選ぶ。成分は位置で解決するので `x`/`r`、`y`/`g`、
`z`/`b`、`w`/`a` は同じ枠を指し、`"xy"` / `"rgb"` / `"a"` のように並べる。

- **未指定は「対象型が決める」**。Color / Vec4 は `rgb`（アルファを保つ）、
  それ以外は全成分。スカラー値は選択された全成分へブロードキャストされる
  ので、既定でアルファも書くと「暗くすると同時に透明になる」。
  アルファを動かすには `a`（または `rgba`）を明示する。
- 対象型に無い成分だけを指定した場合（`Vec2` に `"z"`）は黙って no-op に
  せず、警告して全成分へフォールバックする（group 名と同じ規約）。
- 逆方向（ベクタフィールド → スカラー属性）は無い。スカラー以外の
  フィールドは既存列との**型完全一致**を要求する。

**変調できる型**は `F32` / `Vec2` / `Vec3` / `Vec4` / `Color`。
`I32` / `Bool` / `Str` は成分を持たないので
`FieldError::UnsupportedAttributeType` で拒否する。判定は `amount` の
評価より前に行うので、`amount = 0` でも同じエラーになる。

対象列が無い場合は既定で作る（`create_if_missing`）。`stroke_color` /
`stroke_width` のように誰かが変調するまで存在しない属性を、前段に
`attribute.set` を挟まずに変調できるようにするため。

作る列の中身は、上の「欠けた列の埋め方」の**不在値**（`geometry::absent`）で、
`alpha` への `multiply` は 1 起点、`scale` は `(1, 1)`、`pscale` は 2 起点で始まる。
型は、`Cd` / `stroke_color` が Color、`stroke_width` が F32、`fill` が Bool
（宣言の型で作るので数値合成はエラーになる）、不在値が float・ベクタ・色の予約名は
その型（スカラーフィールドが `scale` を作れば Vec2）。**不在値が I32 / Bool の予約名**
（`source_index` / `stroke_align`）と予約外の名前は、フィールドのサンプル型で作って
型ゼロで埋める（宣言の型にすると、これまで通っていたグラフが拒否されるため）。
Point の `Cd` をパスの頂点に作るときは、所属プリミティブの線色から始まる。

どの要素に作用するかは group が決める（下記「要素スコープ」）。`amount` は
soft な重み付け、`group` は hard な適用可否で直交する。

## ステートフル評価（sim キャッシュ）

### 問題

Hybrid Pull（REQ-CORE-002）は「フレーム t の値は t だけから決まる」前提。
パーティクル等は前フレーム状態に依存するため、そのままでは表現できない。

### 規約

実装は `ravel-core/src/eval/sim.rs`（設計の経緯は
[`../implementation/done/stateful-eval-plan.md`](../implementation/done/stateful-eval-plan.md)）。

```rust
pub trait StatefulProcessor: Send + Sync + 'static {
    type State: Send + Sync + 'static;     // Arc で保持されるフレーム状態
    fn initial(&self, ctx: &EvalContext, inputs: &SimInputs) -> Self::State;
    fn step(&self, prev: &Self::State, ctx: &EvalContext, inputs: &SimInputs)
        -> Self::State;                    // 純関数: (state_{t-1}, t) → state_t
    fn output(&self, state: &Self::State) -> Arc<dyn NodeData>;  // 下流が見る値
    fn byte_size(&self, state: &Self::State) -> u64;             // 予算への申告
}
```

登録は `stateful_processor(p)`（型消去のアダプタで包んだ `NodeProcessor`）。
下流のノードはステートフルかどうかを知らない。

- 評価エンジンはステートフルノードごとに **sim キャッシュ**（`NodeKey` →
  `SimTrack`、フレーム連続区間）を保持する。フレーム t の Pull 要求に対し、
  未計算区間 `[last+1, t]` を順に `step` して埋める。**`step` へ渡す入力と
  パラメータは、要求フレームではなく各 step のフレームで解決する**（入力は
  `TimeShift(node, frame)` スコープ）。そうしないと状態が「どのフレームで
  要求されたか」に依存する。サブネットのピン・調整レイヤーの `source`・
  反復のピースのように**スコープの外から `net.in` へ来る値も同じ**で、各 step の
  フレームで、それを作ったスコープに引き直す（`architecture.md` のバインディング）。
- **前方ジャンプ**: `EvalServiceConfig::sim_jump_frames` を設定したサービスは、
  それより長いジャンプに対し最後に届いた状態を `EvalUpdate::provisional =
  true` で即座に返し、評価ワーカー上で充填を続けて同じ世代の確定値を返す。
  充填中に新しい要求が来たら、その充填の答えは捨てる（計算済みのフレームは
  トラックに残る）。既定は無効で、有効にする側は暫定フラグを扱えること（ビューアは有効）。
- **無効化**: 引くたびに、上流サブグラフ（配線と `NodeOutput` バインディングで
  届くノード）の構造・種別・bypass・全パラメータ（キーフレーム・式を含む）と
  fps・コンプ基準のハッシュをトラックの記録と比べ、変化していたら**全区間破棄**
  する（v1）。ノードの位置・ラベルや上流でないノードの変更では破棄しない。
  上流が**スコープの外から読むもの**もハッシュに入る: `net.in` に届くなら束縛を
  作ったスコープのノードの上流、`layer.ref` の参照先レイヤーのネットワークと
  シェル、シェル読み（`layer.info` / `comp.info`・殻ノード）が読むシェル。
  外を読まない sim は従来のハッシュのままで、同じネットワーク内の無関係な編集で
  破棄されない。`layer.info` / `layer.ref` / 殻ノードのシェル読みはコンポジション単位（そのコンポの
  全レイヤーのシェル）で比べるので別レイヤーのシェル編集でも破棄されるが、`comp.info` は
  コンポの項目とレイヤー数だけを読むので兄弟のシェル編集では破棄されない。
  処理系の差し替え（`register` / `invalidate_node`）と全無効化は即座に
  トラックを落とし、ノードやレイヤーの削除は文書の差分から解放する。
  **影響開始フレーム以降のみ破棄する最適化は v2 で、未実装。**
- **決定性**: 乱数は `seed` パラメータ + `id` 属性由来のハッシュのみ。
  `step` は `ctx`（フレームと fps）・`prev`・渡された入力だけに依存する —
  解像度や品質を読むと状態が要求のされ方に依存するので読まない。
- sim キャッシュは汎用の評価キャッシュとは別の map で保持する（区間が
  順序を持ち、逐次充填という別のアクセスパターンだから）。バイト予算は
  REQ-CORE-006 の単一予算の中に**保護枠**（`CacheKind::Sim`）として確保し、
  通常のフレームキャッシュの圧力では削られない。sim 同士の退避は
  **トラック単位**。
- **トラック内の保持はチェックポイント**: トラック 1 本が保護枠を超えたら、
  保持する状態を開始フレーム・最新フレーム・`stride` の倍数に間引き、収まる
  まで `stride` を倍にする。保持されていないフレームの pull は直前の保持
  フレームから `step` でやり直す（`stride` 未満）。規則はフレーム番号と予算
  だけの関数で、状態の値は変わらない（`sim_cached_frames` は覆っている範囲、
  `sim_stored_states` は保持している数）。GPU 常駐の sim も VRAM 層で同じ規則を
  使う。ディスク層へのスピルは将来拡張とし、長期保持は明示
  キャッシュノードに寄せる。

### スクラブ挙動

| 操作 | 挙動 |
|------|------|
| 後方スクラブ（キャッシュ内） | キャッシュから即表示 |
| 前方再生 | 1 フレームずつ step（通常コスト） |
| 前方ジャンプ | 暫定表示 + バックグラウンドで区間充填 |
| 上流編集 | 影響区間破棄 → 再充填 |

## パーティクル（`particle.simulate`、REQ-MOGRAPH-002）

唯一のステートフルな組み込みノード（`ravel-nodes/src/particle.rs`、計画は
[`M6-expression/particle.md`](../implementation/M6-expression/particle.md)）。出力は Point ドメインだけの
Geometry で、状態そのもの。サブネットは作らず、エミッタとフォースは入力で渡す。
描画は既存のポイントスプライト（`pscale` / `Cd` / `alpha`）で、専用の描画ノードは無い。

| 入力 / パラメータ | 意味 |
|---|---|
| `emitter`（Geometry、任意） | 発生源。未接続は原点から発生。接続済みで発生源が空（点もパスも無い）なら**何も発生しない**（エラーにしない）。3D 位置・Mesh・Geometry 以外は何も発生せず、状態に入った瞬間に 1 回警告する |
| `force`（Field、可変グループ） | フォース。下記の規約 |
| `emit_from` | `auto`（最初のパス → ポイント → インスタンスの順で、あるもの）/ `points` / `path` / `instances`。`path` は**最初のパスの弧長**（`PathArcTable`）で一様にサンプルする |
| `rate` / `life` / `life_variance` | 発生数（毎秒）/ 寿命（フレーム）/ 寿命の幅（フレーム、±）。`rate × 1/fps` の端数は次のフレームへ繰り越す（取りこぼさない） |
| `initial_velocity` / `initial_spread` / `velocity_mode` | 発射速度（px/秒）/ 発射速度に足す円盤状のばらつき（px/秒）/ 向きの決め方。`fixed` は `initial_velocity` のまま、`random` はその速さでランダムな向き、`normal` はその速さでエミッタから外向き（パスは法線、点・インスタンスはエミッタ中心から外向き。向きが定まらなければ `random`） |
| `jitter` | 発生位置のばらつき（円盤の半径、px） |
| `drag` | 速さに比例する減速（毎秒）。**フィールドではなくパラメータ** |
| `force_direction` | スカラーのフォースが押す向き（既定 `(0, 1)` = 下） |
| `seed` / `max_points` | 乱数シード / 同時生存数の上限（既定 100000） |

**属性**（出力の Point ドメイン）: `P`（Vec2、px）、`velocity`（Vec2、px/秒）、`id`（I32、
発生順の通し番号で**寿命を通じ不変**）、`index`（I32、毎フレーム詰め直される配列添字）、
`age`（F32、経過フレーム。発生フレームが 0）、`life`（F32、寿命フレーム）。さらに
**エミッタの行が持つ属性（`Cd` / `pscale` / ユーザ列など。上の 6 つを除く）を継承する**
— 点はその点の行、パスは最寄りの頂点の行、インスタンスはそのインスタンスの行。
寿命・サイズ・色の制御は `age` / `life` を駆動値にした `field.attribute` →
`field.curve_remap` → `field.apply`（パーティクル専用のカーブ UI は無い）。

**1 フレームの順序**: 生存中の粒を積分 → `age + 1 >= life` の粒を削除 → 新しい粒を発生。
発生した粒は発生フレームでは動かない（`age` 0）。積分は前進オイラー:
`P' = P + v·dt`、`v' = v + (a − drag·v)·dt`（`dt = 1/fps`）。`life = L` の粒は `L`
フレーム見える。

**フォースの規約**:

- 各フレーム、`force` の**全フィールドを、生存中の粒の位置でバッチ 1 回ずつ**サンプルする
  （サンプルに渡る属性は粒の列なので `field.attribute("age")` が使える）。値は加速度
  （px/秒²）で、**加算**する。
- **スカラー**のフィールドは大きさで、`force_direction` の向きに掛ける。**`Vec2`** の
  フィールドは加速度そのもの。重力 = `field.constant` × `force_direction`、アトラクタ =
  `field.direction_to` × `field.falloff` × 強さ（`field.multiply` はスカラーを
  ベクタへ拡げる）。**フィールドごとの向きは持たない**（向きが要るなら `Vec2` を作る）。
- `Vec2` でもスカラーでもない（または長さの合わない）答えは 0 として扱い、状態に入った
  瞬間に 1 回警告する。

**上限と警告**: 発生で生存数が `max_points` を超える分は**発生させず**、上限に達した
フレームに 1 回だけ警告する（上限に居続けても毎フレームは出さない）。黙って切り捨てない。
`id` は再利用しない（再利用すると別の粒の乱数を再生する）ので、`i32::MAX` 個を
使い切った後の発生も同じ扱いで止まる。

**決定性**: 乱数は `seed` と `id` のハッシュ（`ops::element_hash`）だけ。同じ seed は
ビット単位で同じ結果で、スクラブ・巻き戻し・チェックポイントからの再計算でも変わらない。
`step` は ctx のフレームと fps、前状態、そのフレームの入力とパラメータだけを読む。

**他ノードのソースとして使う**: 出力は普通の点ジオメトリ。**粒ごとにシェイプを立てる**
のは `scatter.points`（copy-to-points）— 各粒に `instance_source` の 1 インスタンス
を置き、`P` / `rot` / `scale` は粒から取る（**`pscale` は一様スケールとして `scale`
に掛かる**。列が無ければ掛けない）。粒のそれ以外の属性（`Cd` / `alpha` / `id` / `age`
など）はインスタンスドメインへ引き継ぐので、フィールドやスタイルがそのまま読める。
`Vec3` の `P` なら 3D のインスタンスになる（`orient` は粒から、無ければ恒等。
`scale3` は粒の `scale3`（無ければ `(1, 1, 1)`）に `pscale` を掛けたもの。`rot` /
`scale` はそのまま引き継ぎ、`InstanceColumns3` の規則で合成される）。100 万点超は評価エラー。粒の雲そのものを
`scatter.*` / `geometry.repeat` のソースにしてスタンプすることもできる。

**未対応**（計画の非対象）: 衝突、サブフレームエミッション、多段 sim、トレイル、GPU
シミュレーション（`M6-expression/particle.md` 単位 6）。エミッタの 3D 位置は未対応。

## 評価スコープ軸（REQ-CORE-002 / REQ-CORE-011 / REQ-CORE-013）

キャッシュ・dirty のキーは `NodeKey { path: Vec<PathSegment>, node }`。
`path` は「**同じノードを別スコープで評価する**」ための軸で、レイヤー
ネットワークと subnet のネストがここに乗る（REQ-LAYER-003/007）。

同一ノードの複数の評価結果を同時に保持する必要がある機能は、独自の
キャッシュを持たず**この軸を拡張する**。

| バリアント | 用途 |
|---|---|
| `Layer(comp, layer)` | レイヤーの所有ネットワーク |
| `Subnet(node)` | subnet の内部グラフ |
| `Comp(comp)` | ネストコンポジション（PreComp、v2 予約） |
| `Iteration(node, i)` | グラフ内反復の i 回目 |
| `TimeShift(node, frame)` | タイムリマップ等の別フレーム評価 |

例外はシミュレーションキャッシュ（REQ-CORE-011）のみ。フレーム連続区間は
順序に意味を持つ系列で逐次充填という別のアクセスパターンを持つため、
専用の `SimTrack` を維持する。ただしキー型は `NodeKey` を共有する。

## グラフ内反復（REQ-CORE-013）

**ピース単位**で採用する（2026-07-27 に v1 不採用を撤回、理由は
REQ-CORE-013 を参照）。整数属性（既定 `piece`）の値ごとにジオメトリを
分割し、値の種類数だけ内部ネットワークを評価する。`path` に
`Iteration(node, i)` を積むだけなので、評価エンジンは静的 DAG のまま。

- **要素単位の反復は採用しない**。全要素同時変調は属性 + フィールドが担う。
- 反復のネストは不可（1 段）。
- 反復回数は上限を持ち、超過は評価エラー（黙って切り捨てない）。

## 要素スコープ（group）

group 専用の型は導入しない。**Bool 属性を group として扱う**
（Houdini 自身の内部表現と同じ）。

ジオメトリドメインの op は `group` 文字列パラメータを取る。

- 空文字列 = 全要素（既定）
- 属性名 = その Bool 属性が true の要素のみに作用
- 対象外の要素は入力の値をそのまま通す（削除しない）
- 存在しない名前・Bool でない属性・長さの違う列は全要素にフォールバックして警告
  （`field::group_selection` が解決する。**group を取るノードは全部これを使う**）
- **列そのものが無いときは通す値も無い**ので、属性を書く op は「未設定と
  同じ意味の値」を group 外へ置く（`style.fill` なら `fill` に `rasterize`
  のパラメータ既定）。`attribute_set_in_group` の `unset` 引数がそれ

### group を取るノード

| ノード | `group` を読むドメイン | 対象外の要素 |
|---|---|---|
| `field.apply` | `domain` | 既存値（列が無ければ未設定時の値） |
| `attribute.set` | `domain` | 既存値（列が無ければ型の 0 / false / 空文字） |
| `attribute.promote` | **ソース側**（`source_domain`）。集約に参加する元要素を絞る | — 該当要素が無ければターゲット列は既存値、無ければ型の 0。同一ドメインの複写と Detail ソースでは無視 |
| `geometry.transform` | Point。インスタンスは Instance の同名列を**独立に**解決 | 位置・接線・配置がバイト等価。`use_centroid` の中心は対象要素の bbox 中心。Detail の `anchor` は動かさない |
| `style.fill` / `style.stroke` | `domain` | 既存値。列がまだ無いときに `group` を指定すると評価エラー（先に group なしで適用して列を作る） |
| `geometry.bend` / `twist` / `taper` | Point | 位置・接線とも不変 |

`geometry.blast`（空 = **なし**。全削除を避けるため）と `geometry.connect`
（`mode = "group"` の点集合）は別の意味で `group` を持つ。`geometry.transform`
の transform section を共有する他ノードは `group` を読まない（section は
`apply_transform`、group 付きは `apply_transform_in_group`）。

フィールドの `amount` は soft な重み付け、`group` は hard な適用可否で、
両者は直交する。両方指定した場合は「group 内の要素にのみ amount を適用」。

## ジオメトリ操作ノード（削除・並べ替え・計測ほか）

「作る」「変える」に加えて、要素を**減らす・並べ替える・測る・反復する**
ノード群。実装計画は `docs/implementation/M6-expression/geometry-ops.md`。パラメータの
範囲・既定は `registry/builtin.rs`、実装は `geometry/ops.rs`（と `deform.rs` /
`distribute.rs` / `repeat.rs` / `index_group.rs`）が正。

共通の規約:

- **`index` は詰め直し・振り直し、`id` は保存する**（`blast` / `sort` / `resample`）
- **属性列は全て同じ置換で動く**。1 列でも取り残すと値が点からずれる
- **決定的**。同じ入力・同じ seed は同じ結果（`random` は `scatter.*` と共有する `ops::element_hash`）
- `Primitive::Path` は連続範囲（`verts: Range<usize>`）なので、点の並べ替えは
  プリミティブの頂点範囲の内側に閉じる

| ノード | 入力 → 出力 | 主なパラメータ | 要点 |
|---|---|---|---|
| `geometry.blast` | Geometry → Geometry | `domain`（point / primitive / instance）、`group`、`invert` | `group` の Bool が true の要素を消す。**空・解決できない `group` は何も消さない**（他ノードの「全要素」と逆。作った瞬間に空になるのを避ける）。参照点を 1 つでも失ったプリミティブは消える。プリミティブ削除は点を残す。Detail は素通し |
| `geometry.sort` | Geometry (+ `path`) → Geometry | `domain`、`mode`（x / y / radial / along_path / random / attribute / reverse）、`center`、`seed`、`attribute` | 格納順を昇順に並べ替える（降順は `reverse` をもう 1 回）。属性モードのキーはベクタ・色なら第 1 成分。プリミティブドメインの位置基準はその重心。**Mesh のポイントドメイン並べ替えは明示エラー** |
| `geometry.resample` | Geometry → Geometry | `length`、`segments`、`keep_corners` | 全パスを弧長等間隔で打ち直す（`keep_corners` では角で区切った区間ごとに分割数を丸めるので、区間ごとに間隔が違う）。`length` > 0 が優先、0 なら `segments`。F32 / ベクタ / 色は線形補間、I32 / Bool / Str は近い側。`in_tan` / `out_tan` は捨てる。Mesh と 3D 位置は明示エラー。パスが無ければ素通し |
| `geometry.measure` | Geometry → Geometry | `measure`（perimeter / area / curvature / segment_length / bounds / size）、`name` | 出力ドメインは値で固定: perimeter / area / size = Primitive、curvature / segment_length = Point、bounds = Detail。`area` は符号付き（反時計回りが正、開パスは閉じたとみなす）。`bounds` は `Vec4(min x, min y, max x, max y)`、`size` は `Vec2(幅, 高さ)`。パス系は平面 P のみ |
| `geometry.switch` | Geometry ×可変 → Geometry | `index` | 範囲外は**接続済みの最後の入力**へクランプ。負は 0。入力が無ければ空。`Arc` のまま返す |
| `geometry.null` | Geometry → Geometry | — | 恒等（`Arc` をそのまま返す） |
| `geometry.group_index` | Geometry → Geometry | `range`、`domain`、`name`、`invert` | index の範囲から Bool group 列を書く。`3` / `3-7`（両端含む）/ `3,5,9` / `0-20:2`。範囲外・不正なトークンは警告して無視、複数トークンは和集合 |
| `geometry.repeat` | Geometry（ソース、任意）→ Geometry | `count`、`translate`、`rotate`（度）、`scale` | コピー i の変換は 1 コピー分の変換を i 回**累積**。出力は Instance ドメインで `scatter.*` と同じ形。ソースの原点まわり（`center_input` 無し）。スケールが潰れてもコピーは落とさない。`count` は 100000 で頭打ち |
| `geometry.bend` / `twist` / `taper` | Geometry → Geometry | `axis`（x / y）、`start`、`end`、`amount`、`group` | 点位置の純関数で、**接線（`in_tan` / `out_tan`）も同じ写像のヤコビアンで移す**。範囲の手前は不動、先は終端の値を保つ（`bend` は終端の接線方向へ剛体延長）。`amount` は `bend` / `twist` が度、`taper` が終端での幅の減り具合。`amount = 0` は入力を共有して返す。**平面専用・Point ドメインのみ** |
| `geometry.distribute` | Geometry → Geometry | `axis`（x / y）、`mode`（min / center / max / centers / gaps） | 要素のサイズ（bounds）を考慮した整列と等間隔。要素 = プリミティブ、無ければインスタンス。`centers` は中心間、`gaps` は隙間が等しい。3 個未満の等間隔は何も変えない |
| `shape.line` | — → Geometry | `start`、`end`、`segments` | 開パス 1 本、`segments + 1` 点（中間点は `field.apply` の変調対象）。始点 = 終点でもエラーにしない |
| `shape.grid` | — → Geometry | `center`、`size`、`rows`、`columns` | 行と列の線で `rows + columns` 本のパス。**点だけ欲しいときは `scatter.grid`**（こちらはパスを出す） |
| `geometry.connect` | Geometry → Geometry | `mode`（order / nearest / group）、`group`、`interpolation`（linear / bezier）、`closed` | **点を増やさず**、パスを 1 本張る（入力のプリミティブは置き換え、Mesh は明示エラー）。接続対象が 2 点未満なら入力をそのまま返す。点を並べ替えて張るので、`index` は振り直さない。`bezier` は `in_tan` / `out_tan` を隣接点の方向から書く |
| `attribute.curveu` | Geometry → Geometry | `mode`（by_arc_length / by_vertex_order） | 各点にパスパラメータ `u`（0..1）を書く。**primitive ごとに正規化**。標準属性 `u` を参照 |

`geometry.sort` と `field.attribute("index")` の組で stagger の順序を
「左から」「中心から」「ランダム」に変えられる。`geometry.group_index` が書いた
Bool 列は `group` を取るノード（上の表）にそのまま渡せる。線に沿った
グラデーションは
`shape.line → attribute.curveu` を `field.apply(Cd)` の geometry 入力へ、`field.attribute("u") → field.ramp` を同じ `field.apply` の field 入力へつなぐ。

**非対象**: Fuse（近接点統合）、メッシュの Divide / Subdivide / PolyBevel /
PolyExtrude、group の AND / OR / NOT 合成、`shape.box`。

## GPU 方針

- v1 は CPU SoA 評価（rayon 並列、REQ-CORE-005）。
- Rasterize / ポイントスプライトは wgpu の instanced-quad render pass で実装済み。
  flatten した属性とパス頂点を storage buffer へアップロードし、fragment shader
  で non-zero winding と edge distance を評価するため、凹形状・自己交差も
  triangulation なしで扱う。通常ノードは RGBA32Float の `GpuFrameBuffer` を返し、
  Composition synthetic / Viewer ad-hoc は golden 互換の CPU zeno 経路を使う。
- 画像インスタンスは**同じ instanced-quad パスの 3 種目の draw item**として
  描く。fragment で配置行列を逆変換して UV を求め、CPU 参照と同じ
  プレマルチプライ加重のバイリニアで標本化する。テクスチャは
  **ソースが変わる境目で描画を分割**して束ね直す方式で（テクスチャ配列は
  ソースの解像度が揃うことを要求し、アトラスは詰め替えのコストと上限を
  負うため）、順序は分割の構造として保たれる。パスと点だけの run は
  読まないプレースホルダ 1 px を束ねる。
- フィールドは WGSL でも評価できる。`Field::wgsl` が 1 フィールド = 1 関数を
  返し、`field.apply` は木全体と combine を 1 カーネルで走らせる（常駐入力は
  読み戻さない）。WGSL 版が無いフィールド（`field.expression`）や CPU が警告して
  既定値に落ちる構成は CPU が答える。GPU パーティクルの力はこの `FieldProgram`
  を呼ぶ（担当は `M6-expression/particle.md`）。詳細は
  `docs/implementation/M8-platform/gpu-resident-geometry.md` 単位 2。
- **Mesh は既存のラスタライザで描けない。** 現在の `rasterize.wgsl` は
  フラグメントごとにパスセグメントへの最短距離を評価する解析的方式で、
  頂点バッファを使わず `depth_stencil: None`。Mesh の描画は
  **第 2 のレンダーパイプライン**（頂点/インデックスバッファ、深度添付、
  法線補間）になる。`Primitive::Mesh` の enum 追加とレンダラの実装は
  別単位として扱う（`M6-expression/3d-scene.md`）。
- 描画順は不透明 Mesh が深度バッファ、半透明と Path が**オブジェクト単位の
  代表深度**（変換とカメラ行列から求めた view 空間の重心 z）でのソート、
  という 2 パス（REQ-3D-007）。**奥行き専用の属性は持たない** — 位置は `P`
  だけで、奥行きは変換とカメラから決まる。**交差する半透明同士は保証しない** —
  ソートがオブジェクト単位なのでオブジェクト内部の深度差を解決できず、
  かつ解析的カバレッジはアルファなので半透明部分が深度を書くと縁で背景が抜ける。

## 既存コードへの影響

| 箇所 | 改修 | 状況 |
|------|------|------|
| `ravel-core/src/types.rs` | `GeometricData` 実装型の追加 | ✅ `Geometry` が実装（geometry/container.rs） |
| `ravel-core/src/geometry/`（新設） | Geometry / AttributeSet / Field | ✅ 実装済み（式フィールドは REQ-CORE-015 の式言語で実装済み、画像サンプラは未） |
| `ravel-core/src/eval/sim.rs` | sim キャッシュ、`StatefulProcessor` 統合 | ✅ 実装済み（組み込みのステートフルノードは `particle.simulate` だけ） |
| `ravel-core/src/registry/builtin.rs` | シェイプ系の出力型変更 + 新ノード登録 | ✅ shape / scatter / attribute / field / rasterize テンプレート登録済み |
| `ravel-nodes` | シェイプ processor のジオメトリ化、Rasterize、属性・フィールド群 | ✅ shape / scatter / attribute / field と rasterize の GPU + CPU reference processor 実装済み |
| `ravel-core/src/composition/compile.rs` | Shape/Text Layer ソースの展開先変更 | 🔶 Shape は `ShapeGeometry → Rasterize` 展開済み、Text は未 |
| `ravel-app`（Node Editor / Properties） | 新型のポート色/接続判定、属性検査 UI | 🔶 GEOMETRY/FIELD ポート色・Viewer 表示は実装済み、属性検査 UI（TASK-047）は未 |

## 制約・前提

- 属性列の要素数はドメイン内で常に一致（構築時に検証、違反は評価エラー）。
- 文字列属性は低頻度用途（ラベル等）とし、ホットパスでは数値属性を使う。
- `Geometry` の位置は `P` の列型で表し、Vec2（2D）と Vec3（3D）の**どちらも
  許す**。コンテナ構造は変えない（`Primitive` の種別追加は構造変更に含めない）。
  2026-07-29 に「位置は 2D。3D 拡張は属性型の追加で行う」という当初の決定を
  改めた — 3D 位置を別属性にすると位置の情報源が 2 つになるため（REQ-3D-003）。
- ステートフルノードの多段接続（sim の下流に sim）は v1 では 1 段に制限し、
  繋ぐと評価エラーになる。トラックは `TimeShift` を除いたスコープで鍵づけ
  するので、シフトされた視点は 1 本のトラックを共有する（`Layer` / `Subnet` /
  `Iteration` は別トラック）。
