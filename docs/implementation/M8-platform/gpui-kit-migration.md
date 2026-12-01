# GPUI Kit 移行計画（gpui-ce → gpui-pre、gpui-base の採用）

> **Status**: `KIT-0b` 済み（前送りの検証も完了）— 2026-09-07。**判断は GO**。
> 下の「ゲートの実測」節が正で、**2026-09-04 に書いた「エラー 4 個」は誤り**

対象: Ravel が立つ GPUI 実装と、UI コンポーネント層の土台。
関連要件: REQ-UI-002/003/013（UI の作り込み）、REQ-GPU-001（device 共有）。
関連: `M3-responsiveness/zero-copy-viewer.md`、`M8-platform/gpu-device-loss-recovery.md`、
`M3-responsiveness/free-pane-docking.md`。

## 問題

### 上流が別の GPUI に移り、今の構成では追随できない

`longbridge/gpui-component` は **`longbridge/gpui-kit`** に再編され、
3 層 + 拡張層に分かれた（すべて crates.io、0.6.0 は 2026-09-03 公開）。

| クレート | 中身 |
|---|---|
| `gpui-kit` | 傘。GPUI と有効な層を再エクスポートする |
| **`gpui-base`** | **無スタイルの振る舞い・状態・インフラ**（Apache-2.0） |
| `gpui-component` | 60+ のスタイル付きコンポーネント（base の上） |
| `gpui-shell` | Rust アプリ内の JS 拡張ランタイム |

問題は依存の噛み合わせである。

```text
gpui-kit / gpui-base 0.6  →  gpui = { package = "gpui-pre", version = "0.3.1" }
Ravel                     →  gpui = { git = narusenia/gpui-ce-ravel }   (crate 名 gpui, version 0.2.2)
```

`gpui-pre` は **Zed 自身の gpui のスナップショット公開**
（`gpui-pre snapshot of zed@5b055fa`、repo は zed-industries/zed）。
Ravel は **gpui-ce**（コミュニティフォーク）に立っている。

**`[patch]` では埋められない。** Cargo の規則は
「overridden されるコピーは *同じ名前と同じバージョン* を持たなければならない」で、
`package =` キーは同名クレートの複数版を patch するためのものであって
名前の付け替えには使えない。`gpui-pre` を gpui-ce に差し替えるには、
フォーク側のパッケージ名を `gpui-pre` に改名しバージョンも `^0.3.1` に
偽装したうえ、`gpui-pre-platform` / `-macros` / `-sum-tree` / `-web` /
`-reqwest-client` の兄弟すべてを揃える必要がある（gpui-ce に対応物が
無いものもある）。

**ただしこれは「既定の解決では噛み合わない」という話で、ハードな要求ではない。**
`gpui-kit` の**フォーク**を作ってその `Cargo.toml` の
`gpui = { package = "gpui-pre", ... }` を Ravel の gpui フォークへ向ければ、
`[patch]` の改名問題はそもそも発生しない — **今の gpui-component フォークが
まさにその仕組みで動いている**。当初この計画は
「0.6 は gpui-pre を要求する」と読んで gpui 移行を本筋に置いたが、
**それは撤回した**（下の「ゲートの実測」）。

### そして gpui-ce が存在した理由が消えた

gpui-ce は「Zed の gpui が公開されていない」ことへの答えだった。
**`gpui-pre` が日次に近い頻度で公開されるようになった**（0.3.3 が 2026-09-03）
ので、その前提はもう成り立たない。Ravel のピンは 2026-07-30 のままである。

### 一方で Ravel が欲しいものは `gpui-base` にある

`gpui-base` が提供するのは無スタイルの振る舞い層である:
`actions` / `animation` / `component_traits` / **`dock`** /
**`input`（テキスト編集エンジン）** / `motion` / `slider` / `text` /
**`theme_tokens`**。フォーカストラップ、キーボードナビ、
**仮想リスト・ツリー**、スクロールバー、ウィンドウ級のテキスト選択、
undo / 履歴、カレンダー・カラーピッカー・OTP の状態機械。
「presentation styles は意図的に持たない」と明言されている。

これは `project-custom-ui-lib` の方針（gpui-component 脱却 → 独自 UI）と
衝突しない。**衝突しないどころか、その方針が必要としていた
「振る舞いだけ借りて見た目は自分で持つ」層がまさにこれである。**

## 調査結果（2026-09-04）

### フォークの 9 パッチのうち、上流に入っているのは 0 個

`gpui-pre` 0.3.3 と兄弟 4 クレート（`-macos` / `-linux` / `-windows` /
`-wgpu` / `-platform`、いずれも 0.3.3 公開済み）を横断して確認した。

