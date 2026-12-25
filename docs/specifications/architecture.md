# Ravel — アーキテクチャ仕様書

## 概要

Ravelは「ノードグラフファースト」のアーキテクチャ。全てのデータフロー、エフェクト、合成処理がDAG（有向非巡回グラフ）上のノード接続として表現される。タイムラインはこのDAG上の糖衣表現（シーケンスノード）として実装。UI層と処理層は明確に分離され、GPUIによるUI描画とwgpuベースのGPU計算パイプラインがGPUコンテキストを共有する設計を採る（REQ-GPU-001。受け口は `ravel-gpu` 側に固定済み。**macOS はビューアが GPU テクスチャから直接描かれ、Linux / Windows も wgpu surface 経路を実装済み**。Linux / Windows の実機確認は未了）。

## レイヤー構成

```
┌─────────────────────────────────────────────────────────┐
│                    UI Layer (GPUI)                       │
│  ┌──────────┐ ┌──────────┐ ┌────────┐ ┌─────────────┐  │
│  │ Timeline │ │NodeGraph │ │ Viewer │ │ Properties  │  │
│  │  Editor  │ │  Editor  │ │+Scopes │ │  Inspector  │  │
│  └────┬─────┘ └────┬─────┘ └───┬────┘ └──────┬──────┘  │
│       └─────────────┴───────────┴─────────────┘         │
│                         │ Commands / Queries             │
├─────────────────────────┼───────────────────────────────┤
│                  Application Layer                       │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌───────────┐  │
│  │  Undo    │ │Workspace │ │  i18n    │ │  Config   │  │
│  │ Manager  │ │ Manager  │ │  System  │ │  Manager  │  │
│  └──────────┘ └──────────┘ └──────────┘ └───────────┘  │
├─────────────────────────┼───────────────────────────────┤
│                    Core Engine                           │
│  ┌──────────────────────────────────────────────────┐   │
│  │              DAG Evaluation Engine                │   │
│  │  ┌────────┐ ┌──────────┐ ┌───────────────────┐  │   │
│  │  │ Graph  │ │  Node    │ │  Cache Manager    │  │   │
│  │  │Manager │ │Evaluator │ │ (VRAM/RAM/Disk)   │  │   │
│  │  └────────┘ └──────────┘ └───────────────────┘  │   │
│  └──────────────────────────────────────────────────┘   │
│  ┌─────────┐ ┌──────────┐ ┌──────────┐ ┌───────────┐   │
│  │  Type   │ │Animation │ │  Lua     │ │  Plugin   │   │
│  │ System  │ │ Channel  │ │ Runtime  │ │  Host     │   │
│  └─────────┘ └──────────┘ └──────────┘ └───────────┘   │
├─────────────────────────────────────────────────────────┤
│                   Media Layer                            │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌───────────┐  │
│  │  FFmpeg  │ │HW Decode │ │  Audio   │ │   OCIO    │  │
│  │ Backend  │ │ Backend  │ │  Engine  │ │  Backend  │  │
│  └──────────┘ └──────────┘ └──────────┘ └───────────┘  │
├─────────────────────────────────────────────────────────┤
│                    GPU Layer                              │
│  ┌──────────────────────────────────────────────────┐   │
│  │              wgpu Compute Pipeline                │   │
│  │  ┌────────┐ ┌──────────┐ ┌───────────────────┐  │   │
│  │  │Shader  │ │ Texture  │ │  Native API       │  │   │
│  │  │Manager │ │  Pool    │ │  Fallthrough      │  │   │
│  │  └────────┘ └──────────┘ └───────────────────┘  │   │
│  └──────────────────────────────────────────────────┘   │
├─────────────────────────────────────────────────────────┤
│                  Platform Layer                           │
│  ┌──────────┐ ┌──────────┐ ┌──────────┐ ┌───────────┐  │
│  │  macOS   │ │ Windows  │ │  Linux   │ │   File    │  │
│  │ (Metal)  │ │ (D3D11)  │ │(Vulkan)  │ │  System   │  │
│  └──────────┘ └──────────┘ └──────────┘ └───────────┘  │
└─────────────────────────────────────────────────────────┘
```

## コアエンジン詳細設計

### DAG評価エンジン

**評価モデル: Hybrid Pull + Dirty Notification**

```
パラメータ変更
    │
    ▼
 Dirty伝播 (Push)
    │ 下流ノードのdirtyフラグをON
    ▼
 出力ノードからPull評価要求
    │
    ▼
 各ノードを再帰的に評価
    │ dirtyフラグがOFF → キャッシュ返却
    │ dirtyフラグがON  → 再評価 → キャッシュ更新
    ▼
 結果をビューアに表示
```

**タイムラインモデル**: `Document` は Composition を持ち、Composition は順序付きの
レイヤーシェルを持ち、各レイヤーがノードネットワークを 1 つ所有する（REQ-LAYER）。
シェルは時間配置・トランスフォーム・不透明度・ブレンドに加え、任意のタイムリマップ
（レイヤーのネットワークだけをリタイムする）とトラックマット（別レイヤーのアルファ /
輝度で切り抜く。マット元は自身を合成しない）を持つ。`compile_composition` がシェルを
合成用の DAG ノードへ展開し、評価はレイヤーネットワークの境界を再帰的にまたぐ。
オーディオはタイムリマップされない。実装は `crates/ravel-core/src/composition/`。

