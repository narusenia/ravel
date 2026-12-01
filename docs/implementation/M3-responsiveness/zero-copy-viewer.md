# ゼロコピー Viewer 表示 実装計画（HIGH-09 の残り）

> **Status**: Done — 2026-08-12（#391）。macOS / Linux / Windows すべて実機確認済み

対象 issue: [HIGH-09](../../../issues/closed/HIGH-09-viewer-gpu-cpu-gpu-roundtrip.md)
の残り（GPU→CPU→GPU の往復そのもの）。
関連要件: REQ-GPU-001（デバイス共有）、REQ-INFRA-009（GPU バックエンドの内製化）、
REQ-UI-004（スコープ付きビューア）。
前提計画: [`M8-platform/gpu-backend.md`](../M8-platform/gpu-backend.md)（`GPUBK-9` の判断）、
[`M3-responsiveness/gpu-compositing.md`](../M3-responsiveness/gpu-compositing.md)（`GPUCOMP-11`）、
[`M4-color/color-management.md`](../M4-color/color-management.md)（`CM-7` が表示変換を GPU へ移した）。

## 問題

評価が GPU で終わったフレームが、画面に出るまでに **GPU → CPU → GPU** を通る。

```text
評価（GPU テクスチャ）
  → リードバック（GPU→CPU）
  → CPU 側で BGRA バイト列を包む
  → GPUI がテクスチャとしてアップロード（CPU→GPU）
  → 描画
```

**同じ絵が 1 フレームに 2 回バスを渡る。** GPU に置いたまま描ければ、
どちらも要らない。

### 何が既に片付いているか

この issue が挙げた症状のうち **往復以外はすべて解決済み**。

| 症状 | 状態 |
|---|---|
| UI スレッドでの f32 → BGRA 変換 | ✅ `GPUCOMP-9`（#284）が評価ワーカーへ移した（`HIGH-08` 解決） |
| 変換そのものの CPU コスト | ✅ `CM-7`（#367）が GPU へ移した。CPU の per-pixel 処理は経路から消えた |
| リードバック実装（ステージング再利用・二重コピー） | ✅ `GPUBK-6`（#282）が `GPUCOMP-8` を回収 |
| 解像度上限（`VIEWER_MAX_DIM`） | ✅ `VRES-1`（#300）が撤去し係数モデルへ |
| **GPU→CPU→GPU の往復** | ❌ **これがこの計画** |

### 残っているコスト

`CM-7` 後の 1920×1080、交互測定（`docs/dev/perf-baseline.md`）で、**GPU 常駐フレームが
画面に届くまでが 2.14 ms**。CPU の per-pixel 処理はこの経路から消えているので、
**残っているのはリードバック・再アップロード・包みだけ**。

> **内訳はまだ無い。** 既存のリードバックの数字（`GPUBK-6` 後の 1080p で
> 約 2.2〜2.4 ms）は **`CM-7` 前の測定**で、表示変換が GPU へ移って
> リードバック量が 1 画素 16 バイト → 4 バイトになった後の値ではない。
> **総和より大きい部品を内訳として引用しない** — 混ぜて割合を出すと
> 数字が嘘になる。**`ZC-1` が総和と内訳を同じ実行で測り直す**のはそのため。

**「往復を消して何 ms 得られるか」は `ZC-1` の出力であって、この計画書の
前提ではない。** 上限は 2.14 ms（60 fps 予算 16.7 ms の 12.8%）で、
そこから GPUI 側のアップロードと包みを引いた分が得。

## 決定事項

### 障害は Ravel 側ではなく GPUI 側

**`MED-GPU-07`（`Cargo.lock` に wgpu が 2 本）は 2026-08-05 に解決済み。**
`wgpu` / `naga` / `wgpu-core` / `wgpu-hal` はいずれも 1 エントリで、
`ravel-gpu` と `gpui_wgpu` が同じ wgpu を参照する。**Ravel は他人のデバイスを
受け取れる**（`interop::context_from_wgpu` / `interop::wgpu_instance`、
`GPUBK-9` が契約として固定し、`crates/ravel-gpu/tests/device_sharing.rs` が
機械的に確認している）。