| `narusenia/gpui-ce-ravel` のパッチ | 上流 | 移植の重さ |
|---|---|---|
| `set_always_on_top` | 無し | 軽（70 行 / 4 プラットフォーム） |
| minimize 通知（`observe_window_minimized`） | 無し | 軽（132 行） |
| `NativeGpuHandles`（Metal device / queue） | 無し。macOS 側に公開アクセサが 1 つも無い | 中（75 行） |
| **RGBA Metal テクスチャを surface に** | 無し。**上流の `SurfaceSource` は `Surface(CVPixelBuffer)` の 1 バリアントだけ** | **重（137 行 + Metal シェーダ）** |
| surface 完了通知（`SurfaceCompletion`） | 無し | 中（85 行） |
| **`gpu_context_full`** | 無し。**ただし `WgpuContext { pub instance, adapter, device, queue }` は上流で公開済み** | **軽くなった**（アクセサ配線だけ） |
| wgpu テクスチャ surface 完了 | 無し | 中（60 行） |
| Windows への wgpu surface 拡張 | 無し | 軽（27 行） |
| BGRA swizzle | 無し | 極小（6 行） |
| （`gpu_device_lost`） | 無し。**ただし `WgpuContext::device_lost()` は上流で公開済み** | **軽くなった** |

総量 **14 ファイル / +667 −87 行**。gpui-pre も gpui-ce と同じく
プラットフォーム別クレート + wgpu レンダラの構成なので、
**これは書き直しではなく移植**である。

### gpui-component 側のフォークは 4 パッチ → 2 に減る

現在の 4 パッチのうち **`fix: restore gpui-ce compatibility` は
「gpui-component に gpui-ce を噛ませる」ためだけに存在する**ので、
gpui-pre に移れば消滅する。残るのは「メニューの再フォーカス +
キーコンテキストの export」と「ヘッドレステストのガード 2 件」で、
**どれも上流に PR できる形**である。

### 44 ファイルの API 移行は軽い

`gpui_component` を名指しするファイルは 44（`ravel-app` 38 /
`ravel-dock` 4 / `ravel-ui` 1 / `ravel-project` 1）。0.6 の破壊的変更との
突き合わせ:

- **`Input` の 3 分割（Input / Textarea / Editor）→ 影響なし。**
  Ravel は単一行 `Input` / `InputState` / `InputEvent` しか使っていない
- **`Divider` → `Separator` → 影響なし**（未使用）
- **`Table` → `DataTable` → 2 箇所**
- `gpui_kit::init` ファサードへ寄せるのは任意（0.6 の `gpui-component` を
  直接使い続けても動く）

`ScrubInput` は既に Ravel 自前（`widgets`）で、フォークには無い。

## ゲートの実測（2026-09-04、この計画の結論）

**`gpui-kit` 0.6.0 を clone し、ワークスペースの `gpui` / `gpui_macros` /
`sum-tree` を `narusenia/gpui-ce-ravel` へ向けて `cargo check` した。**

### 第 1 報（2026-09-04、**数字は誤り**）

| 不足しているもの | 使用箇所 | 上流での実体 |
|---|---|---|
| `gpui::OngoingScroll` | `event.rs` / `scrollable_mask.rs` | **2 フィールドの構造体**（`last_event: Option<Instant>` / `axis: Option<Axis>`）+ `filter`。`gestures.rs` の一部 |
| `gpui::SpringConfig` / `SpringState` / `SpringTarget`（+ `T::Output`） | `motion.rs` | `spring.rs` **830 行**、依存は `crate::{Hsla, Pixels, Rems, Rgba}` **だけ** |

**API の世界が食い違っているのではなく、上流が gpui-ce の分岐後に足した機能が
2 つ足りないだけ**である。どちらも**新しく設計するものではなく、上流のコードを
前に持ってくるだけ**で済む（自己完結していて、プラットフォーム API を触らない）。

クレート単位の欠落も無い: gpui-ce には `gpui_macros` / `gpui_platform` /
`gpui_sum_tree` / `gpui_web` が揃っている（`sum-tree` は
`package = "gpui_sum_tree"` で読み替えられる）。

> **この「エラー 4 個」は名前解決段の数字で、残差の総量ではなかった。**
> rustc は未解決 import（E0432）で打ち切るので、その先の型検査段
> （E0599 / E0061）は 1 個も表示されない。2 機能を前送りして import が
> 解決した瞬間に **13 個**出てきた。下の「`KIT-0` の実測」が正しい数字である。

### したがって gpui-pre への移行は本筋ではない

