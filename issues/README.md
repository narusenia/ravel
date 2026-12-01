# Ravel — 課題インデックス

未解決の課題だけを扱う索引。コードベース全体（12 クレート、約 36.8 万行）と
ビルド/CI・依存関係・ドキュメントを対象にした監査の結果で、全項目はソース上で
実物を確認してから起票している（仮説・スタイル指摘は除外）。

| 深刻度 | 未解決 | 場所 |
| --- | --- | --- |
| critical | 0 | — |
| high | 14 | [high/](high/) — 1件1ファイル |
| medium | 42 | [medium/](medium/) — 領域別7ファイル |
| low | 54 | [low/backlog.md](low/backlog.md) — 1ファイル |

解決した項目の個票は [closed/](closed/) へ移し、起票時の記述を残したまま各項目の
`**解決済み**` 行に結果を記録する。一覧は [closed/README.md](closed/README.md)。

> **着手順の正は [`docs/implementation/roadmap.md`](../docs/implementation/roadmap.md)。**
> この文書は「何が壊れているか」と「どの項目が互いに絡んでいるか」の台帳で、
> **順序を決めない**。未解決の票は M9（[監査票の一掃](../docs/implementation/M9-audit-sweep/README.md)）
> の単位へ割り当てられている。票 ID から単位は `scripts/docs.sh id <ID>` で引ける。

---

## GPU デバイス喪失

- **[HIGH-33](high/HIGH-33-no-gpu-device-loss-recovery.md)**
  GPU デバイス喪失から復帰できない。`ravel-gpu` に復旧経路が無く、`ZC-8` で
  ウィンドウのレンダラとデバイスを共有するようになったため、GPUI が新しい
  デバイスで復旧しても Ravel は死んだデバイスを持ち続ける。クロスデバイス
  描画だけは `ZC-8` が塞いだが、**復帰後に GPU 評価が動かないことは未解決**

---

## 2026-12 包括監査（開発速度・アーキテクチャ・データ・依存・ドキュメント・パフォーマンス・UI）

### 開発速度・ビルド・依存・ドキュメント

- **[HIGH-36](high/HIGH-36-dev-profile-optimizes-86-percent-of-workspace.md)**
  `profile.dev` がワークスペースの 85.8% を最適化ビルドし、`lefthook` が `*.rs` コミットごとに全件 `clippy --all-targets` を走らせる
- **[HIGH-40](high/HIGH-40-docs-sprawl-and-manual-sync-tax.md)**
  ドキュメント 6.8 万行 / 4.29 MB（40% 超が完了履歴）、8 層乱立、PR ごと 4〜6 文書の手動同期義務、手書き API ダンプ等の陳腐化
- **[HIGH-41](high/HIGH-41-unmaintained-and-fragmented-dependencies.md)**
  保守終了の `im 15`・凍結された `bincode 1`・古い依存・2 つの個人フォークのズレにより `Cargo.lock` で 100 クレートが重複ビルド
- **[HIGH-48](high/HIGH-48-ui-screenshot-and-element-inspection-tooling.md)**
  アプリ UI のスクリーンショット取得と要素検査の組み込み経路が無く、視覚検証が macOS 手作業儀式（`settings.toml` 書き換え + `osascript` + `screencapture`）に依存
- 関連 medium: [medium/build-ci-deps.md](medium/build-ci-deps.md)（`MED-BLD-01`〜`06`）、[medium/docs-repo.md](medium/docs-repo.md)（`MED-DOC-01`〜`04`）

### アーキテクチャ・データモデル・状態管理

- **[HIGH-37](high/HIGH-37-ravel-core-monolith-and-split-node-registry.md)**
  `ravel-core` の 10.4 万行モノリス化（下流 10 クレートへ再ビルド波及）と、ノード定義・実装のクレート分断
- **[HIGH-38](high/HIGH-38-monolithic-panels-and-project-state-god-entity.md)**
  `ProjectState` の 6 責務混在（34 フィールド）と主要 4 パネル（各 4.5k〜6.7k prod LOC、32〜45 フィールド）の巨大化
- **[HIGH-39](high/HIGH-39-global-state-proliferation-and-split-selection.md)**
  39 個の GPUI `Global` 乱立と選択状態の 5 分割による手動同期チェーン・二重通知
- 関連 medium: [medium/core-evaluator.md](medium/core-evaluator.md)（`MED-CORE-15`〜`18`）、[medium/app-shell.md](medium/app-shell.md)（`MED-APP-48`〜`51`）、[medium/media-audio.md](medium/media-audio.md)（`MED-MED-11`, `MED-MED-13`）

### ランタイムパフォーマンス（GPU / 書き出し / UI）

- **[HIGH-42](high/HIGH-42-comp-matte-cpu-only-forces-double-readback.md)**
  `CompMatteProcessor` が CPU 専用で、トラックマット 1 枚ごとに GPU リードバック 2 回と再アップロードを強制
- **[HIGH-43](high/HIGH-43-gpu-uniform-and-bind-group-cache-thrashing.md)**
  GPU ディスパッチの Uniform / BindGroup キャッシュがアニメーション時に 100% ミスし、3D パスも毎フレーム未プールバッファを生成
- **[HIGH-44](high/HIGH-44-render-export-strictly-serialized-single-thread.md)**
  書き出しパイプラインが単一スレッド直列実行で、GPU 評価・色変換・エンコード・ディスク I/O が一切重ならない
- **[HIGH-45](high/HIGH-45-node-editor-and-viewer-quad-explosion-and-ui-thread-field-eval.md)**
  NodeEditor グリッド（最大 8.3 万クワッド）・Viewer チェッカーボード（最大 1.4 万クワッド）・FieldOverlay（UI スレッド同期 4,096 点評価）の描画ボトルネック
- **[HIGH-46](high/HIGH-46-properties-panel-deep-clones-every-render.md)**
  `PropertiesGpuiPanel::render` が毎レンダーで全セクションと 12 種以上のウィジェット配列をディープクローン
- 関連 medium: [medium/core-evaluator.md](medium/core-evaluator.md)（`MED-CORE-19`〜`20`）、[medium/gpu-nodes.md](medium/gpu-nodes.md)（`MED-GPU-12`）、[medium/media-audio.md](medium/media-audio.md)（`MED-MED-12`, `MED-AUD-04`）、[medium/ui-rendering.md](medium/ui-rendering.md)（`MED-UI-08`〜`09`）

### UI 視認性・デザイン

- **[HIGH-47](high/HIGH-47-properties-panel-readability-and-ui-visual-hierarchy.md)**
  Properties パネルの視認性・整列・密度の不統一（固定ヘッダ無し・0〜4 アイコンガターのジグザグ・`ScrubInput` の無枠/不可視ホバー・Enum 二重表示）と、ダークモードのサーフェス階層破綻（`raised_surface()` の明度逆転・ドック二重ボーダー・ツールバー溢れ）