> **`HIGH-09` の個票と `M3-responsiveness/gpu-compositing.md` は「前提として `MED-GPU-07`
> の解消が要る」と書いているが、それは古い。** この計画と同じ変更で直す。

穴は **GPUI 側に 2 つ**（`architecture.md` の「デバイス共有との関係」）:

1. **gpui はレンダラのデバイスを公開していない。** アプリ側に向いた口は
   `App::set_gpu_requirements` と `gpu_specs()` だけ。`gpui_wgpu::WgpuContext` は
   instance / adapter / device / queue を `pub` で持つが `gpui` から辿れない
2. **macOS の gpui は wgpu ではない。** `gpui_wgpu` を使うのは Linux /
   Windows（feature）/ web で、macOS は `gpui_macos` の Metal ネイティブ
   レンダラ。**macOS には「共有すべき同じ `wgpu::Device`」が存在しない**

### 開発機が macOS なので (B) を採る

`architecture.md` が挙げる 2 択:

- **(A) デバイス公開アクセサを足す。** Linux / Windows では成立し、macOS には
  効かない
- **(B) macOS のレンダラを wgpu へ寄せる、または Metal レベルで interop する**

**(A) だけでは開発機で体感が変わらない。** 測定も実機確認も macOS で行って
いるので、(A) を先に入れても「効いているかどうか分からないもの」が増えるだけ。

### (B) は「レンダラの置き換え」ではなく「Metal レベルの interop」から始める

`gpui_macos` の Metal レンダラを wgpu へ書き換えるのは、**この計画の範囲で
背負える大きさではない**（gpui-ce のレンダラ全体の書き直しであり、上流追従の
コストが恒久化する — `architecture.md` の「形の制約」に真っ向から反する）。

代わりに**同じ Metal デバイス上でテクスチャを渡す**。`wgpu` の Metal
バックエンドと `gpui_macos` は、どちらも `MTLDevice` の上に立っている。

**2026-08-05 に前提が 1 つ好転した。** `wgpu` 29.0.4 が
`fix(metal): Restore the Queue::as_raw method`（#9560 / #9789）を含み、
`id<MTLCommandQueue>` が取れるようになった。上流 CHANGELOG が
「v29 で *removed without good reason*」と書いているとおり、これは設計判断では
なく回帰だった。**`MED-GPU-07` の副産物として記録されているが、ゼロコピー
表示との関係は誰も書いていない** — キューが取れることは、
「Ravel が描いたテクスチャを GPUI が読む前に完了を待つ」同期を書くための
前提そのもの。

### 測ってから決める段を最初に置く

**この計画は着手可能だが、実装前に測る単位を先頭に置く。** 理由:

- **`CM-7` 後の内訳が無い。** 手元にあるリードバックの数字は `CM-7` 前の
  もので、リードバック量が 1 画素 16 バイト → 4 バイトになった後の値ではない
- 往復を消しても、GPUI 側のアトラス churn（`HIGH-09` が挙げたもう 1 つの症状）が
  残るなら得は小さい
- **フォークのパッチは上流へ返せる形に保つ**のが `architecture.md` の制約で、
  返せる形かどうかは実装の前に決める必要がある

## 実装単位

| ID | 単位 | 状態 | 依存 |
|---|---|---|---|
| ZC-1 | 往復の内訳を `CM-7` 後の姿で測り直す（**判断ゲート**） | ✅ 実装済み | — |
| ZC-2 | gpui-ce に Metal デバイス / キューの取得口を足す | ✅ 実装済み | ZC-1 |
| ZC-3 | Ravel の出力テクスチャを GPUI のカスタム要素で描く | ✅ 実装済み | ZC-2 |
| ZC-4 | 同期と寿命（フレーム跨ぎの取り違えを起こさない） | ✅ 実装済み | ZC-3 |
| ZC-5 | Linux の経路（(A) のデバイス公開アクセサ） | ✅ 実装済み | ZC-3 |
| ZC-6 | 文書更新（`HIGH-09` の現在地。**クローズは ZC-7/8 の後**） | ✅ 実装済み | ZC-4, ZC-5 |
| ZC-7 | Windows の経路（`ZC-5` から分離。**実機確認は手動**） | ✅ 完了（#391） | ZC-5 |
| ZC-8 | 起動時に GPUI のデバイスを採用する（`ZC-5` が露呈させた欠落） | ✅ 完了（#391） | ZC-5 |