**9 パッチの移植は不要になる見込み。** 代わりに:

1. `OngoingScroll` と spring を `gpui-ce-ravel` へ移植する（10 個目のパッチだが
   **上流からの前送り**で自作ではない）
2. `gpui-kit` のフォークを作り、その `gpui` を `gpui-ce-ravel` へ向ける
   （今の gpui-component フォークと同じ仕組み）
3. **GPU の 9 パッチは 1 行も触らない**

### この実測が言えないこと

- **コンパイルの測定であって挙動の測定ではない。** spring と慣性スクロールが
  gpui-ce の上で正しく動くかは別に確かめる必要がある
- **`gpui-component`（スタイル付き層）の差分はまだ測れていない** —
  `gpui-base` の失敗の後ろに隠れている。既存 44 ファイルが使うのはこの層なので、
  ここが大きい可能性は残る。**`KIT-0` の主目的はこの数字を出すこと**
- `gpui-fps` は `gpui` に `profiler` feature を要求する（Ravel は使わないので
  無害。ワークスペース全体を解決すると引っかかる）

## `KIT-0` の実測（2026-09-05、これが正）

上流 gpui-pre 0.3.3 から必要な API を `gpui-ce-ravel` へ前送りし
（`spring.rs` は**バイト一致で無改変**、`OngoingScroll` は `gestures.rs` から
必要部分だけ切り出し）、`gpui-kit` 0.6.0 を**その path 参照**に向けて測った。

### 前送りが必要だったのは 2 機能ではなく 7 個

| 前送りしたもの | 分類 |
|---|---|
| `spring.rs`（830 行、無改変） | 上流の後付け |
| `OngoingScroll` + 軸ロック + `TouchPhase::Cancelled` | 上流の後付け |
| `App::reduce_motion` / `set_reduce_motion` | 上流の後付け |
| `restrict_scroll_to_axis()` / `aria_numeric_value_step` | 上流の後付け |
| `ClickEvent::Touch` / `TouchClickEvent` | 上流の後付け |
| `flex_grow(f32)` / `flex_shrink(f32)` / `flex_grow_1` / `flex_shrink_1` | **署名が違う**（gpui-ce は引数なし版） |
| `TouchPhase` に `PartialEq` / `Eq` | 上流の後付け |

計 **7 ファイル / +1128 −10 行**。

### `gpui-base --lib` は通る（エラー 0）

**`gpui-base` のテストターゲットは通らない（116 エラー）**:
`Window::simulate_next_frame`（上流の test-support、13 件）と
**`ArenaClearNeeded::clear(&mut App)`（103 件）** — 後者は上流が引数を足して
同一アリーナを assert するようにしたもので、gpui-ce は引数なしのまま。

### `gpui-component --lib` の残差は 38 個で、**B が 0**

| 分類 | 件数 | 代表例 |
|---|---|---|
| **A** 上流の前送りで済む | **24** | `BoxShadow::new` + ビルダ 7、システム通知一式 6、`accessibility_id` 2、`aria_placeholder` / `aria_value` / `Window::is_a11y_active` / `TextLayout::line_layouts` / `Animation::repeat_synced` / `container_query`（126 行・自己完結）/ `WindowOptions::app_owns_titlebar_drag` |
| **B** gpui-ce の分岐が構造的に効く | **0** | — |
| **C** その他 | **14** | `IntoPlot` proc-macro が `crate_name("gpui-kit")` / `crate_name("gpui-pre")` をハードコード（`component-macros/src/crate_path.rs`）で 7 件 + その波及で chart 7 型が `IntoElement` 未実装 |

エラーコードの内訳も突き合わせた: E0599 が 21（**全部が上流の後付け
メソッド**）、E0277 が 7（proc-macro の波及）、E0432 が 2、E0560 が 1。

**38 は下限であって総量ではない。** 未解決 import が 2 つ残っている
（`gpui::container_query`、`gpui::SystemNotification*`）ので、
それを通すと第 2 波が出る。第 1 報で 4 → 13 に化けたのと同じ理屈である。

### 挙動の確認

- **上流のユニットテスト 17 本が gpui-ce 上で全部 pass**
  （spring 11 本 = 伝播行列の合成則・減衰全域での整定時間・HSLA の最短色相補間ほか、
  `OngoingScroll` 6 本 = 優勢軸ロック・方向転換でのアンロック・タイムアウト境界）
- 上流の `motion` example（spring デモ）が gpui-ce 上で**起動し、23 秒間 panic なし**
- `components` ショーケースも起動し、**スクロールイベントを 40 発実注入**して
  `OngoingScroll::filter` を通した。panic なし
