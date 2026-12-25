# Ravel — データモデル仕様書

## 概要

Ravelのデータモデルは3層で構成される: (1) ノードグラフ（DAG）の構造定義、(2) ノード間を流れるデータ型、(3) プロジェクトファイルの永続化形式。

## ノードグラフモデル

### ノード (Node)

```rust
struct Node {
    id: NodeId,
    type_key: NodeTypeKey,        // "blur", "color_correct", "sequence" 等
    parameters: Vec<Parameter>,
    inputs: Vec<InputPort>,       // InputPort.is_param: 公開パラメータポート
                                  // （Graph::expose_param_port、末尾 append。
                                  //  evaluator が process 前に入力を分離し
                                  //  型変換して ResolvedParams へ上書き。
                                  //  優先順位: attribute > pin > parameter）
    outputs: Vec<OutputPort>,
    position: Vec2,               // エディタ上の位置
    metadata: NodeMetadata,
    // サブネットノードのみ Some（REQ-LAYER-003）。ノードが内部 Graph を
    // 所有する（Layer::network と同型の所有構造、REQ-LAYER-009）。
    // Arc 共有によりノード複製は安価で、内部編集は replace_node で
    // ノードごと差し替える（イミュータブル維持）。
    subnet: Option<Arc<Graph>>,
    // Properties の表示グループ（パラメータキー → グループ名）。
    // ネットワークインターフェースの In ノードだけが持ち、それ以外は常に空
    // （型が宣言するので NodeTemplate::param_groups 側にある）。
    // format v12 で追加（PGRP-4）。
    param_groups: BTreeMap<String, String>,
}

struct NodeMetadata {
    label: Option<String>,        // ユーザー定義ラベル
    color: Option<Color>,         // エディタ上のノード色
    collapsed: bool,
    bypassed: bool,               // Bypass: 評価器が process を呼ばず、
                                  // 出力ポートの型に一致する最初の入力値を
                                  // そのまま出力する（eval.rs 参照）
}
```

`Graph` 自体も serde 対応（ノード/エッジを ID 昇順の `Vec` に射影する
決定的形式。読み込みは `Graph::from_parts` を通り再検証される）。
サブネットの入れ子 Graph はこの形式で `Node.subnet` ごと永続化される。

### エッジ (Edge)

```rust
struct Edge {
    id: EdgeId,
    source: (NodeId, OutputPortIndex),
    target: (NodeId, InputPortIndex),
}
```

### パラメータ (Parameter)

```rust
struct Parameter {
    key: String,
    value: ParameterValue,
}

enum ParameterValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    String(String),
    // アニメーション可能な値（統一チャネル、REQ-LAYER-004）
    Channel(AnimationChannel),              // スカラー（f32 相当）
    Channel2([AnimationChannel; 2]),        // Vec2
    Channel3([AnimationChannel; 3]),        // Vec3 / RGB
    Channel4([AnimationChannel; 4]),        // Vec4 / RGBA
    // ペンツールのパス制御点（REQ-UI-011）。定数のみ（パスアニメーションは
    // 将来の PathChannel 設計）。接線は p からのオフセット、ゼロ = コーナー
    PathPoints(Vec<PathPoint>),             // PathPoint { p, in_tan, out_tan }
    // スカラー変換カーブ（`field.curve_remap` の制御点）。定数のみ
    // （カーブ自体のアニメーションは v1 非対象）。v6 より前は
    // `"0:0,1:1"` 文字列だった
    Curve(CurveParam),                      // CurvePoint { x, y, interpolation, tangents }
    // カラーランプ（`field.ramp` / `color.ramp` のストップ列）。定数のみ
    Ramp(RampParam),                        // RampStop { position, color } + 補間種別
    // アニメーション可能な整数（繰り返し数、分割数、ノイズシード等）。
    // v14 で専用の exact `i32` チャネル `IntChannel` へ移行し、2^24 超の
    // 整数でも精度落ちしない（v10〜v13 の f32 RON 表現も透過デシリアライズ）。
    // 定数 `Int` はその定数綴り（`Float` と `Channel` の関係と同じ）
    IntChannel(IntChannel),
    // アニメーション可能な文字列（テキスト内容、列挙の選択）。文字列に中間値は
    // 定義できないので中身は `StepCurve<String>`（キーは補間せず保持）。
    // 定数 `String` はその定数綴り（`Int` と `IntChannel` の関係と同じ）。
    // `channels()` は常に None を返すのでカーブエディタには出ない
    StringSteps(StepCurve<String>),
}
```

RON は variant を名前で書くので、追加位置に制約は無い。ただし**旧ビルドが
新しい variant を含む文書に出会う**側は読めなくなるので、`.ravprj` の版を
上げて開くのを拒否させる場合がある（`docs/dev/persistence.md` の規則が正）。

`IntChannel` は `.ravprj` の `format_version` も上げた（v10）。`StringSteps` も
同じ理由で上げた（v11）。**上げなければ**
どうなるかが理由で、旧ビルドは `document/main.ron` の新しい variant を
パースできず、その失敗は切り詰めたファイルと区別できない —
`load_with_backup` が破損とみなして `.bak` の**古いリビジョン**を開き、
次の保存がそれを上書きする。版印があるので旧ビルドは
`document/main.ron` に到達する前に manifest の版で `MigrationError::TooNew` になり、
`load_with_backup` はその失敗をバックアップで取り繕わない（`ProjectError::is_too_new`）。

- ネットワーク内の**任意のノードパラメータ**がチャネルを持てる（キーフレーム、
  ノード出力バインド、ブレンド。Expression / AudioReactive は placeholder）。
- **Int はアニメーション可能**（`IntChannel`、`.ravprj` v10）:
  中身は f32 チャンネルそのもので、読み出しで `round()` して `i32` にする。
  定数の `Int` はそのまま残り（`Float` と `Channel` と同じ「2 つの綴り」の関係）、
  キーフレームを打った瞬間に再型付けされる。
  **f32 なので 2^24 を超える整数は厳密でない**（`16_777_217` は
  `16_777_216` として読み戻る）。`AnimationChannel` を総称化しない
  （参照 382 箇所）代償で、組み込みパラメータはどれもこの天井に届かない
  （繰り返し回数・分割数・列挙の選択）。`i32` の全域をアニメートさせたい
  パラメータが出たら、そのときは整数チャンネルが必要になる。
  Timeline には f32 の行と同じ 1 レーンの行が出て、カーブエディタでは
  **丸めた値の階段**として描かれる（制御点は f32 のまま掴める）。
- **String もアニメーション可能**（`StringSteps`、`.ravprj` v11）:
  中身は `StepCurve<String>` で、キーは補間せず**そのフレーム以下で最大のキー**を
  返す（最初のキーより前は最初のキーの値、キーが無ければ既定値）。文字列に
  中間値が無いのでこれが唯一の補間で、`channels()` は `None` を返し続けるため
  **カーブエディタには出ない**。定数の `String` はそのまま残り、キーフレームを
  打った瞬間に再型付けされる。Timeline には**キーの追加・移動・削除だけ**が
  できる 1 レーンの行が出て、**補間の切り替えは出ない**（中間値が無いので
  選ぶものが無い）。最後のキーを消すと `ParameterValue::String` へ戻り、
  戻す値はカーブの**既定値**（キーを打つ前の定数）である。
  **Bool は定数のみ**（`StepCurve<T>` が機構としては
  足りるが要求が出ていない）。PathPoints も定数のみ
  （`in_tan`/`out_tan` 点属性として Geometry に展開
  され、曲線区間は rasterize が共有フラット化で消費する）。