### ZC-1 往復の内訳を測り直す（判断ゲート）

**`CM-7` 後の 2.14 ms を分解する。** リードバック / CPU 側の包み / GPUI の
アップロード / アトラスの確保・破棄。

- 1920×1080 と 3840×2160 の両方
- `ViewerResolution` の `Full` / `Half` / `Quarter`
- **交互測定で比を出す**（このマシンは loadavg が 4 を下回らない）

**完了条件**

- 内訳が `docs/dev/perf-baseline.md` に測定条件（loadavg、往復回数）付きで載る
- **「往復を消して何 ms 得られるか」の見積もりが数字で出る**
- 得が 60 fps 予算の 5% を下回るなら、**この計画を凍結する判断を書く**
  （`GPUCOMP-10` が「非同期リードバックは着手しない」と結論した前例と同じ形）

### ZC-2 gpui-ce に Metal デバイス / キューの取得口を足す

フォーク（`narusenia/gpui-ce` の `gpui-ce-compat`）に、**macOS の Metal
レンダラが使っている `MTLDevice` と `MTLCommandQueue` を返すアクセサ**を足す。

- **上流へ PR できる汎用 API の形に保つ**（`architecture.md` の「形の制約」）。
  Ravel 固有の分岐をフォークに置かない
- `set_always_on_top` / `observe_window_minimized` と同じ扱い —
  **アプリ側では原理的に書けないもの**なので線を越えてよい
- **`.agents/rules/rust.md` は pinned git dependency の変更を着手前の確認事項に
  している。** rev を上げるのはこの単位

**完了条件**

- macOS で `MTLDevice` / `MTLCommandQueue` が取れる
- **その受け口が `ravel-gpu` 側に定義されている。** `interop::context_from_wgpu`
  は `wgpu` のデバイスを受け取る口で、**生の Metal ハンドルは受け取れない** —
  macOS の gpui は wgpu ではないので、渡すものが違う。**Metal 専用の取り込み
  経路を新しく定義する**か、`wgpu` の `Device::from_hal` 相当で GPUI の
  `MTLDevice` の上に wgpu デバイスを立てるかを、この単位で決めて書く。
  どちらにせよ `interop` の許可クレート（`gpu-device-sharing` lint）と
  facade 規約（`gpu-facade-wgpu`）に収まる形にすること
- **GPUI が作ったデバイスの上で `ravel-gpu` の抽象 API が最後まで動く**ことの
  テスト（`crates/ravel-gpu/tests/device_sharing.rs` と同じ形）
- **上流へ出せる形になっている**（Ravel 固有の名前・分岐が無い）
- `cargo tree -i gpui` と `cargo tree -i wgpu` がそれぞれ 1 本
  （`MED-GPU-07` の再発を防ぐ。`architecture.md` の「上流追従のコスト」）

### ZC-3 Ravel の出力テクスチャを GPUI のカスタム要素で描く

**完了条件**

- Viewer が GPU テクスチャから直接描かれ、**リードバックが 0 回**になる
  （`GPUCOMP-7` のリードバック計数を流用）
- 絵が従来と一致する（**`CM-7` が定めた ±1 コードの基準**を使う。
  GPU 経路同士なので、より厳しくできるなら厳しくしてよい）
- `ViewerResolution` と `quality` に影響されない

### ZC-4 同期と寿命

**ここが本当の難所。** 別々のタイムラインに乗った 2 つの利用者が同じ
テクスチャを触る。

- Ravel の評価ワーカーが書き終わる前に GPUI が読むと、**古い絵か壊れた絵**が出る
- GPUI が描き終わる前に Ravel がテクスチャをプールへ返すと、**次のフレームが
  上書きする**
- `TexturePool` の寿命管理（`PooledTexture` は Drop で戻らず手動返却）と
  噛み合わせる必要がある

**完了条件**