- **ピクセルの目視はできていない**（この環境の `screencapture` が TCC で
  拒否される）。「正しく見える」は確認していない

## 判断: 条件付き GO（フォーク構成で 0.6 に乗る）

**根拠は「B が 0」の 1 点である。** API の形が構造的に食い違っている箇所が
`gpui-component` に 1 つも無く、残りは「上流が後から足したもの」と
「クレート名のハードコード」だけだった。C の 14 件は **1 ファイルの
proc-macro が原因**で、kit をフォークするなら数行で消える。

**GO の代価として見積もりに入れること**:

- **`flex_grow()` → `flex_grow(f32)` は Ravel 側に波及する。** gpui-ce 内には
  呼び出しが 0 だったが、Ravel の `.flex_grow()` は全部壊れる
- **`ArenaClearNeeded::clear(cx)` は gpui-base のテスト 103 箇所**に効く
- **38 は下限。** 「あと 38 個で終わる」を GO の根拠にしてはいけない。
  根拠は「B が 0 だった」までである

**次に測るべきもの**: `simulate_next_frame`（A・13 件）と `clear(cx)`
（B・103 件）を前送りして **`cargo test -p gpui-base` を緑にする**。
そこで初めて前送りの正しさが検証でき、同時に B の実コストが確定する。

## `KIT-0b` の実測（2026-09-07）

上の「次に測るべきもの」を実行した。フォークの revision は
**`452d028da08d85058ceb95cb262bd9ad14f1f698`**
（`narusenia/gpui-ce-ravel` の `feat/spring-and-ongoing-scroll`、
`27cbf19d9c` から 9 コミット）。

### 前送りしたもの（3 コミット）

| 前送りしたもの | 分類 |
|---|---|
| `Arena` のスコープ深度 + 遅延 `clear` + `ElementArenaScope::exit` + `ArenaClearNeeded::clear(&mut App)` | **A**（署名の引数追加） |
| `Window::simulate_next_frame`（test-support） | 上流の後付け |
| `Arena::allocate` の境界検査をアドレス空間で行う（UB 修正） | 上流のバグ修正 |

### `clear(cx)` は B ではなく A だった

**`KIT-0` の第 1 報はこれを B（gpui-ce の分岐が構造的に効く）に分類していたが、
誤りだった。** 上流は引数を足して「draw した `App` と同一か」を assert する形に
変えただけで、gpui-ce 側の対応は**呼び出し 7 箇所**（`app.rs` 2、`window.rs` 2、
`elements/div.rs` 2、`app/test_app.rs` 1）に `cx` を渡し、`test_context.rs` の
draw 経路を `exit()` 経由に直すだけで済んだ。**B は 0 のままである。**

副産物として **gpui-ce から `unsafe` の生ポインタ deref が 1 つ消えた**:
上流の `clear` はポインタを比較するだけで deref しない。

### `gpui-base` のテストは 116 エラー → 0、**761 / 764 pass**

残った 3 本は `motion::tests` の
`status_transition_reports_delay_running_and_finished` /
`a_completed_transition_stops_requesting_frames` /
`presence_enters_exits_and_only_unmounts_after_exit`。

**これは前送りのせいではない。** `kitprobe` の `Cargo.toml` を素の状態に戻して
**上流構成（gpui-pre 0.3.3）で走らせても同じ 3 本が同じ値で落ちる。**

原因は `Duration::mul_f32` の f32 往復:
`motion.rs` の `let duration = policy.duration.mul_f32(reversing_factor)` は
`reversing_factor == 1.0` でも `Duration::from_millis(100)` を
**`100.000001ms`** にする（`as_secs_f32()` で 0.1 が丸まる）。
`active_elapsed >= duration` が境界ちょうどで成立せず、
`Finished` になるべき最終フレームが `Running` のままになる。
**`gpui-kit` 0.6.0 の既存バグで、`KIT-1` はこれを引き継ぐ。**
上流に投げる価値がある（1 行で直る: 係数が 1.0 のとき `mul_f32` を通さない）。

### そのほか確認したこと

- **`gpui-component --lib` の残差は 38 個のまま**（内訳も同じ:
  E0599 21 / E0277 7 / E0432 2 / E0560 1）。この 2 機能は
  `gpui-component` の穴には含まれていなかった
- **Ravel はどちらの API も呼んでいない**（`ArenaClearNeeded` /
  `simulate_next_frame` / `.draw(cx)` の grep が 0 件）。
  ピン更新で Ravel が壊れることはない