- `Curve` も定数のみ。`CurveParam` は `KeyframeCurve` と
  補間種別・接線規約・区間規約を共有し、入力軸だけが整数フレームでなく
  任意スカラー。定義域外は両端値にクランプ、制御点が空なら恒等
  （`evaluate(x) == x`）。制御点は**入力昇順・一意・有限**が不変条件で、
  デシリアライズもこれを維持する（非有限を落とし、並べ替え、重複入力は
  後の点を残す）。
- `Ramp` も定数のみ。`RampParam` は `CurveParam` と同じ不変条件（位置の
  昇順・一意・有限）を同じやり方で守るが、補間種別（linear / smooth /
  constant）はストップごとではなく**ランプ全体の属性**で、かつ**空になれない**
  — 空のカーブは恒等という答えを持つのに対し、空のランプは返す色を持たない
  ため、空になる経路はすべて既定（黒→白）へ落ちる。
- プロセッサは構築時にパラメータをキャプチャ**しない**。Evaluator が各
  `process()` 呼び出し時にフレーム解決した `ResolvedParams` を渡す
  （アニメーション中のプロセッサ再構築を防ぐ）。
- `NodeTemplate`（registry）の `ParamRange` は UI 用の範囲・デフォルト情報
  として残る。

### サブネットワーク (Subnet, REQ-LAYER-003)

> **v3 変更**: 旧 `Subgraph` 構想（別レジストリの `SubgraphId` 参照）は
> 廃止。入れ子グループは **`Node.subnet: Option<Arc<Graph>>`**（ノードが
> 内部 Graph を直接所有する形）で実装された。

- type_key は `subnet`。内部に `net.in` / `net.out` を 1 つずつ持つ。
- 内部 In のカスタム出力ポート = サブネットの入力ピン、内部 Out の
  入力ポート = 出力ピン（型制約なし・複数可。多出力は `PortRecord`）。
- **未接続の入力ピンは、サブネットノード自身の同名パラメータから解決**
  される（Houdini の promote 相当）。パラメータも無ければ内部 In の
  デフォルトに落ちる。優先順: 接続値 > サブネットのパラメータ >
  内部 In のパラメータ。
- 評価は `EvalScope::evaluate_sub(PathSegment::Subnet(node_id), …)` の
  再帰（レイヤー境界と同一機構）。キャッシュ/dirty は所有パス
  （`CompId / LayerId / [SubnetNodeId ...] / NodeId`）単位。入れ子深さに
  制限なし。
- 親グラフでは入出力ポートを持つ 1 ノードとして表示される。
  ダブルクリックで中に潜る UI は Phase 3。

### Composition / Layer モデル（レイヤーネットワークモデル, v3）

> **v2 からの変更**: 「Layer = LayerSource + ビルトイン Transform + エフェクト
> サブグラフ」および「Composition 全体の平坦化コンパイル（Evaluator 変更不要）」
> を撤回。**1 レイヤー = 殻 + 1 ノードネットワーク**（Houdini 的）に移行。
> 詳細要件は REQ-LAYER、実装計画は
> `docs/implementation/M0-foundation/layer-network-model.md` を参照。

#### Composition

```rust
struct Composition {
    id: CompId,
    name: String,
    resolution: (u32, u32),
    frame_rate: FrameRate,
    duration_frames: u64,
    layers: imbl::Vector<Layer>,     // 下から上への合成順序
    background_color: Color,
    guides: Vec<Guide>,            // ユーザーガイド（縦/横 + コンプ空間の位置）
}
```

Composition はドキュメント層に `imbl::HashMap<CompId, Arc<Composition>>` として保持し、
Graph と同様にイミュータブル操作 + 構造共有で undo 対応。

`guides` はビューアの定規からドラッグして置く整列用の線で、コンプ所有にする
（レイヤーやネットワークは持たない — 同じコンプの全レイヤーが同じ線に揃う）。
format v8 への `#[serde(default)]` の追加フィールドなので版もマイグレーションも
増やさない。表示 / 非表示とロックはセッション状態で、ここには入らない。

#### Layer（殻 + ネットワーク）

```rust
struct AudioSource {
    asset_id: String,              // media_assets のキー（映像と同じアセット表）
    stream_index: usize,           // コンテナ内の音声ストリーム番号
    gain: AnimationChannel,        // レイヤーローカルフレームで評価
    fade_in_frames: u64,
    fade_out_frames: u64,
    audio_muted: bool,             // Layer.muted と独立した音声のみの mute
}

struct Layer {
    id: LayerId,
    name: String,
    network: Graph,                // 所有するノードネットワーク（REQ-LAYER-009）
    // 時間配置（AEセマンティクス: start=配置, in/out=トリム）
    start_frame: i64,              // Comp タイムライン上の開始位置（負も可）
    in_frame: u64,                 // ソース内の表示開始フレーム
    out_frame: u64,                // ソース内の表示終了フレーム [in, out)
    audio: Option<AudioSource>,     // 音声を持つ場合の殻プロパティ
    // ビルトイン Transform（殻の first-class プロパティ）
    transform: LayerTransform,     // anchor_point/position/scale/rotation
    opacity: AnimationChannel,
    // 合成
    blend_mode: BlendMode,
    adjustment: bool,              // 調整レイヤー（REQ-LAYER-010）
    // 状態
    solo: bool,
    muted: bool,
    locked: bool,
    // 親子
    parent: Option<LayerId>,       // Transform 継承（P/R/S のみ、opacity/blend は継承しない）
    // タイムリマップ / トラックマット（評価される。下の「レイヤーローカル時間」と
    // 「トラックマット」を参照）
    time_remap: Option<AnimationChannel>,
    track_matte: Option<TrackMatte>,   // 対象レイヤー側が持つ。`layer` がマット元
}
```

- **`LayerSource` enum は廃止**。レイヤー「種類」（Solid / Video / Shape /
  Audio / Text / PreComp / Null）は作成時テンプレートに降格し、初期ネットワークを
  生成するだけ（REQ-LAYER-008）。データモデル上、全レイヤーは同一構造。
- **テンプレートはデータ駆動**（`composition::templates`）。定義は
  `LayerTemplate`（ノード列 + シンボリックキーのエッジ列、RON
  シリアライズ可能）で、ビルトインの Solid / Shape / Video / Audio / Null / Adjustment は
  `assets/layer-templates/*.ron` を埋め込み提供
  （`builtin_layer_templates()`）。インスタンス化は NodeRegistry の
  型定義（ポート・デフォルトパラメータ）をシードにテンプレート側が
  上書き・追加し、`NodeId::next` で毎回新 ID を採番する。Text / PreComp
  テンプレートは対応ノード実装後に追加（v2）。
- **Null レイヤー**は「ネットワークの Out に `frame` ポートが無いレイヤー」
  として再定義。マージチェーンに参加せず、Layer Ref 経由でのみ消費される
  （REQ-LAYER-005）。
