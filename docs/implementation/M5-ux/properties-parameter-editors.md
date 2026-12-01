# Properties の複合パラメータエディタ 実装計画

> **Status**: In progress — 単位 1（`PARAM-1`）・単位 2（`PARAM-2`）・
> 単位 4（`PARAM-4`）・単位 5（`PARAM-5`）が実装済み。単位 3（`PARAM-3`）は
> `M6-expression/style-attributes.md` 単位 6 が値の側を入れた。他の単位は未着手

対象: カーブとカラーランプを Properties パネルで直接編集できるようにする。
関連要件: REQ-UI-002、REQ-UI-012、REQ-CORE-012、REQ-MOGRAPH-001。

## 問題

`PropertyField`（`crates/ravel-ui/src/properties/mod.rs:23-72`）はスカラー系の
固定バリアントしか持たない。Float / Int / Bool / String / Enum / Color /
Vector / ReadOnly の 8 つで、**行の追加・削除を伴う構造的なパラメータを
編集する手段が無い**。

帰結は既に出ている。

### 1. カーブが文字列で書かれていた（単位 1 で解消）

`field.curve_remap` は制御点を**文字列パラメータ**として持っていた。

```rust
.with_param(string_parameter("points", "0:0,1:1"))
```

Properties では `PropertyField::String` になり、`"0:0,0.5:0.8,1:1"` を
**手打ちする**ことになっていた。構文エラーの検出も、カーブの形の確認も
できない。

単位 1 で `ParameterValue::Curve` に変わり、旧形式は `.ravprj` v5 → v6 の
ロード時変換が拾う。**残っているのは Properties 側の受け皿**（単位 2）で、
現状は読み取り専用サマリ（`N points`）が出るだけ。

`field.curve_remap` は変調の中核ノードで、`done/per-instance-modulation-plan.md` が
用意する変調層の要になる。

### 2. カラーランプの置き場所が無い

`M6-expression/style-attributes.md` に追加する `field.ramp`（位置 → 色のランプ）は、
複数ストップ × 色 × 位置という構造を持つ。文字列に押し込む選択肢を取ると
問題 1 を再生産する。

### 3. カーブエディタの資産が Timeline に閉じている

再利用可能なカーブウィジェットは**既にある**。
`crates/ravel-app/src/widgets/curve_editor.rs` が `CurveSeries` / `CurveEdit` /
`CurveTransform` / ヒットテスト / ドラッグ / `curve_editor_canvas_with_x_scale`
（`:691`）を公開しており、Timeline はこれを使っている（`timeline.rs:2836`）。

つまり足りないのは**ウィジェットではなく、Properties 側の受け皿と
パラメータ表現**。

> 単位 2 の実装で分かったこと: 再利用できたのは `CurveTransform` と評価関数
> までで、ヒットテストとドラッグは整数フレーム軸（`CurveHit::frame: u64`）に
> 固く結び付いていて `CurveParam` の f32 軸には持ち越せなかった。詳細は
> 単位 2 の実装ノート。

## 決定事項

### 構造的パラメータは文字列にしない

`ParameterValue` に専用バリアントを追加する。前例は `PathPoints`
（`properties/node.rs:150` で ReadOnly 表示されている、ペンツール専用の
構造的パラメータ）。同じ枠組みに乗せる。

```rust
enum ParameterValue {
    // ...
    PathPoints(Vec<PathPoint>),   // 既存
    Curve(CurveParam),            // 追加
    Ramp(RampParam),              // 追加
}
```

`field.curve_remap` の `points` 文字列は**ロード時マイグレーションで
`Curve` に変換する**。旧形式で保存されたプロジェクトは開ける。

`Ramp` は新規ノード（`field.ramp`）のためのものなので互換の問題が無い。

### 編集はインライン展開（アコーディオン）。ポップオーバーにしない

行にサムネイル（カーブの形 / グラデーションの帯）を出し、クリックで
**その行の直下にエディタを展開する**。折り畳むと元の 1 行に戻る。

ポップオーバーを採らない理由が 3 つ:

1. **外側クリックで閉じる**。カーブ点をドラッグして形を決め、隣の数値
   パラメータを見て調整し、また点を動かす、という往復ができない。
   カーブとランプはまさにその往復で追い込むパラメータ
