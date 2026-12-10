# Ravel — 課題インデックス

未解決の課題だけを扱う索引。コードベース全体（12 クレート、約 36.8 万行）と
ビルド/CI・依存関係・ドキュメントを対象にした監査の結果で、全項目はソース上で
実物を確認してから起票している（仮説・スタイル指摘は除外）。

| 深刻度 | 未解決 | 場所 |
| --- | --- | --- |
| critical | 0 | — |
| high | 2 | [high/](high/) — 1件1ファイル |
| medium | 9 | [medium/](medium/) — 領域別6ファイル |
| low | 28 | [low/backlog.md](low/backlog.md) — 1ファイル |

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

- 関連 medium: [medium/build-ci-deps.md](medium/build-ci-deps.md)（`MED-BLD-03`）

### アーキテクチャ・データモデル・状態管理

- 関連 medium: [medium/app-shell.md](medium/app-shell.md)（`MED-APP-51`）、[medium/media-audio.md](medium/media-audio.md)（`MED-MED-13`）

### UI 視認性・デザイン

- **[HIGH-47](high/HIGH-47-properties-panel-readability-and-ui-visual-hierarchy.md)**
  Properties パネルの視認性・整列・密度の不統一（固定ヘッダ無し・0〜4 アイコンガターのジグザグ・`ScrubInput` の無枠/不可視ホバー・Enum 二重表示）と、ダークモードのサーフェス階層破綻（`raised_surface()` の明度逆転・ドック二重ボーダー・ツールバー溢れ）
