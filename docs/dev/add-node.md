# ノードを追加する

> 索引: [`README.md`](README.md)

新しいノード型（`type_key`）を 1 つ足す手順。規約は
[`.agents/rules/rust.md`](../../.agents/rules/rust.md)、クレート・モジュールの入口索引は
[`../agent-api-reference.md`](../agent-api-reference.md)。

## チェックリスト

- [ ] `crates/ravel-nodes/src/builtin.rs` に `NodeTemplate` とプロセッサファクトリのペア登録（`catalog.register(...)` または `BuiltinNode` + `catalog.register_node::<T>()`）を追加
- [ ] `assets/locales/en.toml` / `ja.toml` に `[node."<type_key>"]` の
      `label`（必須）と `description` / `params.<name>`（任意）を追加
- [ ] `crates/ravel-app/src/assets.rs` の `RavelIcon::for_node_type` に
      `type_key` のアイコンを 1 行追加（SVG が新規なら Remix Icon から
      `assets/icons/` へ vendoring、無い形は `ravel-*.svg` を描く。手順は `ui-design-impl` スキル）。
      **必須**: `every_node_template_icon_is_embedded` が全テンプレートに
      固有のアイコンを要求するので、カテゴリ既定へのフォールバックは
      テスト失敗になる
- [ ] **色のパラメータがあるなら宣言する**（下記「色を宣言する」。忘れると
      色が 4 成分スクラブで描かれる）。常に色なら `with_color_param`、
      **同じノードの別パラメータで色かベクタが変わるなら
      `with_color_param_when`**（`attribute.set` の `type` がその形）
- [ ] `crates/ravel-nodes/src/<領域>/` に `NodeProcessor` の実装を追加
- [ ] 単体テスト（プロセッサの入出力）
- [ ] GPU 版を足す場合: WGSL を `crates/ravel-nodes/src/shaders/` に置き、
      **CPU 経路との等価性テスト**を追加
- [ ] `mise run check`

**機械的検証**: テンプレートとプロセッサファクトリは `crates/ravel-nodes/src/builtin.rs`
の `register_builtin_catalog` で 1 ペアずつ登録する。`every_registered_template_has_a_processor_factory`
が GPU アダプタ無しで全テンプレートにファクトリがあることを検証する。

## 1. テンプレートとプロセッサをペアで宣言する

`crates/ravel-nodes/src/builtin.rs` にノードの「形」とプロセッサファクトリを並べて登録する。
UI（Properties / Node Editor / 右クリックメニュー）はテンプレートを、評価器は同じカタログの
`ProcessorRegistry` を引く。`ravel-core` は編集・移行用の最小契約だけを持つため、ノードの
パラメータ変更で `ravel-core` や下流クレート全体が再ビルドされることはない。

```rust
NodeTemplate::new("field.noise", "Noise Field", NodeCategory::Field)
    .with_output(OutputPort::new("field", DataTypeId::FIELD))
    .with_param(Parameter::float("frequency", 2.0))
    .with_param_range("frequency", ParamRange::new(0.0, 32.0))
```

- `type_key` は `<領域>.<名前>` のドット区切り。**永続化に載る識別子**なので
  後から変えるとマイグレーションが必要
- `label` は英語リテラルのまま渡す。生成されたノードの `metadata.label` の
  既定値（= ユーザーリネーム検出の基準）として残る一方、UI の表示は
  `assets/locales/{en,ja}.toml` の `[node."<type_key>"] label` を使う
  （[`add-locale.md`](add-locale.md)）。**テンプレートを足したら en / ja 両方に
  キーを足すこと** — `ravel-ui::node_locale` のレジストリ走査テストが欠落を
  落とす。キーが無い型は `type_key` 表示にフォールバックする