- **Audio レイヤー**も In / Out だけで `frame` 出力を持たないため、映像の
  マージチェーンには参加しない。時間配置は `Layer` の `start_frame` /
  `in_frame` / `out_frame` を共有し、`gain` は他の殻チャネルと同じく
  レイヤーローカルフレームで評価する。
- **調整レイヤー**（`adjustment = true`）は、In の `source` ポートに下位
  スタックの合成結果を受け取り、その出力が次の background になる
  （`background' = network(background)`。opacity はエフェクト強度）。
  `source` は予約名で手では足せないため、`Layer::set_adjustment(true)` と
  読み込み時の正規化（`normalize_net_in_ports`）が In に付ける。オンに
  したとき Out の `frame` に何もつながっていなければ `source` をつなぐ
  （素通し。つながっていればユーザーのネットワークとして触らない）。オフに
  戻してもポートと配線は残り、`source` は透明を返す。Adjustment テンプレート
  は `source → frame` の素通しで作り、フラグを立てる。

#### ネットワークインターフェース（In / Out ノード, REQ-LAYER-002）

全レイヤーネットワークは `net.in` / `net.out` を1つずつ持つ（型キーで識別）。

- **`net.in`**（殻 → ネットワークの注入点）: 固定出力 `base_geometry`
  （GEOMETRY、レイヤー幅×高さの quad）と `t`（SCALAR、レイヤーローカル時間・
  秒）と `f`（SCALAR、レイヤーローカルフレーム番号）、調整レイヤーでは
  `source`（FRAME_BUFFER）、さらにユーザー定義の
  カスタムパラメータポート（Float / Int / Bool / Vec2 / Vec3 / Color）。
  `f` ポートを持たない既存ドキュメントはロード時に末尾へ追補される
  （インデックス参照のエッジは不変）。
  カスタムパラメータは殻の Properties パネルに自動露出しキーフレーム可能。
- **`net.out`**: 入力 `frame`（FRAME_BUFFER、殻が消費する唯一のポート）+
  カスタム出力ポート（任意型。Layer Ref から参照される）。
- 多出力ノードの評価値は `PortRecord`（出力ポート順の値ベクタ）で、
  エッジの `source_port` でインデックスされる。

#### 所有権と ID（REQ-LAYER-009）

ネットワークはオーナーが所有する入れ子構造（Layer → Graph、将来の
サブネットノード → 内部 Graph）。ノード ID は**ドキュメント内でグローバル
一意**とする（`NodeId::next` 採番。永続化は読み込み時にこの不変条件を
維持する）。プロセッサのレジストリはこの不変条件の下で NodeId のみで
索引される。評価キャッシュ・dirty 集合は**所有パス**
（`CompId / LayerId / [SubnetNodeId ...] / NodeId`）をキーとする。
所有パスは ID 衝突のためではなく、同一グラフが複数のオーナー（将来の
共有サブネット・PreComp インスタンス）経由で評価される際の、
評価インスタンス区別のために使う。

#### 殻のコンパイル（REQ-LAYER-007）

殻の合成チェーン（時間変換 → Transform → Opacity → Merge）は synthetic
ノードとして従来通りコンパイルするが、レイヤーネットワークは**平坦化
しない**。旧 `Source → TimeOffset → Effects` の位置には**ネットワーク境界
ノード**（`comp.network`）が1つ入るだけで、境界ノードがレイヤーの
ネットワークを再帰的に pull 評価する。

```
normal layer:     [Network boundary] → Transform → Opacity → Merge
adjustment layer: [Network boundary] → Transform → Merge(adjustment)
                       ▲ source（下位スタック）  ▲ background
```

**決定論的 ID**: 殻の synthetic ノードの ID は `(CompId, LayerId, Role)`
から決定論的に導出（`comp_id << 32 | layer_id << 8 | role`、Role =
Network/Transform/Opacity/Merge）。再コンパイルで ID が安定し、Evaluator
のキャッシュが維持される。Synthetic ノードは `metadata.synthetic = true`
で、永続化除外・ノードエディタ非表示の規約。

**殻プロセッサの意味論**（Phase 2 で実装済み、CPU リファレンス実装）:

- `comp.transform`: レイヤーの Transform チャネル
  （anchor / position / scale / rotation。**rotation は度**）を評価し、
  親チェーン（P/R/S 継承）を合成した 2D アフィンを逆写像 +
  premultiplied バイリニア補間で適用する。チャネルは**レイヤーローカル
  フレーム**で評価し、レイヤー値は process 時に Document から読む
  （構築時キャプチャ禁止の不変条件）。恒等変換はパススルー。
  行列そのものは `ravel_core::composition::transform`
  （`Affine` / `layer_matrix` / `world_matrix`）が持ち、Viewer の bbox・
  ヒットテスト・パスオーバーレイも**同じ関数**を使う（描画とオーバーレイが
  ずれないための単一供給源）。`world_matrix` は親を可視性に関係なく辿り、
  各親を**その親自身のローカルフレーム**で評価する。
- `comp.opacity`: レイヤー opacity（ローカルフレーム評価、0–1 clamp）を
  アルファに乗算。opacity = 1 はパススルー。
- `comp.merge.*`: straight-alpha の Porter-Duff over。ブレンドモード
  （add / multiply / screen / overlay）は W3C 合成モデル
  （`(1-ab)·Cf + ab·B(Cb,Cf)` を over に通す）で、背景が透明なら
  どのモードもフォアグラウンドに一致する。
- `comp.merge.adjustment`: `mix(background, adjusted, opacity)`
  （premultiplied 空間で補間）。opacity はエフェクト強度
  （REQ-LAYER-010）。表示区間外は background バイパス。
- `comp.matte.{alpha,alpha_inverted,luma,luma_inverted}`: トラックマット段
  （Opacity と Merge の間）。入力 `input` のアルファに、`matte` 入力から
  取ったマット値 `m` を掛ける（RGB は不変）。`m` は alpha = `a`、
  luma = Rec.709 輝度（straight の RGB）× `a`、`*_inverted` は `1 - m`。
  CPU 実装のみ（GPU 常駐フレームは読み戻す）。種別は type key に入るので、
  種別の変更はブレンドモード同様コンパイルし直しになる。

**レイヤーローカル時間**（REQ-LAYER-006）: 境界ノードは EvalContext を
ローカル時間（`comp_frame - start_frame + in_frame`、秒ベース）に書き換えて
内部評価に渡す（スコープ付き EvalContext）。表示区間 `[in, out)` の外では
ネットワークを評価せず透明フレームを返す。

**タイムリマップ**（`time_remap`、殻の `AnimationChannel`）: レイヤーの
ローカル**出力**フレーム（連続値）を、ネットワークを評価する**ソース側の
ローカルフレーム**（フレーム単位、連続値）へ写す。境界ノード
（`comp.network`）が評価時刻だけを差し替えるので、コンパイル結果の
トポロジは変わらない。写した値は `[in_frame, out_frame - 1]`（最初と
最後の表示フレーム）にクランプされる。`frame` は `floor(写した値)`
（キーフレームの添字）、`time` は小数部を保ったまま `写した値 / fps`
なので、0.5 倍速のネットワーク内アニメーションは 0.5 フレーム位置の値を
取る（フレームブレンドはしない）。**リマップするのはネットワークだけ**で、
Transform / Opacity / Merge のキーはレイヤーの出力タイムライン上のまま
（After Effects と同じ）。表示区間 `[in, out)` の判定もリマップ前の
ローカルフレームで行う。`layer.ref` はリマップを見ない（整数フレームで
参照先ネットワークを評価する）。音声はリマップしない（制限）。
ノードレベルのタイムリマップ（`comp.time_remap`、FX-5）とは別物。
UI は Properties の Timing にある Time Remap スイッチで、オンにすると
`in_frame → in_frame` と `out_frame - 1 → out_frame - 1` の 2 キー（恒等）が
入り、カーブは Timeline の行（グラフ表示）で編集する。

