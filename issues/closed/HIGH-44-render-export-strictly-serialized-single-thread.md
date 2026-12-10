# [HIGH-44] 書き出しパイプラインが単一スレッド直列実行で、GPU 評価・色変換・エンコード・ディスク I/O が一切重ならない

> **解決済み**: `OVERHAUL-4-02` / `SWEEP-2-11`（#683）。`render_frames` を有界チャネル（深さ 3）と `std::thread::scope` で評価とエンコード/I/O の 2 スレッドに分け、エンコーダ側の失敗・キャンセルが評価側へ即座に伝播するようにした（`encoder_failure_stops_evaluator_early_in_pipelined_render`）。色変換は `to_output_space` を rayon 並列化し、`to_output_space_into` でフレーム間のバッファを再利用する。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / media |
| 領域 | ravel-core / runtime/render, ravel-media / encode |
| 該当 | `crates/ravel-core/src/runtime/render.rs:970-1028`, `crates/ravel-core/src/media/encode.rs:213-231` |

## 現状

書き出しループ（`crates/ravel-core/src/runtime/render.rs:970-1028`）は各フレームを 1 本のループ内で完全に直列実行している:

1. `evaluator.evaluate_at`（GPU コンピュート評価）
2. `hooks.finalize`（ブロッキング GPU→CPU リードバック）
3. `to_output_space`（`crates/ravel-core/src/media/encode.rs:213-231` — 4K で **132 MB** の `Vec<f32>` を確保し、シングルスレッドのスカラループで CPU 色変換）
4. `encoder.write_frame`（CPU での PNG/EXR/FFmpeg 量子化・圧縮 + 同期ファイル書き込み）

GPU がフレーム N の評価を終えてリードバックするまで CPU エンコーダは遊んでおり、CPU が色変換・圧縮・ファイル書き出しを行っている間は GPU が完全に遊んでいる。

## 影響

- 4K や長尺コンポジションの書き出し時間が「GPU 時間 + CPU 色変換時間 + エンコード/圧縮時間 + I/O 時間」の単純和になり、スループットがハードウェア性能の数分の一に留まる。
- `MED-MED-12`（FFmpeg 毎フレーム確保・EXR 132 MB コピー・非ストリーミング書き出し）と合わさり、書き出し時のメモリ帯域と実時間を大きく浪費している。

## 修正方針

1. **評価スレッドとエンコード/I/O スレッドのパイプライン化**: 有界チャネル（例: depth 2〜4、メモリ予算内）で「フレーム N+1 の GPU 評価」と「フレーム N の色変換・エンコード・書き込み」を重ねる。
2. **色変換の GPU 化または並列化**: 非 EXR 出力の `to_output_space` を既存のディスプレイ変換 WGSL パイプライン（`crates/ravel-nodes/src/display.rs`）上でリードバック前に実行するか、最低限 `rayon` 並列化 + バッファ再利用にする（`LOW-CORE-10`）。