- `cargo test -p gpui-base`（examples を含む全ターゲット）は
  **example `components` だけが落ちる**。これはフォークの穴ではなく
  **probe の配線の問題**で、`kitprobe` が crates.io の
  `gpui-pre-reqwest-client` を残しているため `HttpClient` が
  gpui-pre のトレイトになり、gpui-ce の同名トレイトと一致しない。
  §0 の「gpui-pre と gpui-ce を混ぜるな」と同じ罠。`KIT-1` の配線で消える
- 追加した 3 本のアリーナテストと `simulate_next_frame` のテストは
  **変異注入 5 件すべてで落ちることを確認**した

### 判断: 条件付き GO → **GO**

`KIT-0` が GO につけていた条件は「前送りの正しさが未検証」「B の実コストが
未確定」の 2 つだった。**どちらも解消した** — 前送りは上流のテスト 761 本を
通し、B は 0 のままだった。

**gpui-pre への移行はフォールバックとして生かしておく** — 第 2 波が
構造的な差を含んでいたらそちらに切り替える。

## 目標構成

```text
                 ┌─ gpui-component 0.6（当面は既存箇所のみ）
gpui-pre 0.3.x ──┼─ gpui-base 0.6 ──→ ravel の独自コンポーネント（新規はここ）
  (+ Ravel の 9  └─ ravel-dock ──→ base の dock に寄せるか判断（KIT-4）
   パッチを移植)
```

**方向**: 新しい UI は `gpui-base` の振る舞いの上に Ravel の見た目で作る。
`gpui-component` は既に使っている箇所を動かし続けるためだけに残し、
**新規採用はしない**。

## 決定事項

### 段階移行はできない。リスクの段階化はできる

**gpui-ce と gpui-pre は 1 バイナリに共存できない** — `Entity<T>` / `App` /
`Window` が別の型になる（`MED-GPU-07` の wgpu 二重化と同じ構図）。
したがって Ravel 内の差し替えは 1 コミットである。

**ただしリスクは段階化できる**: 成否は Ravel の外側（フォーク）で先に
決着させられる。`KIT-0` がその役目を負う。

**なお実測の結果、この制約が効く場面は狭まった** — gpui-ce に留まるなら
GPUI の型の世界は動かないので、共存の問題そのものが起きない。
制約が効くのは**フォールバック（gpui-pre 移行）を選んだときだけ**である。

### go/no-go は `gpui-component` の残差で決める

**当初は「上流の `SurfaceSource` に Metal / wgpu のバリアントを足せるか」を
ゲートに置いたが、実測でそこは問われないと分かった**（gpui-ce に留まれるので
`SurfaceSource` を触る必要が無い）。

新しいゲートは **`gpui-base` を通したうえで `gpui-component` に残るエラーの量**
である。`OngoingScroll` と spring を移植すれば base は通る見込みなので、
そこから先に何が出るかで決める:

- **小さい（上流の前送りと局所的な互換パッチで収まる）** → フォーク構成のまま
  0.6 に乗る。`KIT-1` へ進む
- **大きい（gpui-ce の分岐が構造的に効いている）** → gpui-pre への移行を
  フォールバックとして検討する（当初案。9 パッチの移植が必要になる）

**どちらに転んでも Ravel は無傷で判断できる** — `KIT-0` は Ravel を触らない。

### `ravel-dock` を捨てるかは移行後に決める

`ravel-dock` は 2,190 行で、`gpui_component::dock` の配線を置き換えるために
書いた（`M3-responsiveness/free-pane-docking.md`）。`gpui-base` にも `dock` がある。
**移行と同時に判断しない** — 2 つの大きな変更を 1 つにすると、
どちらが壊したのか分からなくなる。`KIT-4` で独立に測る。

## `gpui-base` の棚卸し（2026-09-08、`KIT-1` 後）

`KIT-1` で `gpui-base` がツリーに入ったので中身を数えた。**この節が
この先の単位の材料である。**

### Ravel が gpui-component から借りているものは、ほぼ全部 base にある

| 借りているもの（箇所） | `gpui-base` の対応 | base の行数 |
|---|---|---|
| `Input`（20） | **`input`**（`InputBase` / IME / 選択 / masking / LSP） | 14305 |
| `dialog`（6） | `dialog` + `alert_dialog` | 675 + 314 |
| `Notification`（5） | `toast` | 1003 |
| `ActiveTheme`（5） | `theme` + `theme_tokens` | 132 + 303 |
| `Select`（4） | `select` | 395 |
| `Checkbox`（4） | `checkbox` | 704 |
| `IndexPath`（8） | `index_path` | 102 |
| `TabBar` / `Slider` / `Radio` / `Popover` / `DataTable` / `Accordion` / `Progress`（各 1） | `tabs` / `slider` / `radio_group` / `popover` / `table` / `accordion` / `progress` | 424 / 834 / 67 / 473 / 398 / 491 / 182 |