**トラックマット**（`track_matte: Option<TrackMatte { layer, kind }>`）:
**マットを掛けられる対象レイヤー**がフィールドを持ち、`layer` が**マット元**
の `LayerId`（並べ替えで壊れない）。`kind` は `Alpha` / `AlphaInverted` /
`Luma` / `LumaInverted` の 4 種。コンパイラは対象の Opacity 出力とマット元の Opacity 出力を
`comp.matte.*` へ繋ぎ、その出力を対象の Merge の前景にする。マット元は
Opacity までのチェーンを持つが**自分の Merge を作らない**（二重に見えない）。
マット元の画は、そのレイヤー自身の殻（Transform / Opacity / 自身の
`time_remap`）を通した同じコンポフレームの結果。次のいずれも**エラーに
せず「マット無し」**として合成する（`Composition::track_matte_of` が唯一の
判定）: マット元がコンポに無い / 対象自身 / `frame` 出力が無い /
調整レイヤー（元も対象も）/ **元が自分自身の `track_matte` を持つ**
（循環・連鎖を 1 規則で排除する。A→B→C なら A のマットは無効で、B は
通常どおり合成され C をマットに使う）。**元の mute / solo は問わない**
（隠したレイヤーもマットとして働く。After Effects と同じ）。対象が合成に
参加しないときはマットを掛ける相手がいないので何もしない。
タイムリマップの結果が有限でないときはリマップ無しとして評価する。
種類の追加は列挙子の追加で、旧ファイルの読み込みに
影響しない（フォーマットバージョンは上げない）。

**Layer Ref**（`layer.ref`、REQ-LAYER-005）: パラメータは `layer`
（同一コンポ内の参照先 LayerId の十進表記を持つ String。既定は `""` =
未指定。v13 で Int から移行、`CPO-5`）と `port`（参照する `net.out`
ポート名、既定 `frame`）。**String なのは候補にラベルを付けられる行
（`PropertyField::Enum`）が文字列行しかないから** —
Properties は `ContextualKind::SiblingLayer` で同じコンポの他レイヤーを
名前で並べ、`port` は `ContextualKind::LayerOutputPort` で**参照先レイヤーの
`net.out` の入力ポート**（＝そのレイヤーの出力、REQ-LAYER-002/003）を並べる。
**出力ポートの型は選ばれた `port` に追随する**（`layer` の変更でも追随する
— 同じ名前のポートが別のレイヤーでは別の型かもしれない）。決めるのは
`registry::builtin::dependent_port_updates` で、適用は
`Graph::set_params_and_output_types` が値・パラメータポート・出力ポートを
1 回の呼び出しで書くので 1 undo。型が変わって運べなくなったエッジは
`network::set_custom_port_type` と同じ規則で破棄される（相手側が新しい型を
受け取れるエッジは残る）。**参照が解決できないときは型を変えない** —
編集の途中で参照が切れただけで既定へ戻ると、繋がっていたエッジが
巻き添えで消える。読み口は `ParameterValue::static_text_identifier`
（数値の口ではない。間違えると循環検出・ID 予約・スコープ無効化が
無言で止まる）。所有パスの最内 `PathSegment::Layer` から
「同じコンポジション」を解決し、参照先ネットワークの **pre-transform の
素の出力**を、参照先の殻の時間配置を適用したローカル時刻で評価して返す。
参照先の表示区間外は型付きゼロ（透明フレーム / 空 Geometry / 0）。
solo / mute はマージチェーンのみに作用し、Layer Ref の解決には影響しない。
循環は `composition::validate::validate_layer_ref_cycles`（サブネット
内部も走査）が編集/コンパイル時に拒否し、評価器のスコープ再入ガードが
実行時にも遮断する。

**メディアアセット**（REQ-LAYER-008 / REQ-PROJ-001）: `Document.media_assets:
imbl::HashMap<AssetId, MediaAssetEntry>` が評価時のアセット表
（`ravel-core::composition::asset`）。キーは採番される `AssetId` で、
表示名（`MediaAssetEntry::name`）とは別物 — 参照は ID なので MediaBin から
自由に改名でき、同名の素材が 2 つあってもよい
（`docs/implementation/M2-format/asset-identity.md`）。
`media` ノードは `asset_id` パラメータでこの表を引き、`AssetKind` に応じて
3 経路でフレームを得る。`Container` はレイヤーローカル時間（秒）から
`media_frame = floor(t · media_fps)`（ストリーム末尾に clamp）でフレームを
要求する — 異 fps メディアは秒ベースで整合する（REQ-LAYER-006）。
`Still` は 1 枚をデコードしてプロセッサ内に Arc キャッシュする。
`Sequence` は `start + floor(t · seq_fps)` を `start..=end` に clamp した
番号のフレームファイルを組み立てて読む（seq_fps は
`metadata.frame_rate`、未設定ならコンプの fps）。コンテナのデコードは
`MediaReader` 抽象経由、静止画・連番は単一画像リーダ経由で、FFmpeg 実装は
`ravel-nodes` の `ffmpeg` feature で有効化。オフライン
（`resolved == None`）またはデコード失敗時は評価を失敗させず、ctx の
解像度の透明フレームを返す（警告はアセットごとに 1 回）。
旧 `type_key: "video"` はロード時に
`Document::normalize_node_type_aliases` が `media` へ書き換える
（永続互換の alias）。アセット参照の管理（相対化・解決）はアプリ層の
責務で、評価は `resolved` だけを読む（下記「アセット参照モデル」）。

**Rasterize の色決定**（REQ-LAYER-008）: 要素色の優先順は
`Cd`/`alpha` 属性 > `color` 入力ピン > `color` パラメータ（既定は
不透明白）。属性欠落時のみピン/パラメータが丸ごと代替し、インスタンスの
tint は乗算のため中立（白）フォールバックを保つ。

**Evaluator の変更（v3 で受け入れ）**: Document-aware（境界ノード・
Layer Ref が他レイヤーのネットワークを解決）、スコープ付き再帰評価
（`EvalScope::evaluate_sub`）、評価時パラメータ解決（`ResolvedParams`）。

#### 設計上の注意事項（Fable レビュー指摘）

- **alpha 規約**: FrameBuffer は straight（非 premultiplied）alpha で
  受け渡す（merge.wgsl / rasterize の実装規約）。補間・混合が必要な箇所
  （transform のバイリニア、adjustment の mix）は内部で premultiply して
  計算し straight に戻す。
- **solo の扱い**: solo は Comp 全体に影響（any solo → 非 solo を非表示）。展開前のプレパスで処理。
- **PreComp 循環検出**: PreComp ノード（`precomp`、v2）の `comp_id` 参照を
  レイヤーネットワーク走査で検出・拒否（`composition/validate.rs`）。
  Layer Ref の循環も同層で検出する（REQ-LAYER-005）。