- アイコンは `RavelIcon::for_node_type(type_key, Some(category))`
  （`ravel-app` の `assets.rs`）が種別ごとに決める。対応表はあそこ 1 箇所
  だけで、`NodeTemplate` にフィールドは増えない。未登録の `type_key` は
  カテゴリ既定アイコン（`RavelIcon::for_category`）にフォールバックする
- `param_ranges` はスクラブ入力のソフトクランプに使う。範囲が無い数値は
  無制限スクラブになる
- `param_options` を付けた文字列パラメータは Properties で dropdown になる
  （自由入力にしない）。候補が**テンプレートに書ける固定の集合**のときは
  `with_param_options`
- 候補が**ノードの置かれた文脈で決まる**ときは
  `with_contextual_param_options(key, ContextualKind)`。解決は
  `registry::contextual_options(kind, node, comp, owner)` の 1 関数で、
  `ContextualKind` は閉じた列挙（`SiblingLayer` / `CompLayer` /
  `LayerOutputPort`）。`SiblingLayer` と `CompLayer` の違いは化粧ではない —
  前者は所有レイヤーを除き（`layer.ref` は参照先を評価するので自分を
  出すと循環を提示することになる）、後者は含む（`layer.info` は殻を
  読むだけで評価しないので自分を指すのは普通に欲しい動作）。
  腕を足したら**候補が無いときの理由のロケールキー**も決める
  （`ravel_ui::properties::node::no_candidates_reason` は網羅 match なので、
  足さないとコンパイルが落ちる。キーは en / ja 両方に入れる）。
  固定の集合で足りるなら `with_param_options` を使うこと
- **あるパラメータがノード自身で決まるなら `with_derived_params` を宣言する。**
  引数はキーの並び・条件のキー・条件の値・`DerivedFrom` で、「`sizing` が
  `auto` を読む間、`center` / `width` / `height` はノードが解決する」を言う。
  Properties はこの宣言だけを見て行を read-only（`1920 ← auto`）にするので、
  **パネル側に `type_key` の match を書かない**（`MED-APP-21` で一度払った）。
  値の導出は `DerivedFrom` の腕ごとに 1 関数
  （`registry::comp_frame_rect`）で、プロセッサは型付きの方、パネルは
  `registry::derived_param_value`（キーだけ渡す方）を呼ぶ。2 つに分けて
  書き直さない — 導出が 2 箇所にあると bbox とラスタがずれる。
  **プロセッサ側のフォールバックは必ず「宣言していない側」**（`fixed`）に
  すること。そのパラメータを持たずに保存されたノードがロードされるので、
  既定を `auto` 側にすると既存の文書が全部化ける。
  **条件を読むパラメータ（モード）は `registry::mode_param` から読む。**
  `ResolvedParams` から読むとアニメートされた綴りをフレームごとにサンプルして
  しまい、サンプルできないパネルと食い違う（行は編集できる顔のまま効かない）。
  モードはアニメートすると**どこでも何も決めない**、が 1 つの答え
- **パラメータが 6 個を超えたら `with_param_group` で意味ごとに切る。**
  引数はグループ名とキーの並びで、Properties がその順にセクションへ割る
  （`node.<type_key>.group.<name>` のロケールキーを en / ja 両方に足すこと。
  `ravel-ui::node_locale` の走査テストが欠落と余りの両方を落とす）。
  **宣言順が表示順**なので `HashMap` ではなく `Vec` で持っている。宣言しない
  パラメータは先頭の見出し無しセクションに残るので、**一部だけ切ると
  中途半端に見える** — `registry/builtin.rs` のテストが「1 つでも切ったら
  全部切る」を強制する。宣言に無いキーは黙って落ちる（テンプレートの
  タイポでパネルが壊れない）ので、**キー名を変えたらグループも直す**
  （`declared_param_groups_name_real_parameters` が落とす）
