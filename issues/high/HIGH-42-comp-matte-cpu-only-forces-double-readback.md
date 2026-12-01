# [HIGH-42] `CompMatteProcessor` が CPU 専用で、トラックマット 1 枚ごとに GPU リードバック 2 回と再アップロードを強制する

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / gpu |
| 領域 | ravel-nodes / comp |
| 該当 | `crates/ravel-nodes/src/comp/matte.rs:79-120` |

## 現状

シェル合成チェーンのうち `comp.transform` / `comp.opacity` / `comp.merge` は GPU 化された（`HIGH-05` 解決済み）が、トラックマット処理を担う **`CompMatteProcessor` には GPU 版が存在しない**。

`CompMatteProcessor::process`（`crates/ravel-nodes/src/comp/matte.rs:79-114`）は毎回以下を実行する:

1. `ensure_cpu(input.as_ref())?` と `ensure_cpu(matte.as_ref())?`（`:95-96`）を呼び、**入力とマットの 2 枚に対してブロッキング GPU→CPU リードバック**を強制する（コマンドエンコーダのバッチもそこでフラッシュされる）。
2. `width * height * 4` の `Vec<f32>` を毎回確保し、シングルスレッドの 2 重ループ（`for y { for x }`、`:104-112`）でピクセル単位にマットを掛ける。
3. CPU `FrameBuffer` を返すため、直後の `CompMergeGpuProcessor` が再び VRAM へアップロードする。
4. さらに `is_time_dependent()` が無条件に `true` を返す（`:116-119`）ため、静止レイヤー＋静止マットの組み合わせでもキャッシュが効かず毎フレームこの往復を踏む。

## 影響

- トラックマットを 1 レイヤー使うだけで、`HIGH-05` で排除したはずの GPU→CPU→GPU 往復が復活し、1080p / 4K 再生・スクラブ性能が大幅に劣化する。

## 修正方針

1. `CompMatteGpuProcessor`（WGSL コンピュートシェーダ）を実装し、`CompTransformGpuProcessor` / `CompMergeGpuProcessor` と同じ GPU バッチ上で完結させる（サイズ不一致のパディング/クロップもシェーダ側で処理）。
2. `is_time_dependent()` を `false` に変更する（入力のキャッシュキーが時間で変化するため、純粋関数ノード自身が `true` を返す必要はない）。
