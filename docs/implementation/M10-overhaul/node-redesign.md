# 組み込みノード基盤と全 142 ノードの全面再設計

- REQ: REQ-CORE-001, REQ-MOGRAPH-001, REQ-GPU-001, REQ-PLUGIN-002
- 状態: [`README.md`](README.md) を参照
- 依存: [`architecture-and-node-overhaul.md`](architecture-and-node-overhaul.md)（Phase 1〜2）

## 現状の全 142 組み込みノード棚卸しで判明した問題

`crates/ravel-core/src/registry/builtin.rs`（5,054 行）と `crates/ravel-nodes/src/lib.rs` の全 142 登録を監査した結果、構造的欠陥は 5 種類に分類できる。

### A. 定義と実装の分断・文字列キー手動同期

- テンプレート（ポート・パラメータ・既定値・範囲・グループ・ロール）は `ravel-core/src/registry/builtin.rs`、プロセッサは `ravel-nodes/src/`、登録ディスパッチは `ravel-nodes/src/lib.rs` の巨大 `match` に分断されている。
- パラメータ読み出しは `params.f32_or("scale", 100.0)` のような文字列キー直書きで、テンプレートの既定値や型とコンパイル時に照合されない。
- パラメータを 1 つ足すだけで最下層 `ravel-core` が変わり、下流 10 クレートすべてが再ビルドされる。

### B. 表現力と必須パラメータの欠落（モーショングラフィックス用途の致命傷）

| ノード | 現状のパラメータ | 致命的な欠落・不整合 |
|---|---|---|
| `comp.noise` | `scale`(f32), `octaves`(f32!), `roughness`(f32), `seed`(f32!), `offset`(vec2), `color_a`, `color_b` | **`evolution`（時間/位相アニメーション）が無い**。ノイズ種別（Perlin / Simplex / Turbulent / Worley）・`lacunarity`・`contrast`/`brightness`・`invert` が無い。`octaves` と `seed` が float のまま丸められている |
| `field.noise` | `seed`(i32), `frequency`(f32), `octaves`(i32) | **`evolution` が無い**。`offset`・`roughness`（persistence）・`lacunarity`・ノイズ種別が無い。`comp.noise` とアルゴリズムも単位（`scale` vs `frequency`）も別物 |
| `field.curl_noise` | `seed`(i32), `frequency`(f32), `octaves`(i32), `step`(f32) | **`evolution` が無い**。時間変化する流体的なカール場を作れない |
| `comp.glow` | `radius`, `intensity`, `color` | **`threshold`（輝度しきい値）と `soft_knee` が無い**。画面全体が白く滲むだけでハイライトにかけられない |
| `blur` | `radius` | X/Y 独立半径・エッジモード（clamp / transparent / repeat）・品質/多段ダウンサンプリング（現在 `MAX_BLUR_RADIUS = 64` 固定）が無い |
| `comp.drop_shadow` | `color`, `opacity`, `offset`, `softness` | `shadow_only`（影だけ出力）・`spread` が無い |
| `comp.fractal` | `type`(mandelbrot/julia), `center`, `zoom`, `iterations`(f32!), `julia`, `stops`, `inside` | 名前が `Fractal` だが実態は Mandelbrot/Julia 集合（映像分野の Fractal Noise と紛らわしい）。`iterations` が float |
| `comp.tile` | `columns`(f32!), `rows`(f32!) | 整数であるべき回数が float。オフセット・ミラータイリングが無い |
| `comp.warp` | `amount`(vec2) + `map` 入力 | チャンネル選択（R/G 固定）・エッジモードが無い。上流 `comp.noise` に `evolution` が無いため揺らぎディストーションすら組めない |

### C. 命名規則・カテゴリ分類の混乱