- **キャンバス上の意味を持つベクタには `with_param_role` を宣言する。**
  `ParamRole::Position` は点、`Size` は Position からのオフセット（半径など）。
  Viewer のマニピュレータは宣言だけを見てハンドルを出すので、宣言しない限り
  そのノードは掴めず、宣言すれば Viewer 側の変更は不要
  （`shape.rect` の `center` が例）。役割は `Channel2` / `Channel3` にだけ
  付ける — スカラーにはハンドルを置く点が無い。**役割を増やすときは
  ハンドルの実装と同じ単位で入れる**（宣言だけ足しても何も掴めない）
- **ジオメトリを出すノードなら `with_transform_section` を宣言するか決める。**
  宣言すると `geometry.transform` と同じ綴り・既定値・範囲の
  `translate` / `rotation` / `scale` / `use_centroid` / `pivot` が
  `transform` グループに付き、`processor_for_node` が返すプロセッサを
  `transform_section::wrap` が包む（適用は `geometry::apply_transform` 1 本）。
  自前の位置を持たないノードは、そのうえで
  `with_param_role("translate", ParamRole::Position)` を宣言する。持つノードは
  **宣言しない** — 1 ノードに Position が 2 つあると Viewer が書く先が宣言順
  まかせになる。どちらに決めても
  `every_geometry_producing_built_in_decides_about_the_section` に載せるまで
  テストが落ちる
- 可変長入力は `variadic_input_group`
- **出力ポートをユーザーに選ばせるなら `with_output_options` で候補を宣言する。**
  引数は `OutputPort` の並び（名前と型は対になっている）で、テンプレートの
  `with_output` はそのうち**新規ノードが最初から持つもの**を宣言する
  （`layer.info` が 17 候補のうち 3 つで始まる形）。候補が要らないノードは
  何も宣言しない。**パネル側に `type_key` の match を書かない** — 編集器は
  候補の追加・削除だけを行い、ポートが何を運ぶかは決めない。読み出しは
  `registry.output_options(type_key)` と
  `template.output_option(name)`。プロセッサは `node.outputs` の名前で値を
  返すので、**候補表とプロセッサの match が食い違わないことをテストで留める**
  （`layer_info::tests::every_declared_candidate_port_answers_with_its_declared_type`）。
  宣言するだけで Properties の Ports セクションが候補チェックリストになる
  （`ravel-ui` の `node_ports_section` が `output_options` の有無で分岐する）。
  **候補の名前はロケールを持たない** — ポート名はどのノードでも
  そのまま描かれる（理由は [`add-locale.md`](add-locale.md) の
  「ポート名は翻訳しない」）ので、名前は英語の識別子として読めるものに
  すること
- **幾何ベクタは 1 パラメータで宣言する。** `center_x` / `center_y` のような
  Float 2 本ではなく `ParameterValue::vec2` / `vec3`（= `Channel2` /
  `Channel3`）を使う。理由は 3 つ: Properties が成分横並びの Vector 行 1 本に
  なる、`expose_param_port` が VEC2 / VEC3 の 1 ポートで受けられる、
  `with_param_range` が成分共通の 1 宣言で済む。3D 対応が来る見込みの
  パラメータは最初から `Channel3` にする（`.ravprj` の移行が 2 回走らない）。
  読み出しは `params.vec2_or(key, default)` / `vec3_or`。
  **成分ごとの `Int` 対は畳まない**（`Channel2` は float チャネルの対なので
  型の意味が変わる）
- **構造的な値を文字列に押し込まない。** カーブは
  `ParameterValue::Curve(CurveParam)`（`ravel_core::param_curve`）、カラー
  ランプは `ParameterValue::Ramp(RampParam)`（`ravel_core::param_ramp`）、
  パスは `PathPoints` を使う。文字列にすると Properties が手打ちのテキスト欄になり、
  後から型を変えるのに `.ravprj` の移行が要る（`field.curve_remap` の
  `points` が実際にそうなった。format v6）。読み出しは
  `params.curve(key)` / `params.ramp(key)` / `params.path_points(key)`。
  この 3 種は wire 型を持たない（`port_data_type()` が `None`）のでパラメータ
  ポートに露出できない
