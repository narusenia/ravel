# [HIGH-40] ドキュメントの肥大化・8 層乱立・手作業同期ルールが PR ごとの開発速度を大きく削っている

**解決済み**: `SWEEP-0-01`〜`03`（#650〜#652）、`SWEEP-0-13`（#658）、`SWEEP-0-14`（#655）。状態の置き場を各マイルストーンの `M*/README.md` の表 1 か所にし（ADR-0001）、「行を消さない」ルールを撤廃した。`roadmap.md` / `backlog.md` / `issues/README.md` から完了履歴を外し、`done/` と `archive/` は `M*/` へ畳んだ。`agent-api-reference.md` はシグネチャの無い入口索引に、`ui-impl-status.md` は機能マトリクスに縮めた。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | docs / process |
| 領域 | docs / issues / .agents |
| 該当 | `docs/` (203 ファイル, 55,850 行, 3.66 MB), `issues/` (53 ファイル, 7,651 行), `.agents/` (30 ファイル, 4,680 行), `docs/dev/doc-checklist.md` |

## 現状

### 1. コード比 30.7%（4.29 MB / 68,181 行）に達する文書量と、40% 超の完了済み履歴の滞留

| 領域 | ファイル数 | 行数 | 容量 |
|---|---:|---:|---:|
| `crates/` (`.rs`) | 428 | 368,164 | 13.98 MB |
| `docs/` 全体 | 203 | 55,850 | 3.66 MB |
| ├─ `docs/implementation/`（うち `done/` 54 件・`archive/` 55 件） | 151 | 38,579 | 2.39 MB |
| ├─ トップレベル `docs/*.md`（`agent-api-reference`, `ui-impl-status` 等） | 4 | 5,993 | 501 KB |
| `issues/`（うち `closed/` が 80.7%） | 53 | 7,651 | 470 KB |
| `.agents/`（rules + skills） | 30 | 4,680 | 154 KB |

- `docs/implementation/` の `done/`（16,545 行）、`archive/`（2,658 行）、`issues/closed/`（6,174 行）、さらに `backlog.md` の完了行（382 / 462 行 = **82.7%**）と `roadmap.md` の完了フェーズ（**15 / 20 フェーズ**）を合わせると、**全文書の 40% 超が過去の完了履歴**のまま現行ディレクトリに居座っている。

### 2. PR ごとに 4〜6 文書の手動同時更新を強制する維持コスト

- `docs/dev/doc-checklist.md` は 15 種のコード変更トリガーと 11 種の計画・課題変更トリガーに対し、同一 PR での手動更新を要求している（例: パネルやウィジェット追加で `specifications/ui/` + `ui-impl-status.md` + `dev/add-*.md` + `agent-api-reference.md` + `backlog.md` + `roadmap.md` + `implementation/README.md` + `REQ-*.md`）。
- さらに `doc-checklist.md` は `backlog.md` の完了行削除を禁止しており、ファイルサイズが単調増加する設計になっている。
- 情報レイヤーが **8 層**（`.agents/rules` / `docs/dev` / `agent-api-reference` & `gpui-ui-guide` / `docs/specifications` / `docs/ui-impl-status.md` / `docs/requirements` / `docs/implementation` / `issues`）に分裂しており、1 つの UI 機能に関する記述が最大 10 ファイルに分散している。

### 3. 手動維持の限界による深刻な陳腐化

- `docs/agent-api-reference.md`（**333 KB / 4,600 行**）: ソースのシグネチャを手書き複製しているが、12 クレート中 4 クレート（`ravel-gpu`, `ravel-media`, `ravel-audio`, `ravel-i18n`）の節が存在しない。
- `docs/ui-impl-status.md`（**125 KB / 456 行**）: 1 行 3,568 バイトに達する表セルを持ち、組み込みノード数を「40 型」「43 型」と誤記（実装は ~127–130 型）。
- `issues/README.md`（293 行）: 「8 クレート、約 9.1 万行」のまま（実態は 12 クレート・36.8 万行）で、「未解決分だけを扱う」と書きつつ約 230 行が解決済み案件の記述。
- ルート `README.md` / `README_ja.md`: 廃止済みの旧設計（Sequence ノード上のシンタックスシュガー、Lua / `mlua`、OpenFX）を現行機能として記載したまま。

## 影響

- 実装そのものよりドキュメントの同期・整合性合わせに費やす時間とコンテキスト消費が肥大化し、開発速度を明確に落としている。
- エージェント・人間ともに「どれが最新か」を判別するための探索コストが高い。

## 修正方針

1. **完了履歴を現行索引から切り離す**: `backlog.md`・`roadmap.md`・`issues/README.md` は**未完了項目のみ**を保持し、完了履歴は git log（または必要なら別アーカイブ 1 箇所）へ逃がす。「行を消さない」ルールを撤廃する。
2. **手書き API ダンプを廃止する**: `docs/agent-api-reference.md`（333 KB）はコードと必ず乖離するため、クレート別の短い入口マップ（数百行以内）に圧縮するか `cargo doc` / ツール生成へ置き換える。
3. **ドキュメント層を整理・統合する**: 役割が重複している `ui-impl-status.md` と `specifications/ui/*.md`、`plan.md` と `roadmap.md` / `implementation/README.md` を統合・削減し、`doc-checklist.md` の必須更新先を最小限に絞る。
4. 具体的な陳腐化箇所の個別タスクは [medium-docs-repo.md](medium-docs-repo.md)（`MED-DOC-01`〜`MED-DOC-04`）で追跡する。