- **無印と `comp.*` の混在**: `blur`, `transform`, `merge`, `color_correct`, `media`, `rasterize`, `constant`, `subnet` だけプレフィックスが無く、後から足された `comp.directional_blur`, `comp.radial_blur`, `comp.brightness_contrast`, `comp.solid` 等と体系が割れている。
- **Color カテゴリの分裂**: `NodeCategory::Color` は `constant.color`, `color.ramp`, `color_correct` の 3 個しかなく、`comp.brightness_contrast`, `comp.hue_saturation`, `comp.levels`, `comp.curves`, `comp.lift_gamma_gain`, `comp.hsl_curves`, `comp.tint`, `comp.fill` がすべて `NodeCategory::Image` に放り込まれている。
- **重複・紛らわしい命名**:
  - `color_correct`（全部入りグレーディング）と `comp.brightness_contrast` / `levels` / `curves` / `lift_gamma_gain` / `hsl_curves` が機能重複。
  - `scatter.scatter`（二重名称）、`scatter.points`、`scatter.grid` vs `shape.grid`、`geometry.repeat` vs `geometry.distribute`。

### D. 型別コピペによるノード爆発（全 142 ノード中の約 17% が単なる型違い）

- `constant`, `constant.color`, `constant.vec2`, `constant.vec3`, `constant.vec4`（5 個）
- `vector.construct_vec2/3/4`, `vector.split_vec2/3/4`, `vector.swizzle_vec2/3/4`, `vector.normalize_vec2/3/4`, `vector.cross_vec2/3`（14 個）
- `field.compose_vec2/3/4`（3 個）
- `field.add`, `field.multiply`, `field.max`（3 個、`math.scalar` は 1 ノードに `op` で統合されているのに Field だけ別ノード）

### E. CPU / GPU 一貫性の欠如

- `comp.matte` が CPU 専用で GPU リードバック 2 回＋再アップロードを強制（`HIGH-42`）。
- 状態を持つ 3 プロセッサが `rebuild_on_node_change() -> false` を実装し忘れ（`MED-GPU-12`）。

---

## 1. 宣言的ノード定義基盤（1 ノード 1 定義）— `OVERHAUL-1-01`

### 設計原則

1. **Single Source of Truth（1 ノード = 1 モジュール/構造体）**
   - テンプレート定義、パラメータ構造体、既定値、範囲/グループ/ロール、プロセッサ生成を `ravel-nodes` 側の 1 箇所に並置する。
   - `ravel-core` は `NodeTemplate` / `NodeRegistry` / `NodeProcessor` の**型定義と登録インターフェースだけ**を持ち、組み込みノードの具体定義を一切知らない。
2. **型付きパラメータ抽出（文字列キーの撤去）**
   - `NodeSpec`（または `TypedNodeProcessor`）トレイトと、パラメータ宣言マクロ/ビルダーを導入し、テンプレートのパラメータ定義と `Params::from_resolved(&ResolvedParams)` を同じ定義から導出する。
   - 存在しないキーの読み出しや、テンプレートの既定値とプロセッサのフォールバック値のドリフトを構造的に不可能にする。
3. **機械的登録整合性テスト（GPU 不要）**
   - `ravel-nodes` のユニットテストで、登録された全 `NodeTemplate` に対して以下を自動検証する:
     - 対応するプロセッサファクトリが登録されている（`MED-CORE-09`）。
     - 全パラメータの `hard` / `ui` 範囲・`ParamGroup` 所属・`ColorParam` / `ParamRole` 整合が正しい。
     - `assets/locales/{en,ja}.toml` に必要な表示名・パラメータラベルキーが欠けていない。

### 目標トレイト像（骨格）

```rust
pub trait BuiltinNode: Send + Sync + 'static {
    const TYPE_KEY: &'static str;
    type Params: NodeParams;

    fn template() -> NodeTemplate;
    fn build_processor(
        node: &Node,
        services: &ProcessorServices<'_>,
    ) -> Arc<dyn NodeProcessor>;
}
```

- 登録テーブルは `register_builtin::<NoiseImageNode>(reg)` の 1 行だけで「テンプレート登録＋ファクトリ登録」の両方を完結させる。
- これにより、`ravel-core/src/registry/builtin.rs`（5,054 行）と `ravel-nodes/src/lib.rs` の巨大な `match` を両方消去できる。

