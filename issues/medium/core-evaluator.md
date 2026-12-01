# medium — ravel-core（評価器・ジオメトリ・undo）

深刻度 medium の課題を領域単位でまとめる。各項目は独立して着手可能。

> **例外**: `MED-CORE-02` / `03` / `06` / `07` は
> `docs/implementation/M3-responsiveness/cache.md` が引き受ける（それぞれ CACHE-4 / CACHE-2 /
> CACHE-3 / CACHE-3）。4 件すべてがキャッシュの同一性・予算・無効化という
> 同じ関数群を書き換えるので、**個別に直すと衝突する**。

---

## MED-CORE-08 | debt | クラッシュ復旧ジャーナルとスレッディングランタイムが完全に未使用、かつ設計が実際の undo 単位を覆えない

**該当**: `crates/ravel-core/src/undo/journal.rs`, `undo/mutation.rs`, `undo/recovery.rs`,
`runtime/eval_pool.rs`, `runtime/decode_pool.rs`, `runtime/channels.rs`, `runtime/io_runtime.rs`

grep で確認: `ravel-core` の外から `JournalWriter` / `recover` / `GraphMutation` / `EvalPool` /
`DecodePool` / `eval_channel` / `decode_channel` / `reply_channel` / `io_runtime` を参照する
コードは無い。アプリが使うのは `UndoStack`（`ravel-ui/src/document.rs:90`、200件上限）と
単一スレッドの `EvalService` のみ。

「後で配線する」のを難しくしている構造的問題が2つ。

1. `GraphMutation` はフラットグラフ操作（Add/RemoveNode、エッジ、メタデータ）のみを covers するが、
   実際の undo / 永続化単位は `Document`（コンポジション、レイヤー、レイヤーネットワーク）
   → ジャーナルは現実の編集の大半を記録できない
2. `append` はミューテーションごとに `flush` + `sync_data`（`journal.rs:258-261`）
   → 編集経路に置くと対話操作ごとにミリ秒級の fsync が加わる

一方この未使用コードは実コストを払わせている。フォーマットバージョンは既に5回上がり（v2〜v6）、
bincode のフィールドレイアウト制約が `graph.rs` 全体の `InputPort` / `NodeMetadata` /
`ParameterValue` の設計コメントを縛っている。

**修正方針**: 二択を決める。(a) ジャーナルを `DocumentMutation` 粒度に昇格させ、
fsync をバッチ / 非同期にして実際に配線する。(b) 計画ができるまで journal / mutation / recovery と
未使用ランタイムプールを削除する。現状 bincode レイアウト制約はスキーマ変更ごとに税を課すだけで
何も買っていない。

**関連**: [medium/app-shell.md](app-shell.md) の MED-APP-11（アプリ側から見た同じ問題）、
[CRIT-03](../closed/CRIT-03-project-write-not-atomic.md)（唯一の防御線が非アトミック保存）

---

## MED-CORE-09 | debt | テンプレートとプロセッサの対応を機械的に確かめるテストが無いので、登録忘れは「置けるが評価されない」ノードになる

**該当**: `crates/ravel-nodes/src/lib.rs`（`processor_for_node` の巨大な
`match`）、`crates/ravel-core/src/registry/builtin.rs`（`register_builtins`）

ノードを足すには 2 か所に書く必要がある — レジストリに `NodeTemplate` を、
`processor_for_node` に `type_key` の腕を。**片方を忘れてもコンパイルは通る**。
テンプレートだけ足すと、Add Node に出て配線もできるが評価だけが `None` を
返すノードができる。`docs/dev/add-node.md` は「忘れやすいもの」として
名指ししているが、**コード側のガードは無い**。

同種の抜けは他の資産では塞がれている: ロケールは
`all_builtin_templates_have_a_label_in_every_locale` が全テンプレートを走査し、
アイコンは `every_node_template_icon_is_embedded` が走査し、テンプレート数は
`register_all_builtins` が数える。**評価経路だけが走査されていない。**

**実害**: 中程度。壊れ方は「ノードを置いたのに何も出ない」で、原因が
レジストリと処理系の食い違いだと分かるまで時間を食う。データは壊れない。

**なぜ素朴なテストが書けないか**: `processor_for_node` は `GpuContext` を
要求するので、「全テンプレートを回して `Some` が返ることを確かめる」テストは
GPU アダプタが無い環境で通らない。