- フレームを跨いだ取り違えが起きないことのテスト（連番の絵を流して順序を検査）
- **テクスチャがプールへ返るのは GPUI が読み終わった後**であることのテスト
- デバイス喪失・ウィンドウ再作成で破綻しない — **未達**。GPUI は新しい
  デバイスで復旧するが Ravel は採用した古いものを持ち続ける。surface 描画は
  デバイス同一性の照合で止まるので落ちないが、評価パイプラインは復帰しない
  （`HIGH-33`）

### ZC-5 Linux の経路

`gpui_wgpu` を使う経路では、**同じ `wgpu::Device` を共有できる**ので Metal の
interop は要らない。`architecture.md` の (A)。

> **この単位は当初「Linux / Windows」だった。Windows は `ZC-7` へ切り出した。**
> 理由は下の `ZC-7` 節に書く。ここは Linux / FreeBSD だけを見る。

**完了条件**

- Linux でもリードバックが 0 回
- **プラットフォームで分岐するのは「テクスチャをどう名指すか」だけ**で、
  何をいつ描くか・いつ諦めるかは共通

> **2 つ目は当初「デバイスの入手方法のみ」と書いていた。実装が示した形に
> 合わせて改めた。** macOS は不透明ポインタ＋完了コールバック、wgpu 経路は
> `Arc<wgpu::Texture>` と、**渡す型そのものがプラットフォームで違う**ので、
> `paint_gpu_surface` を 1 本にはできない。共通に保てるのは呼び出し側 —
> フレームの取り出し、bounds の計算、失敗時に CPU へ落ちる判断 — で、
> そこは実際に共通のままにしてある。「入手方法だけ」という当初の言い方は
> 実装前の見込みで、条件として満たしようがない。

> **1 つ目は実行では検証できない。ビルドは Docker で検証できる。**
> `docker run --platform linux/arm64 rust:1.95-slim` に
> `pkg-config libfontconfig1-dev libasound2-dev libx11-dev libxkbcommon-dev
> libwayland-dev libxcb1-dev libssl-dev cmake clang` を入れれば
> **`cargo check -p ravel-app` が Linux で通る**（Apple Silicon なので
> エミュレーション無しの aarch64 ネイティブ、3 分程度）。
> ただし**コンテナに GPU は無い**ので、GPU テストは
> `skipping: no GPU adapter available` で全部飛ぶ。
> 型と cfg の検証には使えるが、**リードバック 0 の証明には使えない**。
> CI の matrix は `macos-latest` と `windows-latest` だけで Linux ランナーは
> 無いが、Docker があるので**この計画で Linux のコンパイル検証を怠る理由は
> 無い**。

> **1 つ目は達成していない。理由は検証環境ではなく前提の欠落。**
> この単位の実装中に分かったことだが、**Ravel は GPUI のデバイスを採用して
> いない** — `ProjectState::new` は `GpuContext::new_blocking()` で自前の
> デバイスを作り、そのために用意された `interop::context_from_wgpu` には
> **本番の呼び出し元が 1 つも無い**。macOS はポインタ照合で同一性を確認して
> いるので安全だが、Linux には確認する手段が無く、**別デバイスのテクスチャを
> GPUI へ渡すのは未定義動作**になる。
> そこで Linux の capability は `false` に固定してある（描画側の腕は残して
> あり、配線が入れば効く）。配線は `ZC-8`。

### ZC-8 起動時に GPUI のデバイスを採用する（完了）

**`REQ-GPU-001` の「UI と評価パイプラインが 1 つのデバイス」は、
wgpu-backed な Linux / FreeBSD / Windows で配線済みになった。** `GPUBK-9` が
`interop::context_from_wgpu` を契約として固定し、
`crates/ravel-gpu/tests/device_sharing.rs` が「他人のデバイスで抽象 API が最後まで
動く」ことを機械的に確認している。

`RavelWorkspace::new` がウィンドウの `gpu_context_full()` を取得し、
`ProjectState::new_on_host_gpu` へ渡して評価パイプラインをそのデバイス上に作る形へ
変えた。`gpu_device_lost()` は復旧中の送信を止めるための capability / 描画側の
ガードにも使う。

- **評価パイプライン全体の生成方法が変わる**単位なので、`ZC-5` の射程外として
  分離した
- macOS は従来どおり Metal の native interop、wgpu-backed な対象は起動時に
  renderer の full context を採用する
- ウィンドウを生成した後に `ProjectState` を作る既存の順序を利用する