**`gpui-base` に無いのは 5 つだけ**: `Root`、`menu`、`setting`、
`TitleBar`、`icon`。

つまり **`gpui-component` への依存をゼロにする道が見えた。**
`ui-component-layer-plan.md` は「裾の 8 部品は借り続ける」を前提に
書いてあるが、**その前提は費用の話であって不可能ではない**。

### `Input` を借りる判断は誤りだった

`ui-component-layer-plan.md` は「`Input` の再実装は IME・テキスト選択・
undo を自前で持つ費用が見合わない」を根拠に借りると決めていた。
**根拠が事実と違う。**

**`gpui_component::Input`（1077 行）は `gpui_base::InputBase` のラッパである**
（`use gpui_base::InputBase as BaseInput;`）。IME・選択・undo・masking は
全部 `gpui-base` 側にあり、component 側はスタイルを着せているだけ。
`Button` / `Tooltip` と同じ「無スタイル層に着せる」作業である。

→ **`UIX-4b`** を切る（下記）。

### 既存の負債に直接効く primitive

**部品の置き換えより、こちらのほうが効く可能性がある。**
どれも「採るかどうか」は個別の判断が要るので、**候補として記録する**。

| primitive | base の行数 | Ravel の該当 | 効く issue / 不変条件 |
|---|---|---|---|
| **`number_input`** | 489 | `scrub_input.rs` 558 行 | 「**unstyled spinbutton root composed from `InputBase`**」。数値スクラブがまさにこれ。`UIX-4b` で比べる |
| **`tree`** | 643 | `panels/outliner.rs` **2345 行** | `TreeItem` / `TreeEntry` / `TreeState` を持つ。Outliner はツリーで、今は自前 |
| **`virtual_list`** | 879 | Timeline / Viewer の毎フレーム再計算 | 「可視範囲だけ描く」。**`LOW-UI-02` / `LOW-UI-03`** の受け皿 |
| **`undo_history`** | 329 | `ravel-core` の `UndoStack`（5 ファイルが使用） | 「grouped undo transactions」。**不変条件 3（1 操作 1 undo）** |
| **`focus_trap`** | 228 | 自前なし | 「`focus_trap` を足す拡張 trait」。**不変条件 10**（ダイアログのキーボード完結） |
| **`macos_accessibility`** | 78 | 自前なし | 不変条件 10 のスクリーンリーダー側（今は範囲外だが土台がある） |
| **`combobox`** | 246 | ノード検索パレット | 「unstyled controlled combobox root」 |
| **`color_picker`** | 994 | Properties の色パラメータ | — |
| **`text_selection`** / `selectable_text` / `measure` | 3554 / 319 / 48 | テキスト選択と計測 | — |
| **`dock`** | **13251** | **`ravel-dock` 2191 行** | **`KIT-4` の対象**。規模が 6 倍違う |
| **`resizable`** | — | `ravel-dock` の splitter | 同じく `KIT-4` |
| **`motion`** / `animation` | 1531 / 399 | `tokens.rs` の `Motion` | 不変条件 11 |

**注意**: 行数の多さは機能の多さで、Ravel に合うかとは別。
`dock` が 13251 行あるのは N 窓ツリー・タイル・永続化を持つからで、
**`ravel-dock` の 2191 行が足りないという意味ではない**（`KIT-4` が測る）。

### この棚卸しから出た単位

- **`UIX-4b`**（`ui-component-layer-plan.md`）: `Input` を `gpui-base` に
  載せ替え、`scrub_input.rs` を `ravel-widgets` へ移す。
  **`number_input` と比べてどちらを使うかを決める**
- **`KIT-6`**（下記）: 借りられる primitive の採否を 1 つずつ決める単位。
  **一括で採らない** — `tree` を採れば Outliner の 2345 行を書き直す
  ことになり、`undo_history` を採れば不変条件 3 の実装が変わる

## 実装単位

### KIT-0: 不足 2 機能の移植と `gpui-component` の残差の測定（Ravel を触らない）

**これがゲートで、実装単位ではない。** 成果物はフォーク 2 本と**数字**である。

- **`gpui-ce-ravel` に上流の 2 機能を前送りする**:
  `OngoingScroll`（`gestures.rs` の一部）と spring
  （`spring.rs` 830 行、依存は `crate::{Hsla, Pixels, Rems, Rgba}` だけ）。
  **上流のコードをそのまま持ってくる** — 書き直さない。gpui-pre 0.3.3 が出所
