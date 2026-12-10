# medium — ravel-media / ravel-audio

---

`MED-MED-01`（全ての映像デコードが 8bit RGBA を経由する）は
[HIGH-31](../closed/HIGH-31-float-decode-through-8bit-rgba.md) へ昇格した
（2026-08-10）。フェーズ CM で仕様が「リニア EXR を取り込む」と規定したため、
同じ欠陥の深刻さが上がった。**解決ではなく移動**だったが、その `HIGH-31`
自体もこの変更で解決し `closed/` へ入った。`MED-MED-01` の ID は再利用しない。

---

## MED-MED-13 | debt | `ravel-media/src/encoder.rs` にプロダクション `.unwrap()` が 16 箇所あり、`NodeProcessor` のエラーも型消去されている

**該当**: `crates/ravel-media/src/encoder.rs:142, 190, 199, 213, 241-242, 252, 255-256, 271, 282, 314, 320-321, 341, 360`, `crates/ravel-core/src/eval.rs:140, 992`

- `encoder.rs` がオプションのストリーム/エンコーダ状態に対してプロダクション経路で 16 回の `.unwrap()` を呼んでおり、初期化失敗・部分的なクローズ・異常シーケンスでパニックしうる。
- `NodeProcessor::process` が `anyhow::Result` を返し `EvalError::ProcessorError { source: anyhow::Error }` に畳まれるため、呼び出し側（GPU OOM・メディア欠損・不正パラメータなど）が型でエラー種別を分岐できない。

**修正方針**: `encoder.rs` の状態を型状態または明示的な `MediaError` 返却に置き換えて `.unwrap()` をゼロにする。プロセッサエラーは代表的な回復可能エラーを構造化バリアントとして切り出す。

## 低優先の付随項目

以下は [low/backlog.md](../low/backlog.md) に記載。

- `hw_get_format` のフォールバックが先頭要素（別の HW フォーマットの可能性）を返す
- prep スレッドのコメントが存在しない送信タイムアウトを約束している
- FFmpeg ラッパーに対する包括的 `unsafe impl Send`