**完了条件**

- `interop::context_from_wgpu` に本番の呼び出し元がある
- **wgpu 経路にも完了通知がある。** フォークの `Window::paint_surface`、
  `PaintSurface`、`gpui_wgpu::draw_surfaces` が `SurfaceCompletion` を受け渡し、
  `queue.on_submitted_work_done` 後にプールのリースを返す。`SurfaceSource` の
  汎用要素は所有権を持たないため completion を `None` とし、Viewer の直接経路が
  completion を渡す。
- Linux / Windows の capability が有効になり、リードバックが 0 回 — **実機で確認済み**
  （Windows: RTX 3080 / DX12。`capability=true adopted_host_gpu=true`、
  `ravel_gpu::device` の自前アダプタ選択が消えることで採用を確認）
- macOS が退行しない（`ZC-2`〜`ZC-4` のテストが全部通る）
- デバイス喪失・ウィンドウ再作成で破綻しない — **未達**。GPUI は新しい
  デバイスで復旧するが Ravel は採用した古いものを持ち続ける。surface 描画は
  デバイス同一性の照合で止まるので落ちないが、評価パイプラインは復帰しない
  （`HIGH-33`）

### ZC-7 Windows の経路（`ZC-5` から分離、完了）

**Windows でゼロコピーができないわけではない。Ravel の wgpu renderer へ配線した。**
`ZC-5` の実装時に確かめた事実:

- `gpui_windows` には `gpui_wgpu` レンダラが**ある**が、非既定の `wgpu`
  feature の裏
- **既定のレンダラは D3D11**（`gpui_windows/src/directx_renderer.rs` は
  `Direct3D11::*` を使い、`ID3D11Device` / `ID3D11Texture2D` を持つ）
- **Ravel は Windows で D3D12 に乗る**（`wgpu::Backends::PRIMARY`）。
  `interop` の D3D12 対応（`NativeApi::Direct3D12`）は既にあるが、
  **相手が D3D11 なので直接は噛み合わない**
- `PlatformWindow::gpu_context_full` は既に Windows 対応済みで、今回
  `PlatformWindow::gpu_device_lost`、`Window::gpu_device_lost`、surface の Windows
  cfg も揃えた
- **`gpui_wgpu` は Windows では DX12 を選ぶ**
  （`wgpu_context.rs:213-215`: 非 Windows は `VULKAN | GL`、Windows は `DX12`）。
  Ravel も `Backends::PRIMARY`（`VULKAN | METAL | DX12 | BROWSER_WEBGPU`）から
  Windows では DX12 を選ぶので、**wgpu feature を有効にすれば両者は同じ
  D3D12 に揃う**
- **wgpu-hal 29 に D3D11 バックエンドは無い**（`dx12` / `vulkan` / `gles` /
  `metal` のみ）。したがって **Ravel 側に D3D11 の口を生やすことはできない** —
  取り出す先の実装が存在しない

したがって採用した道は (1):

- **(1) `gpui_windows` の `wgpu` feature を使う（採用）。** Ravel の
  `gpui_platform` が Windows でこの feature を有効にし、フォークの
  `gpu_context_full` / `gpu_device_lost` / surface 経路が `ZC-5` / `ZC-8` に
  乗る。**両者が同じ D3D12 デバイスになる**ので interop 自体は要らない。
  既定の D3D11 レンダラから切り替わるため、Windows の描画品質・性能・安定性は
  実機で確認する
- **(2) D3D12 → D3D11 の共有ハンドル。** 向きに注意 — Ravel（D3D12）が作った
  リソースを GPUI（D3D11）が開く形になる。逆は成立しない（上記のとおり
  Ravel に D3D11 は無い）。定石は
  `CreateSharedHandle` → `ID3D11Device5::OpenSharedResource1` で、
  同期も `D3D12_FENCE_FLAG_SHARED` のフェンスを跨がせる。
  **障害は wgpu 側**: `dx12` バックエンドはテクスチャを
  `D3D12_HEAP_FLAG_NONE` で作る（`wgpu-hal/src/dx12/device.rs:102`）ので、
  **共有可能なリソースにならない**。`texture_from_raw` は `pub unsafe` なので
  共有テクスチャだけ自前で `CreateCommittedResource` する逃げ道はあるが、
  **プールの外にテクスチャができる**ので `ZC-4` が解いた寿命問題を別系統で
  もう一度解くことになる

