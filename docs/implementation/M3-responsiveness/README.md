# M3: 応答性・基盤配線

状態: 進行中。吸収するフェーズ: フェーズ C / C2 / C3 / C4。UI の応答性、GPU 合成、キャッシュ、設定画面、書き出し、ドッキング、式言語。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M3-responsiveness/settings-screen.md`](settings-screen.md)
- [`M3-responsiveness/cache.md`](cache.md)
- [`M3-responsiveness/gpu-compositing.md`](gpu-compositing.md)

## 応答性 第3段（`roadmap.md` フェーズ C3）

`responsiveness-stage3-plan.md`。3 クラスタ、14 単位。クラスタ内は依存順、
クラスタ間は独立。

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| RESP3-1 | 隣接インデックスと `ptr_eq` キャッシュ（HIGH-01） | — | — | ✅ | #395 |
| RESP3-2 | レイヤー単位の `ptr_eq` 短絡と親インデックス（HIGH-02） | — | — | ✅ | #395 |
| RESP3-3 | パスのインターンと `Copy` な内部キー（MED-CORE-01） | — | RESP3-1 | ✅ | #395 |
| RESP3-4 | `attribute_transfer` の空間分割と近傍打ち切り（MED-CORE-05） | — | — | ✅ | #395 |
| RESP3-5 | sync 呼び出し回数の計装（MED-UI-06 のゲート） | — | — | ✅ | #397 |
| RESP3-6 | `Params` ヒントでコンパイル済みチェーンを保持（MED-UI-01） | — | — | ✅ | #397 |
| RESP3-7 | Properties の refresh 重複排除と非表示スキップ（MED-UI-02） | — | RESP3-5 | ✅ | #397 |
| RESP3-8 | Timeline の垂直カリング（MED-UI-03） | — | — | ✅ | #397 |
| RESP3-9 | Timeline の revision ゲート（MED-UI-04） | — | RESP3-5 | ✅ | #397 |
| RESP3-10 | Outliner / MediaBin の revision ゲート（MED-UI-05） | — | RESP3-5 | ✅ | #397 |
| RESP3-11 | グローバル駆動 sync の epoch 記録（MED-UI-06） | — | RESP3-9, RESP3-10 | ✅ | #397 |
| RESP3-12 | rasterize ゴールデンの GPU / CPU 一致テスト化（MED-GPU-04 のゲート） | — | — | ✅ | #396 |
| RESP3-13 | `finalize` の GPU ラスタライズと CPU 経路の bbox 限定（MED-GPU-04） | — | RESP3-12 | ✅ | #396 |
| RESP3-14 | `ensure_gpu` のフレーム内メモ化（MED-GPU-05） | — | — | ✅ | #396 |

`HIGH-17`（sws スケーラの毎フレーム再生成）は C3 のメディアデコード
クラスタだったが closed 済みで、単位を持たない。

**14 単位すべてマージ済みだが `RESP3-7` は完了条件を満たしていない** —
「パネル非表示のとき `refresh_values` を走らせない」が未達（タブの可視性が
パネルへ届かず、`ravel-dock` の配線が要る）。同じ理由でフェーズ C3 は
`進行中` のままで、`MED-UI-02` も未解決に残っている
（詳細は `roadmap.md` フェーズ C3 の `実施結果`）。`MED-UI-05` は
MediaBin 側を #400 で片付けて closed になった。

## パネル可視性（フェーズ C3 の残り）

`panel-visibility-plan.md`。裏のタブのパネルが払っている更新を止め、表に
戻ったときに取り返す。**`VIS-4` がフェーズ C3 を閉じる。**

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| VIS-1 | `VisiblePanels` Global と `WindowHost` からの維持（挙動不変。#409） | — | — | ✅ | — |
| VIS-2 | 可視性ゲートの共有ヘルパと Properties への適用（MED-UI-02） | — | VIS-1 | ✅ | #461 |
| VIS-3 | Timeline / Outliner / MediaBin / NodeEditor への適用 | — | VIS-2 | ✅ | #461 |
| VIS-4 | 仕様・実装状況・測定手順の文書、フェーズ C3 を閉じる | — | VIS-3 | ✅ | #461 |

## GPU 合成パイプライン（`issues/README.md` 第2段）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| GPUCOMP-1 | `perf_baseline` に N レイヤーのシェル合成シナリオを追加 | — | — | ✅ | #197 |
| GPUCOMP-2 | `comp.opacity` の GPU 版 | — | GPUCOMP-1 | ✅ | #198 |
| GPUCOMP-3 | `comp.transform` の GPU 版 + アルファ規約・タップ境界の是正 | — | GPUCOMP-2 | ✅ | #198 |
| GPUCOMP-4 | `blur.wgsl` のアルファ規約統一（MED-GPU-02 の残り） | — | GPUCOMP-3 | ✅ | #198 |
| GPUCOMP-5 | `comp.merge.*`（5モード）の GPU 版 | — | GPUCOMP-3 | ✅ | #199 |
| GPUCOMP-6 | `comp.merge.adjustment` の GPU 版 | — | GPUCOMP-5 | ✅ | #199 |
| GPUCOMP-7 | リードバック回数と CPU/GPU 一致の回帰テスト | — | GPUCOMP-6 | ✅ | — |
| GPUCOMP-8 | リードバック実装の改善（HIGH-04） | — | GPUBK-6（#282）が回収 | ✅ | — |
| GPUCOMP-9 | f32→BGRA 変換を評価ワーカーへ（HIGH-08。HIGH-09 は一部） | — | — | ✅ | #284 |
| GPUCOMP-10 | 非同期リードバック（GPUBK-6 の測定で不要と判断） | — | — | ❌ | — |
| GPUCOMP-11 | ゼロコピー表示（**引受先は `zero-copy-viewer-plan.md` の `ZC-*`**） | — | GPUCOMP-9 ✅ | → | — |

GPUCOMP-1（#197）で測定の土台が入り、readback が **N 回 / 完成評価**であることを
実測で確認した。10 レイヤー再生形では `comp.transform` が `evaluate` の 78% で、
その内訳は readback 約 2.2 ms + CPU per-pixel ループ約 1.1 ms（評価1回・1レイヤーあたり）。
数字は `docs/dev/perf-baseline.md`「GPU シェル合成チェーン baseline」。

GPUCOMP-2 / 3 / 4 で transform / opacity が GPU 経路に移り、`comp.transform` は
3.32 ms/回 → 0.067 ms/回、`evaluate` 合計は −14%。ただし **readback の回数は
10 / 完成評価のまま**で、発生位置が transform から merge の `ensure_cpu` に移っただけだった。
数字は `docs/dev/perf-baseline.md`「GPU シェル transform / opacity 投入後」。

GPUCOMP-5 / 6 で merge も GPU 化し、**シェルチェーン由来の readback が 0 になった**
（10 レイヤー再生形で 10 → 0、`evaluate` 合計 −94%、`comp.merge.*` は 1.7〜5.3 ms/回 →
0.02〜0.05 ms/回）。残る1回はアプリ側 `GpuEvalHooks::finalize` の表示用で、
「完成評価あたり 1」の pin は GPUCOMP-7 で入れる。
数字は `docs/dev/perf-baseline.md`「GPU シェル merge 投入後」。

**`GPUCOMP-11` の現在地（2026-08-10 に整理）。** 元の単位は 2 つを抱えていた。

- **`VIEWER_MAX_DIM` の引き上げ** — **`VRES-1`（✅ #300）が回収済み。**
  定数そのものを撤去し、係数モデル（`ViewerResolution`）に置き換えた。
  判断の根拠は `GPUBK-9` の計測（`docs/dev/perf-baseline.md`、「常時フル解像度は
  目標に置かない」）で、そこから `M5-ux/viewer-preview-resolution.md` が
  生まれている。**`VIEWER_MAX_DIM` という識別子はコードに存在しない**ので、
  文書で見かけたら過去の計測記録としてだけ読むこと
- **ゼロコピー表示** — **判断は `GPUBK-9`（✅ #296）で済んでいるが、実装の
  引受先が無い。** `M8-platform/gpu-backend.md` の非対象節が「ゼロコピー表示の実装。
  `GPUBK-9` で判断し、必要なら別計画」と書いており、その別計画はまだ無い。
  `HIGH-09` の残りはこれ

`CM-3` の表示変換が rayon と境界表で 10.1× 速くなった（#363）ので、
**往復のうち CPU 変換が占めていた分は既に消えている。** ゼロコピー化の
判断はこの数字で測り直すこと。

## ゼロコピー Viewer 表示（HIGH-09 の残り）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| ZC-1 | 往復の内訳を `CM-7` 後の姿で測り直す（**判断ゲート**） | — | — | ✅ | #373 |
| ZC-2 | gpui-ce に Metal デバイス / キューの取得口を足す | — | ZC-1 ✅ | ✅ | #382 |
| ZC-3 | 出力テクスチャを GPUI のカスタム要素で描く（マージ時点では既定オフ） | — | ZC-2 ✅ | ✅ | #384 |
| ZC-4 | 同期と寿命（フレーム跨ぎの取り違えを防ぐ。**既定オフを外した**） | — | ZC-3 ✅ | ✅ | #386 |
| ZC-5 | Linux の経路（描画側のみ。**配線は ZC-8**） | — | ZC-3 ✅ | ✅ | #388 |
| ZC-6 | 文書更新（`HIGH-09` の現在地。**クローズは ZC-7/8 の後**） | — | ZC-4 ✅, ZC-5 ✅ | ✅ | #389 |
| ZC-7 | Windows の経路（実機あり。**確認は push して手動**） | — | ZC-5 ✅ | ✅ | #391 |
| ZC-8 | 起動時に GPUI のデバイスを採用する（`REQ-GPU-001` の配線） | — | ZC-5 ✅ | ✅ | #391 |

`CM-7`（#367）が表示変換を GPU へ移し、CPU の per-pixel 処理が経路から消えた。
**`ZC-1`（#373）が内訳を測り、ゲートは開いた。** リードバックと CPU 側の
包みだけで、しきい値（60 fps 予算 16.7 ms の 5% = 0.835 ms）を**全 18 セルが
超える** — 1080p Quarter で 1.88 倍、4K Full で 3.95〜4.64 倍
（`docs/dev/perf-baseline.md`）。GPUI のアップロードとアトラス churn は gpui-ce の
内部にありウィンドウ無しには測れないが、消える側にしか効かないので判断は
変わらない。凍結条件は成立せず、`ZC-2` 以降へ進む。`MED-GPU-07` は前提では
ない（解決済み）。障害は GPUI 側で、macOS の gpui が wgpu ではなく Metal
ネイティブであること。

**`ZC-2`（#382）が macOS 側の障害を取り除いた。** フォークの
`Window::native_gpu_handles()` がレンダラの `MTLDevice` / `MTLCommandQueue` を
返し、`interop::context_from_native` が**同じネイティブデバイスを持つ wgpu
アダプタを列挙から照合して** `GpuContext` を立てる（wgpu 29 の公開 API には
既存 `MTLDevice` からアダプタを作る道が無いため）。ただし GPUI は低消費電力を、
Ravel は HighPerformance を優先するので、**複数 GPU の Mac では照合が失敗して
`None` になる** — `ZC-3` はその場合に CPU 経路へ落とす必要がある。

**`ZC-3`（#384）が経路を通した。ただし既定はオフ。** フォークの surface 経路は
macOS では NV12 動画専用だったので、RGBA テクスチャの腕とシェーダを足した
（`ZC-2` で終わらず、この単位にもフォークパッチが要った — 計画書はそれを
書いていない。`ZC-6` で直す）。止めているのは能力ではなく**寿命**で、
リースの解放が GPUI のコマンドバッファ完了を待たない。独立レビューと
CodeRabbit が別々に同じ欠陥を挙げたため、`workspace.rs` の既定を `false` に
固定してマージした。デバイス照合は `capability` としてログに残る。
したがって**「実行中のアプリでリードバックが 0」は `ZC-4` へ繰り越し**
（ワーカー側は `crates/ravel-nodes/tests/display_surface.rs` が証明済み）。
`ZC-4` はその既定を外すところまでを担う。

**`ZC-4`（#386）が寿命を閉じ、既定を外した。** フォークの
`SurfaceSource::Texture` が完了コールバック（`Arc<dyn Fn()>`）を運び、
`gpui_macos` の 3 つの draw 経路すべてで Metal の `add_completed_handler` に
登録される。Ravel 側は `GpuFrameBuffer::completion_signal()` が**フレームの
クローンを捕獲した**コールバックを返すので、GPUI がコマンドバッファを
retire してブロックが解放されるまでテクスチャはプールへ戻らない。
GPUI はコールバックの中身を知らないため、上流へ出せる汎用 API の形を保っている。
あわせて `wait_for_pending()` が `ZC-3` の残した全体待ちを submission 単位へ狭めた。
**実機で 299 フレーム再生してティアリングなし**、これで「実行中のアプリで
リードバックが 0」も満たした。ただし**デバイス喪失・ウィンドウ再作成の
自動テストは無い**（headless で再現できない）。実装はフォールバックで
受けているが未検証。**クローズは `ZC-7` / `ZC-8` の後**で、`ZC-6` は現在地を書くところまで。

## キャッシュ（REQ-CORE-006）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| CACHE-1 | `FrameBuffer` の精度多相化（規約のみ。`as_f32` アクセサ + lint） | REQ-CORE-006 | — | ✅ | — |
| CACHE-2 | `CacheIdentity` の抽出と時間基準化（旧 BLUR-2、HIGH-03） | REQ-CORE-006 | — | ✅ | — |
| CACHE-3 | `CacheBudget` と退避（MED-CORE-06 / 07） | REQ-CORE-006 | CACHE-1, CACHE-2 | ✅ | #230 |
| CACHE-4 | スコープ無効化の粒度修正（MED-CORE-02） | REQ-CORE-006 | CACHE-2 | ✅ | #227 |
| CACHE-5 | フレームキャッシュ層（comp 単位の無効化） | REQ-CORE-006 | CACHE-3 ✅, GPUCOMP-7 ✅ | ✅ | #366 |
| CACHE-6 | Timeline のキャッシュ帯と `cache_stats` | REQ-CORE-006 | CACHE-5 ✅ | ✅ | #366 |
| CACHE-7 | 無効化を時間範囲に絞る | REQ-CORE-006 | CACHE-5 ✅ | ✅ | #370 |
| CACHE-8 | 共有デコードフレームキャッシュ（HIGH-16 / MED-MED-02） | REQ-CORE-006 | CACHE-3 ✅ | ✅ | #368 |
| CACHE-9 | 先読み（投機充填。中断可能） | REQ-CORE-006 | CACHE-5 ✅ | ✅ | #370 |
| CACHE-10 | 文書更新 | REQ-CORE-006 | CACHE-7 ✅ | ✅ | #370 |
| CACHE-Y | per-pixel ループの format 汎用化（実測後。他は依存しない） | REQ-CORE-006 | CACHE-1 | ❓ | — |
| CACHE-11 | ディスク層（測定ゲート） | REQ-CORE-006 | CACHE-5 ✅ | ❓ | — |

CACHE-1 は `3D-1a` / `3D-1b` と同じ理由で早いほど安い（`FX-1`〜`FX-4` が
per-pixel ループを増やす前に規約を確定させる）。`FrameBuffer` は
`Serialize` を持たないので**永続化フォーマットの移行は無い**。

CACHE-2 は済み。有効判定は `TimeKey`（1/4096 フレーム）と `Precision` を軸に
持つ `CacheIdentity` になり、旧 BLUR-2・MED-CORE-03・HIGH-03 を回収した。
BLUR-3〜5 のゲートは開いた。

CACHE-3 / 4 も済み（#230 / #227）。評価キャッシュは `CacheBudget` の下で
バイト会計され LRU で退避される（MED-CORE-06）。`register()` の全走査は
`NodeId → paths` の逆引き索引で消え、スコープ状態も prune される
（MED-CORE-07）。バインディング差し替え時の無効化は到達集合に絞られた
（MED-CORE-02）。**`settings.toml` の `[cache]` は走行中の予算へ届く**
（`SET-8` / #374。VRAM・RAM の上限と sim 予約率、置き場。ディスク層だけは
課金経路が無いので `CACHE-11` 待ち）。ただし `ravel-cli` は今も既定から
予算を作るので、ヘッドレスレンダーは `[cache]` を無視したまま。

## 設定画面と設定の適用（REQ-PROJ-004）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SET-1 | 設定の適用経路と言語（UI なし。MED-APP-10 の中核） | REQ-PROJ-004 | — | ✅ | #276 |
| SET-2 | 設定ダイアログの骨組み（`gpui_component::setting::Settings`） | REQ-PROJ-004 | — | ✅ | #275 |
| SET-3 | 外観（テーマモード / テーマ選択） | REQ-PROJ-004 | — | ✅ | #278 |
| SET-4 | 言語の切り替え UI | REQ-PROJ-004 | — | ✅ | #278 |
| SET-5 | キーバインドのユーザー上書きと一覧（LOW-APP-15） | REQ-PROJ-004 | — | ✅ | #277 |
| SET-6 | プロジェクト設定画面（既定フレームレート） | REQ-PROJ-004 | — | ✅ | #279 |
| SET-7 | 文書更新 | REQ-PROJ-004 | — | ✅ | #279 |
| SET-8 | キャッシュ設定（ディスク層は `CACHE-11` 待ちで据え置き） | REQ-PROJ-004 | CACHE-3 ✅ | ✅ | #374 |
| SET-9 | 自動保存（間隔 / 無効化） | REQ-PROJ-004 | REQ-PROJ-002 のタイマー実装 | ❓ | — |
| SET-10 | プロキシ設定 | REQ-PROJ-004 | プロキシ生成の実装 | ❓ | — |
| SET-11 | カラー設定（OCIO） | REQ-PROJ-004 | カラー管理の実装 | ❓ | — |
| SET-12 | キーバインドの割り当て編集 | REQ-PROJ-004 | SET-5（別計画に切り出す判断もあり） | ❓ | — |
| SET-13 | 設定の import / export | REQ-PROJ-004 | 項目が揃ってから | ❓ | — |
| SET-14 | UI スケーリング | REQ-PROJ-004 | 調査（パネルが `Theme.font_size` を尊重しているか） | ❓ | — |
| SET-15 | 色覚多様性テーマ / アニメーション削減 | REQ-PROJ-004 | テーマ資産の追加とアニメーション箇所の棚卸し | ❓ | — |
| SET-16 | 停止位置と起動時コンポの設定を設定画面へ出す | REQ-PROJ-004 | UX-11 ✅ #352 | ✅ | #361 |

**「出す項目 = 実際に効く項目」が規約**なので、SET-9 以降は前提機能の
マージ後に着手する（`M3-responsiveness/settings-screen.md`）。同じ規約により、`SET-8` は
キャッシュ設定のうち**効く 4 項目だけ**を出し、ディスク層は据え置いた。

**`SET-1`〜`SET-7` は済み**（#276 / #275 / #278 / #277 / #279）。**環境設定から
言語と外観を、プロジェクト設定から既定フレームレートを切り替えられ、その場で
反映される** — `ja.toml`（235 キー）が製品内から到達可能になり、`MED-APP-10` の
中核が消えた。起動時に `default → global → project` が解決されて `AppSettings`
Global に載り、層ごとに独立した書き込み API（失敗は通知）がある。テーマは名前で
レジストリのエントリを渡すのでホットリロードが効き、無効な名前は同梱テーマへ
フォールバックする。キーバインドは `<config>/ravel/keybindings.toml` が既定へ
重なり（壊れた行はその行だけ捨てる）、環境設定に読み取り専用の一覧が出る
（`LOW-APP-15` 解決）。「既定に戻す」はどの項目でもその層の値を消す（既定値を
書き戻さない）。既定フレームレートは**アクティブなコンポジションがあるとその書式が
勝つ**ので、開いている状態では観測できない（意図。`SET-6`）。

**`SET-8` も済み**（#374）。キャッシュの VRAM / RAM 上限、sim 予約率、置き場が
環境設定に出て、`SharedCacheBudget::reconfigure` で走行中の予算へ届く。
設定ファイルに直接書かれた範囲外の値と相対パスも同じ規則で弾かれる。

残るのは**ゲート付きの `SET-9`〜`SET-15` の 7 件**だけで、前提機能が入るまで
着手しない。`user` 層も未実装のまま（マシン固有 / CLI 上書き用の枠）。
**`MED-APP-10` 自体はまだ閉じない** — `auto_save` / proxy / color が依然未配線で、
`SET-9`〜`SET-11` が残っている
（`SET-8`。`CacheBudget` 自体は `CACHE-3` で入っている）。

## ノードの発見性と説明

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| DISC-1 | ノードのロケールキー化（label / description / params、40 テンプレート） | — | — | ✅ | #251 |
| DISC-2 | ホバー Popover（説明・ポート・パラメータ現在値） | — | DISC-1 | ✅ | #252 |
| DISC-3 | ノード検索パレット（Tab / ダブルクリック、型フィルタ） | — | DISC-1 | ✅ | #253 |
| DISC-4 | 文書 | — | DISC-1〜3, DISC-5 | ✅ | #254 |
| DISC-5 | ノードアイコン（`for_node_type`、カテゴリ既定フォールバック、ヘッダ描画） | — | — | ✅ | #250 |

DISC-1 は `LOW-APP-11`（ハードコード英語）のうちノード名・説明・パラメータ名の
層だけを回収する。コア層はロケールを知らないまま（キー解決は UI 側）。
DISC-5 も同じ向きで、アイコンの対応表は UI 側に置き `NodeTemplate` は
アイコンを持たない。

## 書き出しと CLI（REQ-RENDER-001 / REQ-RENDER-005）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| EXPORT-0 | 永続化を GUI 非依存クレートへ抽出（`crates/ravel-project`） | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #299 |
| EXPORT-1 | エンコーダ抽象と実行時列挙 | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #313 |
| EXPORT-2 | レンダーワーカーとキュー | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #314 |
| EXPORT-3 | **CLI（`ravel-cli render`、別バイナリ）** | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #325 |
| EXPORT-4 | 音声のミックスダウンと多重化 | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #328 |
| EXPORT-5 | 書き出し UI | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #332 |
| EXPORT-6 | 文書更新 | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #335 |
| EXPORT-7 | CLI の対話モード | REQ-RENDER-001 / REQ-RENDER-005 | — | ✅ | #330 |

## 式言語（REQ-CORE-014 / REQ-CORE-015）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| EXPR-1 | 式言語コア（字句・AST・定数畳み込み・依存抽出） | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #312 |
| EXPR-2 | パラメータ式の配線（`ChannelSource::Expression`） | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #316 |
| EXPR-3 | キャッシュキーと dirty 伝播への統合 | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #316 |
| EXPR-4 | Properties の式入力 UI | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #320 |
| EXPR-5 | フィールド式（`field.expression`） | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #316 |
| EXPR-6 | 属性アクセス（`@attr` 相当） | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #320 |
| EXPR-7 | 文書更新 | REQ-CORE-014 / REQ-CORE-015 | — | ✅ | #320 |

## フリードッキング（旧: パネル配置 #181 を吸収）

`M5-ux/panel-placement.md` の PANEL-1〜3 は未着手のまま
`free-pane-docking-plan.md` に supersede。View トグルの解消（#181）は
DOCK-2 が担う。

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| DOCK-1 | レイアウトモデル v2（タブ・インスタンス ID・N 窓ツリー） | — | — | ✅ | — |
| DOCK-2 | シェル統合と既定スロット挿入（#181 の解消） | — | DOCK-1 | ✅ | — |
| DOCK-3 | ravel-dock クレート骨格（静的描画 + gallery） | — | DOCK-1 | ✅ | — |
| DOCK-4 | ravel-dock 対話（D&D・エリアメニュー） | — | DOCK-3 | ✅ | — |
| DOCK-5 | gpui-ce-ravel フォークパッチ（`set_always_on_top` 等） | — | — | ✅ | — |
| DOCK-6 | マルチウィンドウホスト（全窓同型、MED-APP-01 解消） | — | DOCK-3, DOCK-5 | ✅ | — |
| DOCK-7 | TitleBar 共通化と AlwaysOnTop ピン | — | DOCK-6 | ✅ | — |
| DOCK-8 | カットオーバー（旧 dock 削除、LOW-APP-17 解消） | — | DOCK-2, DOCK-4, DOCK-6, DOCK-7 | ✅ | — |
| DOCK-9 | 永続化とカスタムワークスペース（LOW-APP-14 解消） | — | DOCK-8 | ✅ | — |
| DOCK-10 | 実機確認と文書更新 | — | DOCK-9 | ✅ | — |

## 画像インスタンス（FrameBuffer の複製）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| IMG-1 | `SceneContent::Image` の退場（挙動不変。REQ-3D-001 本文の修正を含む）（#309） | — | — | ✅ | — |
| IMG-2 | `InstanceSource` への一般化（`ravel-core`、挙動不変）（#418） | — | — | ✅ | — |
| IMG-3 | `geometry.from_image` ノード（FrameBuffer → Geometry）（#418） | — | IMG-2 | ✅ | — |
| IMG-4 | `rasterize` のテクスチャ経路（CPU 参照）（#426） | — | IMG-2, IMG-3 | ✅ | — |
| IMG-5 | `rasterize` のテクスチャ経路（GPU）（#430） | — | IMG-4 | ✅ | — |
| IMG-6 | レジストリ / ロケール / 文書（#430） | — | IMG-1〜5 | ✅ | — |

**`IMG-1` だけ先に入れる。** `scene.render`（`3D-4`）が未着手で
`SceneContent::Image` / `FlatContent::Image` の消費者がテスト以外ゼロなので、
今なら挙動不変で畳める。`3D-4` / `3D-5` / `3D-7` が両方の上に積んでから
消すと跳ね上がる（`roadmap.md` の基準 3）。

**`IMG-2` 以降はフェーズ C4 の後**（決定 9）だった。ゲートは「書き出しが
開くまで他の投資が回収されない」という基準 0 の判断であって、先行単位の
完了ではない（`IMG-2` に `IMG-1` への技術的な依存は無い）。
**フェーズ C4 が完了した（2026-08-13）のでこの順序ゲートは解け、`IMG-2` は
着手可能になった。** `IMG-3` 以降は `IMG-2` への技術的な依存が残るので
依存待ちのまま。

`GPU-5` は「`instance_sources` は CPU 側メタデータのまま」を前提にしており、
テクスチャハンドルはその前提に収まらない。`CACHE-3` は画像を抱えた
`Geometry` を VRAM 層に計上する必要がある。どちらも
`M3-responsiveness/image-instancing.md` の「未解決の依存」に書いてある。

## 完了した計画

単位は上の表にある。計画書:

- [`zero-copy-viewer.md`](zero-copy-viewer.md)
- [`render-export.md`](render-export.md)
- [`free-pane-docking.md`](free-pane-docking.md)
- [`image-instancing.md`](image-instancing.md)
- [`panel-visibility.md`](panel-visibility.md)
- [`responsiveness-stage3.md`](responsiveness-stage3.md)
- [`expression-language.md`](expression-language.md)
- [`node-discoverability.md`](node-discoverability.md)