- **あるパラメータが別のパラメータの型を決めるなら**、その対応を
  `registry::builtin::dependent_param_updates` に足し、書き込み経路が
  `Graph::set_params` を通るようにする（`attribute.set` の `value` が `type` に
  従う形）。値とポート型が 1 回の呼び出しで変わるので、Document スナップショット
  = undo 単位が保たれる
- **あるパラメータが出力ポートの型を決めるなら**、その対応を
  `registry::builtin::dependent_port_updates` に足し、書き込み経路が
  `Graph::set_params_and_output_types` を通るようにする（`layer.ref` の出力が
  参照先ポートの型に従う形）。返すのは `PortRetype { port, data_type }` で、
  値・パラメータポート・出力ポートが 1 回の呼び出しで変わるので undo 単位は
  1 つ。型が変わって運べなくなったエッジは破棄され、相手側が新しい型を
  受け取れるエッジは残る（規則は `network::set_custom_port_type` と同じ 1 本）。
  **決められないときは何も返さない** — 既定へ戻すと、参照が一時的に切れただけで
  繋がっていたエッジが巻き添えで消える
- パラメータポートが受ける wire 型は `ParameterValue::port_accepted_types()`
  が決める（**集合**。`Channel4` は `[COLOR, VEC4]`）。`port_data_type()` は
  ポート色などで 1 つの型が要る場面のための**主型**なので、接続可否や
  「値の変更でポートが無効になるか」の判定には使わない

## 2. プロセッサを実装する

`crates/ravel-nodes/src/` の該当領域（`field/`、`shape/`、`comp/`、`math.rs` …）に
`NodeProcessor` を実装する。

```rust
impl NodeProcessor for NoiseFieldProcessor {
    fn process(
        &self,
        node: &Node,
        ctx: &EvalContext,
        inputs: &[Option<Arc<dyn NodeData>>],
        params: &ResolvedParams,
        scope: &mut dyn EvalScope,
    ) -> anyhow::Result<Arc<dyn NodeData>> { ... }
}
```

守るべき不変条件:

- **パラメータ値を構造体に capture しない。** 評価器がフレームごとに
  `ResolvedParams` へ解決して渡す。capture すると「パラメータを編集したら
  プロセッサを作り直す」ことになり、編集ごとの再構築が発生する
  （現在はパラメータ編集は dirty マークだけで済んでいる）
- `is_time_dependent()` は**出力がフレームに依存するときだけ** `true`。
  アニメーション付きパラメータを持つノードは評価器側が時間依存として扱うので、
  ここで `true` を返す必要は無い。定数生成器で `true` を返すとキャッシュが効かない
- 入力の欠落（`None`）を必ず扱う。未接続で panic させない
- ネストしたグラフ（ネットワーク境界 / Subnet）や Document 参照が必要なときは
  `scope` を使う。自前で評価器を作らない
- エラーは `anyhow::Result` で返す。`unwrap` で落とさない（評価はワーカースレッド上）
- **前フレームの結果に依存するノード（パーティクル・トレイル・積分系）** は
  `NodeProcessor` ではなく `StatefulProcessor`（`initial` / `step` / `output`）
  で書き、`processor_for_node` では `stateful_processor(p)` で包んで返す。
  `step` は決定的な純関数にする（乱数は `seed` パラメータと `id` 属性のハッシュ
  だけ。時計・`rand`・解像度・品質は読まない）。実例は `ravel-nodes/src/particle.rs`
  （状態を Point ドメインの `Geometry` で持つ。可変入力グループのフィールドを
  毎フレーム生存要素の位置でバッチサンプルする形もそこにある）。入力とパラメータは**各 step の
  フレームの値**で渡るので、`process` のように要求フレームの値を当てにしない。
  下流にステートフルノードを繋ぐことはできない（評価エラー）。仕様は
  `procedural-geometry.md` の「ステートフル評価」
