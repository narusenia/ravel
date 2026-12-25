# M10: アーキテクチャ・ノード設計・CI の全体見直し

状態: 完了（2026-12-25）。根拠: [ADR-0003](../../adr/0003-architecture-and-node-overhaul.md)。

完了条件: 表の全行が ✅ か ❌ になること。各単位の設計・完了条件・`SWEEP-*` との対応は [`architecture-and-node-overhaul.md`](architecture-and-node-overhaul.md) と [`node-redesign.md`](node-redesign.md) が正。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

> M9（[`M9-audit-sweep`](../M9-audit-sweep/README.md)）の未了 85 単位は、本マイルストーンの Phase 0〜4 に再配置・圧縮して回収する。各 `OVERHAUL-*` 単位がマージされたとき、対応する `SWEEP-*` 行も main 上で同時に `✅` と PR 番号を更新する。

## 計画

- [`architecture-and-node-overhaul.md`](architecture-and-node-overhaul.md)（全体再編・CI 高速化・SWEEP 統合対応表）
- [`node-redesign.md`](node-redesign.md)（1 ノード 1 定義基盤・全 142 組み込みノードの棚卸しと再設計仕様）

## 単位

### Phase 0: 開発サイクル・CI 高速化と波 1 残整理

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVERHAUL-0-01 | 統合テスト 66 バイナリの集約（リンク爆発の解消） | REQ-INFRA-001 | — | ✅ | #668 |
| OVERHAUL-0-02 | CI ワークフローの重複排除と PR ゲート高速化 | REQ-INFRA-001 | OVERHAUL-0-01 | ✅ | #668 |
| OVERHAUL-0-03 | レガシー `Document.graph` 撤去・未使用 UI API 削除・`NodeRegistry` 一本化（SWEEP-1-03〜1-05） | — | OVERHAUL-0-01 | ✅ | #668 |
| OVERHAUL-0-04 | 依存整理の完了（`cpal`/`rubato`・`im→imbl`・`gpui-kit` 重複解消、SWEEP-1-07〜1-09） | — | OVERHAUL-0-03 | ✅ | #677 |

### Phase 1: コア分割と「1 ノード 1 定義」の新ノード基盤

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVERHAUL-1-01 | 宣言的ノード定義基盤とテンプレートの `ravel-nodes` 移設（PLUG-1, SWEEP-3-02） | REQ-CORE-001, REQ-PLUGIN-002 | OVERHAUL-0-04 | ✅ | #668 |
| OVERHAUL-1-02 | `IntChannel` 精度修正とパラメータ型の対称化（SWEEP-3-05） | REQ-CORE-003 | OVERHAUL-1-01 | ✅ | #669 |
| OVERHAUL-1-03 | `ravel-core` の分割（ジオメトリ演算・テキスト・レガシー移行分離、SWEEP-3-01/3-03/3-04） | REQ-CORE-001 | OVERHAUL-1-02 | ✅ | #676 |
| OVERHAUL-1-04 | `Composition`/`Graph` 索引化と `ravel-project → ravel-ui` 逆依存解消（SWEEP-3-06/3-07） | REQ-CORE-001 | OVERHAUL-1-03 | ✅ | #678 |

### Phase 2: 全組み込みノードの全面再設計

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVERHAUL-2-01 | ノード命名・カテゴリ・共通パラメータ規約の確定と整理（無印廃止・Color/Image 整理・Scatter 整理） | REQ-CORE-001, REQ-MOGRAPH-001 | OVERHAUL-1-01 | ✅ | #670 |
| OVERHAUL-2-02 | Noise 系統一と `evolution`・ノイズ種別・共通語彙の導入（`comp.noise` / `field.noise` / `field.curl_noise`） | REQ-MOGRAPH-001 | OVERHAUL-2-01, OVERHAUL-1-02 | ✅ | #671 |
| OVERHAUL-2-03 | Procedural・Effects パラメータ刷新と出力バグ修正（`glow.threshold`・`blur`・`fractal` 改名・SWEEP-5-18〜5-20） | REQ-MOGRAPH-001 | OVERHAUL-2-02 | ✅ | #672 |
| OVERHAUL-2-04 | 多態ポートによる型別ノード爆発の解消（`constant.vec*` / `vector.*` / `field.compose_*` 統合） | REQ-CORE-001 | OVERHAUL-2-01 | ✅ | #674 |
| OVERHAUL-2-05 | Image/Comp ノードの GPU 完結（`comp.matte` GPU 化・不要リードバック排除、SWEEP-2-01/2-05） | REQ-GPU-001 | OVERHAUL-2-03 | ✅ | #673 |

### Phase 3: アプリ層・状態管理・巨大パネルの解体

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVERHAUL-3-01 | `SelectionState` 統合とシングルトンハンドル廃止（SWEEP-3-08〜3-10） | REQ-UI-001 | OVERHAUL-1-04 | ✅ | #679 |
| OVERHAUL-3-02 | `ProjectState` の責務別 Entity 分割と共通ヘルパー抽出（SWEEP-3-11〜3-13） | REQ-UI-001 | OVERHAUL-3-01 | ✅ | #680 |
| OVERHAUL-3-03 | 巨大 4 パネル（Viewer / Timeline / Properties / NodeEditor）のモジュール分割（SWEEP-3-14〜3-17） | REQ-UI-001 | OVERHAUL-3-02 | ✅ | #681 |
| OVERHAUL-3-04 | キーバインド・二重テーマ・メニュー/ツールチップ・音声書き出し重複の解消（SWEEP-3-18〜3-22） | REQ-UI-001 | OVERHAUL-3-03 | ✅ | #682 |

### Phase 4: ランタイム性能・UI 視認性・残り課題の回収

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| OVERHAUL-4-01 | GPU パイプライン性能改善（Uniform リング・3D バッファプール・プール帳簿、SWEEP-2-02〜2-04） | REQ-GPU-001 | OVERHAUL-2-05 | ✅ | #675 |
| OVERHAUL-4-02 | 評価器・フォント・書き出し・音声ホットパス改善（SWEEP-2-06〜2-15） | REQ-CORE-006, REQ-RENDER-001 | OVERHAUL-1-04 | ✅ | #683 |
| OVERHAUL-4-03 | UI 描画ボトルネック解消（NodeEditor LOD・Viewer・FieldOverlay・Properties/Timeline/Outliner、SWEEP-2-16〜2-22） | REQ-UI-001 | OVERHAUL-3-03 | ✅ | #684 |
| OVERHAUL-4-04 | ロケールスナップショット・NodeEditor 言語切替・detach 窓位置（SWEEP-4-08〜4-10；UI 視認性・サーフェス・Properties 再設計の SWEEP-4-01〜4-07 / HIGH-47 は M12 へ発展統合） | REQ-UI-001 | OVERHAUL-4-03 | ✅ | #685 |
| OVERHAUL-4-05 | GPU 喪失・自動保存・エラー診断・操作正しさ・rustdoc 警告・フォーク修正の回収（SWEEP-5-02〜5-17, 5-21〜5-24；Windows 実機確認 SWEEP-5-01 / HIGH-33 は M9 に ❓ として残置） | REQ-PROJ-002, REQ-GPU-001 | OVERHAUL-4-04 | ✅ | #686, #687, #688 |
