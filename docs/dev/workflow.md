# 変更の流し方

> 索引: [`README.md`](README.md)

## 着手前

1. **`scripts/docs.sh id <ID>` か `docs/implementation/M*/README.md` の表で単位を探す。**
   状態 `🟡` が依存の解決済みなもの
2. **マイルストーンは `docs/implementation/roadmap.md`。** 順序の判断基準は
   `docs/adr/0001-docs-structure.md` の付録
3. 設計は各計画書（`docs/implementation/` の計画書）が正。**古い計画文書と
   実装が食い違うときは実装が正**
4. バグ・負債・性能問題は `issues/`（深刻度別）。issue は実装単位ではないので
   マイルストーンの表には載らない

## 設計ゲート

**複数クレート・複数パネルにまたがる変更、またはサブシステム（コマンド送出、
フォーカス、評価、永続化）の作り替えは、コードより先に
`docs/implementation/` の計画書が必要。** 雛形は
`M0-foundation/gpui-command-focus-refactor.md`。

計画書に書くこと: 問題 / 目標アーキテクチャ / レビュー可能な実装単位 /
単位ごとの完了条件 / 検証 / 非対象。

小さい修正と単一パネルの機能は計画書を要らない。

## 実装中

- 触る前に、対象ファイルに `paths` が一致する `.agents/rules/*.md` を読む
- 未実装の機能に UI の約束をしない（動かないハンドルやカーソルを作らない）
- ユーザーの作業ツリーの無関係な変更を壊さない

## 完了の定義（`AGENTS.md`）

- 要求された挙動が、無関係な変更なしに実装されている
- テストが挙動を覆っている。または自動テストが無い理由を述べている
- 整形と適切な検査が通っている
- リスクに応じて広めのテストを流した
- エラーとプラットフォーム制約を明示的に扱っている
- **影響する文書・ロケール・アセットを同じ変更で更新した**
- 最終報告に変更ファイル・実施した検証・残る制限を書いた

## 文書の同期

対応表は [doc-checklist.md](doc-checklist.md) が持つ（ここには複製しない）。
要点だけ:

- 単位の状態は該当マイルストーンの `README.md` の表**だけ**を直す
- UI の挙動を変えたら `specifications/ui/<view>.md`（設計意図）と
  `ui-impl-status.md`（実装状況）の**両方**
- 登録経路とアセット形式を変えたら `docs/dev/` の該当手順（規約で義務）

## PR 前

1. `mise run check`
2. **`ravel-review` スキルを diff に対して流す。** lint では見えない文脈依存の
   不変条件（render 純粋性、focus 所有、コマンド経路の単一性、Global の用法、
   コア層の分離）を辿る。PASS しないと `gh pr create` がブロックされる
3. コミットは 1 概念 1 コミット、英語 1 行の Conventional Commit
   （`feat:` / `fix:` / `refactor:` / `docs:` / `test:` / `chore:` / `perf:` / `ci:`）
4. ブランチ名は同じ接頭辞 + 具体的な kebab-case（`fix/node-editor-shortcuts`）
5. **コミット・push・PR 作成はユーザーに頼まれたときだけ**
6. タスク ID・issue 番号・レビュー元・エージェント名をコミットメッセージに
   入れない（明示的に要求された場合を除く）

## ローカルの hook とプロファイル

- `mise run hooks:install` で有効になる。**pre-commit** は軽いものだけ
  （`lint:patterns`、`fmt`、`*.md` をステージしたときの `docs:check`）。
  ワークスペース全体の `clippy --all-targets` は cold な `target/` で数分
  かかるので **pre-push** に置く。push するエージェントのツールには
  10 分のタイムアウトを与える
- `profile.dev` のワークスペースクレートは opt-level 0。アプリを動かすときは
  `mise run dev`（`dev-interactive` プロファイル。計算の重い 6 クレートだけ
  opt-level 1〜2）。`cargo test` と CI は `dev` のまま

## CI が何を走らせるか

`.github/workflows/ci.yml` は macOS と Windows で `clippy` → `test` を流し、
macOS ではその前に `fmt` → `lint:patterns` も流す。`ffmpeg`（macOS、
`--features ffmpeg`）と `linux`（`cargo check --workspace` と `ravel-cli` の
テスト。必要なシステムライブラリは `apt` で入れる）が別ジョブで並ぶ。
時間の大半は**テストバイナリのコンパイル**で、Windows は macOS の約 3 倍かかる。
省けるものは省いてある:

- **文書だけの変更は CI を走らせない。** `docs/**` と `**.md` は
  `paths-ignore` の対象
- ただし `paths-ignore` は pull request では**PR 全体の差分**で判定されるので、
  すでに Rust を変えたブランチに文書だけのコミットを足すとワークフロー自体は
  起動する。そこは**ジョブ側のガードが「この push が変えたもの」を見て**
  重いステップを飛ばす。判定できないとき（初回、force push で `before` が
  消えたとき）は必ず全部走る側に倒れる。判定は `scope` ジョブ 1 つで行い、
  `check` / `ffmpeg` / `linux` が結果を共有する
- **Windows の `clippy` はライブラリとバイナリだけ。** `--all-targets` の
  全ターゲットは macOS が見る。`clippy` と `test` はそれぞれワークスペース全体を
  コンパイルするので、遅い側の二重払いを減らしている（`cfg(windows)` の
  本番コードはこれで lint される）
- **文書の検査は別ワークフロー。** `docs.yml` の `docs-check` が
  `docs/**` `issues/**` `**.md` の変更で `scripts/docs.sh check` を流す
  （`ci.yml` は `docs/**` と `**.md` を無視するため）。`audit.yml` は週 1 回と
  `Cargo.lock` / `deny.toml` の変更で `cargo deny` を流す。ライセンスと bans は
  失敗で落ち、advisories は未精査の指摘があるあいだ報告のみ
- **`fmt` と `lint:patterns` は macOS だけ。** ソーステキストしか読まないので
  プラットフォームで結果が変わらない
- **片方のプラットフォームが落ちたら他方はキャンセルされる**（`fail-fast`）。
  **両プラットフォームの結果が毎回揃うわけではない** — 先に落ちた側があると
  もう片方は途中で止まる。片方だけで起きる失敗は、他方が通っている限り
  完走して見えるが、**両方に問題があるときは片方しか分からない**ので、
  直したら再度流す
- **ベンチは `main` への push だけ**（`github.event_name == 'push'`。
  マージも直接 push も含む）。PR では `clippy --all-targets` が
  ベンチのコンパイルを覆っている

レビュー指摘のうち**文書だけの修正は、PR に push せずマージ後の `main` 側の
文書コミットにまとめる**ほうが速い。`main` では上記の `paths-ignore` が効く。