- **上流を別のフレームで読むノード（時間系）** は `pulls_inputs_itself() = true`
  にして `scope.evaluate_input_at(node, port, frame, ctx)` で引く。`false` のままだと
  評価器が先に現在フレームで上流を評価してしまう（`comp/time.rs` が例）。
  このとき入力スロットは `None` で届き、上流の鮮度は見えない（編集は `mark_dirty`
  で届く）。端数フレームは引けない（`TimeShift` は整数キー）ので、丸めるか混ぜるかを
  ノード側で決めて文書にする

## 3. 配線する

`crates/ravel-nodes/src/lib.rs` の `processor_for_node` に分岐を足す。

```rust
"field.noise" => Some(Arc::new(field::NoiseFieldProcessor::from_node(node))),
```

`register_all_processors` が Graph（と `subnet` の中）を走査してこの関数を呼ぶ。
`None` を返す `type_key` はプラグイン空間として扱われ、評価されない。

## 4. GPU 版を足す場合

CPU 実装を先に置き、GPU はその**同一結果の高速経路**として足す。

- コンストラクタで `GpuContext` / `&mut ShaderManager` / `Arc<Mutex<TexturePool>>`
  を受け取る（`processor_for_node` がすでに持っている。デコード済みフレームを
  読むノードなら `&MediaFrameCache` も同様）
- WGSL は `crates/ravel-nodes/src/shaders/*.wgsl`
- 中間テクスチャと常駐出力は `TexturePool` から取る。`GpuFrameBuffer` は
  drop でテクスチャを返す
- `TextureKey` は `ravel_gpu::TextureFormat` / `TextureUsage` で書く
  （wgpu の `TextureFormat` / `TextureUsages` を渡さない）。rw 中間テクスチャの
  既定は `gpu_util::tex_key_rw(width, height)`
- ディスパッチは `GpuContext::dispatch_compute(&ComputeDispatch { .. })` 1 回で
  書く（`blur.rs` が代表形）。`create_bind_group` / `create_buffer_init` /
  `create_command_encoder` / `queue().submit` をプロセッサから直接呼ばない。
  テクスチャは `PooledTexture::binding()` / `GpuFrameBuffer::binding()`（入力は
  `GpuImage::binding()`）で `TextureBinding` として渡す
- バインド順は契約: 入力が `@binding(0..N)`、出力ストレージテクスチャが
  `@binding(N)`、ユニフォームが `@binding(N+1)`。`BindingDesc` のレイアウトと
  WGSL をこの順で宣言する。パラメータの無いパスは `uniform: &[]` を渡し、
  `@binding(N+1)` を宣言しない（`rasterize.wgsl` の `unpremultiply` がその例）
- **描画パスも同じ形で書く。** `GpuContext::draw_quads(&QuadDraw { .. })` に
  渡す（`rasterize/mod.rs` が唯一の例）。パイプラインは `RasterPipeline::new`
  で作り、カラーアタッチメントは `ColorTarget::new(TextureFormat, BlendMode)`
  で書く。バインド順の契約はユニフォームが `@binding(0)`、読み取り専用
  ストレージバッファが `@binding(1..N+1)`。描画も同じフレーム共有エンコーダに
  載るので、submit も flush 点も compute と同じ
- **三角形メッシュを描くなら `ScenePass` を使う**（`scene.render` が唯一の
  例）。`GpuContext::draw_scene(&ScenePass { .. })` に渡し、静的な頂点データは
  `MeshBuffers`（呼び出し側が鍵で作り・再利用する。パスは作り直さない）、
  毎フレーム変わる行列・色はオブジェクトレコードに置く。変換を頂点に
  焼き込まない — 焼くと静的バッファが無くなる。バインド順はグループ 0 が
  オブジェクトレコード、1 が頂点色、2 がサンプルするテクスチャ
