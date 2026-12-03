# ADR-0002: クラッシュ復旧ジャーナルと未使用スレッドプールを削除する

- 状態: 採用
- 日付: 2026-12-03

## 背景

`ravel-core` には、操作ジャーナル（`undo::{journal,mutation,recovery}`）と、スレッド・非同期ランタイムのプール群（`runtime::{eval_pool,decode_pool,channels,io_runtime}`、それを束ねる `RuntimeManager`）があった。どちらも `ravel-core` の外から一度も呼ばれておらず、アプリが使うのは `UndoStack` と単一スレッドの `EvalService` だけだった。

ジャーナルには設計上の問題もあった（`issues/medium/core-evaluator.md` の MED-CORE-08）。

- `GraphMutation` はフラットなグラフ操作（ノード・エッジ・メタデータ）しか表せない。実際の undo と永続化の単位は `Document`（コンポジション、レイヤー、レイヤーネットワーク）なので、現実の編集の大半を記録できない。
- `append` は 1 操作ごとに `flush` と `sync_data` を行う。編集経路に置くと、対話操作のたびにミリ秒級の fsync が加わる。

未配線のまま、コストだけは払い続けていた。bincode は位置依存のレイアウトなので、`graph.rs` の `InputPort` / `NodeMetadata` / `ParameterValue` の設計がそれに縛られ、フォーマット版は 5 回上がった。`tokio` / `bincode` / `rayon` はコアの依存として残り、`bincode` は `eval/sim.rs` のハッシュ計算にだけ使われていた。

## 決定

- ジャーナル、復旧、`GraphMutation`、未使用のプール・チャネル・`RuntimeManager` を削除する。残すのは `UndoStack` と `EvalService` 系。
- `ravel-core` から `tokio` / `bincode` / `rayon` を外す。`tokio` / `bincode` はワークスペースの依存からも外す。`rayon` は `ravel-media` と `ravel-nodes` が使うのでワークスペースに残す。
- `eval/sim.rs` のハッシュは、`bincode` の代わりにコアが既に持つ RON の直列化を通す。
- REQ-PROJ-002 から、ジャーナルに関する受入条件（追記、リプレイ復元、コンパクション）と `.journal/` の記述を外す。自動保存とプロセス分離の条件は残す。
- `ParameterValue` / `Node` への項目追加で、bincode のレイアウトを理由にした「末尾に足す」「ジャーナル版を上げる」制約をなくす。RON は variant とフィールドを名前で書く。`.ravprj` の版印の規則（`docs/dev/persistence.md`）は変わらない。

## 結果

- クラッシュ後の復旧機構は、現状は無い。自動保存は REQ-PROJ-002 に残る未実装の条件のままで、自動保存の実装で賄う。
- 自動保存より細かい復旧が要る日が来たら、`Document` 粒度の操作列と fsync の方針から設計し直す。今回消した `GraphMutation` 方式を復活させない。
- スキーマ変更の税（ジャーナル版の更新）がなくなる。
- 依存が減る（`tokio`、`bincode`。`Cargo.lock` から消えるのは他クレートが使っていないものだけ）。