**ノード評価の疑似コード**（レイヤーネットワークモデル v3、REQ-LAYER-007）:
```rust
// 実装シグネチャ:
//   NodeProcessor::process(&self, node, ctx, inputs, params, scope)
//     inputs: &[Option<Arc<dyn NodeData>>]  — 入力ポート順スロット（未接続は None）
//     params: &ResolvedParams               — フレーム解決済みパラメータ（REQ-LAYER-004）
//     scope:  &mut dyn EvalScope            — サブグラフ再帰評価・Document 参照
fn evaluate(&self, path: &[PathSegment], node_id: NodeId, frame: Frame, ctx: &EvalContext)
    -> Arc<dyn NodeOutput>
{
    // キャッシュチェック（キーは所有パス + NodeId。REQ-LAYER-009）
    let key = (path, node_id);
    if let Some(cached) = ctx.cache.get(key, frame) {
        if !ctx.dirty_set.contains(key) {
            return cached;
        }
    }

    // 入力の再帰評価（target入力ポート index 昇順で整列、多出力ノードは
    // PortRecord から source_port で抽出）
    let inputs: Vec<Option<Arc<dyn NodeOutput>>> = self.graph
        .inputs(node_id)
        .map(|(input_id, source_port)| self.evaluate(path, input_id, frame, ctx).extract(source_port))
        .collect();

    // パラメータの評価時解決（定数・キーフレーム・ノード出力バインド）
    let params = self.resolve_params(node_id, frame, ctx);

    // パラメータポート（InputPort.is_param）: 接続された入力を inputs から
    // 分離（プロセッサには渡さない）し、型変換して params へ上書き。
    // 優先順位: attribute > pin > parameter（REQ-LAYER-008 の一般化）。
    // 未接続・変換不能は stored パラメータへフォールバック。
    // ただし識別子パラメータ（下記）はワイヤを無視し、保存値だけを使う。
    overlay_param_ports(&mut inputs, &mut params, node);

    // ノード処理実行（プロセッサは Evaluator がノードごとに登録・保持）
    let result = self.processor(node_id).process(node, ctx, &inputs, &params, scope);

    // キャッシュ更新 & dirtyクリア
    ctx.cache.put(key, frame, result.clone());
    ctx.dirty_set.remove(key);

    result
}
```

**識別子パラメータは静的な値しか持てない**: 参照先の生の ID を持つ 3 つ
（`layer.ref` の `layer` と `media` の `asset_id` は十進表記の String、
`precomp` の `comp_id` は Int。判定は
`composition::validate::is_identifier_parameter`）は、読み口が
`ParameterValue::identifier` の 1 つに畳まれている。保存された静的な値だけが
参照であり、**ワイヤ / キーフレーム / 式 / ブレンド / 動けるステップ曲線は
何も参照しない**（`layer.ref` は対象なし、`media` はオフライン）。
ステップ曲線は「動ける」ときだけ — 全部のキーが既定値と同じ曲線は
いつ見ても同じ値を返すので、参照として成立する。理由は
`Document::id_watermarks` が予約できる ID の集合と、評価から見える ID の集合を
構造的に一致させること（REQ-LAYER-009）。フレームごとに変わる参照は予約できず、
次の採番がその番号を引き当てて参照が無関係な対象へ繋ぎ直る。既存文書を壊さない
ため、公開済みのパラメータポートは**残したまま無視する**（解除もできる）。
例外が 1 つあり、`layer.ref` の `layer` は `.ravprj` v13 で `String` になった
ので**ポートが存在できない**（文字列に wire 型が無い）。v12 で公開されていた
ものは移行でエッジごと落ちる — 無視されていた値なので絵は変わらない。
無視した事実は `Document::dynamic_identifiers` から取れ、`ravel-cli render` が
`identifier-not-static` として報告する。

**ネットワークスコープ（v3）**: レイヤーネットワーク・サブネットワークの
評価は `EvalScope::evaluate_sub(segment, graph, output, ctx, bindings)` で
再帰する。`segment`（`Layer(comp, layer)` / `Subnet(node)` / 予約 `Comp`）
が評価パスに積まれ、キャッシュ/dirty はパスで名前空間化される。境界
ノード（`comp.network`）は EvalContext をレイヤーローカル時間に書き換えて
渡し、Evaluator は Document を保持してレイヤーのネットワークを解決する
（Document-aware）。スコープの無効化（`invalidate_scope`）はオーナー
ノードのキャッシュも道連れにし、ネットワーク編集が殻チェーンへ自動伝播する。
バインディングの差し替え（調整レイヤーの `source` が毎フレーム新しい `Arc`
になるなど）はスコープ全体ではなく、**そのバインディング名に対応する
`net.in` 出力ポートから下流に到達するノードだけ**を落とす。到達集合は
スコープごとに 1 回だけ求めてグラフが同一オブジェクトの間は再利用し、
インターフェースノードは出力ポート単位で fresh を報告するので、
`source` の変化が `t` や `base_geometry` の消費者に波及しない。

バインディングは値であると同時に、**別のフレームで引き直す手段**
（`Rebind`）を持てる。バインディングを作るのは `subnet` / `geometry.iterate` /
`comp.network`（調整レイヤー）で、それぞれ自分の `process` と同じ関数で値を
組み直す。`TimeShift` の下（`evaluate_time_shifted`、したがって `time.*` の
ようなステートレスな時間ノードと sim の充填・replay の**両方**）で `net.in` が
読むバインディングは、要求フレームの値の引き継ぎではなく、**バインディングを
作ったスコープでシフト先のフレームに引き直した値**（`EvalScope::bindings_at`）。
引き直しは作ったノード・グラフ・パスの位置（`Anchor`）まで評価スタックを
切り戻して行うので、キャッシュは作ったスコープ配下の
`TimeShift(作ったノード, f)` に入り、現在フレームのエントリを汚さない。
引き直し手段を持たないバインディング（`layer.ref` は何も束縛しない）は
従来どおり引き継ぐ。内側と外側で時間が違う作り手は写像を自分で決める:
調整レイヤーのネットワーク内で `d` フレームずらすと、`source` は**コンポ時間で
同じ `d` フレーム**ずれた下のレイヤー。タイムリマップには逆写像が無いので
「リマップ後のフレームからコンポ時間へ戻す」のではなくフレーム差で写し、
リマップの有無で規則は変わらない。`geometry.iterate` のピースは、シフト先の
フレームでそのピースが無ければ空のジオメトリ。シフトなしの評価は引き直しも複製も増えない。
殻コンパイルは最下段に synthetic な `comp.background` を置き、
`Composition.background_color` を RGBA のまま `FrameBuffer` にしてから各レイヤーを
合成する。空コンプや現在フレームに映像レイヤーが無い場合も、この背景が
コンポジション出力になる。

### 型システム