- ユニフォームは内容をキーに、バインドグループは（パイプライン, テクスチャ,
  ユニフォーム）の同一性で自動的に再利用される。記録はフレーム共有エンコーダに
  載り、submit はリードバック（アプリではビューア境界の 1 フレーム 1 回）などの
  flush 点でまとめて起きる
- 一時テクスチャの `pool.release` / `GpuImage::release` は記録直後に呼んでよい。
  未 flush のバッチが使うテクスチャはプールが再利用を差し止める
- **アルファ規約を揃える**（既存シェーダは straight alpha。混ぜると合成結果が
  変わる）
- **フィールド（`Field`）を足すなら `Field::wgsl` を実装する**（既定は `None` =
  CPU 評価。正しいが加速されない）。1 フィールド = 1 関数
  `field_fn_N(p, i)`、オペランドは先に出す。パラメータは `FieldWgsl::f32` /
  `u32` / `block` で**データとして**渡し、生成テキストに数値を埋めない（動かす
  たびにパイプラインが増える）。CPU が警告して既定値に落ちる構成は `None` を
  返す。CPU 版との一致テストを `ravel-nodes/tests/gpu_field_parity.rs` の
  `every_field` に足す（許容誤差を明記）。式フィールドのように WGSL 版を
  持たないものは足さなくてよい（木全体が CPU で評価される）
- **WGSL を 1 本足したら変換テストが増える。** `gpu_util` の
  `shader_translation` テストが `crates/ravel-nodes/src/shaders/` と
  `crates/ravel-gpu/src/shaders/` を走査し、全ファイルが MSL / HLSL / SPIR-V へ
  変換できることを見る（`ravel_gpu::translate`）。ファイルは自動で拾われるので、
  足したら `SHADER_COUNT` を更新して変換が通ることを確認する。
  `premultiplied.wgsl` の前置が必要なファイルは
  「Prepend `premultiplied.wgsl`」のコメント行を残す — テストの合成判定が
  この行を見ているので、消すと未合成の断片を検証してしまう
- 合成チェーンの synthetic ノードは CPU 参照経路に固定している箇所がある
  （ゴールデンテストが既存のピクセルを固定しているため）。`rasterize` の分岐が
  その例
- **CPU / GPU 等価性テストを必ず追加する**。`crates/ravel-nodes/tests/` の
  既存テスト（`gpu_resident_pipeline.rs`、`shape_layer_golden.rs`）と同じ形

## 5. テスト

- プロセッサの単体テストは実装と同じファイルの `#[cfg(test)]`
- 評価器を通した確認は `crates/ravel-nodes/tests/`
- ゴールデン画像は増やさない。数値で検証できるものは数値で

## 設計原則

- **固定機能のリピーターやスタイル専用ノードを作らない。** 属性とフィールドの
  合成で表現する（[`../specifications/procedural-geometry.md`](../specifications/procedural-geometry.md)）
- 型は `DataTypeId` の既存集合で表す。新しいデータ型を足すのは別の判断
  （`NodeData` の実装と `match` の網羅が全域に波及する）
- **カテゴリも既存集合から選ぶ。** `NodeCategory` を足すのは別の判断で、
  enum・カテゴリ色・カテゴリ既定アイコン・メニュー順・ロケールキーが連動する
  （波及先は `NodeCategory` の参照箇所を `grep -rw NodeCategory crates` で洗う）
- ノード 1 個で解けないものを 1 個に詰め込まない。組み合わせで解く
- **画素の値はリニア光である。** プロセッサが受け取る `FrameBuffer` も
  `COLOR` パラメータも作業空間（リニア Rec.709）で、伝達関数はすでに外れて
  いる。ノードの中でガンマを掛けたり外したりしない — 変換点は入力・表示・
  出力の 3 つだけ
  （[`../specifications/color-management.md`](../specifications/color-management.md)）。
  色を扱うパラメータは `Channel4` で宣言し、`VEC4` のベクタと区別できるように
  する（`.ravprj` の移行がポート宣言型で色を見分ける）

