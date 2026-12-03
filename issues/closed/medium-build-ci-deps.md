# closed / medium — ビルド・CI・依存関係

解決済みの medium 項目。個票は起票時のまま残し、各項目の **解決済み** 行が結果を記録している。

未解決分は [`../medium/build-ci-deps.md`](../medium/build-ci-deps.md)。

---

## MED-BLD-01 | ci | `ravel-app --features ffmpeg` が CI で一度もビルド・テストされていない

> **解決済み**: `SWEEP-0-07`（#654）。`ffmpeg` ジョブが `ravel-app --features ffmpeg` もビルド・テストする。

**該当**: `.github/workflows/ci.yml:417, 420`, `crates/ravel-app/Cargo.toml:18`, `crates/ravel-app/src/{media/import.rs:62, media/thumbnail.rs:442, export.rs:77}`

CI の `ffmpeg` ジョブは `-p ravel-media -p ravel-audio -p ravel-nodes -p ravel-cli --features ffmpeg` のみを実行し、`ravel-app` を除外している。しかし `ravel-app` 側にも `#[cfg(feature = "ffmpeg")]` のプロダクションコードが 3 ファイル存在するため、PR 上で `ravel-app` の FFmpeg 経路がコンパイルエラーになっても CI が緑のまま通ってしまう。

**修正方針**: `ffmpeg` ジョブに `-p ravel-app --features ffmpeg` の `clippy`（少なくとも `check`）と対象テストを追加する。

## MED-BLD-02 | ci | CI の `ffmpeg` ジョブに docs-only ガードと Homebrew キャッシュが無く、`check` ジョブも `clippy` + `test` で二重ビルドしている

> **解決済み**: `SWEEP-0-08`（#659）。`scope` ジョブが docs だけの変更を判定して `ffmpeg` も止め、Homebrew のダウンロードをキャッシュする。Windows の clippy は lib/bin に絞り、`cargo test` との二重コンパイルを減らした。

**該当**: `.github/workflows/ci.yml:166-231, 311-317, 369-425`

- `ffmpeg` ジョブには `check` ジョブのような `scope`（docs-only push 検出）が無いため、コード PR にドキュメント修正だけを push しても毎回 `brew install ffmpeg pkg-config`（キャッシュ無し）と全ビルドが走る。
- `check` ジョブは `mise run clippy`（`--all-targets`、全 33+ の `ravel-app` テスト/example を含む）に続けて `mise run test` を走らせるため、`clippy-driver` と `rustc` でワークスペース全体が 2 回コンパイルされる。

**修正方針**: `ffmpeg` ジョブにも `scope` ガードと Homebrew ボトルキャッシュを導入する。`check` ジョブは `clippy` の対象やキャッシュ分割を見直して無駄な二重コンパイルを削る。

## MED-BLD-04 | ci | サードパーティ GitHub Actions がコミット SHA ではなく可変タグで参照されている

> **解決済み**: `SWEEP-0-07`（#654）。外部 Action をすべてコミット SHA（コメントにバージョン）で固定した。

**該当**: `.github/workflows/ci.yml:136, 233, 260, 285, 343, 372, 374, 381, 396, 436, 438, 445, 475`

`actions/checkout@v4`, `jdx/mise-action@v2`, `kunobi-ninja/kache-action@v1` がすべてメジャーバージョンタグ参照になっている。特に `kunobi-ninja/kache-action@v1` には Cloudflare R2 のシークレット（`R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`）が渡されており、タグ差し替え時のサプライチェーンリスクがある。

**修正方針**: すべての外部 Action をフルコミット SHA（コメントにバージョン併記）へピン留めする。

## MED-BLD-05 | deps | 未使用・過剰スコープの依存クレートが `ravel-core` とヘッドレス `ravel-cli` を肥大化させている

**該当**: `crates/ravel-core/Cargo.toml:15, 17, 19-21`, `crates/ravel-gpu/Cargo.toml:12, 57-58`, `crates/ravel-cli/Cargo.toml:25`, `crates/ravel-media/Cargo.toml:22`, `crates/ravel-app/Cargo.toml:49`, `crates/ravel-nodes/Cargo.toml:24`

> **解決済み**: コア以外は `SWEEP-0-09`、コアは `SWEEP-1-01`（PR #665）で `tokio` /
> `bincode` / `rayon` を外し、`SWEEP-1-02`（PR #666）でロギング依存を既定オフの
> `logging` feature の裏へ移した。

- **完全未使用のランタイム依存**: `ravel-core` の `tokio`（`rt-multi-thread`, `sync`, `time`, `fs`, `io-util`）は呼び出し元ゼロの `IoRuntime` のみが使用しており、`tokio` + `mio` + `socket2` を全 10 下流クレートへ押し付けている。`ravel-core` の `rayon` / `bincode` も未使用サブシステム経由が大半。
- **未使用の `[dependencies]`**: `ravel-app/Cargo.toml:49` の `rayon`（0 参照）、`ravel-nodes/Cargo.toml:24` の `pollster`（0 参照）。
- **テスト/example 専用なのに `[dependencies]` 入り**: `ravel-gpu/Cargo.toml:12` と `ravel-media/Cargo.toml:22` の `anyhow`。
- **過剰スコープ**: `ravel-core` に `tracing-subscriber` + `tracing-appender`（15 パッケージ、バイナリ起動時の `logging.rs` のみ使用）。`ravel-gpu` が `default = ["hot-reload"]` で `notify` を有効にしているため、ヘッドレス `ravel-cli` に 17 個のファイル監視系パッケージが引き込まれている。

**修正方針**: 未使用依存の削除、`anyhow` の `[dev-dependencies]` 移動、`ravel-cli` での `ravel-gpu` の `default-features = false` 化、`logging.rs` の分離を行う。

---

## MED-BLD-06 | build | `rust-toolchain.toml` と MSRV（`rust-version`）、`.cargo/config.toml` が未整備

> **解決済み**: `SWEEP-0-06`（#657）。`rust-toolchain.toml` と `[workspace.package] rust-version = "1.95"` を足した。`.cargo/config.toml`（高速リンカ）は作っていない。

**該当**: `Cargo.toml:18-22`, `mise.toml:8`

Rust バージョン（`1.95`）は `mise.toml` にしか書かれておらず、`rust-toolchain.toml` も `Cargo.toml` の `rust-version` も存在しない。`mise` 外から素の `cargo` を叩くと別バージョンのツールチェーンが黙って使われ、キャッシュ無効化や挙動差を生む。また `.cargo/config.toml` が無く、Windows/Linux 向けの高速リンカ（`lld`）設定なども共有されていない。

**修正方針**: `rust-toolchain.toml` と `[workspace.package] rust-version` を追加してツールチェーンを統一し、必要に応じて `.cargo/config.toml` で高速リンカ等の標準設定を提供する。