2. **Properties は既に Accordion を使っている**（`docs/ui-impl-status.md`
   「Accordion セクション ✅ Node Info / Parameters をデフォルト展開」）。
   展開・折り畳みが既存の操作語彙と一致する
3. **dispatch ツリーへの挿入タイミング問題を踏まない**。新しく生成した要素へ
   アクションを送る形は、`ScrubInput` の全選択が捨てられている問題
   （`issues/medium/app-shell.md` の MED-APP-18）と同じ罠。インライン展開は
   通常の要素ツリーに入るので、この経路自体が発生しない

縦幅は「既定は折り畳み + 展開時の高さをドラッグで変えられる」で足りる。
複数行を同時に展開できる（アコーディオンの排他にしない）。カーブと
ランプを見比べながら調整する需要があるため。

操作は Timeline のカーブエディタに合わせる（空所のダブルクリックで点を
追加するのは Timeline のグラフエディタと同じ）。ただし**ウィジェットの実装は
共有しない**: 単位 2 の実装ノートのとおり、`widgets/curve_editor.rs` は
整数フレーム軸に固く結び付いている。共有するのは座標変換
（`CurveTransform`）と評価関数で、この 2 つが一致していれば見た目と結果は
ずれない。

### 2 つの型に 6 つの消費者がいる

この 2 型を入れる価値は `field.curve_remap` 単体では測れない。カーブと
ランプはそれぞれ 3 つのドメインに現れ、**同じ表現と同じエディタを共有する**。

|  | 値ドメイン | Field ドメイン | Raster ドメイン |
|---|---|---|---|
| **Curve** | `math.curve`（Scalar→Scalar）<br>本計画 単位 7 | `field.curve_remap`<br>実装済み（文字列） | `comp.curves` トーンカーブ<br>`M6-expression/effects-library.md` 単位 1 |
| **Ramp** | `color.ramp`（Scalar→Color）<br>本計画 単位 8 | `field.ramp`（Field→Color）<br>`M6-expression/style-attributes.md` 単位 6 | `comp.gradient`<br>`M6-expression/effects-library.md` 単位 3 |

6 つが別々の表現とエディタを持つ事態を避けるため、**型と Properties の行は
本計画が所有し、各ノードはそれを使う**。ここで言う共有は
「`ParameterValue` の型と、Properties に出る行・展開エディタが 1 つ」という
意味で、**Timeline のグラフエディタとウィジェット実装を共有するという意味では
ない**（上記のとおり、共有するのは座標変換と評価関数）。

インライン展開を選んだ判断はここでも効く。`comp.curves` はチャンネルごとに
`Curve` を持つ（4 本）ので 1 ノードに 4 つのカーブ行が並ぶ。ポップオーバーだと
4 本を見比べられない。

### `color.ramp` は Blender の ColorRamp と同じ位置づけ

スカラー 1 本を色に写す変換は、フィールドとは独立に必要になる。

```text
layer.info(index) → color.ramp → constant.color 相当の Color 出力
  → レイヤーごとに色相がずれる
net.in(t) → color.ramp → 時間で色が変わる
```

`field.ramp` は「要素ごとに位置で色を変える」もので、こちらは
「1 つのスカラーを 1 つの色にする」。出力型が Color フィールドと Color 値で
違うので実装は共有しないが、**ランプの評価関数は共有する**。

### キーフレームは v1 では扱わない

カーブとランプ自体をアニメートする（カーブがフレームごとに変わる）のは
v1 では扱わない。ダイヤボタンは出さない。`AnimationChannel` を入れ子に
するかどうかの決着が必要で、それは REQ-CORE-007 の範囲を広げる判断になる。

### 縦方向のビュー状態はウィジェット側の責務にしない

`widgets/curve_editor.rs` は値域を**呼び出し側から受け取る**設計で、
Timeline はそれを `curve_value_range` で持っている。

Properties 側も同じ形にする。縦ズームの実装は Timeline 側の起票分と
**同じ仕組みを共有する**（ウィジェットに縦ズーム状態を持たせない）。

> 単位 5 で実装済み。値域は `widgets/curve_view.rs` の `CurveValueRange`
> 1 箇所にあり、Timeline と Properties の両方がこれを持つ。Timeline 側の
> ホイール縦ズーム（`MED-APP-17`）は既存のスクロール挙動を変えるので
> 足していない。

## 実装単位