```rust
// 基本トレイト
trait NodeData: Send + Sync + 'static {
    fn data_type_id(&self) -> DataTypeId;
    fn as_any(&self) -> &dyn std::any::Any; // 入力を具体型へ downcast するため
}

// カテゴリトレイト
trait BufferData: NodeData {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn pixel_format(&self) -> PixelFormat;
}

trait TemporalData: NodeData {
    fn duration(&self) -> Duration;
    fn frame_rate(&self) -> FrameRate;
}

trait GeometricData: NodeData {
    fn bounds(&self) -> Rect;
    fn transform(&self) -> Transform2D;
}

// 具体型
struct FrameBuffer { /* RGBA f32 */ }
struct Clip { /* フレーム列 + メタデータ */ }
struct Shape { /* 2Dパスデータ */ }
struct Scalar(f32);
struct Vec2(f32, f32);
struct Color(f32, f32, f32, f32);
struct AudioBuffer { /* PCM f32 */ }
struct ParticleSystem { /* パーティクル群 */ }
// ...

impl BufferData for FrameBuffer { /* ... */ }
impl TemporalData for Clip { /* ... */ }
impl GeometricData for Shape { /* ... */ }
```

### イミュータブルグラフ + アンドゥ

```rust
struct GraphVersion {
    nodes: imbl::HashMap<NodeId, Arc<Node>>,
    edges: imbl::HashMap<EdgeId, Edge>,
    // imbl クレートの persistent data structure で構造共有
}

struct UndoStack {
    versions: Vec<Arc<GraphVersion>>,
    current: usize,
}

impl UndoStack {
    fn push(&mut self, new_version: Arc<GraphVersion>) {
        self.versions.truncate(self.current + 1);
        self.versions.push(new_version);
        self.current += 1;
    }

    fn undo(&mut self) -> Option<&Arc<GraphVersion>> {
        if self.current > 0 {
            self.current -= 1;
            Some(&self.versions[self.current])
        } else {
            None
        }
    }
}
```

### 統一アニメーションチャネル

```rust
enum ChannelSource {
    Constant(f32),
    Keyframes(KeyframeCurve),       // ベジエ/リニア/ステップ
    Expression(LuaExpression),       // Luaスクリプト
    NodeOutput(NodeId, OutputPort),  // 他ノードの出力
    AudioReactive(AudioAnalysisRef), // オーディオ解析
    Blend(Box<ChannelSource>, Box<ChannelSource>, BlendMode, f32),
}

struct AnimationChannel {
    source: ChannelSource,
}

impl AnimationChannel {
    fn evaluate(&self, frame: Frame, ctx: &EvalContext) -> f32 {
        match &self.source {
            ChannelSource::Constant(v) => *v,
            ChannelSource::Keyframes(curve) => curve.sample(frame),
            ChannelSource::Expression(expr) => expr.eval(frame, ctx),
            ChannelSource::NodeOutput(id, port) => ctx.get_output(*id, *port, frame),
            ChannelSource::AudioReactive(r) => r.sample(frame, ctx),
            ChannelSource::Blend(a, b, mode, factor) => {
                mode.blend(a.evaluate(frame, ctx), b.evaluate(frame, ctx), *factor)
            }
        }
    }
}
```

## スレッディングモデル

```
┌──────────────┐
│  UI Thread   │ ← GPUIメインループ、入力処理、描画
│  (GPUI)      │
└──────┬───────┘
       │ crossbeam-channel (ロックフリー)
┌──────┴───────┐
│ Eval Service │ ← ノードグラフ評価（ravel-eval-service スレッド 1 本）
│  Worker      │   レンダーは別の ravel-render-worker スレッド
└──────┬───────┘
       │ GPUコマンドバッファ投入
┌──────┴───────┐
│  GPU Thread  │ ← wgpuコマンド投入、シェーダディスパッチ
└──────────────┘
┌──────────────┐
│ Media Decode │ ← FFmpegデコード、HWデコーダ制御（ravel-media。プールは無い）
└──────────────┘
┌──────────────┐
│ Audio Prep   │ ← ミキシング、エフェクト処理
│  Thread      │   epoch付きchunkをCPALコールバックへ送信
└──────────────┘
┌──────────────┐
│ Audio CPAL   │ ← リアルタイム優先度、CPAL callback
│  Callback    │   ※ 絶対にブロックしない（try_recvのみ）
└──────────────┘
┌──────────────┐
│ OFX Process  │ ← 子プロセス（プラグイン隔離実行）
│  (separate)  │
└──────────────┘
```

### 再生クロック

再生位置の正は状況で切り替わる（`docs/implementation/M1-correctness/audio.md` 決定 4、
実装は `crates/ravel-app/src/audio/` と `src/playback.rs`）:

- **アクティブコンプに音声トラックがあり出力デバイスが開けたとき**:
  CPAL コールバックが出力したサンプル数だけ `SyncClock` を進め、
  UI スレッドのフレーム間隔タイマが `Transport::tick_with(ClockSource::Audio)`
  でそのサンプル位置から表示フレームを読む。音声が途切れない側にクロックを
  合わせるため、長時間再生でドリフトする `Instant` には従わない。
- **それ以外（音声トラック 0 本、デバイス無し、CI・ヘッドレステスト）**:
  従来どおり `ClockSource::Wall(Instant)` で `PlaybackClock` が
  `base_frame + 経過時間 × fps` を閉形式で計算する。
- 切り替えの判定は `audio::playback_clock` 1 箇所。play / pause / seek は
  常に `AudioEngine` にも転送され、クロック切替時に再生位置が跳ばない。
- CPAL コールバックは再生中のみ `SyncClock` を進める（ポーズ中の
  無音出力では進めない）。seek / pause は epoch を更新し、コールバックが
  保持中またはキュー内の旧 epoch chunk を破棄する。アンダーラン時は実際に
  chunk からコピーできたフレーム数だけ進める。epoch / clock の transport 更新と
  callback の clock commit は atomic gate で直列化し、callback は gate 取得に
  失敗した場合にブロックせず無音を返す。
- 出力レート、チャンネル数、sample format は既定デバイスの supported default
  config を採用し、同じ設定をミキサ、`SyncClock`、CPAL stream に渡す。
  全長 SRC は `AudioService` の background task でアセットごとに一度だけ行い、
  出力レートの結果を共有キャッシュへ置く。prep スレッドは完成済み track の
  差し替えとミックスだけ、コールバックは非ブロッキング受信と sample format
  変換だけを行う。