- **fps/解像度不一致**: 子 Comp / 異 fps メディアは秒ベースでマッピング（REQ-LAYER-006）。
- **フレーム範囲**: `[in, out)` 半開区間。
- **time remap**: 評価される（上の「タイムリマップ」）。音声の再生は
  リマップに繋がっていない。
- **muted Layer と Parenting**: 親子付けは可視性と独立（REQ-LAYER-001）。
  muted / 非-solo の親は synthetic ノードごとコンパイルされない（プレパスで
  除外される）が、子の `comp.transform` が `world_matrix` で Document から
  親チェーンを辿るので、親の変換は子に効き続ける。この経路はグラフのエッジに
  現れない Document 側依存なので、殻編集の無効化は親だけでなく**子孫の
  synthetic ノードのキャッシュも落とす**（`Evaluator::set_document`）。
  コンパイル済み `parent_transform` エッジは active な親にしか張れない
  （非 active な親にはソースノードが無い）依存エッジで、値は読まれない。
- **negative start_frame**: Layer の start_frame は i64（負も可）。Comp 先頭より前に配置可能。

## データ型ヒエラルキー

```
NodeData (trait)
├── BufferData (trait)
│   ├── FrameBuffer          # RGBA f32 ピクセルバッファ
│   ├── DepthBuffer          # 単チャネル f32
│   └── MultiLayerBuffer     # マルチレイヤーEXR
├── TemporalData (trait)
│   ├── Clip                 # フレーム列 + メタデータ
│   └── TimeRemap            # タイムリマップカーブ
├── GeometricData (trait)
│   ├── Shape                # 2Dパスデータ
│   ├── Mask                 # マスクデータ
│   ├── Mesh3D               # 3Dメッシュ（基本機能用）
│   └── ParticleSystem       # パーティクル群
├── NumericData (trait)
│   ├── Scalar(f32)
│   ├── Vec2(f32, f32)
│   ├── Vec3(f32, f32, f32)
│   ├── Vec4(f32, f32, f32, f32)
│   ├── Color(f32, f32, f32, f32)
│   └── Curve(KeyframeCurve)
├── AudioData (trait)
│   ├── AudioBuffer          # PCM f32 バッファ
│   └── SpectrumData         # FFT解析結果
└── TextData (trait)
    ├── PlainText(String)
    └── RichText             # スタイル情報付き
```

## アセット参照モデル

`ravel-core::composition::asset`。メディアは `.ravprj` に埋め込まず**参照だけ**を
持つ（REQ-PROJ-001）。

```rust
struct MediaAssetEntry {
    name: String,                 // 永続。UI の表示名。編集可・一意でない。
                                  // **何もこれで参照しない**（キーは AssetId）
    path: AssetPath,              // 永続。相対 / 絶対 / 変数
    kind: AssetKind,              // 永続
    metadata: AssetMetadata,      // 永続。probe で埋まる
    color_space: Option<ColorSpace>,  // 永続。ユーザーの明示指定のみ。
                                  // None = 推定する（メタデータ → 拡張子）
    exposed_owner: Option<String>,    // 永続。このエントリを作った公開宣言の名前。
                                  // None = インポート由来（v9 の後に
                                  // `#[serde(default)]` で追加、format は上げない）
    #[serde(skip)]
    resolved: Option<PathBuf>,    // 実行時のみ。app が注入。None = オフライン
    #[serde(skip)]
    content_revision: u64,        // 実行時のみ。同じパスの中身が変わったら進める（0 から）
}

enum AssetPath {
    Absolute(PathBuf),            // "/Users/me/footage/clip.mov"
    Relative(String),             // "./footage/clip.mov"（プロジェクトルート基準）
    Variable(String),             // "${PROJECT_ROOT}/footage/clip.mov"
}

enum AssetKind {
    Container,                    // FFmpeg で開けるコンテナ（映像 + 任意の音声）
    Still,                        // 単一画像
    Sequence { prefix: String, suffix: String, padding: usize, start: u64, end: u64 },
}

struct AssetMetadata {
    width: Option<u32>,
    height: Option<u32>,
    frame_rate: Option<FrameRate>,
    duration_secs: Option<f64>,
    codec: Option<String>,
    color_space: Option<String>,
    audio_stream_count: usize,
    audio_streams: Vec<AudioStreamMetadata>,   // 追加フィールド（format v4 同居）
    file_size: u64,
}

struct AudioStreamMetadata {
    stream_index: usize,          // **コンテナ内**のストリーム番号
    codec: Option<String>,
    sample_rate: u32,
    channels: u32,
}
```

`audio_streams` は `AudioSource::stream_index` に入れるべき番号
（= デコーダが seek する**コンテナのストリーム番号**）を持つ。映像 0 /
音声 1 のクリップなら `stream_index: 1`。format v4 が出た後に
`#[serde(default)]` で追加したフィールドなので、それ以前に書かれた文書では
空で、`audio_stream_count` だけが本数を記録している（本数からコンテナの
ストリーム番号は復元できないため、`first_audio_stream_index()` は `None`）。

`AssetPath` は**単一の文字列**として永続化する（`${` を含めば `Variable`、
絶対なら `Absolute`、それ以外は `Relative`）。RON が読みやすくなるうえ、
format v3 の `MediaAssetEntry { path: PathBuf }`（常に絶対）がそのまま
`Absolute` として読めるため v3 → v4 の文書側マイグレーションが不要になる。
絶対判定は POSIX とドライブレター / UNC の両方を見る — プロジェクトは
プラットフォームをまたいで移動する。

**責務の分離**:

- 永続化されるのは `name` / `path` / `kind` / `metadata` / `color_space` /
  `exposed_owner`。`resolved` と `content_revision` は保存しない。
  `content_revision` は等価比較に含まれ、メディアのフレームキャッシュのキーと
  開いているリーダーの照合にも入る。進めると Document の diff がキャッシュを捨てる。
- **表示名は編集できる。** インポートは `AssetId::next()` で ID を採り、
  `name` にはファイルステムを入れる（同名は画面上だけ `" 2"` を付ける）。
  MediaBin の行から改名でき（1 ジェスチャ = 1 undo）、素材から作るレイヤーの
  名前もこの表示名から取る。参照は 3 系統すべて `AssetId` なので改名では
  切れない。
- **公開宣言が作った素材は `exposed_owner` で見分ける。** 名前ではない:
  ユーザーが素材を `exposed:foo` に改名しても宣言はそれを自分のものと
  見なさないし、同名の素材が 2 つあっても同じ値の再適用が素材を増やさない
  （`ravel-core::exposed::apply`。同じ宣言を名乗るエントリが 2 つある
  手編集文書は適用を拒否する）。
- **保存時**、`resolved`（絶対パス）を基準に `path` を書き直す:
  プロジェクトルート配下なら `Relative`、それ以外は `Absolute`。
  ユーザーが明示設定した `Variable` と、オフライン（`resolved == None`）の
  エントリは書き換えない。書き換えは保存するスナップショットにだけ効き、
  メモリ上の `Document` は汚さない（保存が編集扱いにならない）。
