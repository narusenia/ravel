# M12: デザインシステム刷新・`gpui-component` 脱却・Properties / ContextMenu / NodeEditor 全面見直し

状態: 計画済み（M10 完了後・M11 より先に着手）。

完了条件: 表の全行が ✅ か ❌ になること。各単位の設計・完了条件は [`ui-design-and-node-editor-overhaul.md`](ui-design-and-node-editor-overhaul.md) が正。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

> M10 の `OVERHAUL-4-04`（旧 `SWEEP-4-01`〜`4-07` / `HIGH-47`）の UI 視認性・サーフェス階層・Properties 再設計は、二度手間を避けるため本マイルストーン（`UIDS-01`〜`05`）へ発展統合した。

## 計画

- [`ui-design-and-node-editor-overhaul.md`](ui-design-and-node-editor-overhaul.md)（Linear 的モダンさ × Houdini 的プロ感を軸としたデザインシステム、`gpui-component` 完全脱却、コンパクトなコンテキストメニュー、Properties・Dock・Node Editor 全面刷新の実装計画）

## 単位

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| UIDS-01 | Linear × Houdini デザインシステム＆多段サーフェストークン刷新（`tnum`・型スケール・ダーク明度階層修正、SWEEP-4-01） | REQ-UI-001 | OVERHAUL-4-05 | ⬜ | — |
| UIDS-02 | コアウィジェット刷新（`ScrubInput` プロ DCC 再構築、`Select`/`CollapsibleSection`/`Slider`/`Radio`/`Progress` 自前化、`ColorPicker`/`Curve`/`Ramp`/`Tooltip` 刷新、SWEEP-4-02） | REQ-UI-001 | UIDS-01 | ⬜ | — |
| UIDS-03 | 自前 `ravel-dock` タブバー＆ペインクローム刷新（フォーカス中ペイン強調・二重ボーダー撤去・スプリッタ/ドロッププレビュー修正、SWEEP-4-03/4-04） | REQ-UI-001 | UIDS-02 | ⬜ | — |
| UIDS-04 | コンパクトなコンテキストメニュー刷新（自前 `ContextMenu`/`Popover`＋全パネルのメニュー項目棚卸し・ショートカット表示・整理） | REQ-UI-001 | UIDS-02 | ⬜ | — |
| UIDS-05 | Properties パネル全面刷新（固定ヘッダ・検索/フィルタ・2 カラム整列＋チャネル状態色＋右クリック集約・複数選択一括編集・折りたたみ永続化、`HIGH-47`, SWEEP-4-05〜4-07） | REQ-UI-001 | UIDS-03, UIDS-04 | ⬜ | — |
| UIDS-06 | 残存 `gpui-component` 依存の完全撤去（`Dialog`/`Notification`/`DataTable`/`Settings`/`TitleBar`/`AppMenuBar`/`Root` 移行・二重テーマ廃止） | REQ-UI-001 | UIDS-04, UIDS-05 | ⬜ | — |
| UIDS-07 | Node Editor マウス操作統一・ワイヤー操作フル装備・型色グラデーションワイヤー・DAG 自動レイアウト刷新（`NGR-4/6/7`） | REQ-UI-002 | UIDS-04 | ⬜ | — |
| UIDS-08 | Node Editor 未接続コア機能配線（リネーム・折りたたみ・カラー・`SubgraphTemplate`）・エラー/警告バッジ・曖昧検索パレット・ショートカット完備 | REQ-UI-002 | UIDS-05, UIDS-07 | ⬜ | — |
| UIDS-09 | Node Editor グラフ整理ツール一式（Backdrop フレーム・Sticky Note・Align/Distribute・グラフ内検索 `Cmd+F`・ミニマップ） | REQ-UI-002 | UIDS-08 | ⬜ | — |
| UIDS-10 | Node Editor 画像系ノード内ミニサムネイル表示（ON/OFF トグル・非同期低解像度サムネイル・ズーム LOD 連動） | REQ-UI-002 | UIDS-09 | ⬜ | — |
