# アーキテクチャ・ノード設計・CI の全体見直し計画

- REQ: REQ-CORE-001, REQ-MOGRAPH-001, REQ-GPU-001, REQ-UI-001, REQ-INFRA-001
- 状態: [`README.md`](README.md) を参照
- 依存: [ADR-0003](../../adr/0003-architecture-and-node-overhaul.md)

## 問題認識

Ravel は機能追加を先行させてきた結果、4 つの領域で構造負債が臨界点に達している。

1. **開発サイクル・CI の停滞**
   - 統合テスト（`tests/*.rs`）がワークスペース全体で **66 バイナリ**（`ravel-app` 31 本、`ravel-nodes` 17 本、`ravel-cli` 5 本、`ravel-gpu` 4 本、`ravel-media` 3 本、`ravel-project` 3 本、ほか 3 本）に分裂し、巨大クレートのリンクを数十回繰り返している。
   - `.github/workflows/ci.yml` は PR ごとに `scope` + `check (macOS / Windows)` + `ffmpeg (macOS: 毎回 brew install + clippy/test 二重実行)` + `linux` の 5 ジョブを動かし、warm キャッシュでも macOS 7〜10 分・Windows 12〜13 分（cold 38 分）かかる。
   - 既存の `M9-audit-sweep` は残り 85 単位を 1 単位 1 PR・波境界で全マージ待ちにする運用であり、現行の CI 速度と噛み合わない。

2. **ノード設計の破綻と表現力不足**
   - テンプレートが `crates/ravel-core/src/registry/builtin.rs`（5,054 行）、プロセッサ登録が `crates/ravel-nodes/src/lib.rs` の巨大 `match` に分断され、1 パラメータ追加で下流 10 クレートが全再ビルドされる（`HIGH-37`）。
   - `comp.noise` / `field.noise` / `field.curl_noise` が別実装・別命名・別型で、**いずれも `evolution` が無い**。`comp.glow` に `threshold` が無く、命名（無印 vs `comp.*`）・カテゴリ（`color_correct` vs `comp.levels` 等）・型別ノード（`vec2/3/4` 系）が混乱している。詳細は [`node-redesign.md`](node-redesign.md)。

3. **コア層・アプリ層のモノリス化**
   - `ravel-core`（10.4 万行）にコアモデル・評価器・ジオメトリ演算カーネル（16k+ LOC）・テキストシェーピング・ノードテンプレート（5k LOC）・レガシー移行（3.3k LOC）が同居している。
   - `ravel-app` では `ProjectState`（34 フィールド・6 責務）、39 個の `impl Global`、5 分裂した選択状態、1 万行超えの巨大パネル 4 本（`viewer` 約 20k / `properties` 11.3k / `timeline` 11.3k / `node_editor` 12k）が保守と変更を阻んでいる（`HIGH-38`, `HIGH-39`）。

4. **既存 SWEEP の順序逆転**
   - 現行 M9 は「波 2（局所性能 22 PR）→ 波 3（構造分割 22 PR）」の順であり、ノード設計の抜本見直しを含まない。壊れた構造と分断されたノード定義の上で細かいパッチを積むと、構造解体とノード刷新で二重作業になる。

## 目標アーキテクチャと進行順序

```text
Phase 0: 開発サイクル・CI 最速化 ＋ 波 1 残整理
   │  66 テストバイナリ → 11 バイナリ、CI 重複排除＆PR 軽量化、不要依存・レガシー撤去
   ▼
Phase 1: コア分割 ＋ 「1 ノード 1 定義」の新ノード基盤
   │  builtin.rs 解体、型付きパラメータ基盤、IntChannel 修正、ravel-core 分割
   ▼
Phase 2: 全 142 組み込みノードの棚卸し・全面再設計   ──┐
   │  命名/カテゴリ統一、Noise evolution 等表現力刷新、   │  (並列で Phase 3 開始可能)
   │  多態ポートによる型別ノード削減、GPU 完結            │
   ▼                                                     ▼
Phase 3: アプリ層・状態管理・巨大パネル解体
   │  SelectionState 統合、ProjectState 分割、4 パネル解体、テーマ/キーバインド統一
   ▼
Phase 4: ランタイム性能・UI 視認性・残り課題の回収
      旧波 2（GPU/評価/書き出し/UI 描画）・旧波 4（見た目/Properties）・旧波 5（残課題）
```

---

## Phase 0: 開発サイクル・CI 高速化と波 1 残整理

### OVERHAUL-0-01: 統合テスト 66 バイナリの集約