**修正方針**: アダプタを要らない形にする。案としては、(a) `type_key` の
集合を宣言的に持って両側から突き合わせる、(b) プロセッサ構築を GPU 依存から
切り離して「構築できるか」だけを問える関数を出す、(c) アダプタ必須の
スイープテストにして CI の GPU 有無で skip する。**(a) が最も安い**
（`processor_for_node` の `match` の腕を配列から生成するか、逆に配列を
match から導く）。

**severity の根拠**: bug ではなく debt（現在の登録は全部揃っている）。
low でないのは、`docs/dev/add-node.md` 自身が警告している穴が
**ノードを足すたびに踏まれる可能性を持ち続ける**ため。2026-09-03 の
`MOD-3` / `MOD-4` / `OPS-2` の実装で**3 回独立に指摘された**。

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

## MED-CORE-15 | debt | レガシーの `Document.graph` が `Document.compositions` と並存し、全ドキュメント走査が二重化している

**該当**: `crates/ravel-core/src/composition/mod.rs:900-922, 1554, 1570, 1607, 1896, 1917, 2123, 2209, 2314-2315`

`Document` に「legacy flat graph」として `pub graph: Graph` が残っており、`compositions: im::HashMap<CompId, Arc<Composition>>` と並存している。そのため `composition/mod.rs` のドキュメント横断パス（8 箇所以上）が毎回 `self.graph` と全コンポジションのレイヤーネットワークの両方を二重走査している。

**修正方針**: 旧フラットグラフの読み込み時マイグレーションのみを `ravel-project` 境界へ閉じ込め、`Document` 型から `graph: Graph` フィールドを撤去する。

## MED-CORE-16 | debt | `Composition.layers` の値保持・線形走査・手動チャネル列挙と、`Graph` の隣接索引欠如

**該当**: `crates/ravel-core/src/composition/mod.rs:356-388, 693, 749, 756-758, 777-779`, `crates/ravel-core/src/graph.rs:966-969`

- `Composition.layers: im::Vector<Layer>` は `Graph`・7 本の `AnimationChannel`・`opacity`・`audio`・`time_remap` を抱える重い `Layer` を値で保持している（`Arc<Layer>` ではない）。
- `Composition::get_layer` は `O(N)` 線形走査、`Composition::composites` は呼び出しごとに `self.layers.iter().any(|l| l.solo)` を走らせるためレイヤーごとに呼ぶと `O(N²)`、`remove_layer` はレイヤーをクローンする。
- `Layer::shell_channels` / `shell_channels_mut`（`:356-388`）は 7 個以上のシェルフィールドを 2 つの `Vec` 確保メソッドで手動列挙しており同期漏れしやすい。
- `Graph` 自体に隣接索引が無く、`inputs_of` / `outputs_of` が毎回全エッジマップを走査する（評価器側だけ別キャッシュで補っている）。

**修正方針**: `Composition.layers` を `Arc<Layer>` 化しつつ `LayerId` 索引または `solo` フラグのキャッシュを持たせる。シェルチャネル列挙は単一定義（マクロまたはイテレータ）に集約する。

## MED-CORE-17 | debt | `ParameterValue` の定数/アニメ非対称（`IntChannel` の f32 精度落ち）と、クレート横断・thread-local 依存のマイグレーション

**該当**: `crates/ravel-core/src/graph.rs:211-272`, `crates/ravel-core/src/id.rs:325`, `crates/ravel-core/src/composition/asset_legacy.rs:42-112`, `crates/ravel-core/src/composition/*_upgrade.rs` (3,358 LOC), `crates/ravel-project/src/migration.rs` (691 LOC)

- `ParameterValue` は `Float`/`Channel`、`Int`/`IntChannel`、`String`/`StringSteps` など定数とアニメーションを別バリアントで持ち、全消費側が両方マッチする必要がある。さらに `IntChannel` は `f32` の `AnimationChannel` を流用しており、`2^24` 超の整数で精度を失う。
- レガシー `.ravprj` のアップグレード処理が合計 **4,049 LOC**（`ravel-core` に 3,358 LOC、`ravel-project` に 691 LOC）へ分断されている。しかも `AssetId::deserialize` が `Deserialize` 中に `asset_legacy` の `thread_local!` テーブルを暗黙に書き換える構造になっており、呼び出し側が `asset_legacy::scoped(...)` で囲み忘れると壊れる。

**修正方針**: マイグレーション専用モジュール（またはクレート）へ 3,358 LOC のアップグレード処理を移し、`thread_local!` ではなく `DeserializeSeed` / 明示コンテキストで旧 ID を解決する。`ParameterValue` の整数チャネル表現も整理する。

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
