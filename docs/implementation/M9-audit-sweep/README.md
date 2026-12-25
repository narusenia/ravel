# M9: 監査票の一掃

状態: 進行中（**M10 へ再編中**）。吸収するフェーズ: （新設）2026-12 の包括監査で `issues/` に積まれた票の一掃。

> **再編注記（[ADR-0003](../../adr/0003-architecture-and-node-overhaul.md)）**: 波 0（14 単位）と波 1 の一部（3 単位）は完了。未了 85 単位は CI 高速化・ノード全面再設計・順序見直し（構造解体 → 性能）を含めて [`M10-overhaul`](../M10-overhaul/README.md) の Phase 0〜4 に統合・圧縮した。既存 `SWEEP-*` ID は参照維持のため本表に残し、対応する `OVERHAUL-*` 完了時に本表の `✅` と PR 番号も同時更新する。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件・触るファイル・対象票は [`audit-sweep.md`](audit-sweep.md) が正。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

依存列の `波 N` は、その波の全単位のマージを待つ（`audit-sweep.md` R3）。依存列が波の指定だけの単位は、前の波の全単位のマージが暗黙の依存になる。

## 計画

- [`audit-sweep.md`](audit-sweep.md)
- [`selection-state.md`](selection-state.md)
- [`project-state-split.md`](project-state-split.md)