- **問題**: Rust の `tests/*.rs` は 1 ファイル = 1 独立実行ファイル。`ravel-app`（`gpui-ce` + `wgpu` + `naga` + 全 Ravel クレート）を 31 回、`ravel-nodes` を 17 回リンクしている。
- **設計**:
  - 各クレートの `tests/*.rs` を `tests/integration/main.rs`（＋サブモジュール）へ集約する。
  - プロセス全体状態を持つものだけは分離し、テスト間の競合を構造的に防ぐ:
    - `crates/ravel-gpu/tests/readback_allocations.rs`: `#[global_allocator]` を持つため単独バイナリ維持（4 → 2 本）。
    - `crates/ravel-app/tests/`: `ravel_i18n::set_locale` を呼ぶ 5 ファイル（`localized_display_text`, `node_hover_popover`, `node_search_palette`, `settings_apply`, `settings_language`）を `tests/locale_integration/main.rs`（共通 `LOCALE_LOCK` 共有）へ、残る 26 ファイルを `tests/integration/main.rs` へ集約（31 → 2 本）。
    - `crates/ravel-nodes/tests/`: 17 → 1 本（`tests/integration/main.rs`）。
    - `crates/ravel-cli/tests/`: 5 → 1 本（`#[cfg(unix)] mod mcp_attach;`）。
    - `crates/ravel-media/tests/`: 3 → 1 本（`integration_ffmpeg` / `audio_sample_format` は `#[cfg(feature = "ffmpeg")]`）。
    - `crates/ravel-project/tests/`: 3 → 1 本。
  - 計 **66 バイナリ → 11 バイナリ（-83%、`ravel-app` + `ravel-nodes` は 48 → 3 バイナリで -94%）**。
  - `--test <旧ファイル名>` を参照しているドキュメント・コメント（`docs/specifications/color-management.md`, `docs/dev/perf-baseline.md` 等）を同時更新する。
- **完了条件**:
  - `mise run check` が全パスする。
  - `find crates -maxdepth 3 -path '*/tests/*.rs'` が 11 ファイル以下（サブモジュールは `tests/<suite>/` 配下）。
  - 変更前後の `cargo test --workspace --no-run` および `cargo test -p ravel-app --no-run` のリンク時間を記録する。

### OVERHAUL-0-02: CI ワークフローの重複排除と PR ゲート高速化

- **問題**:
  - `ffmpeg` ジョブで `clippy` を 2 回、`test` を 2 回呼んでおり、ワークスペースの依存解決とリンクを二重に行っている。
  - PR ごとに `check (windows-latest)`（warm 12〜13 分、cold 38 分）・`ffmpeg (macos-latest)`（毎回 `brew install`）・`linux` が必須待ちになり、1 PR あたりの待ち時間が長い。
- **設計**:
  - `ffmpeg` ジョブの `clippy` 2 ステップを 1 コマンド（`-p ravel-media -p ravel-audio -p ravel-nodes -p ravel-cli -p ravel-app --features ffmpeg`）に統合、`test` 2 ステップも同様に統合する。
  - `check` ジョブで `clippy` と `test` が独立にメタデータ・ビルドを走らせる構成を見直し、不要な重複ターゲットを抑える。
  - **PR ゲートと `main` / 定期ゲートの分離**:
    - PR 時（`pull_request`）: `scope` + `check (macos-latest)`（fmt / lint / clippy / test）+ `docs-check` を標準実行。Windows / Linux / `ffmpeg` は `main` push、スケジュール（毎日）、`workflow_dispatch`、または PR に `ci:full` ラベル（あるいは `Cargo.lock` / プラットフォーム固有ファイル変更）が付いたときに実行する。
    - `Cargo.lock` や `.github/workflows/` を変える PR は自動で全 OS（macOS / Windows / Linux）を走らせる（`scope` ジョブで `run_full_matrix` を判定）。
- **完了条件**:
  - 通常 PR の CI 完走時間が macOS 単軸（目標 3〜5 分圏内）に収まる。
  - `Cargo.lock` / `cfg(windows)` / `ffmpeg` 関連変更や `main` push では全 OS・`ffmpeg` が漏れなく走る。

### OVERHAUL-0-03: レガシー撤去とレジストリ一本化（SWEEP-1-03〜1-05）

- 吸収する SWEEP: `SWEEP-1-03`（`Document.graph` 撤去）、`SWEEP-1-04`（`ravel-ui` 未使用 API 削除）、`SWEEP-1-05`（パネルの `NodeRegistry` を `ProjectState` の 1 つへ統一）。
- 完了条件は各 SWEEP 単位と同一。1〜2 PR にまとめて実施する。

### OVERHAUL-0-04: 依存整理の完了（SWEEP-1-07〜1-09）

