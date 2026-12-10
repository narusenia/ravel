# 監査票の一掃計画（issues/ 未解決 110 件）

> 状態と単位表は [`README.md`](README.md)。単位 ID（`SWEEP-*`）は変えない。
> docs の構成は [ADR-0001](../../adr/0001-docs-structure.md)。

## 背景

`issues/` には未解決の票が 110 件ある（high 14 / medium 42 / low 54）。
2026-12 の包括監査で開発速度・構造・依存・文書・性能・UI の票が一度に
増え、既存のロードマップのフェーズ割り当て（クラスタ単位）では回収しきれ
なくなった。

票の多くは同じファイルを別方向から触る。`properties.rs` には HIGH-38 /
HIGH-46 / HIGH-47 / MED-APP-50 / LOW-APP-12 / LOW-APP-31 / LOW-APP-35 が
集まり、`ravel-core/src/eval.rs` には MED-CORE-14 / MED-CORE-20 /
LOW-CORE-09 / MED-MED-13 が集まる。票ごとに直すと衝突し、構造の分割を
先にやると小さな修正がすべて大移動と競合する。

## 目的

- 110 件すべてを、この計画の単位か既存計画の単位に 1 回だけ対応させる
- `ravel-impl --multi --merge` で並列実行・自動マージできる形に単位を切る
- 小さい性能修正を構造分割より先に入れ、分割時の大移動と競合させない
- 開発速度（ビルド・CI・文書の同期税）を最初に直し、後続の全単位を速くする

## 決定済み事項

利用者が承認済み。この計画では蒸し返さない。

1. **MED-CORE-08 / MED-APP-11**: クラッシュ復旧ジャーナルとスレッドプール群
   （`EvalPool` / `DecodePool` / チャネル / `io_runtime`、`GraphMutation`）は
   **削除**する。`tokio` / `bincode` 依存も外す。MED-APP-11 は「削除で解決」
   として閉じる
2. **HIGH-40**: backlog / roadmap / issues 索引から完了履歴を外し、「行を
   消さない」ルールを撤廃する。docs は姉妹リポジトリ tsukumoe の構成
   （ADR-0014）に揃えて再編する（`SWEEP-0-01`〜`0-04`）
3. **運用**: 単位ごとに PR、`ravel-impl --multi --merge` で並列実行・自動マージ
4. **low 54 件も全部含める**。同じファイルを触る high / medium の単位に
   相乗りさせてよい

## 単位設計の規則

並列・自動マージを安全にするための規則。単位の切り方はすべてこれに従う。

### R1. 同じ波で並列に走る単位は、触るファイルが重ならない

各単位に「主に触るファイル」を書いた。同じ波の中で、依存で結ばれていない
2 単位のファイル集合は交わらない。交わる組には依存を張って直列にした。
実装中に記載外のファイルを触る必要が出たら、**同じ波の他単位の記載と
交わらないことを確かめてから**触る。交わるなら止めて依存を足す。

### R2. `Cargo.lock` を変える単位は直列にする

依存の追加・削除・版上げ・フォークの rev 更新は `Cargo.lock` を書き換える。
`Cargo.lock` の衝突は機械的に解けても自動マージを止めるので、同じ波の中で
`Cargo.lock` を変える単位はすべて 1 本の鎖に並べた（表の「lock」印）。
`Cargo.lock` の変更は手元で見えない他プラットフォームを壊しうるので、
3 OS の CI の緑を完了条件に含める。

### R3. 波の境界は依存として扱う

波 N の単位は、表に明記が無ければ**波 N-1 の全単位のマージ**を暗黙の依存に
持つ。波をまたいで並列に走らせない（R1 の保証が波の中でしか成り立たない
ため）。既存計画の単位を参照する場合（`PLUG-1` / `KIT-3` / `SET-9` など）も
同じ扱いで、その単位が置かれた波の中で走らせる。

### R4. 単位の PR は issues/ と状態表を触らない

票の閉鎖（`issues/` から外す、索引の件数を直す）と状態表の更新は、
**マージ後に呼び出し側（`ravel-impl` の §7）が main 上で直列に行う**。
並列単位が同じ `issues/medium/*.md` や索引を書き換えて衝突するのを防ぐ。
`SWEEP-0-01` がこの手順を `ravel-impl` の skill に書き込む。

### R5. 実装が正

個票の修正方針が実装と食い違う箇所は、コードを確認して各単位に注記した
（「個票と実装の食い違い」節）。単位に着手するときも、行番号ではなく
シンボル名で探し直す。

## 前提（波 0 の前に済ませること）

- **P1. 利用者の未コミットの `issues/` 変更を main に入れる。** HIGH-36〜48、
  `medium/build-ci-deps.md`、`medium/docs-repo.md` などの新しい票は
  作業ツリーにしか無い。worktree は main から切るので、入るまで単位から
  票が見えない
- **P2. この計画を承認し、波 0 の単位だけを現行形式で `backlog.md` に登録
  する。** `SWEEP-0-01` 自体が `ravel-impl` で走るので、現行の解決経路
  （`scripts/docs.sh` が backlog の行を引く）で引ける必要がある。
  `SWEEP-0-01` 以降は新しい構造（マイルストーンの README 表）から引く

## 波の全体像

| 波 | 主題 | 単位数 | 並列度 |
|---|---|---|---|
| 0 | 開発速度（docs 再編・ビルド・CI・UI 検証経路） | 14 | 先頭 4 単位は直列、残りは 4 本の鎖で並列 |
| 1 | 削除と依存整理 | 9 | 3 本の鎖（lock の鎖が最長） |
| 2 | 局所性能 | 22 | ほぼ並列（鎖は短い） |
| 3 | 構造 | 22（+ 既存 `PLUG-1`） | ほぼ直列。パネル分割の 4 単位だけ並列 |
| 4 | UI の見た目 | 10 | 3 本の鎖 |
| 5 | 既存計画分と残り | 24 | 依存の鎖を除き並列 |
| 計 | | **101**（+ 既存 4 単位を参照） | |

性能（波 2）を構造（波 3）より先に置くのは、数十〜数百行の性能修正を先に
入れておけば、パネル分割や `ProjectState` 分割の大移動がそれらと競合しない
ため。逆順だと、分割後のファイル配置に合わせて性能修正を全部書き直す。

---

## 波 0: 開発速度

docs 再編（`SWEEP-0-01`〜`0-04`）は他の全単位が触る backlog / roadmap と
状態表の置き場を書き換えるので、**波 0 の先頭で直列に流す**。並列の単位は
`SWEEP-0-04` のマージ後に流す。

### docs 再編の目標構造

tsukumoe の ADR-0014 に揃える。Ravel 向けの調整点は末尾の表。

- `docs/implementation/roadmap.md`: マイルストーンと完了条件だけ（1 画面）
- `docs/implementation/M{n}-{name}/`: マイルストーンごとのディレクトリ。
  計画 1 本 = 1 ファイル。冒頭に REQ-ID・状態・依存
- 状態は各マイルストーンの `README.md` の表だけで管理する。`done/` や
  `archive/` への移動で状態を表さない（`done/` と `archive/` は解体する）
- `docs/implementation/backlog.md`: 予定の決まっていない項目だけ、200 行程度まで
- 終わった計画は残すが更新しない。残す価値のある設計判断は
  `specifications/` か ADR へ（一括抽出はしない。各単位の通常の文書ルールで
  必要になったときに移す）
- `docs/adr/`: 設計判断の記録。`0000-template.md` と、最初の ADR として
  `0001-docs-structure.md`
- `docs/handoff/`: セッション引き継ぎ。古いものは削除する（git 履歴に残る）
- ファイル名は kebab-case。`-plan` / `-design` 等の接尾辞と日付を付けない
  （`docs/handoff/` の引き継ぎファイルだけは日付を付ける — tsukumoe と同じ）

#### フェーズとマイルストーンの対応案

既存ロードマップのフェーズを、内容の近いものでマイルストーンに束ねる。
個々の計画ファイルの振り分けは `SWEEP-0-02` / `0-03` が roadmap の各
フェーズ節（どの計画がどのフェーズか）を見て決める。どのフェーズにも
書かれていない計画は、主題が最も近い M に置き、PR 本文に一覧を出す。

| M | ディレクトリ | 吸収するフェーズ | 代表的な計画（現ファイル名） |
|---|---|---|---|
| M0 | `M0-foundation/` | TASK-ID 世代（`archive/`）、初期の基盤 | `archive/task-*`、`M0-foundation/layer-network-model.md`、`M0-foundation/gpui-command-focus-refactor.md`、`M0-foundation/playback-foundation.md`、`M0-foundation/developer-docs.md` |
| M1 | `M1-correctness/` | A, A2, A3, A4, A5, A6, B3 | `M1-correctness/data-safety.md`、`M1-correctness/audio-correctness.md`、`M1-correctness/pointer-feedback.md`、`M1-correctness/result-provenance.md`、`M1-correctness/render-warning-channel.md` |
| M2 | `M2-format/` | B, B2 | `M2-format/asset-identity.md`、`M2-format/discrete-keyframes.md`、`M2-format/parameter-groups.md`、`M2-format/exposed-parameters.md` |
| M3 | `M3-responsiveness/` | C, C2, C3, C4 | `M3-responsiveness/settings-screen.md`、`M3-responsiveness/cache.md`、`M3-responsiveness/gpu-compositing.md`、`M3-responsiveness/zero-copy-viewer.md`、`M3-responsiveness/render-export.md`、`M8-platform/gpu-device-loss-recovery.md` |
| M4 | `M4-color/` | CM | `M4-color/color-management.md` |
| M5 | `M5-ux/` | UX, E | `M5-ux/workflow-ux.md`、`done/viewer-*-plan.md`、`M5-ux/tool-system.md` |
| M6 | `M6-expression/` | D, F | `M6-expression/effects-library.md`、`M6-expression/typography.md`、`M6-expression/particle.md`、`M6-expression/style-attributes.md`、`M6-expression/vector-field.md` |
| M7 | `M7-output-layer/` | G | `M7-output-layer/layer-shell-wiring.md`、`M7-output-layer/motion-blur.md` |
| M8 | `M8-platform/` | H, I | `M8-platform/gpu-backend.md`、`M8-platform/plugin-system.md`、`M8-platform/ofx-host.md`、`M8-platform/gpui-kit-migration.md`、`M8-platform/gpu-resident-geometry.md` |
| M9 | `M9-audit-sweep/` | （新設）この計画 | `audit-sweep-plan.md` |

#### Ravel 向けの調整点

| 項目 | tsukumoe | Ravel | 理由 |
|---|---|---|---|
| 単位 ID | `M{n}-NN` | **既存 ID を維持**（`SET-9`、`PLUG-1`、`SWEEP-0-01` …） | ID はソースの doc コメント、`issues/`、PR 履歴、Plane の写しから参照されている。振り直すと参照が全部切れる |
| 状態の表記 | 「完了」等の語 | **既存の記号を維持**（✅ 🟡 ⬜ ❓ ❌） | `ravel-impl` / `plane-sync` / `scripts/docs.sh` が記号を解釈している。語に変えると 3 か所の解釈を同時に直す必要があり、得るものが無い |
| `issues/` | 無い | **残す**。索引は未解決分だけ、`closed/` は現状維持（更新しない） | 票は実装単位ではない（完了条件を持たない）という既存の区別を保つ |
| `archive/tasks/`（52 本） | 無い | 削除する（利用者決定 2026-12-01） | 現行設計ではなく経緯の記録だけ。git 履歴に残る |
| 計画でない文書 | — | `docs/dev/perf-baseline.md` → `docs/dev/perf-baseline.md`、`docs/specifications/path-channel.md` → `docs/specifications/path-channel.md`、`docs/handoff/2026-08-08-hands-on-findings.md` → `docs/handoff/2026-08-08-hands-on-findings.md`、`plan.md` → 削除（中身は roadmap と specifications へ） | 計画ディレクトリには計画だけを置く |
| `docs/implementation/README.md` | 無い | 削除。索引の役は roadmap と各 M の README が持つ | `scripts/docs.sh` の「索引から辿れない文書」検査の許可リストを差し替える |

### SWEEP-0-01 状態の置き場をマイルストーン表へ移す

- **対象票**: HIGH-40（方針 1 と 3）、MED-DOC-01（ステータス分類の乖離と完了履歴）
- **作業**:
  - `docs/adr/0000-template.md` と `docs/adr/0001-docs-structure.md` を作る。
    ADR-0001 は上の目標構造・フェーズ対応・調整点を記録する
  - `docs/implementation/M0-foundation/`〜`M9-audit-sweep/` に `README.md` を
    作り、`backlog.md` の各節の単位表を該当 M の表へ移す（列: ID / 単位 /
    REQ / 依存 / 状態 / PR）。この時点では計画ファイルを動かさず、表の
    リンクは現在のパスを指す
  - `roadmap.md` をマイルストーン表（1 画面）に書き直す。フェーズ節の
    「順序の根拠」のうち残す価値のあるものは ADR-0001 の付録か各 M の
    README の冒頭へ移す
  - `backlog.md` を「予定の決まっていない項目」だけにする（現在の
    「計画外の課題」「まだ計画の無いもの」「要件の残り」）。200 行程度
  - この計画を `M9-audit-sweep/README.md`（単位表）と `audit-sweep.md`
    （本文）へ移す
  - **「行を消さない」ルールを撤廃**し、新しい規則を書く:
    `docs/dev/doc-checklist.md`（必須更新先を最小化）、`AGENTS.md`
    （Repository map と Important references）、`.agents/rules/documentation.md`、
    `docs/README.md`
  - 道具を新しい置き場に追随させる: `scripts/docs.sh`（ID 解決を
    `M*/README.md` の表から引く。索引検査の許可リストを roadmap と
    `M*/README.md` に差し替える）、`.agents/skills/ravel-impl/SKILL.md`
    （§2 の依存判定と §7 の状態更新の参照先、R4 の票閉鎖手順）、
    `.agents/skills/ravel-docs/SKILL.md`、`.agents/skills/plane-sync/SKILL.md`