### 単位 1: `ParameterValue::Curve` とマイグレーション ✅

実装済み。

- `ravel_core::param_curve::{CurveParam, CurvePoint}`。制御点は
  `(x, y)` + 補間種別 + 接線で、`KeyframeCurve` / `Keyframe` と補間種別・
  接線規約・区間規約を共有する（両者とも
  `animation::interpolation::{linear_at, bezier_at}` を通る）。違うのは
  入力軸が整数フレームでなく任意スカラーである点だけ
- **定義域外は両端値にクランプ**（`field.curve_remap` の従来動作）。
  繰り返し / 延長は単位 7 の `math.curve` がノード側のパラメータで持つ。
  制御点が空なら恒等（`evaluate(x) == x`）
- `ParameterValue::Curve` は **`PathPoints` の後ろに追加**（bincode の位置
  索引を壊さないため）。`JOURNAL_FORMAT_VERSION` を 7 に上げた。
  `port_data_type()` は `None`、`ResolvedValue::Curve` として
  `params.curve(key)` でプロセッサに届く
- `field.curve_remap` のテンプレートと `CurveRemapField` を `Curve` に切り替え、
  文字列パーサ（`parse_curve`）と `remap_curve` を削除
- ロード時マイグレーション `Document::upgrade_curve_params`（`.ravprj`
  v5 → v6）。走査は `Document::map_graphs` +
  `composition::graph_walk::map_subnets` を v4 → v5 の畳み込みと共有する。
  **旧リーダー（`parse_curve` + `CurveRemapField::new` の並べ替え +
  `remap_curve`）の規則をそのまま再現する**: 読めない要素は 1 つずつ捨てて
  残りを使い、順序は問わない（旧実装も評価前にソートしていた）。読める点が
  **0 個のときだけ** `CurveParam::identity()` へフォールバックする。
  捨てたものは `tracing::warn!` に個数を載せる
- `CurveParam` の不変条件（x 昇順・一意・有限）は**デシリアライズでも
  維持する**。手編集された `.ravprj` の未整列 / 重複 / 非有限を、
  読み込み時に落とす・並べる・畳むで正規化する（`evaluate` の
  `partition_point` 前提が壊れると黙って誤った値を返すため）
- Properties は読み取り専用サマリ（`PropertyField::ReadOnly` の `N points`）
  だった。単位 2 が `PropertyField::Curve` に置き換えた

**旧形式との差**

「同じカーブとして評価される」は**旧ビルドが書き得た文字列について**成り立つ。
残る差は 2 つで、どちらも Ravel が書かない入力に限られる:

- **非有限値**（`nan:1` など。Rust は `"nan"` / `"inf"` をパースするので旧
  リーダーは受け取っていた）を含む点は落とす。`CurveParam` は順序付けできない
- **同一入力の重複**は旧リーダーでは段差だった（その入力**まで**は先の点、
  **後**は後の点）。1 入力 1 出力の `CurveParam` は両方を保てないので
  **後の点を残す**（`insert_point` とデシリアライズも同じ規則）。差は重複入力へ
  **到達する区間**に限られ、それ以降は一致する

**完了条件**

- 旧形式（文字列）で保存されたプロジェクトが開き、同じカーブとして
  評価されるテスト ✅ — 旧リーダーの実装をテストに写し、正常な文字列・
  **部分的に壊れた文字列**・**重複入力**を掃引して突き合わせる（重複は上記
  のとおり到達区間を除外し、その差自体を別テストで固定する）
- 読める点が 0 個の文字列で開けて既定カーブになるテスト ✅
- 壊れた要素を含む文字列が残りの点を保つテスト ✅
- 未整列 / 重複 / 非有限を含む RON が正規化されて読めるテスト ✅
- ラウンドトリップ（保存 → ロード）で制御点が保存されるテスト ✅
- レイヤーネットワークと subnet 内側も移行されるテスト ✅

### 単位 2: カーブエディタのインライン展開 ✅

**単位 1 の成果物**: 行の値は `ParameterValue::Curve(CurveParam)`。
`CurveParam::points()` が制御点（`x` / `y` / `interpolation` / 接線）を返し、
`insert_point` / `remove_point` / `move_point` が並び順の不変条件を保ったまま
編集する。単位 1 が暫定で出していた `PropertyField::ReadOnly { value:
"N points" }` の行を置き換えた。