- 吸収する SWEEP: `SWEEP-1-07`（`cpal` / `rubato` 更新）、`SWEEP-1-08`（`im` → `imbl`）、`SWEEP-1-09`（`gpui-kit-ravel` の推移依存を `gpui-ce-ravel` に揃える）。
- `Cargo.lock` とフォーク rev を触るため、フォーク変更時は事前確認のうえ 3 OS CI 緑を完了条件とする。

---

## Phase 1: コア分割と「1 ノード 1 定義」の新ノード基盤

### OVERHAUL-1-01: 宣言的ノード定義基盤とテンプレートの `ravel-nodes` 移設

- 吸収する既存単位: `PLUG-1`, `SWEEP-3-02`（`HIGH-37` 方針 2、`MED-CORE-09`）。
- 詳細は [`node-redesign.md`](node-redesign.md#1-宣言的ノード定義基盤1-ノード-1-定義)。
- **完了条件**:
  - `crates/ravel-core/src/registry/builtin.rs` が消え、組み込みノードのテンプレートとプロセッサファクトリが `ravel-nodes` 側で 1 箇所宣言になる。
  - パラメータを 1 つ変更したとき `ravel-core` が再ビルドされない。
  - GPU アダプタ無しで全登録テンプレートにプロセッサが存在することを検証するテストが通る。

### OVERHAUL-1-02: `IntChannel` 精度修正とパラメータ型の対称化

- 吸収する SWEEP: `SWEEP-3-05`（`MED-CORE-17`）。
- 整数パラメータを正確な整数チャネルで扱えるようにし、`octaves` / `seed` / `columns` / `rows` / `iterations` 等を float で誤魔化す必要を無くす。

### OVERHAUL-1-03: `ravel-core` の分割

- 吸収する SWEEP: `SWEEP-3-01`, `SWEEP-3-03`, `SWEEP-3-04`（`HIGH-37` 方針 1、`MED-CORE-17` 移行分断と `thread_local!`）。
- ジオメトリ演算カーネル（`geometry/ops.rs` 8.9k + `field.rs` 4.8k → `ravel-geometry`）とテキストレイアウト（`text/` → `ravel-text`）を切り出し、レガシー移行コード（3,358 行）を `ravel-project` へ寄せる（v0.1.0 方針で不要な旧版移行は整理・削除）。

### OVERHAUL-1-04: `Composition`/`Graph` 索引化と `ravel-project → ravel-ui` 逆依存解消

- 吸収する SWEEP: `SWEEP-3-06`（`MED-CORE-16`）, `SWEEP-3-07`（`MED-CORE-18`）。
- `cargo tree -p ravel-cli | grep -c ravel-ui` が 0 になること。

---

## Phase 2: 全組み込みノードの全面再設計

全 5 単位（`OVERHAUL-2-01`〜`2-05`）の詳細仕様は [`node-redesign.md`](node-redesign.md) を正とする。

- `OVERHAUL-2-01`: 命名・カテゴリ・共通パラメータ規約の統一（無印廃止、`Color` / `Image` 整理、`scatter.*` 整理）。
- `OVERHAUL-2-02`: Noise 系統一と **`evolution`（時間・位相変化）**・ノイズ種別・共通語彙の実装（`comp.noise` / `field.noise` / `field.curl_noise`）。
- `OVERHAUL-2-03`: Procedural・Effects 刷新（`glow.threshold`・`blur` X/Y & エッジモード・`fractal` 改名・出力バグ `SWEEP-5-18`〜`5-20` 解消）。
- `OVERHAUL-2-04`: 多態ポートによる型別ノード爆発の解消（`constant.vec*` / `vector.*` / `field.compose_*` 統合）。
- `OVERHAUL-2-05`: `comp.matte` GPU 化（`HIGH-42`, `SWEEP-2-01`）とプロセッサ再生成防止（`SWEEP-2-05`）。

---

## Phase 3: アプリ層・状態管理・巨大パネルの解体

現行 SWEEP 波 3 後半（`SWEEP-3-08`〜`3-22`）を 4 つの論理単位へ圧縮して実施する。

- `OVERHAUL-3-01`: `SelectionState` 統合とシングルトンハンドル廃止（`HIGH-39`、`SWEEP-3-08`〜`3-10`）。
- `OVERHAUL-3-02`: `ProjectState` の責務別 Entity 分割とパネル横断ヘルパー抽出（`HIGH-38` 前半、`SWEEP-3-11`〜`3-13`）。
- `OVERHAUL-3-03`: 巨大 4 パネル（`viewer` / `timeline` / `properties` / `node_editor`）のモジュール分割と `Timeline` 行レイアウト一本化（`HIGH-38` 後半、`MED-APP-13`、`SWEEP-3-14`〜`3-17`）。
- `OVERHAUL-3-04`: キーバインド・二重テーマ・メニュー/ツールチップ・設定テスト経路・音声書き出し重複の解消（`MED-APP-48`〜`49`, `MED-MED-11`, `SWEEP-3-18`〜`3-22`）。

---

## Phase 4: ランタイム性能・UI 視認性・残り課題の回収

構造解体とノード刷新が完了した後に、旧 SWEEP 波 2 / 波 4 / 波 5 を 5 つの塊で回収する。

- `OVERHAUL-4-01`: GPU パイプライン性能（`HIGH-43`, `SWEEP-2-02`〜`2-04`）。
- `OVERHAUL-4-02`: 評価器・フォント・書き出し並列化・音声ホットパス（`HIGH-44`, `SWEEP-2-06`〜`2-15`）。
- `OVERHAUL-4-03`: UI 描画ボトルネック（`HIGH-45`, `HIGH-46`, `SWEEP-2-16`〜`2-22`）。
- `OVERHAUL-4-04`: UI 視認性・サーフェス階層・Properties レイアウト再設計・i18n スナップショット（`HIGH-47`, `MED-APP-51`, `SWEEP-4-01`〜`4-10`）。
- `OVERHAUL-4-05`: GPU 喪失実機確認・自動保存・エラー診断・操作正しさ・rustdoc 警告・判断待ち票の閉鎖（`HIGH-33`, `SWEEP-5-01`〜`5-17`, `5-21`〜`5-24`）。

---

## 既存 `M9-audit-sweep` 残 85 単位との完全対応表

| 旧 SWEEP 範囲 | 単位数 | 移管先（M10） | 備考 |
|---|---:|---|---|
| `SWEEP-0-01`〜`0-14` | 14 | 完了済み（M9） | — |
| `SWEEP-1-01`, `1-02`, `1-06` | 3 | 完了済み（M9） | — |
| `SWEEP-1-03`〜`1-05` | 3 | `OVERHAUL-0-03` | Phase 0 で圧縮回収 |
| `SWEEP-1-07`〜`1-09` | 3 | `OVERHAUL-0-04` | Phase 0 で依存整理完了 |
| `SWEEP-2-01`, `2-05` | 2 | `OVERHAUL-2-05` | Phase 2（ノード GPU 完結）へ統合 |
| `SWEEP-2-02`〜`2-04` | 3 | `OVERHAUL-4-01` | Phase 4 GPU 性能 |
| `SWEEP-2-06`〜`2-15` | 10 | `OVERHAUL-4-02` | Phase 4 評価・書き出し・音声 |
| `SWEEP-2-16`〜`2-22` | 7 | `OVERHAUL-4-03` | Phase 4 UI 描画性能（パネル解体後） |
| `SWEEP-3-01`, `3-03`, `3-04` | 3 | `OVERHAUL-1-03` | Phase 1 `ravel-core` 分割へ前倒し |
| `SWEEP-3-02` (+ `PLUG-1`) | 1 | `OVERHAUL-1-01` | Phase 1 宣言的ノード基盤へ発展前倒し |
| `SWEEP-3-05` | 1 | `OVERHAUL-1-02` | Phase 1 整数チャネル修正へ前倒し |
| `SWEEP-3-06`, `3-07` | 2 | `OVERHAUL-1-04` | Phase 1 索引化・逆依存解消へ前倒し |
| `SWEEP-3-08`〜`3-10` | 3 | `OVERHAUL-3-01` | Phase 3 選択状態統合 |
| `SWEEP-3-11`〜`3-13` | 3 | `OVERHAUL-3-02` | Phase 3 `ProjectState` 分割 |
| `SWEEP-3-14`〜`3-17` | 4 | `OVERHAUL-3-03` | Phase 3 巨大 4 パネル解体 |
| `SWEEP-3-18`〜`3-22` (+ `KIT-3`) | 5 | `OVERHAUL-3-04` | Phase 3 UI 基盤重複解消 |
| `SWEEP-4-01`〜`4-10` | 10 | `OVERHAUL-4-04` | Phase 4 UI 視認性・i18n |
| `SWEEP-5-18`〜`5-20` | 3 | `OVERHAUL-2-03` | Phase 2 ノード再設計へ吸収 |
| `SWEEP-5-01`〜`5-17`, `5-21`〜`5-24` | 21 | `OVERHAUL-4-05` | Phase 4 残課題回収 |
| **合計（未了分）** | **85** | **M10 の 22 単位へ圧縮** | ほかに新規 `OVERHAUL-0-01/02`, `2-01/02/04` を追加 |