- **主に触るファイル**: `docs/adr/`（新規）、`docs/implementation/{roadmap,backlog,README}.md`、
  `docs/implementation/M*/README.md`（新規）、`docs/dev/doc-checklist.md`、
  `docs/README.md`、`AGENTS.md`、`.agents/rules/documentation.md`、
  `scripts/docs.sh`、`.agents/skills/{ravel-impl,ravel-docs,plane-sync}/SKILL.md`
- **依存**: P1, P2
- **完了条件**:
  - `scripts/docs.sh id SET-9` と `scripts/docs.sh id SWEEP-0-02` が新しい
    README 表から状態と依存を返す
  - `roadmap.md` が 1 画面（40 行程度）に収まり、`backlog.md` が 200 行程度
  - `docs/dev/doc-checklist.md` に「行を消さない」が無く、状態更新先が
    「該当 M の README 表」の 1 か所になっている
  - `ravel-impl` の §2 が新しい表を引くことを、ドライランで `SWEEP-0-02` の
    依存判定が通ることで確かめる
  - `mise run docs:check` が通る。`AGENTS.md` と各ルールファイルが 200 行以下

### SWEEP-0-02 現行計画の移動とリネーム

- **対象票**: MED-DOC-01（トップレベルの混在、`plan.md` の陳腐化）
- **作業**: トップレベルの計画 38 本を対応表に従って `M*/` へ移し、
  接尾辞と日付を落とす（例: `M3-responsiveness/cache.md` → `M3-responsiveness/cache.md`、
  `M5-ux/workflow-ux.md` → `M5-ux/workflow-ux.md`）。計画でない 3 本を
  上の表のとおり移し、`plan.md` を削除する（「未実装」と書いた既に実装済みの
  記述は捨て、現在も正しい概要は `docs/specifications/architecture.md` か
  roadmap へ）。各計画の冒頭を REQ-ID・状態・依存の 3 行に揃える（状態は
  README 表へのリンクにし、本文に状態を二重に持たない）。移動で壊れる
  相対リンクを `docs/`・`issues/`・`.agents/`・`AGENTS.md`・`scripts/` と
  ソースの doc コメント（`crates/**/*.rs`）で直す
- **主に触るファイル**: `docs/implementation/*.md`（移動）、`docs/dev/perf-baseline.md`、
  `docs/specifications/path-channel.md`、`docs/handoff/`（新規）、
  `docs/implementation/M*/README.md`（リンク）、リンク元の文書とソース
- **依存**: SWEEP-0-01
- **完了条件**: `docs/implementation/` 直下が `roadmap.md` / `backlog.md` /
  `M*/` だけになる。`git grep -n 'implementation/[a-z0-9-]*-plan\.md'` が
  `done/` 配下の参照を除いて 0 件。`mise run docs:check` が通る。
  `cargo doc` を回さなくてよい（doc コメントのパス文字列の書き換えだけ）

### SWEEP-0-03 完了計画と archive の再配置

- **対象票**: HIGH-40（方針 1 の完了履歴の切り離し）
- **作業**: `done/` の 54 本と `archive/task-*-plan.md` 3 本を対応表に従って
  `M*/` へ移し、`archive/tasks/` 52 本は削除して、`done/` と `archive/` を
  消す。完了した計画は**中身を書き換えない**（ADR-0014 の「残すが更新しない」）。
  リンクだけを直す。M の README 表に完了行として載せる
- **主に触るファイル**: `docs/implementation/` の `done/`・`archive/`（移動）、
  `docs/implementation/M*/README.md`、リンク元の文書とソース、
  `scripts/docs.sh`（`done/` / `archive/` を除外していた検査）
- **依存**: SWEEP-0-02
- **完了条件**: `done/` と `archive/` が存在しない。`git grep -n 'implementation/\(done\|archive\)/'`
  が 0 件。`mise run docs:check` が通る

### SWEEP-0-04 引き継ぎファイルの整理と skill リンク

- **対象票**: MED-DOC-04
- **作業**: `.claude/skills/ravel-docs` のシンボリックリンクを足す。
  リポジトリ直下の未追跡ファイル `handoff_2026-10-07.md` /
  `handoff_2026-10-27.md` / `handoff_2026-12-01.md` / `.session-progress.md`
  は**利用者のもの**なので、実行時に 1 件ずつ「`docs/handoff/` へ移す /
  削除する / 残す」を利用者に確認してから処理する。移す場合の名前は
  `docs/handoff/2026-10-07.md` の形。`.gitignore` に `handoff_*.md` と
  `.session-progress.md` を足すかも同じ確認で決める。`.DS_Store` は既に
  `.gitignore` 済みで追跡されていないので、リポジトリの変更は無い
- **主に触るファイル**: `.claude/skills/ravel-docs`（新規リンク）、
  `docs/handoff/`、`.gitignore`
- **依存**: SWEEP-0-03
- **完了条件**: `.claude/skills/` に `.agents/skills/` の 7 スキルすべてのリンクが
  ある。リポジトリ直下に引き継ぎファイルが無い（利用者が「残す」と決めた
  ものを除く）。確認の結果を PR 本文に書く

### SWEEP-0-05 dev プロファイルと pre-commit を軽くする

- **対象票**: HIGH-36
- **作業**: `profile.dev` のワークスペースクレートを `opt-level = 0` に戻し、
  `gpui-ce` / `taffy` の高 opt-level は残す。対話実行用に
  `[profile.dev-interactive]`（`inherits = "dev"`、計算の重い 6 クレートだけ
  opt-level を上げる）を作り、`mise run dev` から起動する。`lefthook.yml` の
  pre-commit から `clippy` を外し、`pre-push` へ移す。`AGENTS.md` の
  「`git commit` に 10 分のタイムアウトを与えよ」を新しい hook に合わせて直す
- **主に触るファイル**: `Cargo.toml`（`[profile.*]`）、`lefthook.yml`、
  `mise.toml`、`AGENTS.md`、`docs/dev/workflow.md`
- **依存**: SWEEP-0-04
- **完了条件**: `ravel-core` を 1 行変えたあとの `cargo test -p ravel-core --lib`
  の再ビルド時間を変更前後で測って PR に書く（loadavg も記録）。
  `mise run dev` で起動した Viewer の再生が変更前の `cargo run` と同等で
  あることを目視で確かめる。`*.rs` だけのコミットで clippy が走らない

### SWEEP-0-06 ツールチェーンと MSRV を固定する

- **対象票**: MED-BLD-06
- **作業**: `rust-toolchain.toml` と `[workspace.package] rust-version` を足し、
  各クレートに `rust-version.workspace = true` を書く。`.cargo/config.toml` の
  高速リンカ設定は Windows / Linux で効果を測ってから足す（効かなければ
  足さない）
- **主に触るファイル**: `rust-toolchain.toml`（新規）、`Cargo.toml`、
  `crates/*/Cargo.toml`、`mise.toml`
- **依存**: SWEEP-0-05（`Cargo.toml` / `mise.toml`）
- **完了条件**: `mise` を通さない `cargo --version` が `rust-toolchain.toml` の
  版を返す。3 OS の CI が緑

### SWEEP-0-07 CI の穴を塞ぐ（ffmpeg の ravel-app と Action の固定）

- **対象票**: MED-BLD-01、MED-BLD-04
- **作業**: `ffmpeg` ジョブに `-p ravel-app --features ffmpeg` の clippy と
  対象テストを足す。外部 Action をすべてフルコミット SHA に固定し、版を
  コメントに併記する
- **主に触るファイル**: `.github/workflows/ci.yml`
- **依存**: SWEEP-0-04
- **完了条件**: `ravel-app` の `#[cfg(feature = "ffmpeg")]` に意図的な
  コンパイルエラーを入れた一時コミットで CI が赤くなることを確かめてから戻す
  （変異注入）。`git grep -n 'uses: .*@v[0-9]' .github/` が 0 件

### SWEEP-0-08 CI の重複ビルドと監査の欠落

- **対象票**: MED-BLD-02、MED-BLD-03
- **作業**: `ffmpeg` ジョブに docs-only ガード（`scope`）と Homebrew の
  キャッシュを入れる。`check` ジョブの clippy と test の二重コンパイルを
  減らす。`docs-check` ジョブ、Linux の `ravel-cli` と
  `cargo check --workspace`、定期実行の `cargo-deny`（advisories /
  licenses / bans）を足す
- **主に触るファイル**: `.github/workflows/ci.yml`、`deny.toml`（新規）
- **依存**: SWEEP-0-07（同じファイル）
- **完了条件**: docs だけの push で `ffmpeg` ジョブがスキップされる。
  `docs-check` ジョブがリンク切れを入れた一時コミットで赤くなる。
  Linux ジョブが緑。`cargo deny check` の初回結果（既知の警告）を PR に書く

### SWEEP-0-09 クレート単位の不要依存と log の残り（lock）

- **対象票**: MED-BLD-05（コア以外の部分）、LOW-BLD-01、LOW-BLD-02
- **作業**: `ravel-app` の `rayon`、`ravel-nodes` の `pollster` を消す。
  `ravel-gpu` / `ravel-media` の `anyhow` を `[dev-dependencies]` へ移す。
  `ravel-cli` の `ravel-gpu` を `default-features = false` にする。
  `log::*` の 13 箇所を `tracing::*` に置き換え、`ravel-gpu` / `ravel-nodes`
  から `log` を外す。`ravel-app` の `wgpu` を非 macOS の依存に移す
  （コア側の `tokio` / `bincode` / `rayon` / `tracing-subscriber` は波 1）
- **主に触るファイル**: `crates/{ravel-gpu,ravel-nodes,ravel-app,ravel-media,ravel-cli}/Cargo.toml`、
  `Cargo.lock`、`crates/ravel-gpu/src/{device,buffer_pool,staging,texture_pool,transfer}.rs`、
  `crates/ravel-nodes/src/rasterize/mod.rs`、`crates/ravel-app/src/workspace.rs`
- **依存**: SWEEP-0-06（`crates/*/Cargo.toml`）
- **完了条件**: `cargo tree -p ravel-cli -e normal | grep -c notify` が 0。
  `git grep -n '\blog::' crates/` が 0 件。3 OS の CI が緑

### SWEEP-0-10 live-edit を起動フラグで隔離して開く

- **対象票**: HIGH-48（方針 1）
- **作業**: `ravel --live-edit-socket <path>`（環境変数でも可）で、グローバル
  `settings.toml` を書き換えずに隔離ソケットを開く。終了時にソケットを消す。
  `docs/dev/testing.md` の「設定を退避して書き換え、終わったら戻す」手順を
  このフラグに置き換える
- **主に触るファイル**: `crates/ravel-app/src/main.rs`、`crates/ravel-app/src/live_edit/`、
  `crates/ravel-cli/src/mcp.rs`（`--attach` のソケット指定）、`docs/dev/testing.md`
- **依存**: SWEEP-0-04
- **完了条件**: グローバル設定の `live_edit_enabled` が無い状態で、フラグ付き
  起動に `ravel-cli mcp --attach` が繋がる。終了後にソケットが残らない。
  ソケットパスの解決はヘッドレステストで固定する

### SWEEP-0-11 アプリ画面のスクリーンショット

- **対象票**: HIGH-48（方針 2 の `capture_window`）
- **作業**: live-edit / MCP に `capture_window`（ウィンドウ全体、または
  `debug_selector` で指定したパネル領域を PNG に保存）を足す。前面化を
  要らない、他ウィンドウが写り込まない経路を選ぶ（アプリ内の描画結果を
  取るか、OS のウィンドウ ID 指定）。macOS 以外の扱いは明示エラーでもよい
  （PR に書く）。gpui フォークに手を入れる必要が出たら止めて確認する
  （ピン留めした git 依存の変更）
- **主に触るファイル**: `crates/ravel-app/src/live_edit/`、`crates/ravel-cli/src/mcp.rs`、
  `docs/dev/testing.md`
- **依存**: SWEEP-0-10。新しい依存が要るなら SWEEP-0-09 も（R2）
- **完了条件**: 別ウィンドウを上に重ねた状態で撮っても Ravel だけが写る。
  エージェントが `ravel-cli mcp --attach` から 1 コマンドで PNG を得られる手順が
  `docs/dev/testing.md` にある

### SWEEP-0-12 UI 要素ツリーの検査

- **対象票**: HIGH-48（方針 2 の `inspect_ui_tree`）
- **作業**: `debug_selector`・パネル境界・テキスト・レイアウト矩形を JSON で
  返す `inspect_ui_tree` を足す。クリップ（子が親の矩形からはみ出す）を
  機械的に拾う簡単な検査を 1 つ付ける
- **主に触るファイル**: `crates/ravel-app/src/live_edit/`、`crates/ravel-cli/src/mcp.rs`、
  `docs/dev/testing.md`
- **依存**: SWEEP-0-11
- **完了条件**: HIGH-47 の「Timeline のタイムコード入力が 2px クリップされる」が
  この検査で検出される（波 4 の回帰確認に使う）

### SWEEP-0-13 手書き API ダンプと実装状況表の圧縮

- **対象票**: HIGH-40（方針 2 と 3 の一部）、MED-DOC-02
- **作業**: `docs/agent-api-reference.md` を手書きシグネチャの無い
  クレート / モジュール単位の入口索引（数百行以内、12 クレート全部）に縮める。
  `docs/ui-impl-status.md` を簡潔な機能マトリクスに縮め、
  `docs/specifications/ui/*.md` と重複する記述を片側に寄せる。ノード数の
  誤記（40 型 / 43 型）と `Color` 行の自己矛盾を直す