実装済み。

- `PropertyField::Curve` バリアントと、行のサムネイル描画（折り畳み時）✅
- クリックで行の直下にカーブエディタを展開する。展開状態はパネルが持つ
  （Document に入れない。ビュー状態なので undo の対象外）✅
- 展開時の高さをドラッグで変えられる ✅
- 複数行を同時に展開できる（排他にしない）✅
- 編集は 1 ジェスチャ 1 undo（既存のスクラブと同じ規約）✅
- **グリッドと軸の目盛ラベル**（表示範囲から導出。狭い行では間引く）✅
- **選択点の値表示と数値編集**（`ScrubInput`。未選択時は「制御点が未選択」）✅
- **補間種別の切り替えとベジエ接線のドラッグ** ✅
- **Fit 操作**（表示範囲外の点を必ず取り戻せる）✅
- **表示範囲（入力軸 / 出力軸の min / max）の数値編集とホイールズーム** ✅
  （単位 5 の前倒し。下記）
- **両端 2 点の x を固定**（y のみ編集可）✅

**エディタは `widgets/curve_editor.rs` そのものではなく、新しい
`widgets/param_curve_editor.rs`** になった。前者は `KeyframeCurve` 専用で、
ヒット識別子（`CurveHit::frame: u64`）・ドラッグの量子化（`to_frame` は
整数フレームに丸める）・サンプル間引きがすべて整数フレーム軸に固く
結び付いており、`CurveParam` の f32 軸へ一般化すると Timeline の
既存挙動とテストが変わる。**軸非依存な部分は共有する**:
`CurveTransform`（データ ↔ ウィジェット変換）をそのまま使い、評価は
`CurveParam::evaluate`（内部で `animation::interpolation::{linear_at,
bezier_at}` を通る = `KeyframeCurve::sample` と同じ関数）に委ねる。
第 2 の評価器は作っていない。表示範囲は単位 5 の
`widgets/curve_view.rs`（`CurveValueRange`）に載っていて、Timeline の
グラフエディタと同じ型・同じ Fit / ズーム規則を使う。

**ジェスチャ**: 点のドラッグで移動、空所のダブルクリックで追加（ポインタ
位置に置く）、点のダブルクリックで削除、クリックで選択。ベジエ区間の接線
ハンドルはドラッグで形を変え、Shift で画面上の 45 度にスナップする
（`curve_editor.rs` の `handle_anchor` / `snap_to_diagonals` を Timeline と
共有するので、同じ操作で同じことが起きる）。補間種別の切り替えはツールバー
の 3 ボタンで、Linear → Bezier のときは 1/3 位置に接線を仕込む
（`keyframes::set_curve_interpolation` と同じ規則。形は変わらないまま
ハンドルが掴めるようになる）。

**両端 2 点は x を固定し、y だけ編集できる**（ドラッグ・数値入力の両方）。
両端はカーブの定義域そのもので、`CurveParam` は定義域の外では両端値に
クランプする。出力を狙って動かした結果として定義域が黙って縮んだり、端が
表示範囲の外へ出たりするのを避ける。

**ただし定義域は固定しない。** `field.curve_remap` の入力はフィールドの値で
`0..=1` とは限らず（距離フィールドなら `0..=500`）、文字列パラメータ時代は
`"0:0,500:1"` と書けた。定義域が変わるのは**明示的な 2 操作だけ**:

1. **現在の定義域より外側への点の追加** → その点が新しい端になり定義域が
   広がる（それまでの端は普通の内部点になり、x も動かせるようになる）
2. **端の点の削除**（制御点が 3 つ以上のときのみ） → 定義域が隣の点まで縮む

制御点は最少 2 点を残す（2 点のときはどちらも削除できない。残るのは定数に
なり、空のエディタと見分けが付かない）。

**展開状態の寿命**: パネルのターゲットが変わると展開と高さは捨てる。
`points` のような素のキーはどのノードのものか区別しないので、ターゲットを
跨いで持ち越すと無関係な行が開く。ノード選択を切り替えて戻ると折り畳んだ
状態で出る。

**完了条件**