## キャッシュアーキテクチャ

三層キャッシュ（REQ-CORE-006）は**出力段のフレーム**に対して定義される。
ノード単位の評価キャッシュは 1 ノード 1 値で、同一性の照合によって
有効性を判断する層として別に存在する。

```
要求: (所有パス, TimeKey, 解像度, fps, 品質, 最低精度)
                    │
┌───────────────────▼───────────────────────────────────┐
│  フレームキャッシュ（出力段: Composition / レイヤー出力）│
│    VRAM: GPU テクスチャ（f16）— ゼロコピー表示           │
│    RAM : f16 バイト列 — CPU 消費時のみ f32 展開          │
│    Disk: グローバルなキャッシュディレクトリ（設定可変）    │
└───────────────────┬───────────────────────────────────┘
              ミス │
┌───────────────────▼───────────────────────────────────┐
│  Evaluator（ノード単位 1 エントリ + 同一性照合）         │
│    sim キャッシュは別 map（保護枠を持つ）                │
└───────────────────┬───────────────────────────────────┘
                    │ メディア読み
┌───────────────────▼───────────────────────────────────┐
│  共有デコードフレームキャッシュ（アセット単位）           │
└───────────────────────────────────────────────────────┘

全層が単一のバイト予算の下で会計され、ヒット率とキャッシュ済み範囲を
API から観測できる（ここまでが目標構成。現状は下記「実装状況」）
```

同一性は量子化した時間（`TimeKey`）・解像度・fps・品質・精度・bypass の組。
照合規則は 2 種類だけで、混ぜない:

- **精度以外は厳密一致** — 時間・解像度・fps・品質・bypass。
- **精度は順序比較** — 要求側が最低精度を宣言し、保存精度がそれ以上なら
  ヒット（無損失でそのまま渡せる）、下回ればミス。書き出しは常に f32 を
  要求する。

エントリを縮小・降格して流用する近似ヒットは行わない。画素演算は常に f32 で、
縮約された保存表現は演算へ渡る境界で f32 として読み出す（REQ-CORE-009）。

**無効化はどのコンプかとどのフレームかを別々に決める。** どのコンプかは
文書差分（`Document::compositions` は `Arc<Composition>` なので、触っていない
コンプはポインタ一致で無料）。どのフレームかは、編集が
`InvalidationHint::Params` としてノードを名指ししていて、その全ノードを
所有レイヤーへ解決できたときだけ、そのレイヤーの
`[start_frame, start_frame + 尺)` に絞る。名指しの無い編集は従来どおり
コンプ全破棄で、絞り込みは安全側の既定の上に載る最適化にとどまる。
precomp で他コンプに置かれたコンプの編集は、**それを含むレイヤーの範囲**
として親へ伝播する（親コンプ自身の `Arc` は動かないため、伝播しなければ
親が編集前の絵を返す）。

**殻のフィールドは辺を持たない文書側の入力である。** 殻を読むノード
（シーン情報ノード、REQ-LAYER-005）はグラフの依存関係だけでは dirty に
ならないので、殻の編集（transform / 時間配置 / opacity / 音声）は
`InvalidationHint::Shell` として**どの殻か**（コンプとレイヤーの集合）を
名指しし、ワーカーがその殻を読むノードを走査して dirty にする。
フレームキャッシュの絞り込みには使わない — 殻の変化を説明するノード列が
無いので、コンプ全破棄という安全側へ落ちる。ヒントの強さは
`Structural > Shell > Params > None` で、`Shell` は `Params` より強いが
**別の仕事を指すので吸収しない**（ノード列をそのまま運ぶ。落とすと
coalesce された `Params` が求めたプロセッサ再構築が失われる）。

