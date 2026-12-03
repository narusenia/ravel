# medium — ビルド・CI・依存関係

---

## MED-BLD-03 | ci | CI に Linux ランナー・`docs:check`・リリースビルド検証・脆弱性/依存監査が無い

> **一部解決**: `SWEEP-0-08`（#659）で Linux ジョブ、`docs-check` ジョブ、`cargo-deny` の定期監査を足した。リリースビルドの検証は未着手。

**該当**: `.github/workflows/ci.yml:22-31, 133, 432`

> **一部解決**: `SWEEP-0-08`（#659）で Linux ジョブ、`docs-check` ジョブ、`cargo-deny` の定期監査を足した。リリースビルドの検証は未着手。

- `matrix.os` が `[macos-latest, windows-latest]` のみで、ヘッドレス `ravel-cli` が主対象とする Linux（ALSA 非依存ビルド等）の CI が存在しない。
- `docs/**` / `**.md` は `paths-ignore` で無視され、`mise run docs:check` を実行する CI ジョブが無い（ローカルに `lefthook` を入れていない PR ではリンク切れや索引ズレが素通りする）。
- `cargo build --release` で `ravel` / `ravel-cli` をビルドするワークフローが無く、`cargo-audit` / `cargo-deny` / Dependabot などの依存・脆弱性チェックも未導入。

**修正方針**: 軽量な `docs-check` ジョブと Linux 上での `ravel-cli`（および `cargo check --workspace`）ジョブ、定期実行の `cargo-audit` / `cargo-deny` チェックを追加する。

## MED-BLD-05 | deps | 未使用・過剰スコープの依存クレートが `ravel-core` とヘッドレス `ravel-cli` を肥大化させている

**該当**: `crates/ravel-core/Cargo.toml:15, 17, 19-21`, `crates/ravel-gpu/Cargo.toml:12, 57-58`, `crates/ravel-cli/Cargo.toml:25`, `crates/ravel-media/Cargo.toml:22`, `crates/ravel-app/Cargo.toml:49`, `crates/ravel-nodes/Cargo.toml:24`

> **一部解決**: `SWEEP-1-01`（PR #665）で `ravel-core` の `tokio` / `bincode` / `rayon` を外した。
> 残りはロギング依存（`SWEEP-1-02`）。

- **完全未使用のランタイム依存**: `ravel-core` の `tokio`（`rt-multi-thread`, `sync`, `time`, `fs`, `io-util`）は呼び出し元ゼロの `IoRuntime` のみが使用しており、`tokio` + `mio` + `socket2` を全 10 下流クレートへ押し付けている。`ravel-core` の `rayon` / `bincode` も未使用サブシステム経由が大半。
- **未使用の `[dependencies]`**: `ravel-app/Cargo.toml:49` の `rayon`（0 参照）、`ravel-nodes/Cargo.toml:24` の `pollster`（0 参照）。
- **テスト/example 専用なのに `[dependencies]` 入り**: `ravel-gpu/Cargo.toml:12` と `ravel-media/Cargo.toml:22` の `anyhow`。
- **過剰スコープ**: `ravel-core` に `tracing-subscriber` + `tracing-appender`（15 パッケージ、バイナリ起動時の `logging.rs` のみ使用）。`ravel-gpu` が `default = ["hot-reload"]` で `notify` を有効にしているため、ヘッドレス `ravel-cli` に 17 個のファイル監視系パッケージが引き込まれている。

**修正方針**: 未使用依存の削除、`anyhow` の `[dev-dependencies]` 移動、`ravel-cli` での `ravel-gpu` の `default-features = false` 化、`logging.rs` の分離を行う。