- **主に触るファイル**: `docs/agent-api-reference.md`、`docs/ui-impl-status.md`、
  `docs/specifications/ui/`、`docs/README.md`、`AGENTS.md`、
  `.agents/rules/documentation.md`（役割分担の記述）
- **依存**: SWEEP-0-05（`AGENTS.md`）。`docs/dev/testing.md` は触らない
- **完了条件**: `agent-api-reference.md` が 600 行以下で 12 クレートの節を持つ。
  `ui-impl-status.md` の 1 行が 400 バイトを超えない。組み込みノード数を
  `register_builtins` の数と照合した値で書く。`mise run docs:check` が通る

### SWEEP-0-14 issues 索引とルート README の書き直し

- **対象票**: HIGH-40（方針 1 の issues 索引）、MED-DOC-03
- **作業**: `issues/README.md` から解決済みの長文解説を外し、未解決の
  クラスタと件数だけにする（解決済みの説明は `closed/README.md` に既に
  あるものに任せ、無いものは git 履歴に任せる）。冒頭の規模を実数に直す。
  ルート `README.md` / `README_ja.md` を現行構成（`REQ-LAYER` の
  レイヤーネットワーク、GPUI-CE、`ravel` / `ravel-cli` の 2 バイナリ）に
  書き直し、廃止した設計（シーケンスノードの糖衣、Lua / `mlua`、OCIO、
  OpenFX を現行機能とする記述）を消す
- **主に触るファイル**: `issues/README.md`、`README.md`、`README_ja.md`
- **依存**: SWEEP-0-04
- **完了条件**: `issues/README.md` に「解決済み」の節が無く、件数表が
  `scripts/docs.sh check` の issue 件数検査と一致する。ルート README に
  `mlua` / `OpenFX` / `Sequence` の現行機能としての記述が無い

---

## 波 1: 削除と依存整理

`Cargo.lock` を変える単位は `SWEEP-1-01 → 1-02 → 1-06 → 1-07 → 1-08 → 1-09`
の 1 本の鎖（R2）。`SWEEP-1-04` / `1-05` はこの鎖と並列に走る。

### SWEEP-1-01 ジャーナルとスレッドプールを削除する（lock）

- **対象票**: MED-CORE-08、MED-APP-11（削除で解決）、MED-BLD-05（コアの
  `tokio` / `bincode` / `rayon`）、HIGH-41（方針 1 の `bincode` / `tokio` 除去）
- **作業**: `runtime/{eval_pool,decode_pool,channels,io_runtime}.rs` と
  `undo/{journal,recovery,mutation}.rs` を消し、`runtime/mod.rs` /
  `undo/mod.rs` の再公開を外す。`eval/sim.rs` のハッシュ用
  `bincode::serialize`（`hash_comp_fields` / `hash_layer_shell` / ノード
  パラメータ）をコアが既に持つ直列化（`ron` か `serde_json`）か `Hash` 実装に
  置き換える。`graph.rs` / `param_ramp.rs` / `ravel-project/src/migration.rs`
  の「bincode の位置依存レイアウト」制約コメントを消す。`ravel-core` と
  ワークスペースの `tokio` / `bincode` / `rayon` を外す。
  `docs/requirements/REQ-PROJ.md` の REQ-PROJ-002 からジャーナルの受入条件を
  外し、`architecture.md` の `.journal/` と `data-model.md` の journal 版の記述を
  直す。削除の理由を `docs/adr/0002-remove-crash-journal.md` に残す
- **主に触るファイル**: `crates/ravel-core/src/{runtime,undo}/`、
  `crates/ravel-core/src/eval/sim.rs`、`crates/ravel-core/src/{graph,param_ramp}.rs`（コメント）、
  `crates/ravel-project/src/migration.rs`（コメント）、`crates/ravel-core/Cargo.toml`、
  `Cargo.toml`、`Cargo.lock`、`docs/requirements/{REQ-PROJ,overview}.md`、
  `docs/specifications/{architecture,data-model}.md`、`docs/adr/`
- **依存**: 波 0
- **完了条件**: `git grep -nE 'JournalWriter|GraphMutation|EvalPool|DecodePool|io_runtime|bincode|tokio' crates/ Cargo.toml`
  が 0 件。sim のキャッシュキーが同じ入力で同じ値・違う入力で違う値になる
  ことをテストで固定する（ハッシュの置き換えで衝突が増えていないこと）。
  3 OS の CI が緑

### SWEEP-1-02 ロギング初期化を feature の裏へ

- **対象票**: MED-BLD-05（`tracing-subscriber` / `tracing-appender`）、HIGH-37（方針 1 の `logging.rs`）
- **作業**: 新しいクレートは作らない。`ravel-core` の `logging` モジュールと
  `tracing-subscriber` / `tracing-appender` / `tracing-log` を既定オフの
  `logging` feature の裏に置き、`ravel-app` と `ravel-cli` だけが有効にする
- **主に触るファイル**: `crates/ravel-core/{Cargo.toml,src/lib.rs,src/logging.rs}`、
  `crates/{ravel-app,ravel-cli}/Cargo.toml`
- **依存**: SWEEP-1-01
- **完了条件**: `cargo tree -p ravel-nodes -e normal | grep -c tracing-subscriber` が 0。
  両バイナリのログ出力が変わらない（`RAVEL_LOG=debug` で起動して確認）

### SWEEP-1-03 レガシーの `Document.graph` を撤去する

- **対象票**: MED-CORE-15
- **作業**: 旧フラットグラフの読み込み時マイグレーションを `ravel-project`
  の移行層へ閉じ込め、`Document` から `graph: Graph` を消す。ドキュメント
  横断の二重走査を 1 本にする
- **主に触るファイル**: `crates/ravel-core/src/composition/{mod,asset_upgrade}.rs`、
  `crates/ravel-core/src/{network,eval}.rs`、`crates/ravel-core/src/runtime/eval_service.rs`、
  `crates/ravel-core/src/eval/sim.rs`、`crates/ravel-core/src/exposed/apply.rs`、
  `crates/ravel-project/src/{lib,migration}.rs`
- **依存**: SWEEP-1-01（`sim.rs`）
- **完了条件**: 旧形式（フラットグラフを持つ）の `.ravprj` フィクスチャを
  読んで、内容がコンポジションへ移っていることを確かめるテスト。
  `git grep -n 'pub graph: Graph' crates/ravel-core/src/composition/` が 0 件

### SWEEP-1-04 ravel-ui の未使用 API を消す

- **対象票**: MED-APP-50（前半: `AppShell.properties`）、LOW-APP-18、
  LOW-APP-34（`ravel-ui` のクレート doc の部分）
- **作業**: `AppShell.properties` と、それ以外に使い手が無ければ
  `ravel_ui::panels::properties::PropertiesPanel` を消す。`ViewStates<T>` を
  消す。`ravel-ui/src/lib.rs` のクレート doc を `ravel-dock` / `ravel-widgets`
  構成に直す
- **主に触るファイル**: `crates/ravel-ui/src/{shell,lib,view_state}.rs`、
  `crates/ravel-ui/src/panels/properties.rs`（消す場合）
- **依存**: 波 0
- **完了条件**: `git grep -n 'ViewStates\|fn properties(&self)' crates/` が 0 件。
  `cargo test -p ravel-ui` が通る

### SWEEP-1-05 パネルのノードレジストリを ProjectState の 1 つにする

- **対象票**: MED-APP-50（後半）、MED-APP-14（骨格の波 3 から移動）
- **作業**: `PropertiesGpuiPanel` と `NodeEditorPanel` が自前で
  `register_builtins` するのをやめ、`ProjectState` の `Arc<NodeRegistry>` を
  引く。プロジェクトが無い場合だけ組み込みにフォールバックする
- **主に触るファイル**: `crates/ravel-app/src/panels/{properties,node_editor}.rs`
- **依存**: 波 0
- **完了条件**: プロジェクトのレジストリにだけ登録したテスト用テンプレートが
  Add Node メニューと Properties の `param_range` に出るテスト
- **移動の理由**: MED-APP-50 後半と同じ修正の形で、波 1 の他単位と
  ファイルが交わらない。波 3 に置くとパネル分割の前に同じ行を 2 回触る

### SWEEP-1-06 Ravel 側で固定している古い依存を上げる（lock）

- **対象票**: HIGH-41（方針 1 の `toml` / `sha2` / `base64` / `zip` / `indicatif` / `criterion`）
- **作業**: 6 クレートを上げ、`Cargo.lock` の重複を減らす。呼び出し側の
  API 変更を追う
- **主に触るファイル**: `Cargo.toml`、`crates/*/Cargo.toml`、`Cargo.lock`、
  呼び出し側（主に `ravel-project`、`ravel-cli`、ベンチ）
- **依存**: SWEEP-1-02
- **完了条件**: `cargo tree -d` の重複クレート数を前後で PR に書き、6 クレートの
  重複が消えている。3 OS の CI が緑

### SWEEP-1-07 cpal と rubato を上げる（lock）

- **対象票**: HIGH-41（方針 1 の `cpal` / `rubato`）
- **作業**: 版を上げ、`ravel-audio` の再生とリサンプラを新 API に合わせる。
  rubato の `process_into_buffer` を使える形にしておく（波 2 の SWEEP-2-14 が
  バッファ再利用に使う）
- **主に触るファイル**: `crates/ravel-audio/{Cargo.toml,src/resampler.rs}`、
  `crates/ravel-audio/src/` の再生部、`Cargo.toml`、`Cargo.lock`
- **依存**: SWEEP-1-06
- **完了条件**: リサンプラの既存テストが通る。実機で音声レイヤーを再生し、
  Pause / Seek / 終端停止が変わらないことを確かめる（`playback` feature は
  CI で検証しきれないので手動確認を PR に書く）

### SWEEP-1-08 im から imbl へ（lock）

- **対象票**: HIGH-41（方針 2）
- **作業**: `ravel-core` の 8 ファイルの `im::HashMap` / `im::Vector` を
  `imbl` に置き換える（使い手は `ravel-core` だけ）
- **主に触るファイル**: `crates/ravel-core/Cargo.toml`、`im` を使う 8 ファイル
  （`graph.rs`、`composition/mod.rs`、`scene/mod.rs`、`network.rs`、`undo/mod.rs` ほか）、
  `Cargo.toml`、`Cargo.lock`
- **依存**: SWEEP-1-03（`composition/mod.rs`）、SWEEP-1-07
- **完了条件**: `git grep -n '\bim::' crates/` が 0 件。`.ravprj` の読み書きの
  往復テストと undo のテストが通る。`ptr_eq` の高速路（HIGH-02）が残っている
  ことを既存テストで確かめる

### SWEEP-1-09 gpui-kit-ravel の推移依存を gpui-ce-ravel に揃える（lock）

- **対象票**: HIGH-41（方針 3）
- **作業**: フォーク `narusenia/gpui-kit-ravel` 側で `resvg` / `usvg` /
  `windows` / `notify` を `gpui-ce-ravel` に揃え、Ravel の rev を更新する。
  `[patch]` 表の 2 か所が同じ解決になることを確かめる
- **主に触るファイル**: フォークリポジトリ、`Cargo.toml`（rev）、`Cargo.lock`
- **依存**: SWEEP-1-08。**ピン留めした git 依存の変更なので着手前に利用者に確認する**
  （`.agents/rules/rust.md`）
- **完了条件**: `cargo tree -d` から `resvg` / `usvg` / `notify` の 2 版並存が消える。
  `cargo tree -i gpui-ce` が 1 版だけ。3 OS の CI が緑

---

## 波 2: 局所性能

各単位はファイル単位の小さな修正。鎖は `2-01 → 2-05`、`2-03`/`2-04 → 2-17`、
`2-09 → 2-10 → 2-11`、`2-12 → 2-13`、`2-16 → 2-17`、`2-18 → 2-19` だけ。
検証は「前後の実測」と「振る舞いが変わらないテスト」の組を基本にする。
計測は loadavg を確かめてから取る。

### SWEEP-2-01 トラックマットの GPU 版

- **対象票**: HIGH-42
- **作業**: `CompMatteGpuProcessor`（WGSL）を作り、transform / merge と同じ
  GPU バッチで完結させる（サイズ不一致はシェーダ側で扱う）。
  `is_time_dependent()` を `false` にする
- **主に触るファイル**: `crates/ravel-nodes/src/comp/{matte,mod}.rs`、
  `crates/ravel-nodes/src/shaders/`（新規 WGSL）、`crates/ravel-nodes/src/lib.rs`
- **完了条件**: CPU 版と GPU 版の出力が許容誤差内で一致するテスト（サイズ
  不一致を含む）。トラックマット 1 枚のコンプでリードバック回数が 0 になる
  ことを計数で確かめる。静止レイヤー + 静止マットで 2 フレーム目が
  キャッシュに当たるテスト

### SWEEP-2-02 ディスパッチの Uniform を動的オフセットのリングへ

- **対象票**: HIGH-43（方針 1）
- **作業**: Uniform を動的オフセット付きのリング / スラブに移し、BindGroup の
  キーから Uniform の生バイト列を外す
- **主に触るファイル**: `crates/ravel-gpu/src/{dispatch,pipeline}.rs`
- **完了条件**: パラメータを毎フレーム変えるアニメーションで、ディスパッチ
  あたりの `create_buffer` / `create_bind_group` 回数が 0 に落ちることを計数
  テストで固定する。既存の GPU ゴールデンが通る

### SWEEP-2-03 3D パスのバッファをプールへ

- **対象票**: HIGH-43（方針 2）
- **作業**: `scene_pass::record` のオブジェクト / ライト / クワッドの
  ストレージと Uniform を `BufferPool` かフレーム単位の再利用バッファへ移す
- **主に触るファイル**: `crates/ravel-gpu/src/{scene_pass,buffer_pool}.rs`
- **完了条件**: 3D シーンの連続描画で 2 フレーム目以降の未プール確保が 0。
  3D ゴールデンが通る

