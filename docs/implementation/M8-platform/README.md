# M8: プラットフォーム

状態: 進行中。吸収するフェーズ: フェーズ H / I。GPU バックエンド、プラグイン、OFX、GPUI Kit 移行、AI アシスタント / MCP、CI キャッシュ。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M8-platform/gpu-backend.md`](gpu-backend.md)
- [`M8-platform/plugin-system.md`](plugin-system.md)
- [`M8-platform/ofx-host.md`](ofx-host.md)
- [`M8-platform/gpui-kit-migration.md`](gpui-kit-migration.md)
- [`M8-platform/gpu-resident-geometry.md`](gpu-resident-geometry.md)
- [`M8-platform/ai-assistant-mcp.md`](ai-assistant-mcp.md)
- [`M8-platform/ci-cache.md`](ci-cache.md)

## GPUI Kit 移行（gpui-ce → gpui-pre、gpui-base の採用）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| KIT-0 | **ゲート**: 上流 API の前送りと残差の測定（Ravel は触らない）。`gpui-component` の残差 38 個のうち **B（構造的な差）が 0** | — | — | ✅ | — |
| KIT-0b | `simulate_next_frame` と `ArenaClearNeeded::clear(cx)` を前送りして `gpui-base` のテストを 761/764 pass に（残り 3 本は上流のバグ） | — | KIT-0 | ✅ | — |
| KIT-1 | Ravel の土台差し替え（PR #525。palette 追随 78 箇所、`.flex_grow_1()` 37 箇所。`Table` → `DataTable` は既に済んでいた） | — | KIT-0b ✅ | ✅ | — |
| KIT-2 | gpui-component フォークの棚卸し（**上流 PR は範囲外** — 2026-09-08 の決定） | — | KIT-1 ✅ | 🟡 | — |
| KIT-3 | 最初の Ravel コンポーネントを `gpui-base` で作り、作り方を `docs/dev/` に残す（`UIX-4` が実質これ） | — | KIT-1 ✅ | ✅ | #682 |
| KIT-4 | `ravel-dock`（2191 行）と `gpui-base` の `dock`（13251 行）の比較（判断の単位） | — | KIT-1 ✅ | 🟡 | — |
| KIT-6 | 借りられる primitive の採否を 1 つずつ決める（`focus_trap` / `virtual_list` / `undo_history` / `tree` ほか） | — | KIT-1 ✅ | 🟡 | — |
| KIT-5 | 文書更新（`architecture.md` のフォーク方針、`gpui-ui-guide.md`） | — | KIT-1 ✅ | ⬜ | — |

**`KIT-0` / `KIT-0b` は済み。判断は GO**（2026-09-07）。上流 API を
`gpui-ce-ravel` へ前送りしたうえで測ると、`gpui-component` の残差は **38 個で
B（gpui-ce の分岐が構造的に効いている箇所）が 0**。残りは上流の後付けと
proc-macro のクレート名ハードコードだけだった。**gpui-pre への移行は
フォールバック**として生かす。

`KIT-0b` で前送りの正しさも検証できた: `gpui-base` のテストは **116 エラー → 0、
761/764 pass**。落ちる 3 本は `Duration::mul_f32` の f32 往復による
`gpui-kit` 0.6.0 の既存バグで、**上流構成（gpui-pre）でも同じように落ちる**。
`clear(cx)` は B ではなく **A**（引数追加）で、gpui-ce 側の対応は呼び出し
7 箇所に `cx` を渡すだけだった。フォークは
`452d028da08d85058ceb95cb262bd9ad14f1f698`。

## CI キャッシュ

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| CICACHE-1 | sccache を導入し `target/` のアーカイブを外す | — | — | ✅ | #334 |
| CICACHE-2 | 効果の計測と設定の詰め（cold/warm 実測、R2 見積もり、`line-tables-only`） | — | CICACHE-1 ✅ | ✅ | #339 |
| CICACHE-3 | sccache を kache に置き換える（PR 上で計測し、勝ったときだけ） | — | CICACHE-2 ✅ | ✅ | #648 |
| CICACHE-4 | `D:` が ReFS になった後の Windows 再計測（runner image の切り替え 2026-11-30 待ち） | — | CICACHE-3 ✅ | ❓ | — |

## プラグインシステム（REQ-PLUGIN-002 / REQ-PLUGIN-004）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PLUG-1 | `ProcessorRegistry` と組み込みの移設 | REQ-PLUGIN-002 / REQ-PLUGIN-004 | — | ✅ | #668 |
| PLUG-2 | manifest 形式とスキャン・ロード | REQ-PLUGIN-002 / REQ-PLUGIN-004 | PLUG-1, EXPO-1 ✅ | 🟡 | — |
| PLUG-3 | WGSL シェーダノード | REQ-PLUGIN-002 / REQ-PLUGIN-004 | PLUG-2, GPUBK-1 | ⬜ | — |
| PLUG-4 | プラグインマネージャ UI | REQ-PLUGIN-002 / REQ-PLUGIN-004 | PLUG-3 | ⬜ | — |
| PLUG-5 | WASM ジオメトリノード | REQ-PLUGIN-002 / REQ-PLUGIN-004 | PLUG-2 | ⬜ | — |
| PLUG-6 | 文書更新 | REQ-PLUGIN-002 / REQ-PLUGIN-004 | PLUG-4 | ⬜ | — |

## AI アシスタントと MCP（REQ-PLUGIN-007）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| AI-1 | `ravel-cli mcp`（stdio）: 列挙・検査・書き出し | REQ-PLUGIN-007 | — | ✅ | #617 |
| AI-2a | 編集操作の層の骨格（`ravel-core::edit`）とコンポジション・レイヤーの操作。計画: `M8-platform/edit-operations.md` | REQ-PLUGIN-007 | — | ✅ | #613 |
| AI-2b | 編集操作: ノードの追加・削除・接続（`M8-platform/edit-operations.md`） | REQ-PLUGIN-007 | AI-2a | ✅ | #614 |
| AI-2c | 編集操作: パラメータ設定と書き込み規則の移設（`M8-platform/edit-operations.md`。`local_frame` が無いアニメ済みパラメータは `AnimatedParameter`） | REQ-PLUGIN-007 | AI-2b | ✅ | #615 |
| AI-2d | 編集操作: バッチの 1 undo 段、ホスト側の入口、保存・読み込みの検証、`docs/dev/`（`M8-platform/edit-operations.md`） | REQ-PLUGIN-007 | AI-2c | ✅ | #616 |
| AI-3 | 新規ファイルへの組み立て（頭なし。既存ファイルは書き換えない） | REQ-PLUGIN-007 | AI-1, AI-2d | ✅ | #619 |
| AI-4 | アプリのローカル接続口（既定で閉じる） | REQ-PLUGIN-007 | AI-2d | ✅ | #618 |
| AI-5 | `ravel-cli mcp --attach` と削除・上書きの確認ダイアログ | REQ-PLUGIN-007 | AI-1, AI-4 | ✅ | #622 |
| AI-6 | アプリ内アシスタントパネル（段階 2 の後に再判断） | REQ-PLUGIN-007 | AI-5 | ❓ | — |
| AI-7 | ライブ文書の読み取りとプレビュー（`inspect_document` / `render_preview` に `live: true`） | REQ-PLUGIN-007 | AI-5 | ✅ | #627 |
| AI-8 | キーフレームとレイヤーの殻の操作（`set_keyframes` / `clear_animation` / `set_layer`） | REQ-PLUGIN-007 | AI-2d | ✅ | #624 |
| AI-9 | 式の設定（`set_expression`） | REQ-PLUGIN-007 | AI-8 | ✅ | #627 |

## GPU バックエンド内製化（REQ-INFRA-009）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| GPUBK-1 | バインディング記述をバックエンド非依存に | REQ-INFRA-009 | — | ✅ | #272 |
| GPUBK-2 | 宣言的ディスパッチ API と再利用（MED-GPU-01） | REQ-INFRA-009 | — | ✅ | #274 |
| GPUBK-3 | `TextureKey` の形式・用途を自前型に | REQ-INFRA-009 | — | ✅ | #280 |
| GPUBK-5 | ラスタライズとレンダーパスの抽象 | REQ-INFRA-009 | — | ✅ | #281 |
| GPUBK-6 | リードバックとアップロードの抽象（HIGH-04。旧 GPUCOMP-8） | REQ-INFRA-009 | — | ✅ | #282 |
| GPUBK-7 | シェーダ変換経路（naga の各バックエンド出力） | REQ-INFRA-009 | — | ✅ | #283 |
| GPUBK-8 | interop 出口（OFX / HW デコード用） | REQ-INFRA-009 | — | ✅ | #287 |
| GPUBK-4 | 生ハンドルの公開を停止（façade の仕上げ） | REQ-INFRA-009 | — | ✅ | #291 |
| GPUBK-9 | デバイス共有の契約と GPUI フォーク方針（旧 GPUCOMP-11） | REQ-INFRA-009 | — | ✅ | #296 |
| GPUBK-14 | wgpu 直叩きの取り分を測る（GPUBK-10 の判断ゲート） | REQ-INFRA-009 | — | ✅ | #295 |
| GPUBK-10 | Metal バックエンド（GPUBK-14 の測定で取り分が出ず見送り） | REQ-INFRA-009 | — | ❌ | — |
| GPUBK-11 | D3D12 バックエンド（D3D12 での実測待ち。Metal の結果は横流ししない） | REQ-INFRA-009 | — | ❓ | — |
| GPUBK-12 | Vulkan バックエンド（Vulkan での実測待ち。Metal の結果は横流ししない） | REQ-INFRA-009 | — | ❓ | — |
| GPUBK-13 | 文書更新（GPUBK-14 の判定を要件・仕様へ反映） | REQ-INFRA-009 | GPUBK-14 ✅ | 🟡 | — |
| GPUBK-15 | ディスパッチを 1 コンピュートパスに畳む（149.5 µs / 評価） | REQ-INFRA-009 | GPUBK-14 ✅ | 🟡 | — |
| GPUBK-16 | ブロッキング読み戻しの 1 ms 切り上げを回収（フレームの 3〜6%） | REQ-INFRA-009 | GPUBK-14 ✅ | 🟡 | — |

## GPU デバイス喪失からの復旧（HIGH-33）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| GPULOSS-1 | `ravel-gpu` の device state（epoch + lost）と自前 wgpu device の loss callback、喪失の一度だけのユーザー通知 | — | ZC-8 ✅, GPUBK-9 ✅ | ✅ | — |
| GPULOSS-2 | epoch-aware な評価 worker の停止・再生成と cache budget 維持（PR #485） | — | GPULOSS-1 | ✅ | — |
| GPULOSS-3 | GPUI 採用 wgpu device の loss polling・再採用（Linux / FreeBSD / Windows。PR #495） | — | GPULOSS-1, GPULOSS-2 | ✅ | — |
| GPULOSS-4 | macOS は自前 device の loss で zero-copy を無効化し CPU fallback に留める（PR #493、MED-APP-40 起票） | — | GPULOSS-1, GPULOSS-2 | ✅ | — |
| GPULOSS-5 | window lifecycle、export、Viewer lease、テスト（PR #500、MED-APP-41 / MED-APP-42 起票）。**実機の device loss 確認は未実施** — Windows 実機が要る | — | GPULOSS-2, GPULOSS-3, GPULOSS-4 | ✅ | — |

**この計画は閉じた**。`HIGH-33` は**開いたまま**にしている — 復旧の実装と
自動テストは揃ったが、**実機の device loss で動くところを誰も見ていない**
（macOS には起こす手段が無く、Windows 実機が要る）。

## OFX ホスト

| 単位 | 状態 | 内容 | 依存 |
|---|---|---|---|---|---|
| OFX-0 | 前提の検証と Windows 経路の判断（測定ゲート） | — | GPUBK-8 ✅, MED-GPU-07 ✅ | 🟡 | — |
| OFX-1 | `ofx-host` の骨格と CMake ビルド、ヘッダ vendoring | — | OFX-0 | ⬜ | — |
| OFX-2 | プロセス管理と IPC 境界（クラッシュ隔離） | — | OFX-1 | ⬜ | — |
| OFX-3 | バンドルの走査・ロードと Property / Memory Suite | — | OFX-2 | ⬜ | — |
| OFX-4 | Image Effect Suite（CPU レンダー） | — | OFX-3 | ⬜ | — |
| OFX-5 | Parameter Suite と Ravel UI への表示 | — | OFX-4 | ⬜ | — |
| OFX-6a | `interop` のインポート方向（Metal / D3D12 共通の前提） | — | OFX-0 | ⬜ | — |
| OFX-6b | Metal GPU レンダー（macOS） | — | OFX-4, OFX-6a | ⬜ | — |
| OFX-7a | **CUDA GPU レンダー（Windows。準 1 級なので後回しにしない）** | — | OFX-4, OFX-6a, OFX-0 の判定 | ⬜ | — |
| OFX-7b | OpenCL GPU レンダー（**Experimental**。既定無効、外部テスター検証） | — | OFX-7a | ⬜ | — |
| OFX-8 | 未対応 Suite の `kOfxStatErrUnsupported` と縮退の可視化 | — | OFX-5 | ⬜ | — |
| OFX-9 | 文書更新（REQ-PLUGIN-001 の訂正を含む） | — | OFX-8 | ⬜ | — |

## GPU 常駐ジオメトリ

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| GPU-0 | **Phase 0 測定** → 判断は**実施** | — | — | ✅ | — |
| GPU-1 | `GpuGeometry` 型と転送 | — | — | ✅ | #638 |
| GPU-5 | **`rasterize` が常駐ジオメトリを直接読む（CPU 展開の除去）** | — | GPU-1 | 🟡 | — |
| GPU-3 | 生成ノードの GPU 化 | — | GPU-1 | 🟡 | — |
| GPU-2 | フィールドの WGSL 評価 | — | GPU-1 | ✅ | #641 |
| GPU-4 | 文書更新 | — | GPU-1〜3, GPU-5 | ⬜ | — |

**GPU-0 は測定済み（2026-07-29、`docs/dev/perf-baseline.md`「ジオメトリ評価
スケーリング baseline」）。判断は実施。** 10 万インスタンスの end-to-end が
直列 18.24 ms（予算 16.6 ms）。

**優先順が計画の想定と変わった。** 支配的なのは CPU 評価でもアップロードでも
なく、`rasterize` が毎フレーム CPU でインスタンスを展開するコスト
（10 万で 8.75 ms = CPU 側の 77%）。これを消す単位が上表の **GPU-5** で、
今回の測定で追加した。行の並びが実施順（GPU-1 → GPU-5 → GPU-3 → GPU-2）。
CPU フィールド評価は 10 万で 1.17 ms しかないので、GPU-2 が効くのは
50 万要素超。

`MOD-5` への依存は外れた（フィールドチェーンを手組みで代用して測定済み）。

## 完了した計画

単位は上の表にある。計画書:

- [`edit-operations.md`](edit-operations.md)
- [`gpu-device-loss-recovery.md`](gpu-device-loss-recovery.md)