- **`gpui-kit` 0.6.0 をフォークし、`gpui` / `gpui_macros` / `sum-tree` を
  `gpui-ce-ravel` へ向ける**（`sum-tree` は `package = "gpui_sum_tree"`）。
  ワークスペースの members は `base` / `component` / `component-macros` /
  `assets` に絞る（`fps` が `gpui` の `profiler` feature を要求するので、
  全体を解決すると無関係な所で止まる）
- **`cargo check -p gpui-base` を通し、次に `cargo check -p gpui-component` の
  エラーを分類する** — これがゲートの数字

**完了条件**

- `cargo check -p gpui-base` が macOS で通る
- **`gpui-component` のエラーを「上流の前送りで済むもの / gpui-ce の分岐が
  構造的に効いているもの」に分類した表がある**
- **spring と慣性スクロールが gpui-ce の上で動くことを examples で確認する**
  （コンパイルは挙動の証明ではない。`gpui-base` の examples か、
  `gpui-kit` の story を最小構成で動かす）
- 上の分類にもとづいて **go/no-go を宣言する**（フォーク構成で 0.6 に乗るか、
  gpui-pre 移行をフォールバックとして起こすか）

**この単位でやらないこと**: Ravel の `Cargo.toml` を触ること。
9 パッチの移植（フォールバックが選ばれたときだけ必要になる）。

### KIT-1: Ravel の土台差し替え（1 コミット）

- `Cargo.toml` の `gpui` / `gpui_platform` を
  **`gpui-ce-ravel` の `452d028da08d85058ceb95cb262bd9ad14f1f698`**
  （`KIT-0` / `KIT-0b` の前送り込み）へ、`gpui-component` を
  **`KIT-0` の gpui-kit フォーク**の 0.6 へ差し替える。
  **`[patch."https://github.com/zed-industries/zed"]` の rev も同じものに
  揃える** — 揃えないと `gpui` が 2 つ木に入り、`MED-GPU-07` で wgpu が
  二重化したのと同じことが `Entity<T>` / `App` の型で起きる
- **`[patch."https://github.com/zed-industries/zed"]` は残る**（gpui-ce の
  `gpui` を使い続けるので既存の patch がそのまま効く）。フォークが自分の
  `Cargo.toml` で `gpui` を向け直しているので、`gpui-pre` を patch する
  必要は無い
- 44 ファイルの API 追随（`Table` → `DataTable` の 2 箇所ほか）
- **`gpui-base` を workspace 依存に足す**（新規コンポーネントの土台）
- `ravel-gpu` の `interop` 境界は**変えない**。`.agents/rules/rust.md` が
  「バックエンド置換はこの署名を変える」と書いているとおり、
  変わるのは `interop::context_from_wgpu` に何を渡すかであって境界の位置ではない

**完了条件**

- `mise run check` が通る
- **`ZC-*` と `GPULOSS-*` のテストが全部通る**（ゼロコピー、device 採用、
  epoch 交換、pool lease、window lifecycle）
- **実機でゼロコピー Viewer が出る**（macOS。`ZC-2` の native interop 経路）
- `cargo build -p ravel-cli` が GUI / オーディオのフレームワークを
  リンクしないこと（`otool -L`）

### KIT-2: gpui-component フォークの棚卸し

- フォークが持っているパッチを棚卸しし、**上流に出す価値のあるものを
  記録する**
- **上流 PR は出さない**（2026-09-08 の決定）。記録だけ

`KIT-1` の時点で溜まっているもの:

| 内容 | フォーク側の状態 |
|---|---|
| **`gpui-kit` 0.6.0 の `motion` バグ** — `Duration::mul_f32` の f32 往復で `Duration::from_millis(100)` が `100.000001ms` になり最終フレームが `Finished` にならない（テスト 3 本が落ちる。**上流構成でも落ちる**） | 未修正。直しは「係数が 1.0 のとき `mul_f32` を通さない」の 1 行 |
| **`to_hex` が切り捨てだった** — `Rgba → Hsla → Rgba` の往復で 1 LSB 下がり、パレット JSON の `#22c55e` が `#21C55E` になっていた。**テストがその値を固定していた** | 丸めに修正済み（`5789c1c8`） |
| **メニューの key context の export** — 0.6 の rebase で落ちていた。無いと host が文字列を複製することになり、ドリフトが静かに `MED-APP-16` を再発させる | `pub const POPUP_MENU_CONTEXT` / `APP_MENU_BAR_CONTEXT` を出した（`7eafdc2a`） |
| **`Arena::allocate` の境界検査** — `ptr::add` で past-the-end を作る UB | `gpui-ce-ravel` の `56d92d82b4` で修正済み。上流 gpui-ce に同じ穴があるかは未確認 |