### SWEEP-2-04 GPU プールの帳簿

- **対象票**: MED-GPU-06、LOW-GPU-04
- **作業**: `GpuContext` に `SharedCacheBudget` を渡し、ステージングの
  アイドル許容量を `Tier::Ram` の headroom にする（ロック順はプール → 予算）。
  `TexturePool` の空になった `by_key` エントリを消し、LRU の除去を線形走査
  でなくす
- **主に触るファイル**: `crates/ravel-gpu/src/{staging,texture_pool,device}.rs`、
  `crates/ravel-app/src/project_state.rs`（構築）、`crates/ravel-cli/` の `GpuContext` 構築箇所
- **完了条件**: 設定で RAM 上限を下げるとステージングのアイドル保持が
  それに従うテスト。多数の解像度を通したあと `by_key` が増え続けないテスト

### SWEEP-2-05 プロセッサの無駄な再生成と確保

- **対象票**: MED-GPU-12、LOW-GPU-03
- **作業**: `MediaProcessor` / `MeshImportProcessor` / `GpuApplyFieldProcessor`
  に `rebuild_on_node_change() -> false` を実装し、内部キャッシュをキーで
  無効化する（パス変更時だけ開き直す）。`transparent()` を解像度ごとの
  共有ゼロフレームの `Arc` 複製にする
- **主に触るファイル**: `crates/ravel-nodes/src/{media,comp/mod}.rs`、
  `crates/ravel-nodes/src/model/node.rs`、`crates/ravel-nodes/src/field/mod.rs`
- **依存**: SWEEP-2-01（`comp/mod.rs`）
- **完了条件**: パス以外のパラメータを変えてもデコーダ / メッシュが開き直され
  ないこと、パスを変えると開き直されることの回帰テスト（3 プロセッサ）

### SWEEP-2-06 評価器のホットパス

- **対象票**: MED-CORE-20、LOW-CORE-09
- **作業**: `invalidate_changed_bindings` にバインディング（またはスコープ）
  単位の逆引き索引を持たせ、該当エントリだけを消す。`eval_node` の小 `Vec`
  を `SmallVec` かスクラッチの再利用にし、`ResolvedParams` の検索を線形走査で
  なくす
- **主に触るファイル**: `crates/ravel-core/src/eval.rs`、`ResolvedParams` の定義ファイル
- **完了条件**: ネストしたスコープのあるアニメーションで、フレームあたりの
  走査量が全キャッシュ数に比例しないことを計数テストで固定する。
  `perf_baseline` の評価時間を前後で PR に書く

### SWEEP-2-07 フォントの初回走査を評価から外す

- **対象票**: MED-CORE-19
- **作業**: mtime ベースのフォント索引のディスクキャッシュか、バックグラウンド
  遅延走査とファミリー名のハッシュ索引を入れる。`face_data` キャッシュに
  上限を付ける
- **主に触るファイル**: `crates/ravel-core/src/text/font.rs`
- **完了条件**: 2 回目以降の起動で最初のテキスト評価が走査を待たないことを
  時間で示す（前後を PR に書く）。キャッシュ上限を超えると退避されるテスト

### SWEEP-2-08 Bézier の二分探索に早期終了

- **対象票**: LOW-CORE-03
- **作業**: `solve_t_for_x` に収束判定の早期終了を入れ、60 回は上限にする
- **主に触るファイル**: `crates/ravel-core/src/animation/interpolation.rs`
- **完了条件**: 既存の補間テストが通り、1e-4 の要件を満たす。平均反復回数を
  テストで確かめる

### SWEEP-2-09 エンコーダの確保と量子化

- **対象票**: MED-MED-12
- **作業**: `FfmpegEncoder` の作業フレームを再利用し、量子化を rayon で並列化
  する。EXR を `bytemuck::cast_slice` に、PNG / EXR を `BufWriter<File>` への
  ストリーミング書き出しにする
- **主に触るファイル**: `crates/ravel-media/src/{encoder,encode/sequence}.rs`
- **完了条件**: 出力のバイト一致（PNG / EXR）を既存のゴールデンで確かめる。
  4K 1 フレームの書き出し時間とピークメモリを前後で PR に書く

### SWEEP-2-10 エンコーダの unwrap と Send

- **対象票**: MED-MED-13（前半: `encoder.rs` の `.unwrap()`）、LOW-MED-02
- **作業**: `encoder.rs` の状態を型状態か `MediaError` 返却にして
  プロダクションの `.unwrap()` を 0 にする。生の FFI ハンドルを newtype に
  包み、`unsafe impl Send` をそこに狭める
- **主に触るファイル**: `crates/ravel-media/src/{encoder,hwaccel/device}.rs`
- **依存**: SWEEP-2-09
- **完了条件**: `encoder.rs` の非テストコードに `.unwrap()` が無い（lint で
  固定できるなら `scripts/lint-patterns.sh` に足す）。初期化失敗・二重 close の
  経路がエラーを返すテスト

### SWEEP-2-11 書き出しのパイプライン化

- **対象票**: HIGH-44、LOW-CORE-10
- **作業**: 評価スレッドとエンコード / I/O スレッドを有界チャネル（深さ 2〜4、
  メモリ予算内）で重ねる。`to_output_space` を rayon 並列化 + バッファ再利用に
  する（GPU 化は別判断。リードバック前の表示変換に載せる場合は PR で比較）
- **主に触るファイル**: `crates/ravel-core/src/runtime/render.rs`、
  `crates/ravel-core/src/media/encode.rs`
- **依存**: SWEEP-2-10（エンコーダをスレッド間で渡す）
- **完了条件**: 書き出し結果がフレーム順・内容とも変更前と一致するテスト
  （エンコーダ側の失敗が評価側を止めること、中断が両スレッドを止めることも）。
  4K 書き出しの所要時間を前後で PR に書く

### SWEEP-2-12 デコーダの小修正

- **対象票**: MED-MED-02、LOW-MED-01
- **作業**: 単一画像入力では HW デバイスを作らない（最初の映像デコード時に
  遅延生成）。`hw_get_format` のフォールバックをハードウェアでない最初の
  フォーマットにする
- **主に触るファイル**: `crates/ravel-media/src/{image_seq,decoder}.rs`
- **完了条件**: 画像シーケンスのキャッシュミスで HW デバイス生成が呼ばれない
  テスト。混在リストで SW フォーマットを返す単体テスト（FFI を純粋関数に出す）

### SWEEP-2-13 音声トラック構築を UI スレッドから外す

- **対象票**: MED-APP-09、LOW-AUD-02
- **作業**: `build_track` を generation ガード付きでバックグラウンドへ移すか、
  ジェスチャー中はデバウンスしてコミット時に再構築する。音声チャンク収集の
  容量をストリーム長の見積りで確保する
- **主に触るファイル**: `crates/ravel-app/src/audio/{mod,mixdown}.rs`、
  `crates/ravel-media/src/decoder.rs`（`AudioChunkCollector`）
- **依存**: SWEEP-2-12（`decoder.rs`）
- **完了条件**: トリムのドラッグ中に UI スレッドでサンプルの memcpy が走らない
  ことをテストで示す。3 秒のファイルの確保量が 128 MiB でない

### SWEEP-2-14 ミキサとリサンプラの確保

- **対象票**: MED-AUD-04
- **作業**: `Mixer::mix_into` でゲイン・フェード・チャンネル対応を融合し、
  トラックごとの複製をやめる。リサンプラは事前確保バッファを再利用する
- **主に触るファイル**: `crates/ravel-audio/src/{mixer,resampler}.rs`
- **完了条件**: ミックス結果が変更前とサンプル一致するテスト。ホットループで
  確保が起きないことを計数で示す

### SWEEP-2-15 音声の mute / solo 規則と失敗の記憶

- **対象票**: LOW-AUD-04、LOW-AUD-03
- **作業**: `desired_tracks` を `Composition::composites` に寄せ、`any_solo` の
  自前計算を落とす。`mix_range` で失敗したデコードも覚える
- **主に触るファイル**: `crates/ravel-audio/src/{mixdown,offline}.rs`
- **完了条件**: solo / mute の組み合わせ表のテストが変わらず通る。上限超過の
  素材を 2 レイヤーで使っても `prepare` が 1 回のテスト

### SWEEP-2-16 NodeEditor グリッドの LOD

- **対象票**: HIGH-45（方針 1）
- **作業**: ズームに応じて間引きステップを切り替え、ドット数を常に数千以下に
  抑える
- **主に触るファイル**: `crates/ravel-app/src/node_editor/painting.rs`（`paint_grid`）
- **完了条件**: ズーム 0.25 / 1.0 / 4.0 で発行クワッド数の上限を確かめる
  純粋関数のテスト

### SWEEP-2-17 NodeEditor の描画あたりのコスト

- **対象票**: MED-UI-08、LOW-UI-01、LOW-UI-02
- **作業**: 5 つのマップを `Arc` 共有にする。エッジに端点 AABB の
  ビューポートカリングを入れる（MED-UI-08 と LOW-UI-01 の重複部分は 1 回で
  直す）。Z 順をグラフ・選択の変更時だけ作る。整形済みパラメータ文字列を
  ノードのリビジョンでキャッシュする。`NodeEvalTimings` を `Arc<HashMap>`
  にし、非表示時は更新を飛ばす
- **主に触るファイル**: `crates/ravel-app/src/panels/node_editor.rs`、
  `crates/ravel-app/src/node_editor/painting.rs`、`crates/ravel-app/src/project_state.rs`
- **依存**: SWEEP-2-16（`painting.rs`）、SWEEP-2-04（`project_state.rs`）
- **完了条件**: 画面外のエッジが描画されないことのテスト。1,000 ノードの
  グラフで paint の時間を前後で PR に書く

### SWEEP-2-18 Viewer の再描画コスト

- **対象票**: HIGH-45（方針 2）、LOW-UI-03
- **作業**: チェッカーボードを背景色 + 片側セルだけ、または事前生成画像の
  タイリングにする。選択 bbox / パスオーバーレイの計算を
  （ドキュメントのリビジョン, フレーム, 選択）でキャッシュする
- **主に触るファイル**: `crates/ravel-app/src/panels/viewer.rs`
- **完了条件**: 1080p でチェッカーボードのクワッド数が桁で減ることを純粋関数で
  確かめる。選択が変わらない再生中に bbox 計算が走らないテスト

### SWEEP-2-19 FieldOverlay のキャッシュと非同期化

- **対象票**: HIGH-45（方針 3）
- **作業**: `(field_id, frame, viewport_bounds, resolution)` でサンプル結果を
  キャッシュし、重い評価をバックグラウンドへ逃がす
- **主に触るファイル**: `crates/ravel-app/src/panels/viewer/field.rs`
  （`viewer.rs` を触るなら SWEEP-2-18 の後）
- **依存**: SWEEP-2-18
- **完了条件**: ホバーやパンだけの再描画で `sample_grid` が呼ばれないテスト

### SWEEP-2-20 Properties の render の深いクローン

- **対象票**: HIGH-46
- **作業**: `sections` とウィジェット束縛の一覧を `Arc` / `Rc` にし、
  `key_states` を sync / フレーム変更時だけ差分更新する。不要な `String`
  キーの複製をなくす
- **主に触るファイル**: `crates/ravel-app/src/panels/properties.rs`
- **完了条件**: render 1 回あたりの確保数を計数テストで固定する。
  パラメータの多いノード選択中の再生で render 時間を前後で PR に書く

### SWEEP-2-21 Timeline の render の二重計算

- **対象票**: MED-UI-09
- **作業**: `layer_blocks` を render 冒頭で 1 回だけ作り、`state` /
  `selected_keyframes` の 2 回のクローンを `Arc` 共有か軽量スナップショットに
  する
- **主に触るファイル**: `crates/ravel-app/src/panels/timeline.rs`
- **完了条件**: render 1 回で `layer_blocks` が 1 回だけ呼ばれることのテスト

### SWEEP-2-22 Outliner の全行構築

- **対象票**: LOW-UI-06
- **作業**: `rows` を `Arc` 共有にし、可視範囲だけを作る（`uniform_list` か
  同等）。`KIT-6` の `virtual_list` の採否が先に決まっていればそれに従う
- **主に触るファイル**: `crates/ravel-app/src/panels/outliner.rs`
- **完了条件**: 1,000 行で生成される要素数が可視行数に比例するテスト

---

## 波 3: 構造

ほぼ直列。HIGH-37 / HIGH-38 / HIGH-39 は 1 単位で書ききれる大きさではない
ので、それぞれ先頭に**設計の単位**（文書だけを書く）を置き、その成果物を
後続単位の正にする。設計単位はコードを触らないので、波の中で他と並列に
走らせてよい。

鎖: `PLUG-1 → 3-02 → 3-03 → 3-04 → 3-05 → 3-06 → 3-07`（コア）、
`3-02 → 3-09 → 3-10 → 3-12 → 3-13 → {3-14, 3-15, 3-16, 3-17}`（アプリ）、
`3-13 → 3-18`、`3-13 → 3-19 → 3-21`、`{3-14..3-17} → 3-20`、`3-13 → 3-22`。
`Cargo.lock` を変えるのは `3-03`、`3-07`、`3-21` で、`3-21` は `3-07` にも
依存させる（R2）。

### PLUG-1（既存: `M8-platform/plugin-system.md`）

- **対象票**: MED-CORE-09 の前半（未知の `type_key` が明示エラーになる）
- 内容と完了条件は計画書が正。この計画では再定義しない

### SWEEP-3-01 ravel-core の分割境界を決める（設計）

- **対象票**: HIGH-37（方針 1 のジオメトリ・テキストの切り出し）
- **作業**: `geometry/` と `text/` を独立クレートにしたときの依存の向き
  （`NodeData` トレイトの所在、`drawn_bounds` などコアの合成側からの利用）を
  調べ、循環しない境界を決める。決まらない場合は「切り出さない」も結論に
  してよい。結果を `docs/adr/` に ADR として書く