## 単位

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SWEEP-0-01 | 状態の置き場をマイルストーン表へ移す | — | — | ✅ | #650 |
| SWEEP-0-02 | 現行計画の移動とリネーム | — | SWEEP-0-01 | ✅ | #651 |
| SWEEP-0-03 | 完了計画と archive の再配置 | — | SWEEP-0-02 | ✅ | #652 |
| SWEEP-0-04 | 引き継ぎファイルの整理と skill リンク | — | SWEEP-0-03 | ✅ | #652 |
| SWEEP-0-05 | dev プロファイルと pre-commit を軽くする | — | SWEEP-0-04 | ✅ | #653 |
| SWEEP-0-06 | ツールチェーンと MSRV を固定する | — | SWEEP-0-05 | ✅ | #657 |
| SWEEP-0-07 | CI の穴を塞ぐ（ffmpeg の ravel-app と Action の固定） | — | SWEEP-0-04 | ✅ | #654 |
| SWEEP-0-08 | CI の重複ビルドと監査の欠落 | — | SWEEP-0-07 | ✅ | #659 |
| SWEEP-0-09 | クレート単位の不要依存と log の残り（lock） | — | SWEEP-0-06 | ✅ | #660 |
| SWEEP-0-10 | live-edit を起動フラグで隔離して開く | — | SWEEP-0-04 | ✅ | #656 |
| SWEEP-0-11 | アプリ画面のスクリーンショット | — | SWEEP-0-10, SWEEP-0-09 | ✅ | #663 |
| SWEEP-0-12 | UI 要素ツリーの検査 | — | SWEEP-0-11 | ✅ | #664 |
| SWEEP-0-13 | 手書き API ダンプと実装状況表の圧縮 | — | SWEEP-0-05 | ✅ | #658 |
| SWEEP-0-14 | issues 索引とルート README の書き直し | — | SWEEP-0-04 | ✅ | #655 |
| SWEEP-1-01 | ジャーナルとスレッドプールを削除する（lock） | — | 波 0 | ✅ | #665 |
| SWEEP-1-02 | ロギング初期化を feature の裏へ | — | SWEEP-1-01 | ✅ | #666 |
| SWEEP-1-03 | レガシーの `Document.graph` を撤去する | — | SWEEP-1-01 | ✅ | #668 |
| SWEEP-1-04 | ravel-ui の未使用 API を消す | — | 波 0 | ✅ | #668 |
| SWEEP-1-05 | パネルのノードレジストリを ProjectState の 1 つにする | — | 波 0 | ✅ | #668 |
| SWEEP-1-06 | Ravel 側で固定している古い依存を上げる（lock） | — | SWEEP-1-02 | ✅ | #667 |
| SWEEP-1-07 | cpal と rubato を上げる（lock） | — | SWEEP-1-06 | ✅ | #668 |
| SWEEP-1-08 | im から imbl へ（lock） | — | SWEEP-1-03, SWEEP-1-07 | ✅ | #668 |
| SWEEP-1-09 | gpui-kit-ravel の推移依存を gpui-ce-ravel に揃える（lock） | — | SWEEP-1-08 | ✅ | #677 |
| SWEEP-2-01 | トラックマットの GPU 版 | — | 波 1 | ✅ | #673 |
| SWEEP-2-02 | ディスパッチの Uniform を動的オフセットのリングへ | — | 波 1 | ✅ | #675 |
| SWEEP-2-03 | 3D パスのバッファをプールへ | — | 波 1 | ✅ | #675 |
| SWEEP-2-04 | GPU プールの帳簿 | — | 波 1 | ✅ | #675 |
| SWEEP-2-05 | プロセッサの無駄な再生成と確保 | — | SWEEP-2-01 | ✅ | #673 |
| SWEEP-2-06 | 評価器のホットパス | — | 波 1 | ✅ | #683 |
| SWEEP-2-07 | フォントの初回走査を評価から外す | — | 波 1 | ✅ | #683 |
| SWEEP-2-08 | Bézier の二分探索に早期終了 | — | 波 1 | ✅ | #683 |
| SWEEP-2-09 | エンコーダの確保と量子化 | — | 波 1 | ✅ | #683 |
| SWEEP-2-10 | エンコーダの unwrap と Send | — | SWEEP-2-09 | ✅ | #683 |
| SWEEP-2-11 | 書き出しのパイプライン化 | — | SWEEP-2-10 | ✅ | #683 |
| SWEEP-2-12 | デコーダの小修正 | — | 波 1 | ✅ | #683 |
| SWEEP-2-13 | 音声トラック構築を UI スレッドから外す | — | SWEEP-2-12 | ✅ | #683 |
| SWEEP-2-14 | ミキサとリサンプラの確保 | — | 波 1 | ✅ | #683 |
| SWEEP-2-15 | 音声の mute / solo 規則と失敗の記憶 | — | 波 1 | ✅ | #683 |
| SWEEP-2-16 | NodeEditor グリッドの LOD | — | 波 1 | ✅ | #684 |
| SWEEP-2-17 | NodeEditor の描画あたりのコスト | — | SWEEP-2-16, SWEEP-2-04 | ✅ | #684 |
| SWEEP-2-18 | Viewer の再描画コスト | — | 波 1 | ✅ | #684 |
| SWEEP-2-19 | FieldOverlay のキャッシュと非同期化 | — | SWEEP-2-18 | ✅ | #684 |
| SWEEP-2-20 | Properties の render の深いクローン | — | 波 1 | ✅ | #684 |
| SWEEP-2-21 | Timeline の render の二重計算 | — | 波 1 | ✅ | #684 |
| SWEEP-2-22 | Outliner の全行構築 | — | 波 1 | ✅ | #684 |
| SWEEP-3-01 | ravel-core の分割境界を決める（設計） | — | 波 2 | ✅ | #676 |
| SWEEP-3-02 | 組み込みテンプレートをプロセッサの隣へ | — | PLUG-1 | ✅ | #668 |
| SWEEP-3-03 | ravel-core の分割の実施（lock） | — | SWEEP-3-01, SWEEP-3-02 | ✅ | #676 |
| SWEEP-3-04 | 移行処理を ravel-project へ寄せる | — | SWEEP-3-03 | ✅ | #676 |
| SWEEP-3-05 | 整数チャネルの精度（フォーマット変更） | — | SWEEP-3-04 | ✅ | #669 |
| SWEEP-3-06 | Composition.layers と Graph の索引 | — | SWEEP-3-05 | ✅ | #678 |
| SWEEP-3-07 | ravel-project から ravel-ui への依存を切る（lock） | — | SWEEP-3-06 | ✅ | #678 |
| SWEEP-3-08 | 選択状態の統合（設計） | — | 波 2 | ✅ | #679 |
| SWEEP-3-09 | SelectionState の実装 | — | SWEEP-3-08, SWEEP-3-02 | ✅ | #679 |
| SWEEP-3-10 | シングルトンハンドルの廃止と DI | — | SWEEP-3-09 | ✅ | #679 |
| SWEEP-3-11 | ProjectState とパネルの分割（設計） | — | 波 2 | ✅ | #680 |
| SWEEP-3-12 | ProjectState の分割 | — | SWEEP-3-10, SWEEP-3-11 | ✅ | #680 |
| SWEEP-3-13 | パネル横断の重複を共有化する | — | SWEEP-3-12 | ✅ | #680 |
| SWEEP-3-14 | Viewer の分割 | — | SWEEP-3-13 | ✅ | #681 |
| SWEEP-3-15 | Timeline の分割と行レイアウトの一本化 | — | SWEEP-3-13 | ✅ | #681 |
| SWEEP-3-16 | Properties の分割 | — | SWEEP-3-13 | ✅ | #681 |
| SWEEP-3-17 | NodeEditor の分割 | — | SWEEP-3-13 | ✅ | #681 |
| SWEEP-3-18 | キーバインドのコンテキストとプレースホルダパネル | — | SWEEP-3-13 | ✅ | #682 |
| SWEEP-3-19 | 二重テーマパイプラインの解消 | — | SWEEP-3-13 | ✅ | #682 |
| SWEEP-3-20 | メニューとツールチップを ravel-widgets へ | — | KIT-3, SWEEP-3-14〜3-17 | ✅ | #682 |
| SWEEP-3-21 | 設定フィールドのテスト経路（lock） | — | SWEEP-3-19, SWEEP-3-07 | ✅ | #682 |
| SWEEP-3-22 | 音声書き出しの重複を ravel-audio へ | — | SWEEP-3-13 | ✅ | #682 |
| SWEEP-4-01 | サーフェス階層のトークン | — | 波 3 | ⬜ | — |
| SWEEP-4-02 | ScrubInput の入力欄らしさ | — | SWEEP-4-01 | ⬜ | — |
| SWEEP-4-03 | ドックのドロップ表示とタブ下の枠 | — | 波 3 | ⬜ | — |
| SWEEP-4-04 | パネルの二重枠・ツールバーの溢れ・行フォント | — | SWEEP-4-03 | ⬜ | — |
| SWEEP-4-05 | Properties のレイアウト再設計 | — | SWEEP-4-02 | ⬜ | — |
| SWEEP-4-06 | Vector 行のリンクトグル | — | SWEEP-4-05 | ⬜ | — |
| SWEEP-4-07 | Outliner の非アクティブコンプの行 | — | SWEEP-4-04 | ⬜ | — |
| SWEEP-4-08 | ロケールの読み出しをスナップショットに | — | 波 3 | ✅ | #685 |
| SWEEP-4-09 | NodeEditor の言語切替と評価時間の表示 | — | SWEEP-4-08 | ✅ | #685 |
| SWEEP-4-10 | detach した窓をドロップ位置に開く | — | 波 3 | ✅ | #685 |
| SWEEP-5-01 | GPU デバイス喪失の実機確認 | — | 波 4 | ❓ | — |
| SWEEP-5-02 | macOS の device 喪失の検出と退役フレーム | — | SWEEP-5-04 | ✅ | #688 |
| SWEEP-5-03 | zero-copy の可否を session 単位と明記する | — | SWEEP-5-02 | ✅ | #688 |
| SWEEP-5-04 | gpui-ce-ravel フォークの小修正（lock） | — | 波 4 | ✅ | #688 |
| SWEEP-5-05 | 自動保存のタイマー | — | 波 4 | ✅ | #686 |
| SWEEP-5-06 | 評価エラーの原因を出し、型で分ける | — | 波 4 | ✅ | #686 |
| SWEEP-5-07 | コンパイル済みノード ID の衝突 | — | 波 4 | ✅ | #686 |
| SWEEP-5-08 | シェルチャンネルの `NodeOutput` / `Expression` | — | SWEEP-5-06 | ✅ | #686 |
| SWEEP-5-09 | 黙って無視する書き込みを明示エラーに | — | SWEEP-5-12 | ✅ | #686 |
| SWEEP-5-10 | 稀に落ちるテストに診断を足す | — | 波 4 | ✅ | #687 |
| SWEEP-5-11 | 計測の取り直しと計測ハーネスの嘘の分母 | — | 波 4 | ✅ | #687 |
| SWEEP-5-12 | 何も変えないジェスチャーが undo を積む | — | SWEEP-5-05 | ✅ | #687 |
| SWEEP-5-13 | Timeline の操作の正しさ | — | SWEEP-5-12 | ✅ | #687 |
| SWEEP-5-14 | Shift ボックス選択の拡張 | — | SWEEP-5-12 | ✅ | #687 |
| SWEEP-5-15 | ravel-ui の表示文字列 | — | 波 4 | ✅ | #687 |
| SWEEP-5-16 | UI 状態の変更を未保存として扱うか | — | SWEEP-5-05 | ✅ | — |
| SWEEP-5-17 | 公開パラメータの Vec4 型（フォーマット変更） | — | 波 4 | ✅ | #686 |
| SWEEP-5-18 | blast 後の孤立点 | — | 波 4 | ✅ | #672 |
| SWEEP-5-19 | rasterize の基底線幅を bbox が見ない | — | SWEEP-5-18 | ❓ | — |
| SWEEP-5-20 | ノード出力の小さな誤り | — | 波 4 | ✅ | #672 |
| SWEEP-5-21 | rustdoc の警告 | — | 波 5 の他の全単位 | ✅ | #687 |
| SWEEP-5-22 | プロキシ・OCIO 設定の扱いを決めて票を閉じる | — | 波 4 | ✅ | — |
| SWEEP-5-23 | 評価時間の表示位置の票を閉じる | — | 波 4 | ✅ | #685 |
| SWEEP-5-24 | LOW-CORE-04 を閉じる | — | 波 4 | ✅ | — |