---

## 2. 命名・カテゴリ・共通パラメータ規約 — `OVERHAUL-2-01`

### 名前空間規約（無印の廃止）

すべての組み込みノードは `<domain>.<name>` の 2 段形式に統一する。

| 名前空間 | カテゴリ (`NodeCategory`) | 担当領域 | 主な整理（現行 → 新案） |
|---|---|---|---|
| `image.*` | `Image` | 画像合成・変形・ブラー・ディストーション・スタイライズ・マスク・キー・メディア入力 | `media` → `image.media`, `merge` → `image.merge`, `transform` → `image.transform`, `blur` → `image.blur`, `rasterize` → `image.rasterize`, `comp.directional_blur` → `image.directional_blur`, `comp.warp` → `image.warp`, `comp.glow` → `image.glow` 等 |
| `generate.*` | `Image` | 入力無しでフレーム画像を生成するジェネレータ | `comp.solid` → `generate.solid`, `comp.gradient` → `generate.gradient`, `comp.noise` → `generate.noise`, `comp.checkerboard` → `generate.checkerboard`, `comp.fractal` → `generate.mandelbrot`（Julia モード併設） |
| `color.*` | `Color` | 色値・カラーランプ・グレーディング・色調補正全般 | `constant.color` → `color.constant`, `color.ramp` 維持, `color_correct` → `color.grade`（統合グレーディング）, `comp.brightness_contrast` → `color.brightness_contrast`, `comp.hue_saturation` → `color.hue_saturation`, `comp.levels` → `color.levels`, `comp.curves` → `color.curves`, `comp.lift_gamma_gain` → `color.lift_gamma_gain`, `comp.hsl_curves` → `color.hsl_curves`, `comp.tint` → `color.tint`, `comp.fill` → `color.fill` |
| `time.*` | `Time` | 時間操作 | `comp.time_remap` → `time.remap`, `comp.freeze_frame` → `time.freeze`, `comp.frame_blend` → `time.frame_blend` |
| `shape.*` | `Geometry` | 2D プリミティブ生成 | `shape.rect/ellipse/polygon/star/line/grid/custom_path` 維持 |
| `mesh.*` | `Geometry` | 3D プリミティブ・モデル読込 | `mesh.box/sphere/cylinder/plane/import` 維持 |
| `geometry.*` | `Geometry` | ジオメトリ変形・複製・合成・フィルタ | `geometry.*` 維持。`scatter.scatter` → `geometry.scatter_surface`（または `scatter.random`）に改名し二重名称を解消 |
| `scatter.*` | `Geometry` | インスタンス配置・配列 | `scatter.grid`, `scatter.circular`, `scatter.path`, `scatter.points`, `scatter.random` |
| `attribute.*` / `style.*` | `Geometry` | 属性操作・2D スタイル属性 | 現行維持 |
| `field.*` | `Field` | 空間場・ノイズ場・合成・適用 | `field.add/multiply/max` → `field.math`（`op` 選択）へ統合検討 |
| `scene.*` | `Scene` | 3D シーン構築・カメラ・ライト・描画 | 現行維持 |
| `text.*` | `Geometry` / `Utility` | フォント・レイアウト・パス変換 | 現行維持 |
| `math.*` / `value.*` / `graph.*` | `Utility` | 定数・スカラー/ベクトル演算・レイヤー参照・サブネット | `constant*` → `value.constant`, `vector.*` → `math.vector_*`, `subnet` → `graph.subnet`, `layer.ref/info`, `comp.info` |

> **互換ポリシー（ADR-0003）**: v0.1.0 段階として新 `type_key` を正とし、旧キーからの読込が必要な場合のみ `ravel-project` の移行テーブル 1 箇所でマップする。ノード実装側に旧キーやレガシー分岐を残さない。

### 共通パラメータ語彙と単位規約