- **主に触るファイル**: `docs/adr/`（新規 ADR）
- **依存**: 波 2（コードを触らないので波 3 の中では並列）
- **完了条件**: ADR が「切り出すクレート・移すモジュール・残す型・依存の向き」
  を持ち、`cargo tree` の想定図がある

### SWEEP-3-02 組み込みテンプレートをプロセッサの隣へ

- **対象票**: HIGH-37（方針 2）、MED-CORE-09（後半: 登録漏れの機械的検査）
- **作業**: `registry/builtin.rs` のテンプレート登録を `ravel-nodes` へ移し、
  テンプレートとプロセッサのファクトリを 1 か所で宣言する。全テンプレートに
  ファクトリがあることを **GPU アダプタ無しで**確かめるテストを足す。
  コア内部（移行・テスト）がテンプレートを要する箇所は調べて PR に書く
- **主に触るファイル**: `crates/ravel-core/src/registry/{builtin,mod}.rs`、
  `crates/ravel-nodes/src/`（テンプレートの新しい置き場、`lib.rs`）、
  `register_builtins` の呼び出し側（`ravel-app/src/{project_state,node_locale,assets}.rs`、
  `ravel-cli`、各テスト）、`docs/dev/add-node.md`
- **依存**: PLUG-1
- **完了条件**: テンプレートだけを足しファクトリを足さない一時変更でテストが
  赤くなる（変異注入）。ノードのパラメータを 1 つ変えたときに `ravel-core` が
  再ビルドされない

### SWEEP-3-03 ravel-core の分割の実施（lock）

- **対象票**: HIGH-37（方針 1 のジオメトリ・テキスト）
- **作業**: SWEEP-3-01 の ADR のとおりに切り出す。ADR が「切り出さない」なら
  この単位は ❌ にして理由を README 表に残す
- **主に触るファイル**: ADR が決める。少なくとも `crates/ravel-core/src/{geometry,text}/`、
  新クレートの `Cargo.toml`、ワークスペースの `Cargo.toml`、`Cargo.lock`、
  `.agents/rules/rust.md`（クレート境界）、`AGENTS.md`（Repository map）
- **依存**: SWEEP-3-01、SWEEP-3-02
- **完了条件**: ジオメトリ演算の 1 行変更で `ravel-core` に依存する全クレートが
  再ビルドされない（`cargo build -v` のログで確かめる）。3 OS の CI が緑

### SWEEP-3-04 移行処理を ravel-project へ寄せる

- **対象票**: HIGH-37（方針 1 のレガシー移行）、MED-CORE-17（移行の分断と `thread_local!`）
- **作業**: `composition/*_upgrade.rs` と `asset_legacy.rs` を `ravel-project` の
  移行層へ移し、`AssetId::deserialize` の `thread_local!` 書き換えを
  `DeserializeSeed` か明示コンテキストに置き換える
- **主に触るファイル**: `crates/ravel-core/src/composition/{*_upgrade,asset_legacy}.rs`、
  `crates/ravel-core/src/id.rs`、`crates/ravel-project/src/migration.rs`
- **依存**: SWEEP-3-03
- **完了条件**: 旧版フィクスチャ全部の読み込みテストが通る。
  `git grep -n 'thread_local!' crates/ravel-core/src/composition/` が 0 件

### SWEEP-3-05 整数チャネルの精度（フォーマット変更）

- **対象票**: MED-CORE-17（`IntChannel` の f32 精度落ち、定数 / アニメの非対称）
- **作業**: `IntChannel` を整数を正確に持てる表現にし、`.ravprj` の版を上げて
  移行を書く。定数 / アニメの対称化は `ParameterValue` の消費側の数で効果を
  見積もり、範囲を PR で決める（全面対称化は別単位に切り出してよい）
- **主に触るファイル**: `crates/ravel-core/src/{graph,animation}/`、
  `crates/ravel-project/src/migration.rs`、`docs/specifications/data-model.md`、
  `docs/dev/change-persistence.md`
- **依存**: SWEEP-3-04
- **完了条件**: `2^24 + 1` をキーフレームに持つ整数パラメータが往復で値を
  保つテスト。旧版からの移行テスト

### SWEEP-3-06 Composition.layers と Graph の索引

- **対象票**: MED-CORE-16
- **作業**: `Composition.layers` を `Arc<Layer>` にし、`LayerId` 索引か `solo`
  キャッシュを持たせる。シェルチャネルの列挙を単一定義にする。`Graph` に
  隣接索引を持たせるか、評価器側の索引で足りる理由を PR に書く
- **主に触るファイル**: `crates/ravel-core/src/composition/mod.rs`、`crates/ravel-core/src/graph.rs`
- **依存**: SWEEP-3-05（`graph.rs`）
- **完了条件**: `get_layer` と `composites` がレイヤー数に対して線形でないことの
  計数テスト。シェルチャネルを 1 つ足すと列挙が自動で追随する（列挙の漏れを
  検出するテスト）

### SWEEP-3-07 ravel-project から ravel-ui への依存を切る（lock）

- **対象票**: MED-CORE-18
- **作業**: `LayoutDocument` / `LayoutDocError` / `BpmGrid` / `ViewerResolution` /
  `EdgeStyle` / `FlowDirection` を `ravel-project` へ移し、`ravel-ui` が
  `ravel-project` を引く向きに反転する（循環しないことを確かめる）
- **主に触るファイル**: `crates/ravel-project/{Cargo.toml,src/lib.rs,src/ui_state.rs,src/settings.rs}`、
  `crates/ravel-ui/{Cargo.toml,src/layout_doc.rs,src/panels/timeline.rs,src/panels/viewer.rs}`、
  型の利用側、`Cargo.lock`、`.agents/rules/rust.md`
- **依存**: SWEEP-3-06（`Cargo.lock` の鎖と `ravel-project` の移行層）
- **完了条件**: `cargo tree -p ravel-cli | grep -c ravel-ui` が 0

### SWEEP-3-08 選択状態の統合（設計）

- **対象票**: HIGH-39
- **作業**: 5 つの選択 Global を 1 つの `SelectionState` にする設計、
  `TimelinePanelHandle` / `NodeEditorHandle` の廃止後のルーティング、
  サービスロケータ Global の絞り方を、[`docs/implementation/M9-audit-sweep/selection-state.md`](selection-state.md)
  に書く（テンプレートは `gpui-command-focus-refactor` の計画）
- **主に触るファイル**: 上記の新規文書と `M9-audit-sweep/README.md` の表
- **依存**: 波 2（並列可）
- **完了条件**: 状態遷移の一覧、各パネルの購読の前後、二重通知が消える理由が
  書かれている。利用者のレビューを通る

### SWEEP-3-09 SelectionState の実装

- **対象票**: HIGH-39（方針 1）
- **作業**: SWEEP-3-08 のとおりに統合する
- **主に触るファイル**: `crates/ravel-app/src/panels/mod.rs`、全パネル、`crates/ravel-app/src/workspace.rs`
- **依存**: SWEEP-3-08、SWEEP-3-02（`project_state.rs`）
- **完了条件**: 設計文書の完了条件。少なくとも、ノードパラメータのドラッグ 1 回で
  通知が 1 回になるテスト、コンポ切替とレイヤー選択がアトミックなテスト

### SWEEP-3-10 シングルトンハンドルの廃止と DI

- **対象票**: HIGH-39（方針 2 と 3）
- **作業**: `TimelinePanelHandle` / `NodeEditorHandle` を廃止し、フォーカス経路と
  ドックレイアウト経由に統一する。サービスロケータ Global を設計文書の
  数まで減らす
- **主に触るファイル**: `crates/ravel-app/src/panels/mod.rs`、`crates/ravel-app/src/workspace.rs`、
  ハンドルの利用側
- **依存**: SWEEP-3-09
- **完了条件**: 2 つの Timeline / 2 つの NodeEditor を開いた状態でのコマンドが
  フォーカス中のペインに届くテスト。`impl Global` の数を前後で PR に書く

### SWEEP-3-11 ProjectState とパネルの分割（設計）

- **対象票**: HIGH-38
- **作業**: `ProjectState` を通知粒度の合う Entity 群に分ける境界と、4 パネルの
  サブモジュール構成を `M9-audit-sweep/project-state-split.md` に書く。
  `mirror_epoch` の手動ゲートが消える条件を明記する
- **主に触るファイル**: 上記の新規文書
- **依存**: 波 2（並列可）
- **完了条件**: 34 フィールドの行き先表、Entity 間の通知の向き、パネルごとの
  モジュール表がある。利用者のレビューを通る

### SWEEP-3-12 ProjectState の分割

- **対象票**: HIGH-38（方針 1）
- **作業**: SWEEP-3-11 のとおりに分ける
- **主に触るファイル**: `crates/ravel-app/src/project_state.rs`（分割後のファイル群）と利用側
- **依存**: SWEEP-3-10、SWEEP-3-11
- **完了条件**: 保存完了・GPU 状態変化・ピクセル読み出しの更新がパネルの再構築を
  起こさないテスト。`mirror_epoch` の手動比較の数を前後で PR に書く

### SWEEP-3-13 パネル横断の重複を共有化する

- **対象票**: LOW-APP-12、LOW-APP-13、LOW-APP-34（`Rc<Cell>` 捕捉セルの部分）
- **作業**: 重複ヘルパー 5 組を共有モジュールへ上げる。ノード / パラメータキーの
  共有定数を置き、リテラルを置き換える。prepaint 捕捉の `Rc<Cell<…>>` を
  共通ヘルパーにする。パネル分割の前にやるのは、分割後は同じ重複を 4 つの
  ディレクトリで探すことになるため
- **主に触るファイル**: `crates/ravel-app/src/panels/{properties,composition_form,outliner,viewer,timeline,node_editor}.rs`、
  共有モジュール（新規）、`crates/ravel-ui/src/document.rs`、キー定数の置き場（`ravel-core` か `ravel-nodes`）
- **依存**: SWEEP-3-12
- **完了条件**: 各組の旧実装が消え、`git grep` でリテラルキーの残りを PR に書く。
  既存テストが通る

### SWEEP-3-14 Viewer の分割

- **対象票**: HIGH-38（方針 2 の Viewer）
- **作業**: `viewer.rs`（+ `overlay.rs` / `field.rs`）を設計文書のサブモジュールに
  分ける。挙動は変えない。`panels/mod.rs` は触らない
- **主に触るファイル**: `crates/ravel-app/src/panels/viewer*`
- **依存**: SWEEP-3-13
- **完了条件**: 既存テストが変更無しで通る。最大ファイルの prod 行数を PR に書く

### SWEEP-3-15 Timeline の分割と行レイアウトの一本化

- **対象票**: HIGH-38（方針 2 の Timeline）、MED-APP-13
- **作業**: `timeline.rs` を分ける。描画・ヒットテスト・ラバーバンド・高さ計算を
  駆動する単一の `(RowHit, y_range)` イテレータを抽出する
- **主に触るファイル**: `crates/ravel-app/src/panels/timeline*`
- **依存**: SWEEP-3-13
- **完了条件**: 4 つの走査が同じイテレータを使い、チャンネル数のソースが 1 つ。
  行構成を変えたときに描画とヒットテストがずれないテスト

### SWEEP-3-16 Properties の分割

- **対象票**: HIGH-38（方針 2 の Properties）
- **作業**: `properties.rs` を分け、13 本の束縛テーブルを型でまとめる
- **主に触るファイル**: `crates/ravel-app/src/panels/properties*`
- **依存**: SWEEP-3-13
- **完了条件**: 既存テストが変更無しで通る。構造体のフィールド数を PR に書く

### SWEEP-3-17 NodeEditor の分割

- **対象票**: HIGH-38（方針 2 の NodeEditor）
- **作業**: `node_editor.rs`（+ `painting.rs`）を分け、6 種のキャッシュマップを
  1 つの描画キャッシュにまとめる
- **主に触るファイル**: `crates/ravel-app/src/panels/node_editor*`、`crates/ravel-app/src/node_editor/`
- **依存**: SWEEP-3-13
- **完了条件**: 既存テストが変更無しで通る

### SWEEP-3-18 キーバインドのコンテキストとプレースホルダパネル

- **対象票**: MED-APP-49、LOW-APP-25
- **作業**: `keybindings.toml` に任意の `context` を足し、`PANEL_BINDINGS` を
  データ駆動に統合してユーザー上書きを効かせる。未実装の 9 パネルをメニュー
  とプリセットから隠す（機能フラグ）。キーバインド一覧の表示形を保存形
  （`Display`）と分け、非 macOS で `Ctrl+` を出す
- **主に触るファイル**: `crates/ravel-app/src/workspace.rs`、`crates/ravel-app/src/panels/mod.rs`、
  `crates/ravel-ui/src/{command,panel,shell,menu}.rs`、`crates/ravel-ui/src/keybindings/mod.rs`、
  `assets/keybindings/default.toml`、`docs/dev/{add-command,add-panel}.md`
- **依存**: SWEEP-3-13
- **完了条件**: パネル固有のバインドをユーザーの `keybindings.toml` で上書き
  できるテスト。資産の書式（`Cmd+S`）が変わらないテスト。表示形の
  プラットフォーム分岐は純粋関数で両腕をテストする

### SWEEP-3-19 二重テーマパイプラインの解消

- **対象票**: MED-APP-48（二重テーマ）、LOW-APP-21
- **作業**: `ThemeSpec` → `ThemeSet` JSON 変換と影のレジストリ `RavelThemes` の
  二重化をやめ、権威を 1 つにする。`is_default` のテーマがホットリロードで
  スキップされる件は、まず実機で再現を確かめ、再現すれば同じ変更で塞ぐ
