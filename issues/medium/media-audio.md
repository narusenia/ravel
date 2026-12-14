# medium — ravel-media / ravel-audio

---

`MED-MED-01`（全ての映像デコードが 8bit RGBA を経由する）は
[HIGH-31](../closed/HIGH-31-float-decode-through-8bit-rgba.md) へ昇格した
（2026-08-10）。フェーズ CM で仕様が「リニア EXR を取り込む」と規定したため、
同じ欠陥の深刻さが上がった。**解決ではなく移動**だったが、その `HIGH-31`
自体もこの変更で解決し `closed/` へ入った。`MED-MED-01` の ID は再利用しない。

---

未解決の項目なし（起票分はすべて [`../closed/medium-media-audio.md`](../closed/medium-media-audio.md) へ移動済み）。

## 低優先の付随項目

以下は [low/backlog.md](../low/backlog.md) に記載。

- `hw_get_format` のフォールバックが先頭要素（別の HW フォーマットの可能性）を返す
- prep スレッドのコメントが存在しない送信タイムアウトを約束している
- FFmpeg ラッパーに対する包括的 `unsafe impl Send`