- **整数パラメータは必ず `Int` 型**（`OVERHAUL-1-02` 以降）: `seed`, `octaves`, `iterations`, `columns`, `rows`, `segments`, `sides`, `points`, `count*`。
- **時間/位相の変化パラメータは `evolution`（単位: 回転数 / 周期、連続 float、キーフレーム・式対応）に統一**。
- **空間スケール**: 画像系（`generate.*`, `image.*`）は composition ピクセル基準で解像度独立（`composition_scale` を掛ける）。場系（`field.*`）はジオメトリ空間単位。
- **角度**: すべて度数（degrees）。
- **色**: 0..1 ピッカーで扱う色は必ず `.with_color_param(...)`。HDR/負値が必要なリフト/ゲイン等は `Vec3` として明示。
- **ブレンド量**: 効果の強さを元画像と混ぜるエフェクトは共通名 `mix`（0.0..1.0、既定 1.0）を検討・統一。

---

## 3. Noise 系統一と `evolution` 導入 — `OVERHAUL-2-02`

### 共通ノイズモデル（画像 `generate.noise` と場 `field.noise` / `field.curl_noise` の設計統一）

CPU（`ravel-geometry` / `field`）と GPU（WGSL）で同じノイズ語彙・同じ数学的意味を持たせる。

1. **3D ノイズ（2D 空間 + `evolution` 軸）の標準化**
   - `evolution: f32`（既定 `0.0`）を空間座標 `(x, y)` に対する第 3 軸（あるいは 3D 空間では第 4 軸 / 勾配回転角）として評価する。
   - 勾配ノイズでは **格子点勾配ベクトルの位相回転**（`angle = base_angle + evolution * TAU`、または 3D Simplex/Perlin の Z スライス `z = evolution`）を採用することで、**滑らかで周期的（ループ可能）な時間変化** を得る。
   - `evolution_cycle`（オプション / あるいは勾配回転方式により `evolution = 0.0` と `1.0` が完全一致する自動ループ仕様）にすると、モーショングラフィックスで必須の「シームレスループ背景・揺らぎ」がキーフレーム 2 点で作れる。
2. **統一パラメータセット**

| パラメータ | 型 | 既定値 | `generate.noise` | `field.noise` | `field.curl_noise` | 説明 |
|---|---|---:|:---:|:---:|:---:|---|
| `noise_type` | Enum | `"perlin"` | ✅ | ✅ | ✅ | `perlin` / `simplex` / `turbulent`（絶対値折り畳み）/ `ridged`（1 - \|n\|）/ `cellular`（Worley） |
| `scale` | Float | `100.0` (img) / `100.0` (field) | ✅ | ✅ | ✅ | 特徴サイズ（`field.noise` の `frequency` を `scale` または明示的換算で統一） |
| `evolution` | Float | `0.0` | ✅ | ✅ | ✅ | **連続位相変化（1.0 で滑らかに 1 周期ループ可能な設計）** |
| `octaves` | Int | `4` (img) / `3` (field) | ✅ | ✅ | ✅ | フラクタル重畳段数（1..=8） |
| `roughness` | Float | `0.5` | ✅ | ✅ | ✅ | 振幅減衰率（persistence, 0.0..=1.0） |
| `lacunarity` | Float | `2.0` | ✅ | ✅ | ✅ | 周波数倍率（1.0..=4.0） |
| `offset` | Vec2 / Vec3 | `(0, 0)` | ✅ | ✅ | ✅ | 空間オフセット（スクロール用） |
| `seed` | Int | `0` | ✅ | ✅ | ✅ | 乱数シード |
| `contrast` / `brightness` | Float | `1.0` / `0.0` | ✅ | — | — | ノイズコントラスト・明度調整 |
| `color_a` / `color_b` | Color | 黒 / 白 | ✅ | — | — | 出力色マッピング（将来的に Ramp 切替も可） |
| `step` | Float | `0.01` | — | — | ✅ | 数値微分の刻み幅（Curl 用） |