- **主に触るファイル**: `crates/ravel-app/src/{theme_tokens,app_settings}.rs`、`assets/themes/ravel.json`
- **依存**: SWEEP-3-13
- **完了条件**: テーマファイルを 2 回編集して 2 回とも反映される（実機確認を PR に書く）。
  テーマ変換の経路が 1 本になったことをテストで固定する

### SWEEP-3-20 メニューとツールチップを ravel-widgets へ

- **対象票**: MED-APP-48（`ravel-dock` へのメニュー間借り、二重オーバーレイ）
- **作業**: `ravel-dock/src/menu.rs` の汎用 `MenuTrigger` / `MenuButton` を
  `ravel-widgets` へ移す（`gpui-component` を使わない形。`KIT-3` の作り方に
  従う）。`TooltipOverlays` の二重化を解く
- **主に触るファイル**: `crates/ravel-dock/src/menu.rs`、`crates/ravel-widgets/src/`（新規メニュー、`tooltip.rs`）、
  メニューの利用側（`ravel-app` のパネル）、`docs/dev/add-widget.md`
- **依存**: KIT-3（既存: `M8-platform/gpui-kit-migration.md`）、SWEEP-3-14〜3-17（利用側のパネル）
- **完了条件**: `ravel-dock` にドック以外の部品が無い。gallery にメニューが出る

### SWEEP-3-21 設定フィールドのテスト経路（lock）

- **対象票**: MED-APP-48（`settings_dialog.rs` のテスト不能）、LOW-APP-20
- **作業**: フォーク `gpui-kit-ravel` の `AnySettingField` に値の取得 / 設定を
  足し、「その dropdown を選ぶとその設定が書かれる」配線をテストする
- **主に触るファイル**: フォークリポジトリ、`Cargo.toml`（rev）、`Cargo.lock`、
  `crates/ravel-app/src/settings_dialog.rs`
- **依存**: SWEEP-3-19、SWEEP-3-07（R2）。**ピン留めした git 依存の変更なので
  着手前に利用者に確認する**
- **完了条件**: 全設定フィールドの書き込み配線を叩くテストがあり、1 つを別の
  設定へ書くよう変えると赤くなる（変異注入）

### SWEEP-3-22 音声書き出しの重複を ravel-audio へ

- **対象票**: MED-MED-11
- **作業**: `PendingAudio`・一時ファイルとアトミック公開・`WavWriter` の駆動・
  スキップ理由の名前解決・上書き確認を `ravel-audio` に抽出し、`ravel-app` と
  `ravel-cli` から呼ぶ
- **主に触るファイル**: `crates/ravel-audio/src/`（新規モジュール）、
  `crates/ravel-app/src/export.rs`、`crates/ravel-cli/src/audio.rs`
- **依存**: SWEEP-3-13
- **完了条件**: 2 か所の旧実装が消える。アプリと CLI の音声書き出し結果が
  サンプル一致するテスト

---

## 波 4: UI の見た目

HIGH-46（波 2）と HIGH-38（波 3）の後なので、Properties は分割後の
ディレクトリに対して直す。**検証は SWEEP-0-11 / 0-12 の経路を使う**:
各単位の PR に、ライト / ダーク両方の変更前後のスクリーンショットと、
`inspect_ui_tree` のクリップ検査の結果を載せる。

鎖: `4-01 → 4-02 → 4-05 → 4-06`、`4-03 → 4-04 → 4-07`、`4-08 → 4-09`。
`4-10` は単独。

### SWEEP-4-01 サーフェス階層のトークン

- **対象票**: HIGH-47（方針 2 のトークン）
- **作業**: `Colors` に `surface` / `input_bg` を足し、`raised_surface()` を
  ダークテーマで明るい側へ混ぜる
- **主に触るファイル**: `crates/ravel-widgets/src/tokens.rs`、`crates/ravel-widgets/examples/gallery`
- **完了条件**: ダークで `raised_surface` が `background` より明るいことのテスト。
  gallery の両パレットのスクリーンショット

### SWEEP-4-02 ScrubInput の入力欄らしさ

- **対象票**: HIGH-47（方針 1 の `ScrubInput`）
- **作業**: 通常時の控えめな入力背景 / 枠と、ダークでも見えるホバー / フォーカス
  を付ける
- **主に触るファイル**: `crates/ravel-widgets/src/scrub_input.rs`
- **依存**: SWEEP-4-01
- **完了条件**: 読み取り専用の `kv_row` と見分けがつくことを両パレットの
  スクリーンショットで示す

### SWEEP-4-03 ドックのドロップ表示とタブ下の枠

- **対象票**: HIGH-47（方針 2 のドック）
- **作業**: `render_drop_highlight` に `colors.drop_target` を使う。タブバー直下の
  枠をドック側で 1px に決める
- **主に触るファイル**: `crates/ravel-dock/src/dock.rs`
- **完了条件**: ダークでドロップ先が識別できるスクリーンショット

### SWEEP-4-04 パネルの二重枠・ツールバーの溢れ・行フォント

- **対象票**: HIGH-47（方針 2 の二重ボーダーとツールバー）、LOW-APP-35（Properties 以外）
- **作業**: 4 パネルの重複 `.border_t_1()` を消す。Viewer / Timeline / MediaBin の
  ツールバーを折り返し可能にし、タイムコード入力の 2px クリップを直す。
  24px 行のフォントを `font_size_compact` トークンに揃え、`.text_xs()` の
  直書きを置き換える
- **主に触るファイル**: `crates/ravel-app/src/panels/{outliner,media_bin}.rs`、
  `crates/ravel-app/src/panels/timeline*`、`crates/ravel-app/src/panels/viewer*`
- **依存**: SWEEP-4-03
- **完了条件**: `inspect_ui_tree` のクリップ検査が Timeline で 0 件。
  既定レイアウトの 1280px 幅でツールバー項目が欠けないスクリーンショット

### SWEEP-4-05 Properties のレイアウト再設計

- **対象票**: HIGH-47（方針 1 の Properties）、LOW-APP-35（Properties の部分）
- **作業**: スクロール外の固定ターゲットヘッダ（種別バッジ + 名前 + パス）、
  2 カラムのグリッド（固定比率ラベル + 入力、トグルは固定幅ガター）、
  2 段行のトグルの上端揃え、`Enum` の値の重複表示の削除、`String` / `Bool` の
  `.compact()` 統一、`custom_port_row` の固定幅の見直し。既定値へのリセットは
  入れるなら別単位に切る
- **主に触るファイル**: `crates/ravel-app/src/panels/properties*`
- **依存**: SWEEP-4-02
- **完了条件**: 既定レイアウト（Properties 幅 18%）で全種の行のラベル開始位置が
  揃うことを `inspect_ui_tree` の矩形で示す。スクロールしてもヘッダが見える

### SWEEP-4-06 Vector 行のリンクトグル

- **対象票**: LOW-APP-31
- **作業**: `ParamRole::Size` のパラメータにだけリンクトグルを出す。**状態の
  置き場（ビュー状態か文書か）は着手前に利用者が決める**
- **主に触るファイル**: `crates/ravel-app/src/panels/properties*`、置き場に応じて
  `ravel-project` の UI 状態か `ravel-core` の文書
- **依存**: SWEEP-4-05
- **完了条件**: リンク中に 1 成分を動かすと比率を保って全成分が動くテスト

### SWEEP-4-07 Outliner の非アクティブコンプの行

- **対象票**: LOW-APP-26
- **作業**: まず「非アクティブなコンプの行のシングルクリックは無反応」を
  固定するテストを足す。そのうえで (a) 選べないことを見て分かるようにする /
  (b) コンプを切り替えてから選ぶ、のどちらかを利用者が決めて入れる
- **主に触るファイル**: `crates/ravel-app/src/panels/outliner.rs`
- **依存**: SWEEP-4-04（`outliner.rs`）
- **完了条件**: 決めた挙動のテスト

### SWEEP-4-08 ロケールの読み出しをスナップショットに

- **対象票**: MED-APP-51（`ravel-i18n` のグローバル `RwLock`）
- **作業**: `ravel-i18n` を世代番号付きのスナップショット `Arc<LocaleStore>` に
  する（新規依存を足さずに書けるならそうする）。テストごとにロケールを
  分離できるようにする
- **主に触るファイル**: `crates/ravel-i18n/src/lib.rs`
- **完了条件**: 2 つのテストが別ロケールで並列に走っても干渉しないテスト

### SWEEP-4-09 NodeEditor の言語切替と評価時間の表示

- **対象票**: MED-APP-51（`NodeEditorPanel` のキャッシュ）、LOW-APP-23（評価時間の
  表示位置。重複 ID の一方、下記の注記を参照）
- **作業**: 設定の購読でロケール変更を検知し、`node_labels` / `add_node_menu` を
  作り直す。評価時間の表示位置は、**2026-08-09 に利用者が「見送り」と判断している**
  ので、着手時に「直す / 見送りのまま閉じる」を再確認する
- **主に触るファイル**: `crates/ravel-app/src/panels/node_editor*`、`crates/ravel-app/src/node_editor/`
- **依存**: SWEEP-4-08
- **完了条件**: 実行時に言語を切り替えると Add Node メニューとノードラベルが
  変わるテスト

### SWEEP-4-10 detach した窓をドロップ位置に開く

- **対象票**: LOW-APP-19
- **作業**: 新規 detach ではリリース位置を初期 placement に使う
- **主に触るファイル**: `crates/ravel-app/src/window_host.rs`
- **完了条件**: placement を決める関数の純粋関数テスト（画面外に出ないクランプ込み）

---

## 波 5: 既存計画分と残り

既存計画の単位に載っている票はその単位を参照するだけにする。残りの medium /
low をここで単位化する。

### 既存計画の単位を参照するもの

| 票 | 既存単位 | 状態 | この計画での扱い |
|---|---|---|---|
| HIGH-33 | `GPULOSS-1`〜`5`（`gpu-device-loss-recovery`、完了） | 実装・自動テストは済み。実機確認だけ残る | 実機確認を SWEEP-5-01 として置く（完了計画は更新しない） |
| MED-APP-10 | `SET-9`（自動保存）、`SET-10`（プロキシ）、`SET-11`（OCIO）（`settings-screen`） | ❓（前提機能待ち） | 自動保存のタイマー本体を SWEEP-5-05 で作り、`SET-9` の前提を解く。`SET-10` / `SET-11` は下記の判断待ち |
| MED-CORE-09 | `PLUG-1`（`plugin-system`） | 🟡 | 波 3 で走らせる。検査テストは SWEEP-3-02 |
| MED-APP-48 | `KIT-3`（`gpui-kit-migration`） | 🟡 | 波 3 の SWEEP-3-20 の依存として走らせる |

### SWEEP-5-01 GPU デバイス喪失の実機確認

- **対象票**: HIGH-33
- **作業**: Windows 実機で `Win+Ctrl+Shift+B` によるドライバ再起動を起こし、
  完了済み計画 `gpu-device-loss-recovery` の `GPULOSS-5` 節の手順で復帰を
  確かめる。結果を `docs/specifications/architecture.md` の該当節に記録する
- **主に触るファイル**: `docs/specifications/architecture.md`
- **完了条件**: 復帰後に GPU 評価のフレームが出ることを実機で確認し、PR に
  手順と結果を書く。Windows 実機が無ければ ❓ のまま残す

### SWEEP-5-02 macOS の device 喪失の検出と退役フレーム

- **対象票**: MED-APP-40、MED-APP-42
- **作業**: フォーク `gpui-ce-ravel` の `gpui_macos` に、callback を上書きせず
  native device の identity / 喪失を読む口を足せるか調べ、足せれば足して
  `GPULOSS-3` と同じ復旧に載せる（足せなければ「`GPULOSS-4` の安全側確定が
  macOS の最終形」を architecture.md に書いて MED-APP-40 を閉じる）。
  `report_gpu_device_loss` で fence 付きの blank を入れ、`GPULOSS-4` のテストを
  「blank → CPU フレーム」の順を見るよう書き換える
- **主に触るファイル**: フォークリポジトリ、`Cargo.toml`（rev）、`Cargo.lock`、
  分割後の GPU デバイス Entity（旧 `project_state.rs`）、`crates/ravel-app/src/panels/viewer*`、
  `crates/ravel-app/src/workspace.rs`、`docs/specifications/architecture.md`
- **依存**: SWEEP-5-04（フォークの rev の鎖、R2）。**フォーク変更は着手前に確認**
- **完了条件**: CPU フレームの要求が失敗する経路でも退役 pool への lease が
  解放されるテスト。macOS 腕の identity 照合テスト（口を足した場合）

### SWEEP-5-03 zero-copy の可否を session 単位と明記する

- **対象票**: MED-APP-41
- **作業**: per-window の可否は「実際に要る状況が出てから決める」という票の
  判断を採り、現行の仕様（可否は session 全体で 1 つ、別 GPU の窓を開くと
  main window も CPU フレームになる）を `docs/specifications/architecture.md` に
  書く。票の「完了条件と実装の食い違い」はこれで解消する（完了計画の本文は
  更新しない）
- **主に触るファイル**: `docs/specifications/architecture.md`
- **依存**: SWEEP-5-02（同じファイル）
- **完了条件**: 仕様の記述があり、`ui-impl-status.md` と矛盾しない

### SWEEP-5-04 gpui-ce-ravel フォークの小修正（lock）

- **対象票**: MED-APP-43、LOW-APP-23（スプラッシュ後の `window not found`。重複 ID の
  もう一方）、LOW-UI-04
- **作業**: `gpui_macos` の `handle_key_event` で、`key_char` の無いキーは
  `handleEvent:` の早期 return を通らず `run_callback` へ落ちる経路を足す
  （固定中の rev `7a52224` でも 2962〜2971 行に同じ形で残っている）。
  削除済みウィンドウへの `log_err()` を黙らせる。Windows の初回サーフェス
  サイズ 2^31 の初期化順を追い、原因が分かれば直す（分からなければ調査結果を
  票に書いて閉じるか利用者に確認する）