- `field.curve_remap` を選ぶとカーブ行が出る `ravel-ui` テスト ✅
- 展開・折り畳みが値に影響しないテスト ✅
- 2 行を同時に展開できるテスト ✅
- 点の追加・移動・削除が Document に反映され、1 ジェスチャ 1 undo になるテスト ✅
- 展開状態が undo に積まれないテスト ✅
- ノード選択を切り替えて戻ったときの展開状態の扱いが定義どおりであるテスト ✅
- グリッドと目盛が表示範囲から導かれ、範囲を変えると追従するテスト ✅
  （短い軸ではラベルを落とすことも含む）
- 選択点の値が表示され、数値編集が Document に反映されるテスト ✅
- 補間種別を Bezier に切り替え、接線ドラッグで形が変わるテスト ✅
  （1 ジェスチャ 1 undo を保つ）
- 表示範囲の外にある点が Fit で必ず可視化されるテスト ✅
- 両端の x がドラッグでも数値入力でも変わらないテスト ✅
- 定義域より外側への追加で定義域が広がり、端の削除で縮み、2 点のときは
  どちらの端も削除できないテスト ✅
- 接線を引いた状態で Fit するとハンドルが可視域に入るテスト ✅
- 大きな値の周りで深くズームしても変換が有限のままであるテスト ✅
- 非有限値の数値入力が適用されず、入力が直前の値に戻るテスト ✅
- 表示範囲の変更が undo に積まれないテスト ✅

### 単位 3: `ParameterValue::Ramp` と `field.ramp` ✅

`M6-expression/style-attributes.md` 単位 6 が実装した（値の側のみ。CRUD は単位 4 が
足した）。

- `RampParam`（位置 + 色のストップ列 + 補間種別）
- `field.ramp` ノード: スカラー入力（または `P` からの座標）→ Color
  出力のフィールド。仕様の詳細は `M6-expression/style-attributes.md` が持つ
- Color を返すフィールドなので、`field.apply` の Color ターゲットに
  そのまま入る（`crates/ravel-core/src/geometry/field.rs:592` の
  `component_arity` は Color を 4 として扱う）

**依存**: `M6-expression/style-attributes.md` の `field.ramp` 単位

**完了条件**

- ランプが位置に応じた色を返すテスト（既知のストップで特定位置の色が期待値）
- `field.apply(target = "Cd")` で色相が変化するテスト（スカラーフィールドでは
  グレースケールにしかならない現状との差分を pin する）

### 単位 4: グラデーションエディタのインライン展開 ✅

実装済み。

- `PropertyField::Ramp` / `PropertyValue::Ramp` と、行のグラデーション帯
  プレビュー ✅
- 展開部: 帯の上のストップをドラッグで移動、空所のダブルクリックで追加、
  マーカーのダブルクリックで削除、クリックで選択 ✅
- ストップ選択で色を編集（既存の `ColorPicker`）✅
- 補間種別（linear / smooth / constant）の切り替え ✅
- 選択ストップの位置の数値編集（`ScrubInput`）✅
- 編集は 1 ジェスチャ 1 undo（ドラッグは `Change` …… `Commit`、色は
  Color 行と同じデバウンス commit）✅

**エディタは `widgets/param_ramp_editor.rs`**。単位 2 のカーブエディタとは
別のウィジェットで、共有するのは 3 つ:

- **`RampParam` の評価関数**（帯もサムネイルも `RampParam::evaluate` を通る。
  第 2 の評価器は無い）
- **ドラッグのクランプ規則**（`param_curve_editor::clamp_between`）。ランプの
  ストップも位置で同定されるので、隣接要素を追い越すと片方が黙って消える
- **展開の仕組みそのもの**。展開集合と行ごとの高さはパネルが持つ 1 組の
  状態（`expanded_rows` / `row_heights`）で、カーブ行とランプ行が同じものを
  使う。「単位 2 と一致する」のは実装が 1 つしかないため

共有**しない**もの: 表示範囲（`widgets/curve_view.rs` の `CurveValueRange`）。
ランプには出力軸が無く、位置軸は帯そのものの `0..=1` に固定なので、
Fit もズームも意味を持たない。

**色は `ColorPicker` がパネル側にある。** `ColorPickerState` の生成と
`set_value` が `Window` を要求するため、他のすべての `ColorPicker` と同じく
`panels/properties.rs` が持ち、ウィジェットは選択ストップと
`set_selected_color` だけを公開する。ピッカーはジェスチャ終端イベントを
持たないので、undo は Color 行と同じ `apply_color_change` のデバウンスに
乗せた。