**完了条件**

- フォークのパッチが列挙され、それぞれに「上流に出す価値があるか」の
  判断が付いている

### KIT-3: 最初の Ravel コンポーネントを gpui-base で作る

**この計画で一番大事な単位。** 土台を移した意味がここで出る。

- `gpui-base` の `component_traits` / `theme_tokens` に乗る
  Ravel 独自コンポーネントを 1 つ作り、**作り方を `docs/dev/` に残す**
- 最初の対象は `ScrubInput`（既に自前なので比較ができる）か、
  Properties のカーブ / ランプエディタ

**完了条件**

- 1 コンポーネントが `gpui-base` の振る舞いの上に載り、見た目は Ravel が持つ
- `docs/dev/` に「Ravel のコンポーネントを足す」ページがある
- **`gpui-component` の同等品を使うより何が良くなったかを書く**
  （良くならなかったなら、それも結論として書く）

### KIT-4: `ravel-dock` と base の dock の比較

- `gpui-base` の `dock` が `ravel-dock` の要求（分割 / タブ / D&D /
  N 窓ツリー / `PaneContent`）を満たすかを**測る**
- **規模は `gpui-base` の `dock` が 13251 行、`ravel-dock` が 2191 行**
  （2026-09-08 実測）。base 側は `dock_area` / `tab_group` / `tiles_*` /
  `state_convert` / `registry` / `drag` を持ち、`resizable` が隣にある。
  **6 倍あるのは機能の差で、`ravel-dock` が足りないという意味ではない**
- 満たすなら移行計画を別に切る。満たさないなら `ravel-dock` を残す理由を
  `free-pane-docking-plan.md` に追記する

**完了条件**

- どちらにするかの判断と根拠がある（コードは書かない単位でもよい）

### KIT-6: 借りられる primitive の採否（1 つ 1 判断）

**棚卸しの節で候補に挙げた primitive を、1 つずつ採否を決める。**
一括で採らない — どれも Ravel 側の既存実装を置き換える判断だからである。

優先順（Ravel の負債への効き方で）:

1. **`focus_trap`**（228 行、自前なし）— **不変条件 10** の
   ダイアログ側。既存実装を壊さないので一番安い
2. **`virtual_list`**（879 行）— **`LOW-UI-02` / `LOW-UI-03`**。
   Timeline / Viewer の毎フレーム再計算の受け皿
3. **`undo_history`**（329 行）— **不変条件 3**。ただし `ravel-core` の
   `UndoStack` は 5 ファイルが使っていて、Document スナップショット undo の
   原子性（`.agents/rules/rust.md`）に関わるので**慎重に**
4. **`tree`**（643 行）— Outliner の **2345 行**を書き直すことになる。
   効果は大きいが risk も大きい
5. **`combobox`** / **`color_picker`** / **`macos_accessibility`** —
   要るときに

**完了条件**

- 各候補に「採る / 採らない」と根拠がある（採るものは別単位を切る）
- **採らないものにも理由が書かれている**（あとから何度も再検討しないため）

### KIT-5: 文書更新

- `architecture.md` の「UI フレームワークのフォーク方針」を書き換える
- `docs/gpui-ui-guide.md` を 0.6 / base の語彙に合わせる
- `AGENTS.md` のリポジトリマップ（`ravel-dock` の説明は `KIT-4` の結果次第）

## やらないこと / 見送る選択肢

- **フォークを `gpui-pre` に改名して両取り**（前述の C 案）。Cargo に嘘を
  つく維持コストと、兄弟クレートの不足で成立しない
- **`gpui-shell`（JS 拡張）の採用**。Ravel の拡張点は
  `M8-platform/plugin-system.md`（WGSL / WASM）と `M8-platform/ofx-host.md` が持つ。
  スクリプト層を 3 つ目として今持ち込まない
- **`gpui-component` の新規採用**。既存箇所を動かすためだけに残す
- **移行と `ravel-dock` の置き換えを同時にやる**（前述）
- **`gpui-base` の見た目を借りる**。借りるのは振る舞いだけで、
  見た目を借りたら独自 UI にした意味がない

## 検証

- `KIT-0` はフォーク単体の build + examples の目視
- `KIT-1` は `mise run check` + `ZC-*` / `GPULOSS-*` + 実機のゼロコピー確認
- `KIT-3` 以降は各単位の完了条件
- **`KIT-1` は CI の両プラットフォーム（macOS / Windows）が緑になるまで
  マージしない。** cfg 跨ぎの変更が入るので手元だけでは足りない