- **読み込み時**、`path` をプロジェクトルート（`.ravprj` を置くディレクトリ）と
  変数表で解決して `resolved` を埋める。解決できなければ `None` = オフライン。
  オフラインのアセットを指す `media` ノードは評価を失敗させず、ctx の解像度の
  透明フレームを返す（`docs/implementation/M1-correctness/media-import.md` の決定 7）。
- **`Save As` でプロジェクトルートが変わったとき**、新しいルートを基準に
  `path` を相対化し直し、`resolved` を張り直す（`rebase_asset_references`）。
  `Variable`（`${PROJECT_ROOT}/…`）はユーザーが選んだ形なので書き換えず、
  新しい `${PROJECT_ROOT}` で解決し直す — 変数パスを設定できる意味はそこに
  ある。オフラインのエントリは書き換える `resolved` を持たないので保存された
  パスを保ち、新しいルートがそれに答えられればオンラインに戻る。
  **これは編集ではない**: `revision` を進めず undo にも積まない
  （ディスク上の書庫が既にその形を持っているので「保存された内容と一致」は
  保たれる）。undo 履歴に残っている版も同じ写像を通すので、undo が旧ルート
  基準の読みを復活させることはない。
- したがって「保存 → プロジェクトディレクトリごと移動 → 再オープン」で
  参照は解決したままになり、「保存 → ロード → 保存」はバイト一致する。
- **「オフライン」は参照が解決しないことだけを意味する**（`resolved == None`。
  `media` ノードや `AudioSource` が持つ `AssetId` をアセット表が持っていない
  場合も、参照としては同じくオフライン）。`AssetPath::resolve` はディスクを
  触らないので、**解決するパスのファイルを消しただけではオフラインにならない**
  — 次にそのパスを解決し直すもの（ロード / `Save As` / Relink）が走るまでは
  オンラインのままで、評価は `media` ノードのデコード失敗として透明フレームに
  なる。判定を広げるにはバックグラウンドの `stat` とその結果の置き場が必要で、
  描画経路と評価経路に I/O を入れないという制約がそれを別の設計にする。
  UI ではこの判定が MediaBin の行バッジ、Properties のファイルセクション、
  Outliner と Timeline のレイヤー行の印（`media_bin::layer_is_offline`）に
  出る。レイヤーの印は殻の音声ソースと、入れ子のサブネットを含む
  ネットワーク全体の `media` ノードを見る。

プロキシ（`ProxyInfo`）とハッシュによる同一性判定は未実装。将来
`MediaAssetEntry` の予約フィールドとして再導入する。

## 公開パラメータ宣言モデル (REQ-PROJ-006)

プロジェクトの**外部契約**。CLI のテンプレートレンダリング（REQ-RENDER-005）、
サブグラフテンプレートの公開入力（REQ-PLUGIN-005 (2)）、シェーダ manifest
（REQ-GPU-003 / REQ-PLUGIN-002）が**同じ 1 つの機構**に乗る
（`ravel-core::exposed`）。

```rust
struct ExposedParameter {
    name: String,            // 契約名。一意・トリム済み
    value_type: ExposedType, // float / int / bool / string /
                             // vec2 / vec3 / vec4 / color / media
    default: ExposedValue,   // value_type と一致し、有限
    description: String,     // 呼び出し側に見せる説明（省略可）
    binding: ExposedBinding, // { node: NodeId, key: String }
}

struct ExposedParameters { entries: Vec<ExposedParameter> }  // 順序＝提示順
```

- **契約は名前であってパスではない。** 束縛は `NodeId` + パラメータキーで、
  ノード ID は文書全体で一意（REQ-LAYER-009）かつ改名・再配線で変わらない。
  レイヤー名やノードパスは外部契約に出さないので、レイヤーを改名しても
  呼び出し側の `--param` は壊れない。
- **不変条件は 3 つ**: 名前の一意性、既定値が宣言型と一致すること、既定値が
  有限であること。コンストラクタと `Deserialize` の両方が強制する。
  `.ravprj` は手編集・マージされるテキストなので、不変条件を破る宣言は
  **その宣言だけを捨てて**プロジェクトは開く（警告に出す）。
- **追従が要るのはパラメータキーの改名だけ。** ポート改名は「4 箇所を 1 操作で
  書き換える」（`M2-format/network-interface-editing.md`）に宣言の束縛を 5 番目として
  加え、`KeyRename` が同一 Document スナップショットで運ばれる。
- **値の範囲は定数と素材参照に限る。** キーフレーム・式・`PathPoints` ・
  `Curve` は非対象で、宣言は値ソースを置き換えず `ChannelSource::Constant` の
  値だけを書き換える。定数でない成分は据え置き、`BindingIssueReason` として
  報告する（`ravel-core::exposed::apply`）。`Channel4` パラメータは
  `ravel_core::registry::is_color_parameter` が色と宣言したものを `color`、
  非色の 4 成分ベクタを `vec4` として公開宣言する（`.ravprj` v17 で旧版の
  非色 `color` 宣言も読み込み時に `vec4` へ移行する）。
- **束縛先が消えても宣言は残る。** 解決不能として `apply::resolve` が報告し、
  機械可読な列挙（`ExposedListing`）は `resolved: false` を付ける。隠すと
  「そんな名前は無い」と「その名前の裏側が壊れている」が区別できない。

### サブグラフテンプレート (REQ-PLUGIN-005 (2))

サブネットの内部グラフ + そのサブネット内に束縛された宣言を 1 ファイルに
まとめたもの（`ravel-core::subgraph_template::SubgraphTemplate`）。

```rust
struct SubgraphTemplate {
    name: String,
    inner: Graph,                    // net.in / net.out を含む内部グラフ
    declarations: ExposedParameters, // 上と同じ型・同じ検証
}
```

- **宣言の型を 2 系統に分岐させない。** テンプレートの公開入力は
  `ExposedParameters` そのもので、読み込み時に通る検証も `.ravprj` と同一。
- **インスタンス化は ID を振り直す**（`Graph::duplicate_with_fresh_ids`。
  入れ子サブネットとノード出力束縛も追従）。宣言の束縛も同じ対応表で書き換わる
  ので、同じテンプレートを何度貼っても互いを踏まない。
- **書き換えられない束縛はインスタンス化を失敗させる。** 内側グラフに無い
  ノードを指す宣言（手編集や古いファイル）を元の `NodeId` のまま残すと、
  貼り付け先の文書が同じ整数の ID を持っていた場合にそのノードを掴む。
  読み込みは通し、拒否はインスタンス化で行う。
- 生成された宣言は `Document.exposed_parameters` に**加える**ので、
  `.ravprj` のフォーマットは変わらない。名前が衝突したときは
  `subgraph_template::add_declarations` が `<name>_2` / `_3` へ付番し、
  行った改名を呼び出し側へ返す。

## 永続化形式

### manifest.json

```json
{
  "format_version": 9,
  "ravel_version": "0.1.0",
  "project_name": "My Lyric Video",
  "created_at": "2026-06-22T10:00:00Z",
  "modified_at": "2026-06-22T15:30:00Z",
  "frame_rate": { "num": 30, "den": 1 },
  "resolution": { "width": 1920, "height": 1080 },
  "color_config": "aces_1.2"
}
```

### document/main.ron (RON形式、フォーマット v14)