- `field.noise` / `field.curl_noise` も GPU 場バックエンド（`crates/ravel-nodes/src/field/gpu.rs`）と CPU 評価のパリティテスト（`gpu_field_parity`）を同時に更新し、`evolution` を含む全パラメータで CPU/GPU 一致を保証する。

---

## 4. Procedural・Effects の一斉点検とバグ回収 — `OVERHAUL-2-03`

- **`image.glow`（旧 `comp.glow`）**: `threshold`（既定 `0.6`, 範囲 `0.0..=10.0`）と `soft_knee`（既定 `0.2`, 範囲 `0.0..=1.0`）を追加。しきい値抽出 → ブラー → 加算合成の正しいパイプラインにする。
- **`image.blur`（旧 `blur`）**: `radius` に加えて `aspect`（または `radius_x`/`radius_y`）と `edge_mode`（`clamp` / `transparent` / `repeat`）を追加し、解像度独立（`SWEEP-5-20` の `composition_scale` 幾何平均）を適用。
- **`image.drop_shadow`**: `shadow_only`（Bool, 既定 `false`）を追加。
- **`generate.mandelbrot`（旧 `comp.fractal`）**: 名前を実態に合わせ、`iterations` を Int 化。
- **`image.tile`**: `columns` / `rows` を Int 化し、`offset`・`mirror` オプションを追加。
- **既存出力バグの同時解消（`SWEEP-5-18`〜`5-20`）**:
  - `merge.wgsl` の premultiply → mix → un-premultiply 統一。
  - `image.radial_blur`（zoom）の中心縦線継ぎ目修正。
  - `geometry.blast` の孤立点処理と `rasterize` の基底線幅 bbox 整合。

---

## 5. 多態ポートによる型別ノード爆発の解消 — `OVERHAUL-2-04`

### 対象（現在 25 ノード → 目標 9 ノード）

| 現行ノード群 | 現行数 | 再設計後 | 方式 |
|---|---:|---|---|
| `constant`, `constant.vec2/3/4`, `constant.color` | 5 | `value.constant`（`type` モードで Scalar/Vec2/Vec3/Vec4/Color 切替、または `color.constant` のみ別枠） | 既存の `PortRetype` / `ParamCondition` 機構を活用 |
| `vector.construct_vec2/3/4` | 3 | `math.vector_construct`（`dim`: 2/3/4） | `PortRetype` で出力ポート型と入力ポート数を切替 |
| `vector.split_vec2/3/4` | 3 | `math.vector_split`（`dim`: 2/3/4） | 同上 |
| `vector.swizzle_vec2/3/4` | 3 | `math.vector_swizzle` | 入力接続型に追随 or `dim` 指定 |
| `vector.normalize_vec2/3/4` | 3 | `math.vector_normalize` | 入力ポートが `Vec2/Vec3/Vec4` を受け、出力を同型に解決 |
| `vector.cross_vec2/3` | 2 | `math.vector_cross` | 入力型に応じて Vec2→Scalar / Vec3→Vec3 |
| `field.compose_vec2/3/4` | 3 | `field.compose`（`dim`: 2/3/4） | モード切替 |
| `field.add`, `field.multiply`, `field.max` | 3 | `field.math`（`op`: add/subtract/multiply/divide/min/max） | `math.scalar` と統一 |

- `NodeTemplate` には既に `PortRetype` と `ParamCondition` が存在するため、評価器側の型解決をわずかに整理するだけで大部分を無理なく統合できる。
- Add Node メニューの検索ノイズが減り、ノードグラフ構築体験が大きく向上する。

---

## 6. GPU 完結化 — `OVERHAUL-2-05`

- `comp.matte` の GPU プロセッサ（WGSL）実装（`HIGH-42`, `SWEEP-2-01`）。
- 状態を持つプロセッサ（`MediaProcessor`, `MeshImportProcessor`, `GpuApplyFieldProcessor`）の `rebuild_on_node_change() -> false` 実装と `transparent()` ゼロフレーム共有（`MED-GPU-12`, `SWEEP-2-05`）。