- **主に触るファイル**: フォークリポジトリ、`Cargo.toml`（rev）、`Cargo.lock`
- **依存**: 波 4。**フォーク変更は着手前に確認**
- **完了条件**: macOS 実機で素の Escape が `observe_keystrokes` に届く（票の
  プローブ手順で確認）。起動ログに `window not found` が出ない。
  Windows の確認は実機があれば行い、無ければその旨を PR に書く

### SWEEP-5-05 自動保存のタイマー

- **対象票**: MED-APP-10（自動保存の部分）
- **作業**: REQ-PROJ-002 の自動保存を作る（間隔・無効化を `auto_save` 設定から
  読む）。ジャーナルは SWEEP-1-01 で要件から外れているので、自動保存だけが
  クラッシュ時の保険になる。これで `SET-9` の前提が解ける
- **主に触るファイル**: 分割後の保存 Entity（旧 `project_state.rs`）、
  `crates/ravel-app/src/app_settings.rs`、`crates/ravel-project/src/settings.rs`、
  `docs/requirements/REQ-PROJ.md`
- **依存**: SWEEP-5-03 の後に置く理由は無いが、保存 Entity を触る SWEEP-5-12 /
  5-16 と直列にするため、この単位を鎖の先頭にする
- **完了条件**: 間隔経過で自動保存が走り、保存失敗が通知されるテスト。
  無効化で走らないテスト

### SWEEP-5-06 評価エラーの原因を出し、型で分ける

- **対象票**: MED-CORE-14、MED-MED-13（後半: プロセッサエラーの型消去）
- **作業**: `render.rs` の表示でエラー連鎖を辿り、ノード ID を型名とレイヤー名に
  解決して出す。代表的な回復可能エラー（GPU OOM、メディア欠損、不正
  パラメータ）を構造化バリアントにする（`NodeProcessor::process` のシグネチャは
  変えず、`anyhow` からの downcast で拾える形を優先する）
- **主に触るファイル**: `crates/ravel-core/src/{eval,runtime/render}.rs`、`crates/ravel-cli/` の表示
- **完了条件**: 票の再現（種類の違う `scatter.grid` 2 つを `geometry.merge`）で
  CLI に原因の本文とレイヤー名が出るテスト

### SWEEP-5-07 コンパイル済みノード ID の衝突

- **対象票**: LOW-CORE-01
- **作業**: エンコード範囲を検査して違反時は明示的に失敗させる。エッジ ID を
  両端点の構造から衝突しない packed 方式で作る
- **主に触るファイル**: `crates/ravel-core/src/composition/compile.rs`
- **完了条件**: `LayerId ≥ 2^24` で明示エラーになるテスト。衝突していたエッジ対が
  衝突しないテスト

### SWEEP-5-08 シェルチャンネルの `NodeOutput` / `Expression`

- **対象票**: LOW-CORE-02
- **作業**: シェルの transform / opacity を評価器経由で解決する。実装が重ければ
  検証時に拒否する（どちらにしたかを PR に書く）
- **主に触るファイル**: `crates/ravel-core/src/animation/channel.rs`、
  `crates/ravel-core/src/composition/transform.rs`、必要なら `eval.rs`
- **依存**: SWEEP-5-06（`eval.rs`）
- **完了条件**: 位置をノード出力に束縛したレイヤーが原点に描かれないテスト
  （または束縛が拒否されるテスト）

### SWEEP-5-09 黙って無視する書き込みを明示エラーに

- **対象票**: LOW-CORE-07、LOW-UI-05
- **作業**: `Graph::set_params` の未知キーを `Err` にし、意図して無視する
  呼び出し箇所を名指しする。`remove_layers` がロック済みを飛ばす理由を
  `LayerLocked` で返す。**`AI-2a` / `AI-2c` はマージ済みだが、この 2 つは
  変わっていない**（下記の注記）
- **主に触るファイル**: `crates/ravel-core/src/graph.rs`、`set_params` の呼び出し側
  （`ravel-app/src/{project_state,live_edit/mod}.rs`、`panels/properties*`、
  `ravel-core` の移行・sim）、`crates/ravel-ui/src/document.rs`
- **依存**: SWEEP-5-12（`project_state` / Properties を触る鎖の後ろ）
- **完了条件**: タイポしたキーでエラーになるテスト。ロック済みだけの選択で
  理由付きの結果が返るテスト

### SWEEP-5-10 稀に落ちるテストに診断を足す

- **対象票**: LOW-CORE-04
- **作業**: 再現できないので、落ちたときに原因を絞れる情報（捕まえた警告の
  全量、購読者の状態）をアサーションのメッセージに出す。足したうえで票を
  閉じるか残すかは利用者が決める
- **主に触るファイル**: `crates/ravel-core/src/composition/mod.rs`（テスト）
- **完了条件**: アサーションが失敗時に診断を出すことを、一時的に失敗させて
  確かめる

### SWEEP-5-11 計測の取り直しと計測ハーネスの嘘の分母

- **対象票**: LOW-CORE-08、LOW-GPU-05
- **作業**: `perf_baseline` が成功 0 回のときに平均を `N/A` と出すようにする。
  そのうえで loadavg を確かめて 3 つの値（sim 導入後のステートレス評価、
  `GPU_MIN_ELEMENTS`、`particle.simulate` の step 時間）を取り直し、
  `docs/dev/perf-baseline.md`（再編後の置き場）と定数を更新する
- **主に触るファイル**: `crates/ravel-nodes/examples/perf_baseline.rs`、
  `docs/dev/perf-baseline.md`、`crates/ravel-nodes/src/field/gpu.rs`、particle の既定値
- **完了条件**: 全失敗の実行が成功 1 回と同じ形の数字を出さないテスト。
  取り直した表に loadavg が併記されている

### SWEEP-5-12 何も変えないジェスチャーが undo を積む

- **対象票**: LOW-APP-29、LOW-APP-30、LOW-APP-10
- **作業**: 押下時に捕まえた文書と `drag_ended` 時点の文書を比べ、等しければ
  コミットせずプレビューを捨てる（`restore_document_snapshot` の仕組みを使う）。
  NodeEditor の往復ドラッグは `NodeMoveOrigin` へ戻す。Viewer の stale
  ジェスチャー掃除に `shape_drag` を足し、対象が解決できないコミットを飛ばす
- **主に触るファイル**: 分割後の文書 Entity（旧 `project_state.rs`）、
  `crates/ravel-app/src/panels/timeline*`、`crates/ravel-app/src/panels/node_editor*`、
  `crates/ravel-app/src/panels/viewer*`
- **依存**: SWEEP-5-05
- **完了条件**: クランプで飽和したトリム、往復のノードドラッグ、外部削除された
  対象へのジェスチャーで undo が積まれないテスト

### SWEEP-5-13 Timeline の操作の正しさ

- **対象票**: LOW-APP-04、LOW-APP-05、LOW-APP-06、LOW-APP-16
- **作業**: ラバーバンドの `min_x` をクランプする。major tick を minor の倍数に
  丸める。コンポ切替 / 短縮でプレイヘッドをクランプする。panic 箇所 2 つを
  `filter_map` と `min` / `max` に直す（`let _ = changed;` は既に無い）
- **主に触るファイル**: `crates/ravel-app/src/panels/timeline*`
- **依存**: SWEEP-5-12
- **完了条件**: 4 件それぞれのテスト（23.976fps のルーラーを含む）

### SWEEP-5-14 Shift ボックス選択の拡張

- **対象票**: LOW-APP-03
- **作業**: 開始時点の選択 ∪ ボックス内容を publish する
- **主に触るファイル**: `crates/ravel-app/src/panels/node_editor*`
- **依存**: SWEEP-5-12
- **完了条件**: Shift ドラッグで既存選択が残るテスト

### SWEEP-5-15 ravel-ui の表示文字列

- **対象票**: LOW-APP-09、LOW-APP-28
- **作業**: `format_duration` を 0.1 秒に丸めてから桁上げする。数を埋め込む
  文言は **(a) 複数形の選択機構 / (b) 「Audio streams: 1」型への書き換え**の
  どちらかを利用者が決め、ロケール全体に一律で入れる
- **主に触るファイル**: `crates/ravel-ui/src/panels/media_bin.rs`、
  `crates/ravel-ui/src/properties/media_asset.rs`、`assets/locales/{en,ja}.toml`、
  (a) なら `crates/ravel-i18n/src/lib.rs`
- **完了条件**: 59.96 秒が `1:00.0` になるテスト。`{count}` を持つ全キーが
  決めた規約に従うことを走査するテスト

### SWEEP-5-16 UI 状態の変更を未保存として扱うか

- **対象票**: LOW-APP-27
- **作業**: (a) UI 状態の変更も dirty にする（`revision` と別フラグでよい）/
  (b) 明示保存の対象外と割り切って文書に書く、を利用者が決めて入れる
- **主に触るファイル**: 分割後の保存 Entity、(b) なら `docs/specifications/`
- **依存**: SWEEP-5-05
- **完了条件**: (a) なら畳んだあとの終了で保存確認が出るテスト。(b) なら仕様の記述

### SWEEP-5-17 公開パラメータの Vec4 型（フォーマット変更）

- **対象票**: LOW-APP-32
- **作業**: `ExposedValue` に `Vec4` を足し、`seed_value` がレジストリの同じ
  宣言を単一の入口で読むようにする。`.ravprj` と CLI の外部契約なので移行を書く
- **主に触るファイル**: `crates/ravel-core/src/exposed/apply.rs`、
  `crates/ravel-project/src/migration.rs`、`crates/ravel-cli/`（`--param`）、
  `docs/specifications/data-model.md`、`docs/dev/add-node.md`
- **完了条件**: `constant.vec4` を公開すると `vec4` 型の宣言になるテスト。
  旧版の `color` 宣言の移行テスト

### SWEEP-5-18 blast 後の孤立点

- **対象票**: MED-GPU-11
- **作業**: (a) `rasterize` が孤立点を描くのが意図か、(b) primitive 削除で
  参照を失った点を落とすべきかを先に切り分け、決めた側で直す（(a) なら
  `blast` に「未参照の点も消す」オプションと既定値）
- **主に触るファイル**: `geometry.blast` の実装（SWEEP-3-03 の結果によって
  `ravel-core` か新クレート）、`crates/ravel-nodes/src/rasterize/mod.rs`、
  `docs/specifications/procedural-geometry.md`
- **完了条件**: 票の再現グラフで rect の 4 隅に点が残らないテスト

### SWEEP-5-19 rasterize の基底線幅を bbox が見ない

- **対象票**: LOW-APP-33
- **作業**: 票の結論（線幅を属性へ寄せるのが筋）に沿い、`rasterize` の
  `stroke_width` パラメータを「属性の無い要素の既定値」でなくす方法を
  `style-attributes` 計画と突き合わせて決める。フォーマットや既定の絵が変わる
  なら利用者に確認する
- **主に触るファイル**: `crates/ravel-nodes/src/rasterize/mod.rs`、`drawn_bounds` の実装、
  `docs/specifications/procedural-geometry.md`
- **依存**: SWEEP-5-18（同じ領域）
- **完了条件**: `shape.rect` → `rasterize(stroke_width = 40)` の bbox が内容を覆う
  テスト

### SWEEP-5-20 ノード出力の小さな誤り

- **対象票**: LOW-GPU-02、LOW-GPU-06、LOW-GPU-07
- **作業**: `merge.wgsl` の最終 mix を premultiply → mix → un-premultiply にする
  （CPU の `merge_adjustment` と揃える）。`blur` の半径に `composition_scale` の
  幾何平均を掛け、`comp.sharpen` 側の補正を外す。`comp.radial_blur`（zoom）の
  中心縦線の継ぎ目を調べて直す
- **主に触るファイル**: `crates/ravel-nodes/src/shaders/merge.wgsl`、
  `crates/ravel-nodes/src/blur.rs`、`comp.sharpen` と `comp.radial_blur` の実装
- **完了条件**: アルファの異なる 2 入力の mix が CPU 版と一致するテスト。
  Half 解像度とフル解像度で blur の見た目の半径が一致するテスト。radial blur の
  中心左右が対称なテスト

### SWEEP-5-21 rustdoc の警告

- **対象票**: LOW-APP-22
- **作業**: 構造の移動が終わった最後に、警告を 0 にして CI に
  `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` を足す
  （票の選択肢 2。pre-commit には入れない）。選択肢は着手前に利用者に確認する
- **主に触るファイル**: 警告の出る doc コメント（全クレート）、`.github/workflows/ci.yml`、`mise.toml`
- **依存**: 波 5 の他の全単位（doc コメントの移動が落ち着いてから）
- **完了条件**: `cargo doc --workspace --no-deps` の警告が 0。CI の doc ジョブが
  壊れたリンクを入れた一時コミットで赤くなる

### SWEEP-5-22〜5-24（判断待ちの票を閉じる手続き）

判断の結果「直さない」になった票を閉じる単位。コードは触らない。

| ID | 対象票 | 内容 |
|---|---|---|
| SWEEP-5-22 | MED-APP-10（プロキシ・OCIO の部分） | `SET-10` / `SET-11` が開くまで `proxy_resolution` / OCIO 設定を残すか、消費側ができるまで設定から外すかを利用者が決め、決めた側を `settings-screen` 計画と票に記録する |
| SWEEP-5-23 | LOW-APP-23（評価時間の表示位置） | SWEEP-4-09 で「見送り」が再確認された場合に、理由を記録して閉じる |
| SWEEP-5-24 | LOW-CORE-04 | SWEEP-5-10 の診断を入れたうえで「閉じる」と決まった場合に記録して閉じる |

---

## 個票と実装の食い違い

実装が正。各単位の作業はこちらに合わせてある。

