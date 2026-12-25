# 実装ロードマップ

マイルストーンと完了条件だけを持つ。状態は各マイルストーンの `README.md` の
表だけで管理する（[ADR-0001](../adr/0001-docs-structure.md)）。順序の判断基準も
ADR-0001 の付録にある。予定の決まっていない項目は [`backlog.md`](backlog.md)。

| M | 内容 | 完了条件 |
|---|---|---|
| [M0](M0-foundation/README.md) | 基盤（TASK-ID 世代、レイヤーネットワーク、コマンド / フォーカス） | 完了済み |
| [M1](M1-correctness/README.md) | 正しさ: 保存・音声・出力の誤りをなくす（旧 A〜A6, B3） | 表の全行が ✅ |
| [M2](M2-format/README.md) | フォーマット: 永続化を触る単位（旧 B, B2） | 表の全行が ✅ |
| [M3](M3-responsiveness/README.md) | 応答性・基盤配線: GPU 合成、キャッシュ、設定、書き出し（旧 C〜C4） | 表の全行が ✅ |
| [M4](M4-color/README.md) | カラーマネジメント（旧 CM） | 表の全行が ✅ |
| [M5](M5-ux/README.md) | 使い勝手: ワークフロー UX、グラフの可読性、Viewer（旧 UX, E） | 表の全行が ✅ |
| [M6](M6-expression/README.md) | 表現力: ジオメトリ、スタイル、タイポ、パーティクル、3D（旧 D, F） | 表の全行が ✅ |
| [M7](M7-output-layer/README.md) | 出力とレイヤー機能（旧 G） | 表の全行が ✅ |
| [M8](M8-platform/README.md) | プラットフォーム: GPU バックエンド、プラグイン、OFX（旧 H, I） | 表の全行が ✅ |
| [M9](M9-audit-sweep/README.md) | 監査票の一掃（2026-12 の監査、波 0〜1 一部完了。残 85 単位は M10 へ再編） | 表の全行が ✅ |
| [M10](M10-overhaul/README.md) | 全体見直し: CI・テスト高速化、1 ノード 1 定義基盤、全ノード再設計、構造解体と M9 回収（[ADR-0003](../adr/0003-architecture-and-node-overhaul.md)） | 表の全行が ✅ |
| [M12](M12-ui-design-and-node-editor/README.md) | UI・コンポーネント・NodeEditor 全面刷新: Linear × Houdini デザインシステム、`gpui-component` 完全脱却、コンパクトなコンテキストメニュー、Properties / Dock / Node Editor 刷新 | 表の全行が ✅ |
| [M11](M11-3d-viewport-ux/README.md) | 体験刷新: 中央原点 Y-up 統一、3D パイプライン＆ビューポート再設計、Field / Viewer / Timeline 視認性刷新、Wrangle（M12 完了後に着手） | 表の全行が ✅ |

- 状態の記号は ✅ マージ済み / 🟡 着手可能 / ⬜ 依存待ち / ❓ 判断待ち / ❌ 中止。
- 単位 ID（`SET-9`、`PLUG-1`、`SWEEP-0-01`、`OVERHAUL-0-01` …）は M をまたいで一意。
  `scripts/docs.sh id <ID>` が表から状態と依存を引く。
- 着手順は、依存が解けた単位のうち ADR-0001 の判断基準（損失と誤り、移行コスト、
  他を塞ぐもの、挙動不変のリファクタ、編集できないもの）が強い順。M10 は完了済み、次は **M12 → M11**。
