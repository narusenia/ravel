# medium — ravel-core（評価器・ジオメトリ・undo）

深刻度 medium の課題を領域単位でまとめる。各項目は独立して着手可能。

> **例外**: `MED-CORE-02` / `03` / `06` / `07` は
> `docs/implementation/M3-responsiveness/cache.md` が引き受ける（それぞれ CACHE-4 / CACHE-2 /
> CACHE-3 / CACHE-3）。4 件すべてがキャッシュの同一性・予算・無効化という
> 同じ関数群を書き換えるので、**個別に直すと衝突する**。

---

## MED-CORE-14 | debt | 評価失敗のメッセージが原因を落とし、ノード ID しか出ない

**該当**: `crates/ravel-core/src/runtime/render.rs:271`
（`#[error("evaluating frame {frame} failed: {source}")]`）、
`crates/ravel-core/src/eval.rs:130`（`ProcessFailed` は `#[source]` に `anyhow::Error` を持つ）

`render.rs` は `{source}` の `Display` だけを書くので、`ProcessFailed` の下にある
**処理系のエラー本文（原因）が出ない**。殻の合成ノードがレイヤーネットワークの失敗を
包むと、出るのは `evaluating frame 0 failed: processing failed for node node:25769813248`
（シェル側のノード ID）だけで、どのレイヤーのどのノードが何で失敗したか分からない。
`RUST_LOG=debug` でも出ない。

**再現**: 種類の違う `scatter.grid` 2 つを `geometry.merge` するレイヤーを
`ravel-cli render` する（`merge_pair` の「merging two distinct instance sources is
unsupported」が原因と推測。原因メッセージは表示されないので未確認 — それ自体がこの課題）。

**実害**: 中程度。CLI と（同じ型を使う）書き出しでの診断が効かない。MCP（`AI-1`）は
このエラーをエージェントに返すので、原因が無いと自己修正できない。

**修正方針**: 表示側でエラー連鎖を辿る（`anyhow` の `{:#}` 相当、または
`std::error::Error::source` を順に連結）。ノード ID は型名とレイヤー名に解決して出す。

## MED-CORE-19 | perf | `FontLibrary::shared()` が初回評価時にシステム全フォントを同期走査・パースし 1〜2 秒停止する

**該当**: `crates/ravel-core/src/text/font.rs:248-270, 328-339, 370-373`

`FontLibrary::shared()` の `LazyLock` が初回呼び出し時にシステム/ユーザーフォントディレクトリを `MAX_SCAN_DEPTH = 8` で再帰走査し、すべてのフォントファイルを `ttf-parser` で同期パースする（数百フォント環境で 1〜2 秒、コード内コメントにも明記）。初回テキストフレームの評価ワーカーをそのまま止める。また `best_match` がミス時 `O(F)` 線形走査で、`resolve` / `face_data` のプロセス全体 `Mutex<HashMap>` に上限/退避が無い。

**修正方針**: ディスクキャッシュ（mtime ベースのフォントインデックス）またはバックグラウンド遅延スキャン・ファミリー名ハッシュ索引を導入し、`face_data` キャッシュに上限を設ける。

## MED-CORE-20 | perf | `Evaluator::invalidate_changed_bindings` が毎フレーム全インターンパスと全キャッシュを走査する

**該当**: `crates/ravel-core/src/eval.rs:2967-2981`

調整レイヤーやサブネットなどネストされたスコープへ変更バインディング付きで再入場するたび（アニメーション再生中は毎フレーム）、`invalidate_changed_bindings` が全インターンパス（`self.paths.iter()`）を舐めて 2 つの `HashSet<PathId>` を新規確保し、さらに `self.store.retain(...)` で評価キャッシュ全体を走査する（`O(P + C)` / スコープ入場 / フレーム）。

**修正方針**: バインディング単位（またはスコープ単位）の逆引きキャッシュ索引を持ち、該当スコープのエントリだけをピンポイントで無効化する。