## 色を宣言する

`Channel4` は**色にもベクタにもなる**ので、`Channel4` で宣言しただけでは
編集器はどちらか分からない。**色ならテンプレートで明示する**:

```rust
.with_param(color_parameter("color", [1.0, 1.0, 1.0, 1.0]))
.with_color_param("color")
```

これで決まるのは**画面での描き方だけ**（`MED-APP-19` / `MED-APP-44`、
UX 不変条件 7）:

| 宣言 | Properties | Timeline のキー行 |
|---|---|---|
| 色（`with_color_param`） | ColorPicker | `R` / `G` / `B` / `A` |
| 無し | 4 成分の Vector 行 | `X` / `Y` / `Z` / `W` |

**宣言を忘れると色が 4 成分のスクラブになる。** 組み込みの全 `Channel4` は
`registry::builtin::tests::every_builtin_four_component_parameter_is_classified`
が列挙して分類を固定しているので、新しい `Channel4` を足すとこのテストが
落ちて気づける — 落ちたら宣言するか、**色でないなら**期待表に
`(type_key, key, false)` を足す。

色かどうかが**同じパラメータで `type` によって変わる**場合（`attribute.set` の
`value` が `type = "color"` と `type = "vec4"` で同じ `Channel4`）は
条件付きで宣言する:

```rust
.with_color_param_when("value", "type", "color")
```

解決は `ravel_core::registry::is_color_parameter(registry, node, key)` の
1 箇所。**UI 側に種別判定を書き足さないこと** — ネットワークインタフェースの
In ノードと subnet ノードは宣言を持てない（テンプレートが無い）ので、
**この関数がそれらの `Channel4` を無条件に色として扱う**。無条件で正しいのは
`CustomPortType` に `Vec4` が無いからで、**その制約は上流側の不変条件**
（`allowed_for_in` / `ALL_PORT_TYPES`）であってこの関数が確かめている
ものではない。`Vec4` をカスタムポート型に足す日が来たら、ここが
最初に嘘になる。

`ParamRole`（`Position` / `Size`）とは**別の宣言**である。あちらは Viewer の
マニピュレータがハンドルを置く幾何的な意味で、「色である」はハンドルを
持たない。

## パラメータが外部契約に出られるか (REQ-PROJ-006)

Properties のパラメータ行には**公開トグル（□ / ■）**があり、押すとその
パラメータがプロジェクトの公開パラメータ宣言になる（CLI の `--param`、
サブグラフテンプレートの公開入力）。**ノード側に書くことは何も無い**が、
どのパラメータにトグルが出るかは `ParameterValue` の種別で決まる。

| `ParameterValue` | 宣言される型 |
|---|---|
| `Float` / `Int` / `Bool` / `String` | 同じ定数型 |
| `Channel` | `float` |
| `Channel2` / `Channel3` | `vec2` / `vec3` |
| `Channel4`（色として宣言済み） | `color`（`is_color_parameter` が真） |
| `Channel4`（非色の 4 成分ベクタ） | `vec4`（`is_color_parameter` が偽） |
| `media` ノードの `asset_id` | `media`（素材差し替え） |
| `PathPoints` / `Curve` / `Ramp` | **対象外**（トグルを出さない） |

対応は `ravel-core::exposed::apply::seed_value` の 1 箇所だけが持ち、
`Channel4` の `color` / `vec4` 判定も上の [色を宣言する](#色を宣言する) と同じ
`ravel_core::registry::is_color_parameter` の単一の入口から読む。
**UI 側で種別判定を書き足さないこと** — 2 つ目の対応表ができた瞬間、
`apply` が書き戻せない宣言を作れるようになる。`PathPoints` / `Curve` /
`Ramp` が外れているのは内部表現を外部契約に露出させないため
（[`../specifications/data-model.md`](../specifications/data-model.md) の
公開パラメータ宣言モデル）。
