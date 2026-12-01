# medium — ravel-media / ravel-audio

---

`MED-MED-01`（全ての映像デコードが 8bit RGBA を経由する）は
[HIGH-31](../closed/HIGH-31-float-decode-through-8bit-rgba.md) へ昇格した
（2026-08-10）。フェーズ CM で仕様が「リニア EXR を取り込む」と規定したため、
同じ欠陥の深刻さが上がった。**解決ではなく移動**だったが、その `HIGH-31`
自体もこの変更で解決し `closed/` へ入った。`MED-MED-01` の ID は再利用しない。

---

## MED-MED-02 | perf | `read_image_frame` が静止画1枚ごとにハードウェアデバイスコンテキスト込みのデコーダを構築する

**該当**: `crates/ravel-media/src/image_seq.rs:74-86`, `crates/ravel-media/src/decoder.rs:361-366`

画像シーケンスの各フレームが `FfmpegDecoder::open` を通り、avformat のプローブと
`HwDeviceContext::try_create`（VideoToolbox / CUDA デバイス作成）を実行する
— HW アクセラレーションを使えない PNG / EXR 静止画に対して。
**複数フレームキャッシュの側は `CACHE-8` が解決した**（2026-08-10）。シーケンスの
各フレームは `ravel-media` の共有デコードキャッシュに入り、予算が許すかぎり
常駐する（`crates/ravel-media/src/frame_cache.rs`。回帰テストは
`a_sequence_keeps_the_recent_frames`）。**残っているのは HW デバイス作成の回避
だけ**で、それはキャッシュがミスしたフレームの代価として今も払われている。

**修正方針**: 単一画像入力では HW デバイス作成をスキップする
（`open` ではなく最初の映像デコード呼び出し時に遅延生成する）。

## MED-MED-11 | debt | 音声トラック書き出しパイプラインが `ravel-app` と `ravel-cli` にほぼ丸ごと重複実装されている

**該当**: `crates/ravel-app/src/export.rs:608-700`, `crates/ravel-cli/src/audio.rs:186-280`

`PendingAudio`、一時ファイルへの書き出しとアトミック公開（`temporary_path`）、`WavWriter` の駆動、スキップされたソースのレイヤー/アセット名解決、上書きチェックが `ravel-app/src/export.rs` と `ravel-cli/src/audio.rs` にほぼ行単位でコピーされている（`PendingAudio` の doc コメントまで同一）。

**修正方針**: 共通の音声書き出しオーケストレーションを `ravel-audio`（または `ravel-core` のレンダーランタイム側）へ抽出し、`ravel-app` と `ravel-cli` の両方から呼ぶ。

## MED-MED-12 | perf | `FfmpegEncoder` と `ImageSequenceEncoder` が書き出しフレームごとに巨大な一時確保・単一スレッド量子化・全量 RAM バッファリングを行う

**該当**: `crates/ravel-media/src/encoder.rs:154-182`, `crates/ravel-media/src/encode/sequence.rs:520-566`

- `FfmpegEncoder::write_video_frame`（`encoder.rs:154-182`）は毎フレーム新規に `frame::Video::new(PixelFmt::RGBA, w, h)`（4K で 33 MB）と `yuv_frame` を確保し、`f32 -> u8` 量子化をシングルスレッドの 2 重ループで実行している（`decoder.rs` は `rayon` 並列化済み）。
- `ImageSequenceEncoder::encode_exr`（`sequence.rs:556-560`）は `pixels.len() * 4` バイト（4K で **132 MB**）の `Vec<u8>` を確保して `to_ne_bytes()` をスカラループでコピーしており、`bytemuck::cast_slice` によるゼロコピーを使っていない。
- `encode_png` / `encode_exr` ともにファイル全体をメモリ上の `Vec<u8>` にエンコードしてから `file.write_all` しており、`BufWriter<File>` へのストリーミング書き出しになっていない。

**修正方針**: `FfmpegEncoder` で作業フレームを再利用し量子化を `rayon` 並列化する。EXR は `bytemuck::cast_slice` に置き換え、PNG/EXR とも `BufWriter<File>` へ直接書き出す。

## MED-MED-13 | debt | `ravel-media/src/encoder.rs` にプロダクション `.unwrap()` が 16 箇所あり、`NodeProcessor` のエラーも型消去されている

**該当**: `crates/ravel-media/src/encoder.rs:142, 190, 199, 213, 241-242, 252, 255-256, 271, 282, 314, 320-321, 341, 360`, `crates/ravel-core/src/eval.rs:140, 992`

- `encoder.rs` がオプションのストリーム/エンコーダ状態に対してプロダクション経路で 16 回の `.unwrap()` を呼んでおり、初期化失敗・部分的なクローズ・異常シーケンスでパニックしうる。
- `NodeProcessor::process` が `anyhow::Result` を返し `EvalError::ProcessorError { source: anyhow::Error }` に畳まれるため、呼び出し側（GPU OOM・メディア欠損・不正パラメータなど）が型でエラー種別を分岐できない。

**修正方針**: `encoder.rs` の状態を型状態または明示的な `MediaError` 返却に置き換えて `.unwrap()` をゼロにする。プロセッサエラーは代表的な回復可能エラーを構造化バリアントとして切り出す。

## MED-AUD-04 | perf | `Mixer::mix` と `Resampler` がホットループ（21 ms 周期 / 1024 サンプルごと）で毎回 `Vec` を確保している

**該当**: `crates/ravel-audio/src/mixer.rs:245, 279`, `crates/ravel-audio/src/resampler.rs:93-125, 217-235`

- リアルタイム音声準備スレッドから約 21 ms ごとに呼ばれる `Mixer::mix` が、毎回新しい `output` `Vec` に加えて、**アクティブなトラックごとに** `track.samples[sample_start..sample_end].to_vec()`（`:279`）を確保している（ゲイン・フェード適用後に出力へ加算するだけ）。
- `Resampler::process` / `resample_buffer_cancellable` も 1024 フレームのチャンクごとに `Vec<Vec<f32>>` のプレーナ入力バッファと rubato の出力バッファを毎回新規確保している。

**修正方針**: `Mixer::mix_into` にゲイン・フェード・チャンネルマッピングを融合させてトラックごとの複製を廃止する。`Resampler` は事前確保した入出力バッファを `process_into_buffer` で再利用する。

---

## 低優先の付随項目

以下は [low/backlog.md](../low/backlog.md) に記載。

- `hw_get_format` のフォールバックが先頭要素（別の HW フォーマットの可能性）を返す
- prep スレッドのコメントが存在しない送信タイムアウトを約束している
- FFmpeg ラッパーに対する包括的 `unsafe impl Send`