現行フォーマットの主体。`Document`（`ravel-core::composition::Document`）全体を
pretty RON で永続化する: 全 Composition/Layer（各レイヤーの
ネットワーク・シェルプロパティ・予約フィールド含む）、メディアアセット
（`MediaAssetEntry`。v4 で相対 / 変数パス対応、v8 で入力色空間の明示指定
`color_space` を追加）、公開パラメータ宣言（`exposed_parameters`。v7 で追加）。
**v10 で `ParameterValue::IntChannel`**（アニメーション可能な整数）、
**v11 で `ParameterValue::StringSteps`**（アニメーション可能な文字列）が入る。
**v12 で `Node.param_groups`**（In ノードのカスタムパラメータの表示グループ、
`PGRP-4`）が入る。**v13 で `layer.ref` の `layer` が Int から String へ**
（参照先 LayerId の十進表記、`CPO-5`）。**v14 で `IntChannel` が専用の exact `i32`
チャネル（`IntChannel` / `IntKeyframeCurve`）へ移行**し、2^24 超の整数精度落ちを
解消（v10〜v13 の浮動小数点 RON 表現もデシリアライザが透過変換する）。v12 以前のファイルはロード後の
型付きパスで一度だけ変換する（`Document::upgrade_layer_ref_targets`。
旧 `-1` は `""`、公開されていた SCALAR パラメータポートはエッジごと落ちる）。

**v8 で色の意味が変わった。** 作者が指定した色（ノードの `COLOR` パラメータ、
`Composition.background_color`、`exposed_parameters` の `color` 既定値）は
**リニア光**として保存される。v7 以前のファイルはロード後の型付きパスで
一度だけ読み替える（`Document::linearize_colors`）。規範は
[color-management.md](color-management.md)。
`compositions`/`media_assets` は ID・キー昇順にソートされ決定的出力となるため git diff
が有効。`exposed_parameters` は宣言順そのものが提示順（＝データ）なので
`Vec` としてそのまま並び、ソートしない。読み込み後は `Document::advance_id_counters()` で全 ID カウンタを文書の最大
ID 超に進める（REQ-LAYER-009）。

`Layer.audio` は format v4 への追加フィールドとして同居し、migration は
追加しない。既存 v4 の欠落フィールドは `None`、各 `AudioSource` フィールドの
欠落は serde default で補う。`struct_names(true)` の RON では値を
`Some(AudioSource(...))` として永続化する。

format v5 はノードのベクタパラメータを `_x` / `_y` の Float 対から
`Channel2` / `Channel3` の 1 パラメータへ畳んだ。RON の構造自体は変わらない
（パラメータは自由なキー / 値の対）ので、移行はロード後の型付きパス
`Document::fold_component_params()` が担う（`manifest.json` の連鎖ではない）。

format v6 は `field.curve_remap` の制御点を `"0:0,1:1"` 文字列から
`ParameterValue::Curve` へ変えた。理由も形も v5 と同じで、移行は
`Document::upgrade_curve_params()` が担う。旧リーダーと同じく読めない要素は
1 つずつ捨て、読める点が 0 個のときだけ恒等カーブ（0:0, 1:1）へフォールバック
する。捨てたものは警告に出す。

format v7 は `Document.exposed_parameters`（公開パラメータ宣言、REQ-PROJ-006）を
追加した。**追加フィールドだけ**なので移行は型付きパスを持たず、v6 以前の文書は
`#[serde(default)]` で「宣言ゼロ」として読める。それでも版を上げるのは、宣言が
別のツールが名前で読む契約で、旧ビルドが黙って捨てて書き戻すと画面上は何も
変わらないまま契約が消えるため（判断基準は
[`../dev/persistence.md`](../dev/persistence.md)）。

### graph/main.ron (RON形式、フォーマット v1–v2)

`GraphDoc`（`ravel-app::project::graph_doc`）として永続化。ライブ`Graph`から
`NodeId`/`EdgeId`昇順でソートした`Vec`に射影し、決定的出力でgit diffを有効化。
ノードは入出力ポート (`inputs`/`outputs`) とエディタ用メタデータ (`metadata`) を保持。
v3 以降は書き込まれず、旧アーカイブの読み込み時に `Document::graph` へ包まれて
マイグレーションされる（評価対象はルート Composition のレイヤーネットワーク）。

```ron
GraphDoc(
  nodes: [
    Node(
      id: NodeId(1),
      type_key: "read_media",
      inputs: [],
      outputs: [
        OutputPort(name: "out", data_type: DataTypeId(1)),
      ],
      metadata: NodeMetadata(label: None, position: (100.0, 200.0), collapsed: false),
    ),
    Node(
      id: NodeId(2),
      type_key: "color_correct",
      inputs: [
        InputPort(name: "in", accepted_types: [DataTypeId(1)]),
      ],
      outputs: [
        OutputPort(name: "out", data_type: DataTypeId(1)),
      ],
      metadata: NodeMetadata(label: None, position: (300.0, 200.0), collapsed: false),
    ),
    Node(
      id: NodeId(3),
      type_key: "sequence",
      inputs: [
        InputPort(name: "in", accepted_types: [DataTypeId(1)]),
      ],
      outputs: [],
      metadata: NodeMetadata(label: None, position: (500.0, 200.0), collapsed: false),
    ),
  ],
  edges: [
    Edge(id: EdgeId(1), source: NodeId(1), source_port: OutputPortIndex(0), target: NodeId(2), target_port: InputPortIndex(0)),
    Edge(id: EdgeId(2), source: NodeId(2), source_port: OutputPortIndex(0), target: NodeId(3), target_port: InputPortIndex(0)),
  ],
)
```

> ノードパラメータ（`gain`/`gamma`等の値・アニメーションチャネル）は
> `Node::parameters` としてモデル化済みで、Graph/Document の RON に含まれる。

### assets/refs.json（v4 で廃止）

アセット参照は `document/main.ron` の `media_assets` に一本化した。v3 以前も
このエントリは**常に空のコレクション**しか書いていないため、残っている
アーカイブを開いても情報は失われない — 単に無視する。

### ui_state.json (UI 状態、REQ-UI-013)

```json
{
  "active_comp": 2,
  "bpm_grid": { "enabled": true, "bpm": 174.0, "offset_frames": 12.0 },
  "loop_ranges": [[2, { "in_frame": 30, "out_frame": 89 }]],
  "collapsed_param_groups": [["scatter.grid", "source"]],
  "show_node_param_values": false
}
```

`bpm_grid` は Timeline の拍グリッド（on/off、テンポ、1 拍目のフレーム）。
既定のままなら**エントリ自体が書かれない**。読み出しは
`UiState::bpm_grid()` を通し、手で書き換えられたテンポは 1〜999 BPM に
丸め込む。

`loop_ranges` は**コンポジションごとの**ループ再生範囲（閉区間）。JSON の
オブジェクトは整数をキーにできないので、`[CompId, LoopRange]` の配列で持つ。
1 件も無ければ**エントリ自体が書かれない**。読み出しは
`UiState::loop_ranges(&document)` を通し、ドキュメントに無いコンプジションの
分は捨て、Duration の外へ出た範囲は引き戻す（残らなければその 1 件を捨てる）。
手で `in_frame` と `out_frame` を逆に書いた場合は**読み込み時に並べ替える**
（`LoopRange` の Deserialize が `LoopRange::new` を通る）。逆順のまま折り返しに
渡すと減算がアンダーフローするため、BPM の 1〜999 丸め込みと同じ扱いにしてある。