**位置は `0..=1` にクランプする。** `RampParam` 自体は任意の位置を許すが、
`field.ramp` が `in_min` / `in_max` で入力を `0..=1` に正規化して渡すので、
エディタの帯は `0..=1` そのもの。既存のランプが範囲外のストップを持つ場合、
描画は帯の端にピン留めし、ドラッグしたストップは `0..=1` に入る。

**完了条件**

- ストップの追加・移動・削除・色変更が Document に反映されるテスト ✅
  （`adding_and_removing_ramp_stops_reach_the_document` /
  `dragging_a_ramp_stop_commits_one_undo_step` /
  `recolouring_the_selected_stop_reaches_the_document_once`）
- ストップが 1 個以下にならないことのテスト ⚠️ **実装は「最低 1 個」**。
  `RampParam` の不変条件は「**空にならない**」で、単位 3 は
  「ストップが 1 個のとき全域が単色になる」を正当な状態として固定している
  （`a_single_stop_is_one_colour_everywhere`）。したがって floor は
  カーブの 2 点ではなく 1 個で、エディタは最後の 1 個を削除できない
  （`the_last_ramp_stop_cannot_be_removed`、
  `RampParam::remove_stop` が `None` を返す）
- 位置が範囲外にならないことのテスト ✅
  （`a_dragged_stop_stays_inside_the_band` /
  `the_end_stops_clamp_to_the_band_edges` /
  `the_position_field_moves_the_selected_stop_within_the_band`）
- 展開の挙動が単位 2 と一致するテスト ✅
  （`ramp_rows_expand_through_the_same_state_as_curve_rows`）

**この単位で入れていないもの**

- **Escape でのドラッグ取り消し**。ウィジェットにフォーカスハンドルが無く、
  キーイベントが届かない。単位 2 のカーブエディタも同じ状態なので、
  入れるなら両方まとめて（フォーカス所有権の規則に触れる変更になる）
- **アルファのチェッカーボード背景**。半透明のストップはパネル背景の上に
  そのまま合成される

### 単位 7: `math.curve`（値ドメインのカーブ remap）

`ParameterValue::Curve` の値ドメインの消費者。既存の `math.remap`
（線形の入出力レンジ変換）に対して、任意形状のカーブで写す。

- `math.curve`: Scalar → Scalar。入力の正規化範囲（`in_min` / `in_max`）と
  出力範囲（`out_min` / `out_max`）をパラメータで持ち、その間を `Curve` で写す
- 範囲外の扱い: クランプ / 繰り返し / 延長（カーブ端の接線を延ばす）を
  パラメータで選ぶ
- `field.curve_remap` とは**出力型が違う**（Field → Field ではなく
  Scalar → Scalar）ので実装は共有しないが、**カーブの評価関数は共有する**。
  同じ制御点で同じ値が出ることをテストで pin する

**完了条件**

- 恒等カーブ（0:0, 1:1）で入力と一致するテスト
- 範囲外の 3 つのモードがそれぞれ定義どおりであるテスト
- 同じ制御点に対して `field.curve_remap` と同じ値を返すテスト
- カーブエディタが単位 2 と同じ行として出るテスト

### 単位 8: `color.ramp`（値ドメインのカラーランプ）✅

Blender の ColorRamp 相当。`ParameterValue::Ramp` の値ドメインの消費者。

- `color.ramp`: Scalar → Color。入力の正規化範囲（`in_min` / `in_max`）と
  範囲外の扱い（クランプ）を持つ
- `field.ramp`（`M6-expression/style-attributes.md` 単位 6）とは出力型が違う
  （Color フィールド対 Color 値）ので実装は共有しないが、**ランプの評価関数は
  共有する**。同じストップで同じ色が出ることをテストで pin する
- アルファも出す（ストップは RGBA を持つ）。Color 型が α を含むので
  別ポートにはしない

> 実装済み。プロセッサは `crates/ravel-nodes/src/color.rs` の
> `ColorRampProcessor`、テンプレートは `registry::builtin::color_ramp`
> （`NodeCategory::Color`、パラメータは `value` / `in_min` / `in_max` /
> `stops`）。色は共有の `RampParam::evaluate` が答える。
> **`extrapolation` パラメータは持たない** — カーブは端が傾きなので
> `repeat` / `extend` が定義できるが、ランプの端は色なのでクランプ以外に
> 意味が無い。値 → ランプ位置の正規化は `RampField::normalized` と同じ規約
> （幅が有限非零でなければ `in_min` での硬いステップ、`in_max < in_min` で
> 反転）で、両者が一致することをテストが固定している