**ステートフル評価**（REQ-CORE-011）は、前フレームの結果に依存するノード
（パーティクル等）を、ノード結果キャッシュとは**別の** sim トラック
（`NodeKey` → フレーム連続区間）で持つ。トラックは単一予算の保護枠
（`CacheKind::Sim`）に載り、通常のフレームの圧力では退避されない。長い前方
ジャンプは最後に届いた状態を暫定として先に返し（`EvalUpdate::provisional`）、
充填は評価ワーカー上で続けて、新しい要求が来たら諦める。設計と制約は
[`procedural-geometry.md`](procedural-geometry.md#ステートフル評価sim-キャッシュ)。

**先読み（投機充填）** は、評価ワーカーが一定時間なにも要求されていない
ときにプレイヘッド前方のフレームを埋める。投機は対話要求とは別のキューに
入り、対話要求が来たら残りは破棄され、**すでに評価中のフレームも次の
`process()` の手前で打ち切る**（判定はチャネルが空かどうかで、時計は見ない）。
世代番号を進めず、結果の通知（`on_update`）も出さない — キャッシュに書く
だけなので、ビューアの表示が勝手に差し替わることはない。予算の退避順では、
**先読みが作ったフレームキャッシュのエントリと評価器のノード結果**が
通常エントリより先に落ちる。共有デコードキャッシュはアセット単位で対話評価と
共有されるので、投機ランクの対象ではない（同じデコード結果を対話側も使う）。

単一の予算は `ravel_core::cache_budget::CacheBudget` が持つ。層ごとに
バイト上限を持ち、`reserve(kind, bytes)` が上限超過時に**退避対象のリスト**を
返す（実際に落とすのは呼び出し側）。退避順は
`投機で入ったエントリ → 通常エントリ（最終アクセス順）` で（投機ランクで
入るのは先読みが作ったフレームとノード結果）、sim の予約枠は
通常エントリの圧力では削られない（sim の再計算はフレーム数に比例し、
他の層と非対称なため）。VRAM は「キャッシュ保持分 + テクスチャプールの
アイドル枠」の総額で、**アイドル枠は残余**として動的に決まる — プールは
自分の上限を持たない。予算を作れる場所は 1 箇所（`ravel-app` の
`ProjectState::new`）で、`Default` は公開しない。

> **実装状況**: 単一予算（`CacheBudget`）、ノード単位の評価キャッシュの
> バイト上限と LRU 退避、テクスチャプールの従属、`Evaluator::cache_stats()`
> による件数・理由別ミス・層別バイトの観測は実装済み（`CACHE-3`）。
> シェーダ / パイプラインキャッシュ、メディアのデコーダ・静止画キャッシュ、
> サムネイルのディスクキャッシュは予算の外にある。
> 出力段のフレームキャッシュ（`ravel_core::runtime::frame_cache`）とその
> キャッシュ済み範囲の API（`cached_ranges`、Timeline のキャッシュ帯）は
> 実装済み（`CACHE-5` / `CACHE-6`）。**ただし今エントリが載るのは RAM 層だけ**
> — ビューア向けの `finalize` が GPU フレームを読み戻すので、保持されるのは
> ホストメモリ側の値になる。層は保存する値の `is_gpu_resident()` で決まるので、
> 表示が GPU テクスチャから行われるようになれば VRAM 層がそのまま動き出す。
> 無効化のレイヤー時間範囲への絞り込みと precomp 親への伝播（`CACHE-7`）、
> アイドル時の先読み（`CACHE-9`）も実装済み。先読みは既定で無効で、
> `EvalServiceConfig` で入れる — 実際に入れているのは `ravel-app` の
> Viewer 用サービスだけで、レンダーとベンチマークは要求したフレームだけを
> 評価する。
> **ディスク層・共有デコードキャッシュは未実装**で、担当は
> `docs/implementation/M3-responsiveness/cache.md` の `CACHE-8` / `CACHE-11`。
> 予算の上限は**解決済みの `settings.toml` の `[cache]` から作られる**
> （`SET-8`）。起動時は `ProjectState::new` が
> `ResolvedSettings::cache_budget()` で予算を作り、その後の変更 —
> 環境設定 ▸ キャッシュの編集と、プロジェクト層の着脱 — は
> `app_settings::apply` から `SharedCacheBudget::reconfigure` へ流れる。
> **`cache.disk_enabled` / `disk_limit_mb` だけは実行時に効かない**。
> ディスク層自体が `CACHE-11` 待ちで、既定の `disk_enabled = false` では
> 割り当てが 0 になるため、設定画面にも出していない。

### 結果を受け入れる地点での前提照合

評価・デコードの結果は、作られてから受け入れられるまでの間に前提
（コンポジション、表示設定、係数、素材の中身）が変わりうる。**結果を受け入れる
地点は、その結果が作られたときの前提の識別子を、受け入れる瞬間の現在値と比べ、
一致しなければ受け入れない。** 前提を変える側が「忘れずに消す」ことに依存しない
ための規則で、識別子は地点ごとに持つ（全体で 1 つの epoch にすると、無関係な
変更で全地点が捨てる）。

| 受け入れ地点 | 識別子 | 前提を変える側がすること |
|---|---|---|
| Viewer への publish（`ProjectState::on_eval_update`） | 評価の世代と fence（`published_generation`）。ステートフルノードの暫定更新があるので**（世代, 暫定か）の組**（`published_provisional`）で、同じ世代の確定値は暫定値を置き換え、逆はしない | 結果を**誤り**にする変更（コンプ切替、表示チャンネル、ピクセル読み取り、プロジェクトの差し替え、素材の変更）は再要求の前に `fence_in_flight_results` を呼ぶ |
| 出力段フレームキャッシュへの insert（ワーカー） | insert epoch（`InsertTicket`。要求の取り出し時に取る） | `SharedFrameCache::clear` / `invalidate_comp` が epoch を進める（空でも）。暫定（`EvalUpdate::provisional`）の絵は別規則で、**そもそも insert しない**（そのフレームの絵ではない）。確定した絵だけが入る |
| Timeline のキャッシュ帯（`publish_cache_band`） | 帯の鍵（frame cache version、コンプ、`viewer_eval_context`） | 何もしない。入力が変われば鍵が変わる |
| 共有デコードキャッシュのヒット（`ravel-media` `FrameKey`）とリーダー | 素材の版（`MediaAssetEntry::content_revision`、セッション限り） | 素材の監視（`media/watch.rs`）が変更を検知したら `rederive` で版を進める。パスをキーにした音声デコードキャッシュとサムネイルも同時に捨てる |
| `scene.render` の静的メッシュバッファのヒット（`StaticMeshCache`） | メッシュの鍵（`MeshKey`: `P` / `N` / `uv` / `Cd` / `alpha` 各列の `Arc` アドレス、インデックス blob のアドレスと長さ、頂点・インデックス範囲） | 何もしない。列を編集すると copy-on-write で別アドレスになり鍵が変わる。エントリがジオメトリを保持するのでアドレスは再利用されない。16 フレーム使われなかったエントリは捨てる |
| ライブ編集の削除の承認（`live_edit::handle`） | 確認を出した時点のプロジェクトの世代（`ProjectState::generation`）と文書 | 何もしない。新規・読み込みで世代が進み、編集で文書が変わる。不一致なら `document-changed` を返す |
| sim トラックの状態の再利用（`Evaluator::sim_state_at`、`eval/sim.rs`） | 上流サブグラフの構造・パラメータ・fps・コンプ基準のハッシュ（`SimTrack` の `Premise::hash`）に、**上流がスコープの外から読むもの**を足したもの: `net.in` に届くなら束縛を作ったスコープのノードの上流（`net.in` に届く限り外へ辿る）、`layer.ref` の参照先レイヤーのネットワーク（参照の閉包）とシェル、`layer.info` / 殻ノードが読むコンポジションのメタ情報と全レイヤーのシェル、`comp.info` が読むコンポジションの項目とレイヤー数（と読む側レイヤー自身のシェル）、束縛を作る殻ノード（`comp.network`）の自レイヤーのシェル（タイムリマップ・配置。内側のネットワークは sim 自身のスコープなので入れない）、上流（束縛を作ったスコープ側と、サブネット内のノードを含む）の**ノードごとの無効化エポック**（`invalidate_node` と処理系の差し替え `register` が進める。素材の再読み込みも同じ経路）。高速経路（`known`）はグラフに加えて、前回から無効化が 1 つも無いこと（エポックの時計）と、外を読む場合は**文書と束縛を作ったスコープのグラフが同一オブジェクト**であること（`ExternalStamp`）も確かめる | 何もしない。引くたびに現在値と比べ、不一致ならトラックを全破棄して充填し直す。外を読まない sim は従来のハッシュのままで、同じネットワーク内の無関係な編集でも落ちない。`invalidate_all` / `reset` は即座に落とし、ノード・レイヤーの削除はスコープ剪定（`sim_prune_scope`）が解放する |
| 音声トラックのバックグラウンド構築（`AudioService::sync`、`audio/mod.rs`） | 文書世代 `AudioService::generation` とレイヤー単位の単調ビルド ID（`pending_builds[layer_id]`） | 文書差し替えで `generation` を進めて `pending_builds` を空にし、再編集・レイヤー削除・アセット無効化で当該レイヤーの `pending_builds` エントリを上書きまたは削除する。完了時に一致しなければ構築済みトラックを捨てる |
| Viewer 選択 bbox / パスオーバーレイのキャッシュ（`SelectionOverlayCache`、`panels/viewer/overlay.rs`） | 文書リビジョン・解像度・fps・選択リビジョン・ツール種別・選択スコープ内 `EvalResults` の `Arc<dyn NodeData>` ポインタ同一性（ABA 防止のため保持）。時間依存シェルを持つレイヤー選択時は再生フレームも照合 | 何もしない。文書編集で `DocumentState::revision`、選択変更で `SelectionState` リビジョンが進み、ジオメトリ変化で `Arc` が差し替わるため不一致で自動再計算する |
| Viewer フィールドグリッドのバックグラウンドサンプリング（`FieldGridCache::accept`、`panels/viewer/field.rs`） | `FieldSampleKey`（選択ノード・`FieldValue` の `Arc` 同一性・レイヤーローカルフレーム・fps・評価/コンプ解像度・逆シェル行列ビット列・グリッド解像度 `(cols, rows)`） | 新しい要求で `inflight` の鍵を上書きまたはクリアする（キャッシュヒット時も別鍵の `inflight` を破棄）。バックグラウンド完了時に `inflight` の鍵と一致しなければ古いグリッドを捨てる |
| Properties のトグル／折りたたみメタデータキャッシュ（`PropertiesRenderMeta`、`panels/properties/mod.rs`） | `structural_doc_rev`（`DocumentState::revision`）とターゲット切替時の `force_structural`（`rebuild_widgets` で `true`）。再生中のフレーム移動では `key_states` のみ in-place 更新 | 文書編集・差し替えで `DocumentState::revision` が進み、ターゲット切替・構造変化で `rebuild_widgets` が `force_structural = true` で構造メタデータ（`port_states` / `exposed_states` / `param_group_keys`）を再構築する |

照合はすべて「一致しなければ捨てる」に倒す。有効な結果を捨てた損失は
再評価 1 回、古い結果を受け入れた損失は次の無効化まで誤った絵が残ることだから。
ただし**精度が落ちるだけの変更**（プレビュー解像度）は fence しない — 飛んで
いる旧係数の結果は正しい絵で、捨てると応答性だけが落ちる。

新しい受け入れ地点（結果を後から受け取るキャッシュや publish）を足すときは、
この表に行を足し、「どの前提で作ったか」を照合する手段を同じ変更で入れる。
経緯と個々の判断は
[`result-provenance.md`](../implementation/M1-correctness/result-provenance.md)。

## プロジェクトファイル構造

```
project.ravprj (zip)
├── manifest.json            # フォーマットバージョン、メタデータ
├── graph/
│   ├── main.ron             # ルートノードグラフ定義
│   └── subgraphs/
│       ├── color_grade.ron  # サブグラフ定義 (Group or Comp)
│       └── intro_effect.ron # Comp: 独自解像度/FPS/尺を持つ
├── assets/
│   └── refs.json            # v4 で廃止（常に空だった。読み飛ばす）
├── presets/
│   └── node_presets.ron     # ノード単位プリセット
├── settings.toml            # プロジェクト固有設定オーバーライド
└── ui_state.json            # UI 状態（アクティブコンプ・BPM グリッド等、任意エントリ）
```

派生キャッシュ（サムネイル・波形・フレーム）はコンテナ内に置かず、
グローバルなキャッシュディレクトリに置く（REQ-CORE-006、REQ-PROJ-001）。

```
<config_base>/ravel/cache/    # 格納先は設定で変更可能
├── thumbnails/
├── waveforms/
└── frames/<project-key>/
```

> **実装状況**: 現行実装（`ravel-project/src/container.rs`）が読み書きするのは
> `manifest.json` / `document/main.ron` / `settings.toml` /
> `ui_state.json`（フォーマット v4）。`ui_state.json` は任意エントリで、
> 欠落時は既定値で読むため、この UI 状態の追加時には format_version 3 を
> 据え置いた（REQ-UI-013）。`document/main.ron` は Composition/Layer・各
> レイヤーネットワーク・`Layer.audio`・メディアアセット（`MediaAssetEntry`。
> v4 で相対 / 変数パス対応、REQ-PROJ-001）を含む `Document` 全体の RON。
> `Layer.audio` は v4 への加算的フィールドで、v5 や migration は追加しない。
> `assets/refs.json` は v4 で廃止済みで、レガシーアーカイブに残っていても読み飛ばす。
> v1–v2 の `graph/main.ron`（レガシー平坦グラフ）は読み込み時のマイグレーション専用。
> `subgraphs/`・`presets/` は将来拡張。グローバルなキャッシュ
> ディレクトリのうち実装済みは `thumbnails/` のみ
> （`ravel-app/src/media/cache.rs`）。

## OpenFX統合アーキテクチャ

```
┌──────────────────────────────────┐
│         Ravel Main Process       │
│                                  │
│  ┌────────────────────────────┐  │
│  │      OFX Host Shim        │  │
│  │  (Rust → C/C++ FFI)       │  │
│  │                            │  │
│  │  ┌──────────────────────┐  │  │
│  │  │   Suite Registry     │  │  │
│  │  │  - Image Effect ✓    │  │  │
│  │  │  - Parameter ✓       │  │  │
│  │  │  - GPU Render ✓      │  │  │
│  │  │  - Multi-clip (将来) │  │  │
│  │  │  - Temporal (将来)   │  │  │
│  │  │  - Interact (将来)   │  │  │
│  │  └──────────────────────┘  │  │
│  └──────────┬─────────────────┘  │
│             │ IPC (shared mem)   │
├─────────────┼────────────────────┤
│             ▼                    │
│  ┌────────────────────────────┐  │
│  │    OFX Plugin Process     │  │ ← 子プロセス（隔離）
│  │  - プラグインDLLロード      │  │
│  │  - renderAction実行        │  │
│  │  - クラッシュ時自動再起動    │  │
│  └────────────────────────────┘  │
└──────────────────────────────────┘
```

## カラーマネジメントパイプライン

```
入力メディア → [入力カラースペース変換 (OCIO)] → 作業空間 (32bit float リニア)
                                                          │
                                                  ノード評価
                                                          │
                                                          ▼
作業空間 → [表示カラースペース変換 (GPU 3D LUT)] → ビューア表示
                                                          │
作業空間 → [出力カラースペース変換 (OCIO)] → エンコード → ファイル出力
```

- 全内部処理は32bit floatリニア空間
- OCIO `.ocio`設定でカラースペース変換を定義
- ビューア表示用はGPU 3D LUTにベイクしwgpuシェーダで適用
- LUT再生成は設定変更時のみ（フレーム毎ではない）

## UI フレームワークのフォーク方針

Ravel は UI フレームワークを**フォークして使う**。これは選択肢ではなく既定の
事実で、本節はその範囲・境界・上流追従のコストを定める
（`REQ-INFRA-009`、[`gpu-backend.md`](../implementation/M8-platform/gpu-backend.md)
の `GPUBK-9`）。

### 二段構成

| 依存 | フォーク | 固定方法 |
|---|---|---|
| `gpui` / `gpui_platform` | `narusenia/gpui-ce-ravel` | ピン履歴は [fork-changelog.md](../dev/fork-changelog.md) |
| `gpui-component` / `gpui-base` / `gpui-kit-assets` | `narusenia/gpui-kit-ravel` | ピン履歴は [fork-changelog.md](../dev/fork-changelog.md) |

系譜は `zed-industries/zed` の gpui → gpui-ce（コミュニティ版）→
`gpui-ce-ravel`。`gpui-component` は上流が Zed の gpui を参照するので、
`Cargo.toml` の `[patch.crates-io]` と
`[patch."https://github.com/zed-industries/zed"]` の**両方**で gpui を
`gpui-ce-ravel` へ寄せている。これが `cargo tree -i gpui` を 1 本に保つ仕組みで、
2 節のどちらかを落とすと gpui が 2 本になり型が食い違う。`gpui_macros` は
patch していない（proc-macro で型を運ばないので 2 本入っても無害）。

**gpui-kit 0.6 以降、`gpui-kit-ravel` は自分の `Cargo.toml` で `gpui` 一族を
`gpui-ce-ravel` へ向けている**ので、上の 2 節が実際に効く場面は無くなった。
それでも両方残すのは、上流の依存が Zed の gpui を再び引いたときに黙って
2 本になるのを防ぐためで、消すなら `cargo tree -d` で gpui が 1 本のままだと
確かめたうえで消す。両節の rev と `package` は
`[workspace.dependencies]` と一致していなければならない。

### フォークに載せるもの / 載せないもの

**載せる**のは「Ravel が要求し、かつ上流にも汎用 API として通る形のもの」。
実績は 3 つ:

- `Window::set_always_on_top(bool)` — 分離ウィンドウのピン留め（REQ-UI-001 の
  AlwaysOnTop）。macOS は NSWindow のレベル切替
- `Context::observe_window_minimized` — メイン窓の最小化に分離窓を追従させる
- `Window::native_gpu_handles()` — レンダラのネイティブデバイスとコマンド
  キューを不透明な組で返す（`ZC-2`）。macOS 以外は `None`。デバイス共有
  （REQ-GPU-001）はアプリ側では原理的に書けない

**載せない**のは、アプリ側で代替できるもの。カスタムカーソル描画・
`CursorStyle::Move` の追加・カーソル非表示はいずれも gpui-ce へのパッチが
前提になるため見送っており、この線を動かすのは「アプリ側では原理的に
書けない」ときだけ。

**形の制約**: パッチは上流（gpui-ce）へ PR できる汎用 API の形に保つ。
Ravel 固有の分岐をフォークに置くと、上流へ返せないまま差分が増え、
追従コストが恒久化する。`gpui-ce-ravel` の runtime 確認は
`cargo run -p ravel-app --example always_on_top` と
`cargo run -p ravel-app --example shared_metal_device`（後者は実ウィンドウの
デバイスを `interop::context_from_native` に通し、共有できたアダプタ名を
表示する）。ウィンドウを開かないと確かめられないので、どちらも自動テストに
できない。

### デバイス共有との関係

`REQ-GPU-001` の受入条件「UI フレームワークと GPU デバイスが共有される」の
受け口は `ravel_gpu::interop::context_from_wgpu` と
`ravel_gpu::interop::wgpu_instance`。`GPUBK-9` でこれを契約として固定し、
lint（`gpu-device-sharing`）が呼び出し元を `ravel-gpu` と `ravel-app` に限り、
`crates/ravel-gpu/tests/device_sharing.rs` が「他人のデバイスで抽象 API が
最後まで動く」ことを機械的に確認している。

穴は 2 つあった。**macOS 側は塞がった**:

1. **gpui はレンダラのデバイスを公開していなかった。** アプリ側に向いた GPU の
   口は `App::set_gpu_requirements`（features / limits を渡す）と
   `gpu_specs()`（情報のみ）だけだった。`gpui_wgpu::WgpuContext` は
   instance / adapter / device / queue を `pub` フィールドで持つが、
   `gpui` からは辿れない。**フォークの `Window::native_gpu_handles()` が
   macOS の口を開けた**（`ZC-2`）。Linux / Windows は
   `Window::gpu_context_full()` が instance / adapter / device / queue を返し、
   Ravel が起動時にその context を採用する（`ZC-8`）。
2. **macOS の gpui は wgpu ではない。** `gpui_wgpu` を使うのは Linux /
   Windows（feature）/ web で、macOS は `gpui_macos` の Metal ネイティブ
   レンダラ。つまり macOS には「共有すべき同じ `wgpu::Device`」が存在しない。
   **`ravel_gpu::interop::context_from_native` はこれを迂回する**: 渡された
   `MTLDevice` と同じネイティブデバイスを持つ wgpu アダプタを列挙から探し、
   その上に `GpuContext` を立てる。wgpu 29 の公開 API には既存の
   `MTLDevice` から直接アダプタを作る道が無い（`AdapterShared::expose` は
   private）ため、照合が唯一の安全な手段

したがってフォーク側の作業は 2 択だった:

- **(A) デバイス公開アクセサを足す。** Linux / Windows で成立する
  （`gpu_context_full()`）。macOS には効かない。**`ZC-5` が描画側を置き、
  `ZC-8` が `interop::context_from_wgpu` の本番呼び出し元と起動時の採用を追加した**。
  Ravel の Windows build は `gpui_windows` の wgpu feature を有効にするので、
  既定の D3D11 renderer ではなく GPUI の DX12/wgpu renderer を使う（`ZC-7`）。
- **(B) macOS のレンダラを wgpu へ寄せる、または Metal レベルで interop する。**
  ゼロコピー表示（GPUI カスタム要素にビューアのテクスチャを直接描かせる）は
  こちら側の話。**`ZC-2` が後者（Metal レベルの interop）を採り、
  `ZC-3` / `ZC-4` が描画と寿命を仕上げた。macOS のビューアは完了**

**残る制約: デバイス選択方針が両者で違う。** GPUI は
`MetalRenderer::create_device` で低消費電力・非リムーバブルを優先し、Ravel の
`GpuContext::new` は `PowerPreference::HighPerformance` を要求する。単一 GPU の
Apple Silicon では同じデバイスに落ちるが、**複数 GPU の Mac では別デバイスを
選びうる**。`context_from_native` はその場合 `None` を返す（照合が失敗する）ので、
呼び出し側は「共有デバイス無し」として扱う必要がある。複数 GPU での受け渡しは
未解決の課題として残る（該当機が無いと検証できない）。

**macOS のデバイス喪失方針（`GPULOSS-4` / `MED-APP-40` / `MED-APP-42`）。**
`gpui_apple::MetalRenderer` は `native_gpu_handles()` で毎描画のデバイス同一性
照合を提供する一方、非リムーバブル GPU を起動時に一度選択する設計であり、Metal 側の
デバイス喪失通知やレンダラ再生成経路を持たない（交換可能な代替デバイスが無い）。
したがって macOS では `GPULOSS-4` の安全側フォールバックを最終形とする: 自前 wgpu
デバイスの喪失を観測したら `viewer_surface_enabled` をセッション残余にわたって
`false` に固定し、即時に `FrameCache` クリア・in-flight 結果のフェンス・
`ViewerFrame::Blank` 発行を行って退役テクスチャのリースを解放したうえで、以降の
評価を CPU フレーム経路へ落とす（CPU 要求が失敗する・ワーカーが既に無い場合も
退役リースは残らない）。

**zero-copy 可否のスコープ（`MED-APP-41`）。**
zero-copy の有効/無効（`GpuDeviceSession::viewer_surface_enabled`）はウィンドウ
単位ではなく **セッション全体で 1 つ**の共有フラグである。評価ワーカーの出力表現を
1 系統に保ち権威を二重化しない設計のため、マルチ GPU 機で別 GPU に載った分離
ウィンドウを開いた場合はメインウィンドウを含むセッション全体が CPU フレームへ
切り替わる（クロスデバイス描画は起きない）。ウィンドウ単位の独立判定は実機での
需要が顕在化してから検討する。

### 上流追従のコスト

rev 固定なので上流の変更は**手動で取り込む**。怠ると何が起きるかの実例が
`MED-GPU-07`（[解決済み](../../issues/closed/medium-gpu-nodes.md)）:
wgpu を git フォークに固定していたため、`gpui_wgpu`（crates.io 29.0.4）と
`ravel-gpu`（git 29.0.3）で **Cargo にとって別クレート = 型が別**になり、
`REQ-GPU-001` のデバイス共有が構造的に不可能になっていた。しかもフォークから
得ていたものは Linux の GLES/EGL 限定の 23 行パッチだけで、それは上流の
29.0.4 に取り込まれていた。**片側だけ rev を動かしたことが原因**である。

方針:

1. `wgpu` / `naga` は crates.io の版を 1 本で使う。パッチが必要になったら、
   **gpui-ce 側を同じ revision へ揃える変更と同じ PR で**行う
2. `gpui` / `gpui-component` の rev を上げるときは両系譜を同時に見て、
   `cargo tree -i gpui` と `cargo tree -i wgpu` がそれぞれ 1 本であることを
   確認する（`cargo tree -d` で重複を洗う）。二重化を検出する lint は無い
3. パッチは上流に PR し、取り込まれたら rev を上げてフォークから落とす。
   **差分を小さく保つことが追従コストそのもの**
4. フォークの rev 変更は pinned git dependency の変更なので、着手前に確認する
   （`.agents/rules/rust.md`）

## 制約・前提条件

- UI フレームワークは gpui-ce のフォーク（`gpui-ce-ravel`）に依存し、
  rev 固定のため上流追従は手動（→ UI フレームワークのフォーク方針）。
  wgpu は crates.io 版を 1 本に保つ（`MED-GPU-07`）
- FFmpegはLGPLダイナミックリンク（静的リンク不可）
- OCIOはC++ライブラリ（FFIコスト、ビルド複雑度）
- OFXプラグインはC ABI（型安全性なし、プロセス分離で安全性確保）
- オーディオスレッドはリアルタイム制約（ヒープアロケーション/ロック禁止）
- macOSリード開発のため、Windowsでの動作確認は設計段階からCI含めて行う
