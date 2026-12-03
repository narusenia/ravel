# closed / medium — ドキュメント・リポジトリ構成

解決済みの medium 項目。個票は起票時のまま残し、各項目の **解決済み** 行が結果を記録している。

起票分すべて解決。未解決分の索引は [`../README.md`](../README.md)。

---

## MED-DOC-01 | docs | `docs/implementation/` に現役・ほぼ完了・陳腐化・非計画文書が混在し、完了履歴が 8 割超を占めている

> **解決済み**: `SWEEP-0-01`〜`03`（#650〜#652）。計画を `M*/` へ移し、状態を各 M の README 表に寄せた。`plan.md` と `docs/implementation/README.md` は削除し、`roadmap.md` と `backlog.md` から完了履歴を外した。

**該当**: `docs/implementation/README.md`, `docs/implementation/backlog.md` (1,502 行), `docs/implementation/roadmap.md` (1,206 行), `docs/implementation/plan.md` (241 行)

- トップレベルに 42 ファイル（34 本の `*-plan.md` + `docs/handoff/2026-08-08-hands-on-findings.md` 等）が並び、`README.md` のステータス分類が実態と乖離している（`M3-responsiveness/gpu-compositing.md` は 9 単位完了済みなのに `In progress`、`M6-expression/3d-scene.md` / `M6-expression/particle.md` / `M7-output-layer/layer-shell-wiring.md` / `M3-responsiveness/cache.md` / `M4-color/color-management.md` / `M8-platform/ci-cache.md` などは大半マージ済みなのに `Planned`、`M5-ux/panel-placement.md` は置換済みなのにトップレベル残留）。
- `plan.md` が「ステートフルシミュレーションや多層フレームキャッシュは未実装」「collapse/extract が未実装」など既に完了済みの内容を未実装と記述したまま。
- `backlog.md` は **382 完了行 vs 80 未完了行（82.7% が完了履歴）**、68 計画節のうち 43 節が 100% 完了済み。`roadmap.md` も 20 フェーズ中 15 フェーズが完了済みで、冒頭の `issues/ の 102 件` も実数（191 件）と食い違う。

**修正方針**: 完了済み計画を `done/` へ移し、`backlog.md`・`roadmap.md` から完了履歴を切り離して「今残っている作業」だけに絞る。`plan.md` は `roadmap.md` / `README.md` へ統合して廃止する。

## MED-DOC-02 | docs | `agent-api-reference.md`（333 KB）と `ui-impl-status.md`（125 KB）が手書きモノリス化し、コードと乖離している

> **解決済み**: `SWEEP-0-13`（#658）。`agent-api-reference.md` を 12 クレートの入口索引（シグネチャ無し）に縮め、`ui-impl-status.md` を 1 行 400 バイト以内の機能マトリクスにしてノード数の誤記と `Color` 行の矛盾を直した。

**該当**: `docs/agent-api-reference.md` (4,600 行 / 333 KB), `docs/ui-impl-status.md` (456 行 / 125 KB)

- `docs/agent-api-reference.md` は「コンパクトな地図」の意図に反して 4,600 行の手書き API ダンプになっており、しかも 12 クレート中 4 クレート（`ravel-gpu`, `ravel-media`, `ravel-audio`, `ravel-i18n`）の節が欠落している。
- `docs/ui-impl-status.md` は 1 行あたり 2,000〜3,568 バイトに達する巨大な表セルを含み diff が読めない上、組み込みノード数を L21 で「43 型」、L93 で「40 型」と誤記している（実装 `builtin.rs` は ~127–130 型）。また L120 で `Color` を「将来: 専用ウィジェット」と書きながら直上の L116–118 で `ColorPicker` を記載する自己矛盾がある。

**修正方針**: `agent-api-reference.md` は手書きシグネチャを廃止してクレート/モジュール単位の短い入口索引にする（詳細はソース / `cargo doc` を正とする）。`ui-impl-status.md` は `specifications/ui/*.md` と統合または簡潔な機能マトリクスへ縮約する。

## MED-DOC-03 | docs | `issues/README.md` とルート `README.md` / `README_ja.md` の記載が大きく陳腐化している

> **解決済み**: `SWEEP-0-14`（#655）。`issues/README.md` を未解決のクラスタと件数だけにし、ルート `README.md` / `README_ja.md` を現行構成（レイヤーネットワーク、GPUI-CE、`ravel` / `ravel-cli`）に書き直した。

**該当**: `issues/README.md:3, 21, 55-287`, `README.md`, `README_ja.md`

- `issues/README.md` は「8 クレート、約 9.1 万行」（実態: 12 クレート、36.8 万行）のまま。さらに「未解決分だけを扱う」と明記しつつ、293 行中約 230 行が解決済み issue の解説になっている。
- ルート `README.md`（6 月更新）と `README_ja.md` は廃止済みの旧アーキテクチャ（タイムラインをシーケンスノードの糖衣構文とする記述）、Lua (`mlua`) スクリプティング、OpenColorIO、OpenFX を主要機能として掲げ、`README_ja.md` は `GPUI (Zed由来)` のままになっている。

**修正方針**: `issues/README.md` から解決済みの長文解説を `closed/README.md` へ逃がして未解決クラスタ中心へ整理し、ルート `README.md` / `README_ja.md` を現行の `REQ-LAYER` + `GPUI-CE` + 2 バイナリ（`ravel` / `ravel-cli`）構成へ書き直す。

## MED-DOC-04 | repo | `.claude/skills/` のリンク欠落と、未追跡の引き継ぎファイル・`.DS_Store` の残存

> **解決済み**: `SWEEP-0-04`（#652）。`.claude/skills/ravel-docs` のリンクを足し、ルートの引き継ぎファイルと `.DS_Store` を片付けた（引き継ぎは `docs/handoff/` に置く）。

**該当**: `.claude/skills/`, `.session-progress.md`, `handoff_2026-10-07.md`, `handoff_2026-10-27.md`, `crates/.DS_Store`

- `.claude/skills/` には `.agents/skills/` の 7 スキル中 6 個しかシンボリックリンクが張られておらず、**`ravel-docs` が欠落している**（`docs/README.md` が利用を推奨しているにもかかわらず）。
- リポジトリルートに未追跡のセッション引き継ぎファイル 3 件（`.session-progress.md`, `handoff_2026-10-07.md`, `handoff_2026-10-27.md`）と、各ディレクトリに `.DS_Store`（4 箇所）が残存している。

**修正方針**: `.claude/skills/ravel-docs` のシンボリックリンクを追加し、不要な未追跡引き継ぎファイルと `.DS_Store` を清掃する。