**完了条件**

- 既知のストップで特定入力値の色が期待値になるテスト ✅
  （`known_stops_map_an_input_to_the_expected_colour`。α も同じ `Color` に
  乗ることを含む）
- 同じストップに対して `field.ramp` と同じ色を返すテスト ✅
  （`the_value_ramp_and_the_field_ramp_agree`。`field.ramp` のプロセッサが
  組み立てる `RampField` と突き合わせ、退化した範囲も含めて一致を見る）
- 入力が範囲外のとき両端にクランプされるテスト ✅
  （`out_of_range_input_clamps_to_the_end_stops`）
- `layer.info(index) → color.ramp` でレイヤーごとに色が変わる結合テスト
  （`layer.info` は `done/scene-info-nodes-plan.md` 単位 2 が追加した）
  → **`layer.info` 版は `INFO-2` で追加する。** `layer.info` が未実装のため、
  駆動源を `math.scalar` に差し替えた結合テストで代替した
  （`a_driven_value_changes_the_colour`: 上流のスカラーが変われば出力色が
  変わることを、パラメータポート経由のノード 2 つで固定する）
- グラデーションエディタが単位 4 と同じ行として出るテスト ✅
  （`the_color_ramp_template_produces_the_same_ramp_row`）

### 単位 5: 縦ズームの共有 ✅

単位 2 と同じ PR で前倒しした（実機で「表示範囲を変えられないと使えない」
ことが分かったため）。

- 値域のビュー状態は `crates/ravel-app/src/widgets/curve_view.rs` の
  `CurveValueRange` 1 箇所にある。`auto`（データに追従）と pinned の 2 状態
  で、`fit()` は「データ追従に戻す」ことそのもの。目盛の刻み
  （`value_grid_values` / `nice_value_step` / `format_value_label`）と
  fit のマージン（`padded_bounds`）も同じモジュールが持つ
- Timeline の `curve_value_range` はこの型になり、`fit_curve_values` は
  `CurveValueRange::fit()` を呼ぶ。**Timeline の見た目と操作は変えていない**
  （ホイール縦ズームは Timeline には足していない。足すと既存の
  スクロール挙動が変わるため。`MED-APP-17` は Timeline 側に残る）
- Properties 側はホイールで出力軸、Shift + ホイールで入力軸をズームし、
  ツールバーで min / max を数値編集でき、Fit で両軸をデータ追従に戻す

**完了条件**

- ホイールで縦方向にズームでき、Fit で自動範囲へ戻るテスト ✅
- 値域の仕組みを Properties と Timeline が共有していることのテスト ✅
  （`the_graph_value_range_is_the_shared_view_state`）
- **Timeline の既存テストが無改変で緑** ✅

### 単位 6: ロケール / 文書

**単位 1〜5 と 7〜8 のすべてを対象にする**（最後に実施する）。

- 展開部のラベルとツールチップ
- `docs/ui-impl-status.md` の Properties 表を更新
- `docs/agent-api-reference.md` に新しい `ParameterValue` バリアントを記載
  （`Curve` は単位 1 で記載済み。残りは `Ramp`）
- `M6-expression/effects-library.md` 単位 1 のトーンカーブと単位 3 のグラデーションが
  本計画の `Curve` / `Ramp` を使うことを両計画に明記する

## 検証

- `mise run check`
- パラメータ表現とマイグレーションは `ravel-core` の headless テストで覆う
- ウィジェットのヒットテストとドラッグは既存の `widgets/curve_editor.rs` の
  テストを流用する。GPUI テストはポップオーバーの開閉に限る

## 非対象

- **カーブ / ランプ自体のアニメーション**。上記の決定事項どおり v1 では扱わない
- **プリセット（イージングライブラリ）**。値の表現が固まってから
- **`PathPoints` のエディタ化**。Viewer のペンツールが担当
  （`done/tool-system-plan.md`）。Properties 側は現状の ReadOnly 表示を維持する
- **LUT の編集**。`M6-expression/effects-library.md` が `.cube` 読み込みとして扱う