| 票 | 食い違い | 扱い |
|---|---|---|
| LOW-APP-23 | **同じ ID が 2 件ある**（評価時間の表示位置 / スプラッシュ後の `window not found`） | 片方に新しい ID を振る必要がある（利用者判断）。この計画では前者を SWEEP-4-09、後者を SWEEP-5-04 に対応させた |
| LOW-APP-23（評価時間） | `docs/handoff/2026-08-08-hands-on-findings.md` に 2026-08-09 の利用者判断「見送り」があるのに票は開いたまま | SWEEP-4-09 で再確認 |
| LOW-CORE-07 / LOW-UI-05 | 票は「`AI-2c` / `AI-2a` で解消する」と書くが、両単位はマージ済みで `Graph::set_params`（未知キーで `continue`）と `remove_layers`（ロック済みで `continue`）は変わっていない | 未解決として SWEEP-5-09 |
| MED-CORE-08 / HIGH-41 | `bincode` はジャーナルだけでなく `eval/sim.rs` のハッシュ（`hash_comp_fields` ほか 3 箇所）でも使われている。`rayon` もコアではプール群だけが使う | SWEEP-1-01 でハッシュの直列化を置き換え、`rayon` も外す |
| MED-CORE-08 | 削除は要件 REQ-PROJ-002（Must）の受入条件「操作ジャーナル」「ジャーナルリプレイで復元」と食い違う | SWEEP-1-01 で要件を改める（決定事項 1 の帰結） |
| MED-DOC-04 | `.DS_Store` は既に `.gitignore` 済みで追跡されていない。引き継ぎファイルは利用者の未追跡ファイル（1 本は今日作られた） | リポジトリの変更はリンクだけ。引き継ぎは SWEEP-0-04 で利用者確認 |
| LOW-APP-09 | 該当は `ravel-app/src/panels/media_bin.rs` ではなく `ravel-ui/src/panels/media_bin.rs:188`。不具合は残っている | SWEEP-5-15 |
| LOW-APP-16 | `let _ = changed;` は既に無い。`expect` と `clamp` は行が移っただけで残っている | SWEEP-5-13 は残り 2 件 |
| MED-APP-14 | 自前レジストリは `node_editor.rs:707-708` に移っている（内容は同じ） | SWEEP-1-05 |
| LOW-UI-01 / MED-UI-08 | エッジのカリング欠如が両方に書かれている | SWEEP-2-17 で 1 回だけ直す |
| MED-APP-43 | 票は rev `a93d6ccd` を引くが、現在の固定は `7a52224`。同じ早期 return が `window.rs` 2962〜2971 行に残っている | SWEEP-5-04 |
| MED-BLD-05 | 骨格では波 0 と波 1 の両方に載っていた | コア以外を SWEEP-0-09、コアを SWEEP-1-01 / 1-02 に分けた |

## 骨格から動かした単位

| 単位 | 骨格 | 移動先 | 理由 |
|---|---|---|---|
| MED-APP-14 | 波 3 | 波 1（SWEEP-1-05） | MED-APP-50 後半と同じ修正で、波 1 の他単位とファイルが交わらない |
| MED-BLD-05 | 波 0 と波 1 | 0-09 と 1-01 / 1-02 に分割 | コアの依存はジャーナル削除と同じ `Cargo.toml` を触る |
| LOW-UI-01 / 02 / 03 / 06 | 波 4 | 波 2 | 見た目ではなく性能の票で、同じファイルの性能単位（MED-UI-08 / HIGH-45 / MED-UI-09 の隣）に相乗りできる |
| LOW-UI-04 | 波 4 | 波 5（SWEEP-5-04） | フォークの修正で、Escape の修正と同じ rev 更新に載る |
| LOW-UI-05 | 波 4 | 波 5（SWEEP-5-09） | UI ではなく編集操作の層の規則 |
| LOW-APP-18 / LOW-APP-34（doc） | — | 波 1（SWEEP-1-04） | 未使用 API の削除と同じ `ravel-ui/src/lib.rs` |
| MED-GPU-06 / LOW-GPU-04 | — | 波 2（SWEEP-2-04） | GPU プールの性能と帳簿。骨格に置き場が無かった |
| MED-APP-09 | — | 波 2（SWEEP-2-13） | UI スレッドの負荷で、性能の波の性質 |
| MED-DOC-01 / HIGH-40 | 波 0 | 波 0 の先頭で直列（0-01〜0-03）+ 0-13 / 0-14 | docs 再編の追加要件。他の全単位が触る backlog / roadmap を書き換えるため |
| MED-DOC-04 | 波 0 | 波 0 の先頭（0-04） | 引き継ぎファイルの扱いが docs 再編の `docs/handoff/` に含まれる |
| LOW-APP-22 | — | 波 5 の最後（SWEEP-5-21） | 構造の移動で doc コメントが動くので、先に潰すと二度手間 |

## 利用者の判断が要る点

- ~~**P1**~~: `issues/` の未コミット変更はこの計画書と同じ PR で main に入れる（2026-12-01）
- **LOW-APP-23 の重複 ID**: どちらに新しい ID を振るか
- ~~**`archive/tasks/` の 52 本**~~: 削除に決定（2026-12-01）
- **リポジトリ直下の引き継ぎファイル 4 本**: SWEEP-0-04 の実行時に 1 件ずつ確認
- **ピン留めした git 依存の変更**: SWEEP-1-09 / 3-21 / 5-02 / 5-04（フォーク 2 つ）
- **REQ-PROJ-002 の改訂**: ジャーナルの受入条件を外す（決定事項 1 の帰結だが、
  Must 要件の文言変更なので文面を確認してほしい）
- **個票の未決**: LOW-APP-27（UI 状態を dirty にするか）、LOW-APP-28（複数形の
  機構か文言の書き換えか）、LOW-APP-31（リンク状態の置き場）、LOW-APP-26（選べない
  表示か切り替えか）、LOW-APP-22（rustdoc を CI に入れる選択肢）、MED-APP-10 の
  プロキシ・OCIO（残すか外すか）、MED-GPU-11（孤立点の扱い）、LOW-APP-33
  （既定の絵が変わる場合）
- **SWEEP-3-08 / 3-11 / 3-01 の設計文書**: レビューを通してから実装単位へ進む

---

## 票 → 単位の対応表

110 件（high 14 / medium 42 / low 54）。LOW-APP-23 は 2 件あるので 2 行。
「既存」は他の計画の単位。

### high（14）

| 票 | 単位 |
|---|---|
| HIGH-33 | 既存 GPULOSS-1〜5（完了）+ SWEEP-5-01 |
| HIGH-36 | SWEEP-0-05 |
| HIGH-37 | SWEEP-1-01, SWEEP-1-02, SWEEP-3-01, SWEEP-3-02, SWEEP-3-03, SWEEP-3-04 |
| HIGH-38 | SWEEP-3-11, SWEEP-3-12, SWEEP-3-14, SWEEP-3-15, SWEEP-3-16, SWEEP-3-17 |
| HIGH-39 | SWEEP-3-08, SWEEP-3-09, SWEEP-3-10 |
| HIGH-40 | SWEEP-0-01, SWEEP-0-02, SWEEP-0-03, SWEEP-0-13, SWEEP-0-14 |
| HIGH-41 | SWEEP-1-01, SWEEP-1-06, SWEEP-1-07, SWEEP-1-08, SWEEP-1-09 |
| HIGH-42 | SWEEP-2-01 |
| HIGH-43 | SWEEP-2-02, SWEEP-2-03 |
| HIGH-44 | SWEEP-2-11 |
| HIGH-45 | SWEEP-2-16, SWEEP-2-18, SWEEP-2-19 |
| HIGH-46 | SWEEP-2-20 |
| HIGH-47 | SWEEP-4-01, SWEEP-4-02, SWEEP-4-03, SWEEP-4-04, SWEEP-4-05 |
| HIGH-48 | SWEEP-0-10, SWEEP-0-11, SWEEP-0-12 |

### medium（42）

| 票 | 単位 |
|---|---|
| MED-BLD-01 | SWEEP-0-07 |
| MED-BLD-02 | SWEEP-0-08 |
| MED-BLD-03 | SWEEP-0-08 |
| MED-BLD-04 | SWEEP-0-07 |
| MED-BLD-05 | SWEEP-0-09, SWEEP-1-01, SWEEP-1-02 |
| MED-BLD-06 | SWEEP-0-06 |
| MED-DOC-01 | SWEEP-0-01, SWEEP-0-02 |
| MED-DOC-02 | SWEEP-0-13 |
| MED-DOC-03 | SWEEP-0-14 |
| MED-DOC-04 | SWEEP-0-04 |
| MED-UI-08 | SWEEP-2-17 |
| MED-UI-09 | SWEEP-2-21 |
| MED-GPU-06 | SWEEP-2-04 |
| MED-GPU-11 | SWEEP-5-18 |
| MED-GPU-12 | SWEEP-2-05 |
| MED-CORE-08 | SWEEP-1-01 |
| MED-CORE-09 | 既存 PLUG-1 + SWEEP-3-02 |
| MED-CORE-14 | SWEEP-5-06 |
| MED-CORE-15 | SWEEP-1-03 |
| MED-CORE-16 | SWEEP-3-06 |
| MED-CORE-17 | SWEEP-3-04, SWEEP-3-05 |
| MED-CORE-18 | SWEEP-3-07 |
| MED-CORE-19 | SWEEP-2-07 |
| MED-CORE-20 | SWEEP-2-06 |
| MED-MED-02 | SWEEP-2-12 |
| MED-MED-11 | SWEEP-3-22 |
| MED-MED-12 | SWEEP-2-09 |
| MED-MED-13 | SWEEP-2-10, SWEEP-5-06 |
| MED-AUD-04 | SWEEP-2-14 |
| MED-APP-09 | SWEEP-2-13 |
| MED-APP-10 | SWEEP-5-05 + 既存 SET-9 / SET-10 / SET-11 + SWEEP-5-22 |
| MED-APP-11 | SWEEP-1-01（削除で解決） |
| MED-APP-13 | SWEEP-3-15 |
| MED-APP-14 | SWEEP-1-05 |
| MED-APP-40 | SWEEP-5-02 |
| MED-APP-41 | SWEEP-5-03 |
| MED-APP-42 | SWEEP-5-02 |
| MED-APP-43 | SWEEP-5-04 |
| MED-APP-48 | SWEEP-3-19, SWEEP-3-20, SWEEP-3-21 + 既存 KIT-3 |
| MED-APP-49 | SWEEP-3-18 |
| MED-APP-50 | SWEEP-1-04, SWEEP-1-05 |
| MED-APP-51 | SWEEP-4-08, SWEEP-4-09 |

### low（54）

| 票 | 単位 |
|---|---|
| LOW-CORE-01 | SWEEP-5-07 |
| LOW-CORE-02 | SWEEP-5-08 |
| LOW-CORE-03 | SWEEP-2-08 |
| LOW-CORE-04 | SWEEP-5-10, SWEEP-5-24 |
| LOW-CORE-07 | SWEEP-5-09 |
| LOW-CORE-08 | SWEEP-5-11 |
| LOW-CORE-09 | SWEEP-2-06 |
| LOW-CORE-10 | SWEEP-2-11 |
| LOW-GPU-02 | SWEEP-5-20 |
| LOW-GPU-03 | SWEEP-2-05 |
| LOW-GPU-04 | SWEEP-2-04 |
| LOW-GPU-05 | SWEEP-5-11 |
| LOW-GPU-06 | SWEEP-5-20 |
| LOW-GPU-07 | SWEEP-5-20 |
| LOW-MED-01 | SWEEP-2-12 |
| LOW-MED-02 | SWEEP-2-10 |
| LOW-AUD-02 | SWEEP-2-13 |
| LOW-AUD-03 | SWEEP-2-15 |
| LOW-AUD-04 | SWEEP-2-15 |
| LOW-UI-01 | SWEEP-2-17 |
| LOW-UI-02 | SWEEP-2-17 |
| LOW-UI-03 | SWEEP-2-18 |
| LOW-UI-04 | SWEEP-5-04 |
| LOW-UI-05 | SWEEP-5-09 |
| LOW-UI-06 | SWEEP-2-22 |
| LOW-APP-03 | SWEEP-5-14 |
| LOW-APP-04 | SWEEP-5-13 |
| LOW-APP-05 | SWEEP-5-13 |
| LOW-APP-06 | SWEEP-5-13 |
| LOW-APP-09 | SWEEP-5-15 |
| LOW-APP-10 | SWEEP-5-12 |
| LOW-APP-12 | SWEEP-3-13 |
| LOW-APP-13 | SWEEP-3-13 |
| LOW-APP-16 | SWEEP-5-13 |
| LOW-APP-18 | SWEEP-1-04 |
| LOW-APP-19 | SWEEP-4-10 |
| LOW-APP-20 | SWEEP-3-21 |
| LOW-APP-21 | SWEEP-3-19 |
| LOW-APP-22 | SWEEP-5-21 |
| LOW-APP-23 | SWEEP-4-09, SWEEP-5-23（評価時間の表示位置） |
| LOW-APP-23 | SWEEP-5-04（スプラッシュ後の `window not found`） |
| LOW-APP-25 | SWEEP-3-18 |
| LOW-APP-26 | SWEEP-4-07 |
| LOW-APP-27 | SWEEP-5-16 |
| LOW-APP-28 | SWEEP-5-15 |
| LOW-APP-29 | SWEEP-5-12 |
| LOW-APP-30 | SWEEP-5-12 |
| LOW-APP-31 | SWEEP-4-06 |
| LOW-APP-32 | SWEEP-5-17 |
| LOW-APP-33 | SWEEP-5-19 |
| LOW-APP-34 | SWEEP-1-04, SWEEP-3-13 |
| LOW-APP-35 | SWEEP-4-04, SWEEP-4-05 |
| LOW-BLD-01 | SWEEP-0-09 |
| LOW-BLD-02 | SWEEP-0-09 |