`collapsed_param_groups` は Properties で**畳んだ**パラメータグループを
`(type_key, group)` の対で持つ（`PGRP-3`）。ノードごとではなく**ノード型**を
キーにするのは、グループが型の宣言だからで、同じ型のノードを選び直すたびに
畳み直す手間を作らないため。既定は全展開なので**畳んだものだけ**を書き、
1 件も無ければ**エントリ自体が書かれない**。読み出しは
`UiState::collapsed_param_groups()` を通し、重複した対は 1 件に畳み、
`type_key` が空の項目は捨てる。手編集で存在しない型やグループを書いても
どのセクションにも一致しないだけで、何も畳まれない。

`show_node_param_values` はノードエディタがノード本体にパラメータ名 / 値の行を
描くかどうか（`PGRP-5`）。**キャンバス全体で 1 つ**で、ノードごとには持たない。
既定は「描く」なので**消したときだけ**書き、既定のままなら
**エントリ自体が書かれない**。読み出しは `UiState::show_node_param_values()` を
通し、エントリが無ければ `true` を返す。

ユーザーが「何を見ていたか」はドキュメントの一部ではない — アクティブコンプを
`Document` に入れると undo スナップショット（undo の単位）に載ってしまい、
編集を戻すとコンプ切替まで巻き戻る。そのため独立エントリに置く。

**未保存判定（`is_dirty`）と保存の扱い**: `ui_state.json` に載る UI 状態
（アクティブコンプ、BPM グリッド、ループ範囲、畳んだパラメータグループ、ノード本体の
パラメータ値表示）の変更は**プロジェクトを未保存（dirty）にしない**。閲覧や
表示調整だけで終了・新規作成・別プロジェクト読み込み時の保存確認を出さない設計であり、
これらの状態は明示的な Save（および自動保存）でドキュメントと一緒に書き出される
（単独で変更して未保存のまま閉じた場合は前回保存時の状態に戻る）。

このエントリは**読み書きとも任意**である。エントリを持たないアーカイブは
デフォルト値で読め（アクティブコンプは `Document::root_comp` にフォールバック）、
新しい Ravel が書いた未知のフィールドは無視する。壊れて読めないエントリも
警告ログを出してデフォルトに縮退する — ユーザーデータを持たないエントリのために
無傷のプロジェクトを開けなくしない。したがって
このエントリ自体は `format_version` を上げない（追加時も据え置きだった）。将来の UI 永続状態（Outliner の展開集合、
Node Editor のビュー位置など）もここに集約する。

### settings.toml (プロジェクトオーバーライド)

```toml
locale = "ja"

[appearance]
theme_mode = "system"
light_theme = "Ravel Light"
dark_theme = "Ravel Dark"

[color]
ocio_config = "./ocio/config.ocio"
working_space = "ACEScg"
display_space = "sRGB"

[playback]
frame_rate = "30"
proxy_mode = "auto"
proxy_resolution = 0.5
stop_returns_to_play_start = false

[startup]
create_composition = true

[node_editor]
edge_style = "bezier"

[auto_save]
enabled = true
interval_seconds = 120

[cache]
vram_limit_mb = 1024
ram_limit_mb = 2048
disk_limit_mb = 4096
sim_reserve_ratio = 0.25
disk_enabled = false
```

`[appearance]` は UI の外観。`theme_mode` は `system` / `light` / `dark`
（既定は `system` = OS 追従）で、`light_theme` / `dark_theme` は
テーマレジストリのテーマ名（既定は同梱の `Ravel Light` / `Ravel Dark`）。
2 つのテーマ名を別に持つのは、モードを切り替えても他方の選択が消えないため。
存在しないテーマ名は適用時に同梱テーマへフォールバックし、設定値は要求された
名前を保持する（テーマディレクトリは非同期に読まれるので、後から現れた
テーマを忘れないため）。

`playback.stop_returns_to_play_start`（既定 `false`）は停止の着地点。`false`
なら従来どおりフレーム 0 へ巻き戻し、`true` なら**その再生を開始したフレーム**
へ戻る。一度も再生していない状態で停止したときは再生ヘッドを動かさない
（戻る先が無く、0 へ巻き戻すのはこの設定が止めたかった破棄そのものだから）。

`[startup]` の `create_composition`（既定 `true`）は、**中身の無いドキュメント
がコンポジションを 1 つ持って始まるか**。起動時のドキュメントと `File ▸ New`
の両方に効く（どちらも「継承元が無い」同じ状態）。`false` ならコンポジション
0 個で始まり、アクティブコンポジションは `None` になる — `ui_state.json` が
何も指していないプロジェクトと同じ状態で、各パネルは空表示になる。

`[node_editor]` の `edge_style`（既定 `bezier`）はノードエディタのエッジ描画。
プロジェクトではなくユーザーの好みなので、パネルは `global` 層へ書き戻す。

`[cache]` は `CacheBudget`（`ravel_core::cache_budget`）の上限で、
`default → global → project → user` の 4 段マージに他の節と同じ形で乗る。
全フィールド任意で、既定値は `CacheBudgetConfig` の定数が正
（設定側に数値を二重に持たない）。

- `vram_limit_mb` は VRAM の**総額**である。キャッシュが保持している
  テクスチャとテクスチャプールのアイドル枠の合計で、アイドル枠は残余
  （総額 − 保持分）として動的に決まる。プールは自分の上限を持たない
- `ram_limit_mb` は評価結果キャッシュなどホスト側の総額
- `sim_reserve_ratio` は各層でシミュレーション状態のために確保する割合。
  通常エントリはこの枠を使えず、通常エントリの圧力で sim が退避されることも
  ない
- `root` / `disk_limit_mb` / `disk_enabled` はディスク層の設定。**層の実装は
  未実装で、担当は `docs/implementation/M3-responsiveness/cache.md` の `CACHE-11`。**
  `disk_enabled = false`（既定）では割り当ては 0 になる
- **`vram_limit_mb` / `ram_limit_mb` / `sim_reserve_ratio` は実行時に届く**
  （`SET-8`）。起動時の予算は解決済みのこの節から作られ、環境設定 ▸
  キャッシュの編集とプロジェクト層の着脱は `app_settings::apply` 経由で
  `SharedCacheBudget::reconfigure` に流れる。上限を下げた分は、その層で次に
  予約が起きたときに退避として回収される（走行中の予約は壊さない）
- **`root` は「キャッシュを作る側が読む値」**なので、変更は次にそのキャッシュを
  作るとき（実質は次回起動）から効く。`app_settings::cache_root` が唯一の
  読み口で、未設定なら `global_config_dir()` を返す。既に書かれたファイルは
  移動しない
- **`disk_limit_mb` / `disk_enabled` はまだ実行時に届かない。**
  `CACHE-11` 待ちで、設定画面にも出していない

## 制約・前提条件

- 全内部処理は32bit float
- RON形式はRustネイティブでパース/シリアライズが高速
- プロジェクトファイルはgit diffが有効なテキスト形式
- アセットはプロジェクト内に埋め込まず参照のみ保持
- 関連要件: REQ-CORE-001, REQ-CORE-003, REQ-CORE-007, REQ-PROJ-001
