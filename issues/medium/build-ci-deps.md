# medium — ビルド・CI・依存関係

---

## MED-BLD-03 | ci | CI に Linux ランナー・`docs:check`・リリースビルド検証・脆弱性/依存監査が無い

**該当**: `.github/workflows/ci.yml:22-31, 133, 432`

> **一部解決**: `SWEEP-0-08`（#659）で Linux ジョブ、`docs-check` ジョブ、`cargo-deny` の定期監査を足した。リリースビルドの検証は未着手。

- `matrix.os` が `[macos-latest, windows-latest]` のみで、ヘッドレス `ravel-cli` が主対象とする Linux（ALSA 非依存ビルド等）の CI が存在しない。
- `docs/**` / `**.md` は `paths-ignore` で無視され、`mise run docs:check` を実行する CI ジョブが無い（ローカルに `lefthook` を入れていない PR ではリンク切れや索引ズレが素通りする）。
- `cargo build --release` で `ravel` / `ravel-cli` をビルドするワークフローが無く、`cargo-audit` / `cargo-deny` / Dependabot などの依存・脆弱性チェックも未導入。

**修正方針**: 軽量な `docs-check` ジョブと Linux 上での `ravel-cli`（および `cargo check --workspace`）ジョブ、定期実行の `cargo-audit` / `cargo-deny` チェックを追加する。
