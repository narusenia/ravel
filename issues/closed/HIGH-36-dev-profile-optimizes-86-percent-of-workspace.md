# [HIGH-36] `profile.dev` がワークスペースの 85.8% を最適化ビルドし、`lefthook` の毎回全件 clippy と合わせて開発サイクルを圧迫している

**解決済み**: `SWEEP-0-05`（#653）。ワークスペースのクレートを `dev` の既定（opt-level 0）に戻し、重いクレートの最適化は `mise run dev` が使う `dev-interactive` プロファイルへ分けた。全件 clippy は pre-commit から pre-push へ移した。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / build |
| 領域 | Cargo.toml / lefthook / 開発体験 |
| 該当 | `Cargo.toml:197-232`, `lefthook.yml:6-18`, `mise.toml:25-27` |

## 現状

### 1. ワークスペースの 85.8%（315,773 / 368,164 LOC）が `dev` プロファイルで最適化ビルドされる

`Cargo.toml:197-216` が 6 クレート（ワークスペース総 LOC の 85.8%）に対して `opt-level = 2` または `1` を `profile.dev` に直接設定している:

- `opt-level = 2`: `ravel-core`（104,653 LOC）、`ravel-nodes`（66,670 LOC）、`ravel-widgets`（16,770 LOC）、`ravel-gpu`（10,935 LOC）、`ravel-media`（8,368 LOC）→ 計 **207,396 LOC**
- `opt-level = 1`: `ravel-app`（108,377 LOC）

この設定は `cargo run` だけでなく **`cargo test` と CI のテストビルドにもそのまま掛かる**。ユニットテストを 1 本回すだけの編集・テストループでも、毎回 LLVM 最適化パスを支払っている。さらに `ravel-core`（104.7k LOC、10 クレートが依存）を 1 行編集するだけで、最適化付き再コンパイルがワークスペース全体へ波及する。

### 2. `lefthook.yml` が `*.rs` を含むすべての `git commit` で全件 `clippy --all-targets` を走らせる

`lefthook.yml:16-18` は `*.rs` がステージされたすべてのコミットで `mise run clippy`（`cargo clippy --workspace --all-targets -- -D warnings`）を実行する。`ravel-app` だけで 33 本のテスト/example バイナリ（965 クレート依存）を抱えており、`AGENTS.md` 自身が「cold な worktree では 2 分超え、10 分タイムアウトを与えよ」と書くほどの待ち時間がローカルコミットのたびに発生する。

## 影響

- 編集 → テスト → コミットの反復速度が構造的に低下している（特に `ravel-core` / `ravel-nodes` / `ravel-app` の変更時）。
- CI の `test` ステップも全テストバイナリを `opt-level = 1〜2` でビルドするため、キャッシュミス時の実行時間が膨らむ。

## 修正方針

1. **実行用とテスト用のプロファイルを分離する**: `profile.dev` ではワークスペースクレートを `opt-level = 0`（または最小限）に戻し、外部依存（`gpui-ce`, `taffy` 等）だけ高 `opt-level` を維持する。実機でインタラクティブ実行する用途には `[profile.dev-interactive]`（`inherits = "dev"` に必要なクレートだけ `opt-level = 2`）を用意し、`mise` タスク（例: `mise run dev`）から起動する。
2. **`pre-commit` から全件 `clippy --all-targets` を外す**: `pre-commit` は軽量な `fmt` / `lint:patterns` / `docs:check` に絞り、全ワークスペース `clippy` は `pre-push` または `mise run check`（PR 前検証）へ移す。
