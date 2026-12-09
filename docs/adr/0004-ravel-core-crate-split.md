# ADR-0004: `ravel-core` のクレート分割境界とレガシー移行の `ravel-project` 集約

- 状態: 採用（2026-12-10）
- 関連: `HIGH-37`, `MED-CORE-17`, `OVERHAUL-1-03`（`SWEEP-3-01` / `SWEEP-3-03` / `SWEEP-3-04`）

## 背景

`ravel-core` は `ravel-i18n` を除くワークスペース下流ほぼ全クレートの最下層に位置しながら、約 10 万行（コア DAG・Composition・評価器・ジオメトリ演算カーネル・フィールド・テキストシェーピング・レガシー `.ravprj` 移行）を単一コンパイル単位に抱えていた。その結果:

1. ジオメトリ演算（`geometry/ops.rs` 約 9,000 行、`geometry/field.rs` 約 5,000 行）やテキストレイアウト（`text/` 約 2,800 行）を 1 行編集するだけで、`ravel-gpu`・`ravel-media`・`ravel-audio`・`ravel-ui`・`ravel-widgets`・`ravel-dock`・`ravel-project` を含むワークスペース全体が再ビルドされていた。
2. `ravel-core` が `earcut`・`ttf-parser`・`rustybuzz`・`unicode-bidi`・`unicode-linebreak` を直接依存していた。
3. `.ravprj` 旧版（v5〜v13）のアップグレード処理と `thread_local!` を用いる `asset_legacy` が `ravel-core/src/composition/` に置かれ、`ravel-project` の移行層と分断されていた。

## 決定

### 1. 切り出すクレートと残す型

- **`ravel-core` に残すもの（軽量データモデル・評価器・ランタイム）**:
  - `geometry/{attribute, container, names, rotation}.rs` および `wgsl_element_type(AttributeType)`（`Scene`・`ravel-gpu`・`ravel-ui`・`ravel-app` が共有するデータコンテナと最小ヘルパーのみ。外部依存追加ゼロ）。
  - `graph`, `composition`（現行モデル・コンパイル・検証のみ）, `network`, `eval`, `expression`, `animation`, `color`, `scene`, `types`, `id`（`AssetId::deserialize` は純数値化）, `registry`, `runtime`, `exposed`, `cache_budget`, `undo`, `edit`, `media`, `param_curve`, `param_ramp`, `subgraph_template`。
- **新クレート `crates/ravel-geometry`**:
  - 移設モジュール: `ops`, `field`, `field_wgsl`（+ `field_prelude.wgsl`）, `absent`, `deform`, `distribute`, `index_group`, `repeat`, `triangulate`。
  - 移設サンプル: `examples/field_expression_scaling.rs`。
  - 移設依存: `earcut`（`ravel-core` から撤去）。
  - 依存の向き: `ravel-geometry → ravel-core`（一方向・循環なし）。
- **新クレート `crates/ravel-text`**:
  - 移設モジュール: `font`, `layout`。
  - 移設サンプル: `examples/text_layout_baseline.rs`。
  - 移設依存: `ttf-parser`, `rustybuzz`, `unicode-bidi`, `unicode-linebreak`（すべて `ravel-core` から撤去）。
  - 依存の向き: `ravel-text → ravel-core`（一方向・循環なし）。
- **レガシー移行の `crates/ravel-project/src/upgrade/` への集約**:
  - `composition/{asset_legacy, asset_upgrade, color_upgrade, curve_upgrade, layer_ref_upgrade}.rs` を `crates/ravel-project/src/upgrade/` へ移設する。
  - `asset_legacy` の `thread_local!` を撤去し、`ron::Options::from_str_seed` + `LegacyDocumentSeed` / `LegacyAssetDeserializer` による明示的 `&mut LegacyAssetKeys` コンテキストへ置き換える（`source_version < 9` 読み込み時のみ経由）。`ravel-core::id::AssetId::deserialize` は数値表現のみを受け付ける純粋な実装に戻す。

### 2. 依存グラフ（想定 `cargo tree`）

```text
ravel-core (データ型・DAG・Composition・評価器・ランタイム; earcut / text 依存なし)
 ├── ravel-geometry (ops / field / triangulate; earcut)
 │    ├── ravel-nodes
 │    └── ravel-app (viewer の drawn_bounds / FieldOverlay)
 ├── ravel-text (font / layout; ttf-parser / rustybuzz / unicode-*)
 │    └── ravel-nodes
 ├── ravel-gpu (ravel-core のみ依存; ravel-geometry / ravel-text に非依存)
 ├── ravel-media / ravel-audio / ravel-ui / ravel-widgets / ravel-dock (ravel-core のみ)
 └── ravel-project (ravel-core + 旧版アップグレード層; thread_local! なし)
```

## 帰結

- `ravel-geometry` の演算カーネルを編集しても、`ravel-core`・`ravel-gpu`・`ravel-media`・`ravel-audio`・`ravel-ui`・`ravel-widgets`・`ravel-dock`・`ravel-project`・`ravel-text` は一切再ビルドされない。
- `ravel-text` を編集しても再ビルドされるのは `ravel-text` → `ravel-nodes` → バイナリのみ。
- `ravel-core/src/composition/` から `thread_local!` と旧版専用アップグレードコードが消え、永続化移行の責務が `ravel-project` に一本化される。
