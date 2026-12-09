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

## MED-CORE-16 | debt | `Composition.layers` の値保持・線形走査・手動チャネル列挙と、`Graph` の隣接索引欠如

**該当**: `crates/ravel-core/src/composition/mod.rs:356-388, 693, 749, 756-758, 777-779`, `crates/ravel-core/src/graph.rs:966-969`

- `Composition.layers: im::Vector<Layer>` は `Graph`・7 本の `AnimationChannel`・`opacity`・`audio`・`time_remap` を抱える重い `Layer` を値で保持している（`Arc<Layer>` ではない）。
- `Composition::get_layer` は `O(N)` 線形走査、`Composition::composites` は呼び出しごとに `self.layers.iter().any(|l| l.solo)` を走らせるためレイヤーごとに呼ぶと `O(N²)`、`remove_layer` はレイヤーをクローンする。
- `Layer::shell_channels` / `shell_channels_mut`（`:356-388`）は 7 個以上のシェルフィールドを 2 つの `Vec` 確保メソッドで手動列挙しており同期漏れしやすい。
- `Graph` 自体に隣接索引が無く、`inputs_of` / `outputs_of` が毎回全エッジマップを走査する（評価器側だけ別キャッシュで補っている）。

**修正方針**: `Composition.layers` を `Arc<Layer>` 化しつつ `LayerId` 索引または `solo` フラグのキャッシュを持たせる。シェルチャネル列挙は単一定義（マクロまたはイテレータ）に集約する。

## MED-CORE-18 | arch | `ravel-project` が UI 型 4 個のためだけに `ravel-ui`（2.6 万行）へ依存し、ヘッドレス `ravel-cli` に UI 層を引き込んでいる

**該当**: `crates/ravel-project/Cargo.toml:11`, `crates/ravel-project/src/{lib.rs:80,113, ui_state.rs:28-29, settings.rs:22}`, `crates/ravel-cli/Cargo.toml:29`

`ravel-project` が `ravel-ui`（35 ファイル、26,013 LOC）へ依存している理由は、`LayoutDocument` / `LayoutDocError`、`BpmGrid` / `ViewerResolution`、`EdgeStyle` / `FlowDirection` の小さな設定型数個だけ。`ravel-cli` が `ravel-project` へ依存するため、ヘッドレス CLI バイナリが `ravel-ui` 全体を推移コンパイル・リンクしている。

**修正方針**: 永続化に必要な小さな設定/レイアウト DTO 型を `ravel-project`（または極小の共有型クレート）へ移し、`ravel-project -> ravel-ui` の依存辺を削除する。

## MED-CORE-19 | perf | `FontLibrary::shared()` が初回評価時にシステム全フォントを同期走査・パースし 1〜2 秒停止する

**該当**: `crates/ravel-core/src/text/font.rs:248-270, 328-339, 370-373`

`FontLibrary::shared()` の `LazyLock` が初回呼び出し時にシステム/ユーザーフォントディレクトリを `MAX_SCAN_DEPTH = 8` で再帰走査し、すべてのフォントファイルを `ttf-parser` で同期パースする（数百フォント環境で 1〜2 秒、コード内コメントにも明記）。初回テキストフレームの評価ワーカーをそのまま止める。また `best_match` がミス時 `O(F)` 線形走査で、`resolve` / `face_data` のプロセス全体 `Mutex<HashMap>` に上限/退避が無い。

**修正方針**: ディスクキャッシュ（mtime ベースのフォントインデックス）またはバックグラウンド遅延スキャン・ファミリー名ハッシュ索引を導入し、`face_data` キャッシュに上限を設ける。

## MED-CORE-20 | perf | `Evaluator::invalidate_changed_bindings` が毎フレーム全インターンパスと全キャッシュを走査する

**該当**: `crates/ravel-core/src/eval.rs:2967-2981`

調整レイヤーやサブネットなどネストされたスコープへ変更バインディング付きで再入場するたび（アニメーション再生中は毎フレーム）、`invalidate_changed_bindings` が全インターンパス（`self.paths.iter()`）を舐めて 2 つの `HashSet<PathId>` を新規確保し、さらに `self.store.retain(...)` で評価キャッシュ全体を走査する（`O(P + C)` / スコープ入場 / フレーム）。

**修正方針**: バインディング単位（またはスコープ単位）の逆引きキャッシュ索引を持ち、該当スコープのエントリだけをピンポイントで無効化する。