**(2) は不採用。** (1) は既にコード配線が成立しており、(2) の共有フラグ欠如・
跨ぎフェンス・プール外資源を導入する必要がない。

**実機で確認した（2026-08-12）。** Windows のコンパイルはローカル環境に
SDK / linker が無いので `windows-latest` の CI が担い、描画は RTX 3080 の実機で
確認した。ここで**色が反転していた** — Ravel の `display_transform.wgsl` は
`Rgba8Unorm` テクスチャに BGRA バイト順で書く（CPU 経路が UI ツールキットの
BGRA 画像へ直接流し込むため）が、macOS の `rgba_surface_fragment` にある
`.bgra` 補正が `gpui_wgpu` の `fs_surface` に無かった。フォーク側で揃えて解消。
**Linux も同じ経路なので同じ欠陥を踏むはずだった**（実機確認より先に見つかった
形）。

**完了条件**

- Windows でリードバックが 0 回 — **実機で確認済み**
- (1) を採る判断と、(2) を採らない根拠が記録されている
- 既定レンダラ変更の影響（描画品質・性能・安定性）は実機で確認済み — UI に問題なし
- `ZC-5` が置いた「テクスチャの名指し方だけが分岐する」形を壊さない

### ZC-6 文書更新（`HIGH-09` は現在地を書き直す）

> **`HIGH-09` はこの単位では閉じない。** 個票の症状は「毎フレームの
> GPU→CPU→GPU 往復」であり、Linux / Windows は配線と経路の実装が完了したが、
> 実機確認が未了。
> `issues/README.md` は open な findings の索引なので、**まだそこに居るのが
> 正しい**。
>
> この単位がやるのは**現在地を正確に書くこと**で、閉じることではない。
> 個票の冒頭に「macOS は `ZC-2`〜`ZC-4` で解決、Linux / Windows は
> `ZC-7` / `ZC-8` 実装済み・実機未確認」と**プラットフォーム別の状態表**を置く。
> **クローズは実機確認が済んでから**行う。
>
> （当初この節は「`ZC-6` で閉じる、ただし Windows は残課題と明記」と書いて
> いたが、**「症状がすべて解決してから閉じる」と両立しない**。矛盾したまま
> 運用すると、次に読む人がどちらに従うか分からなくなる。）

- **`HIGH-09` は `issues/high/` に残す。** 個票をプラットフォーム別の現在地へ
  書き換え、`ZC-7` / `ZC-8` を引受先として名指しする
- `M3-responsiveness/gpu-compositing.md` の `GPUCOMP-11`、`architecture.md` の
  「デバイス共有との関係」、`M8-platform/gpu-backend.md` の非対象節
- `docs/dev/perf-baseline.md` に往復除去後の実測
- **`MED-GPU-07` を前提として引用している古い記述を全部落とす**
  （`HIGH-09` の個票、`M3-responsiveness/gpu-compositing.md`）

## 非対象

- **`gpui_macos` の Metal レンダラを wgpu へ書き換えること。** 上流追従の
  コストが恒久化する。同じ `MTLDevice` の上で interop する
- **アトラス churn の解消**（`HIGH-09` が挙げたもう 1 つの症状）。カスタム要素で描けば
  アトラスを経由しなくなる見込みだが、**それは結果であって目標ではない**。
  `ZC-1` の測定で切り分ける
- **非同期リードバック**（`GPUCOMP-10`）。`GPUBK-6` の測定で不要と判断済みで、
  往復そのものを消すこの計画とは排他
- **表示変換**（`CM-7` で GPU へ移った）と**カラーマネジメント**（`CM-9`）

## 検証

- GPU テストは**アダプタが必要**。`CM-7` と同じく、アダプタ無しでは skip される
  ことを前提に、**実機で通す手順を文書に明記する**
- **リードバック回数**が主要な観測量（`GPUCOMP-7` の計数）。時間ではなく回数を
  pin する — 時間は負荷で動くが回数は動かない
- 性能を主張するときは交互測定で比を出し、測定条件を併記する
