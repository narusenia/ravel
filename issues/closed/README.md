# closed — 解決済みの課題

解決済みの個票を集めた場所。**未解決分の索引は [`../README.md`](../README.md)** で、
そちらは未解決だけを扱う。

個票は起票時の記述をそのまま残し、各項目の `**解決済み**` 行が結果と PR 番号 /
フェーズを記録する。削除しないのは、同じ症状が再発したときに「前回どう直したか」を
引けるようにするため。

解決の根拠は `docs/implementation/roadmap.md` のフェーズ（`実施結果` 節）と、
各実装計画書（`docs/implementation/M*/`）にある。

| 深刻度 | 件数 | 形式 |
|---|---|---|
| critical | 4 | 1件1ファイル |
| high | 46 | 1件1ファイル |
| medium | 117 | 領域別7ファイル（`medium-*.md`） |
| low | 63 | [low.md](low.md) 1ファイル |

## critical（4件 — 起票分すべて解決）

| ID | 内容 | 解決 |
|---|---|---|
| [CRIT-01](CRIT-01-eval-update-notifies-whole-workspace.md) | 評価結果ごとに全5パネルが再構築 | 第1段 / PR #191-193 |
| [CRIT-02](CRIT-02-save-failure-invisible-and-swallows-quit.md) | 保存失敗が不可視、Quit / Close を無言で破棄 | フェーズ A2 |
| [CRIT-03](CRIT-03-project-write-not-atomic.md) | 保存が非アトミック、`.bak` フォールバックなし | フェーズ A2 |
| [CRIT-04](CRIT-04-uncommitted-gesture-baked-by-foreign-commit.md) | 未コミットジェスチャーが他パネルのコミットで焼き付き | フェーズ A2 |

## high（46件）

| ID | 内容 | 解決 |
|---|---|---|
| [HIGH-01](HIGH-01-evaluator-no-adjacency-index.md) | 評価器に隣接インデックスが無く 1 回の pull が O(N·E) | `RESP3-1`（#395） |
| [HIGH-02](HIGH-02-graph-eq-no-ptr-eq-fastpath.md) | 編集ごとに全レイヤーネットワークを deep compare | `RESP3-2`（#395） |
| [HIGH-03](HIGH-03-params-resolved-per-visit.md) | キャッシュヒット時もパラメータ全再解決 | `CACHE-2` |
| [HIGH-04](HIGH-04-per-frame-blocking-readback.md) | 表示フレームごとにブロッキングリードバック（毎回ステージング確保 + デバイス全体待ち + 二重コピー） | `GPUBK-6` |
| [HIGH-05](HIGH-05-shell-chain-cpu-per-pixel.md) | 殻の合成チェーンが CPU per-pixel | `GPUCOMP-2/3/5/6` |
| [HIGH-06](HIGH-06-pipeline-recompiled-per-param-edit.md) | パラメータ編集ごとにパイプライン再コンパイル | 第1段 |
| [HIGH-07](HIGH-07-document-changed-cascade-per-mouse-move.md) | マウス移動ごとに `document_changed` 全カスケード | 第1段 |
| [HIGH-08](HIGH-08-ui-thread-f32-to-bgra-conversion.md) | UI スレッドで全フレーム f32→BGRA 変換 | `GPUCOMP-9` |
| [HIGH-09](HIGH-09-viewer-gpu-cpu-gpu-roundtrip.md) | ビューアが毎フレーム GPU→CPU→GPU 往復 | `ZC-1`〜`ZC-8`（#391） |
| [HIGH-10](HIGH-10-audio-chunk-seek-wrong-time-base.md) | 音声チャンク seek の時間基準誤り | フェーズ A3 |
| [HIGH-11](HIGH-11-audio-chunk-no-trim.md) | 音声チャンクが要求位置までトリムされない | フェーズ A3 |
| [HIGH-12](HIGH-12-pause-does-not-stop-queued-audio.md) | Pause でキュー済み音声が止まらない | フェーズ A3（epoch） |
| [HIGH-13](HIGH-13-seek-does-not-flush-audio-queue.md) | Seek でチャンクキューを flush しない | フェーズ A3（epoch） |
| [HIGH-14](HIGH-14-clock-advances-over-underrun.md) | アンダーラン中も同期クロックが進む | フェーズ A3（epoch） |
| [HIGH-15](HIGH-15-settrack-resamples-on-prep-thread.md) | `SetTrack` が prep スレッドで全長リサンプル | フェーズ A3 / A4 |
| [HIGH-16](HIGH-16-no-decoded-frame-cache.md) | デコード済みフレームキャッシュが無く逆方向スクラブが GOP を再デコード | `CACHE-8` |
| [HIGH-17](HIGH-17-sws-scaler-recreated-per-frame.md) | sws スケーラをフレームごとに再生成 + スカラー per-pixel 変換 | #380 |
| [HIGH-18](HIGH-18-open-failure-invisible.md) | プロジェクトを開けないが無言 | フェーズ A2 |
| [HIGH-19](HIGH-19-timeline-zoom-anchor-window-space.md) | Timeline の Cmd/Ctrl + ホイールズームがルーラー原点でなくウィンドウ座標を基準にする | 基準をスクラブと同じ `ruler_origin_x` に |
| [HIGH-20](HIGH-20-media-import-failure-invisible.md) | メディアインポート失敗が無言 | フェーズ A2 |
| [HIGH-21](HIGH-21-node-editor-repaints-every-playback-frame.md) | NodeEditor が再生中毎フレーム全再構築 | フェーズ A |
| [HIGH-22](HIGH-22-port-hit-test-ignores-z-order.md) | ポートヒットテストが z 順を無視 | フェーズ A |
| [HIGH-23](HIGH-23-resampled-audio-not-cached.md) | リサンプル結果が未キャッシュ | フェーズ A4 |
| [HIGH-24](HIGH-24-timeline-end-pause-not-forwarded-to-audio.md) | 終端の自動 Pause が音声へ転送されない | フェーズ A4 |
| [HIGH-25](HIGH-25-compositing-in-display-referred-space.md) | 合成が display-referred 空間で行われている | フェーズ CM |
| [HIGH-28](HIGH-28-scrub-commit-lost-when-properties-rebuilds.md) | スクラブの `Commit` が再構築で失われ undo が飛ぶ | 実機フィードバック |
| [HIGH-27](HIGH-27-timeline-keyframes-invisible-inside-subnets.md) | Subnet の中のキーフレームが Timeline から消える | 実機フィードバック |
| [HIGH-30](HIGH-30-subnet-port-rename-drops-outer-edges.md) | Subnet 内のポート名変更で外側のエッジが消える | 実機フィードバック |
| [HIGH-31](HIGH-31-float-decode-through-8bit-rgba.md) | float / 高ビット深度のデコードが 8bit RGBA を経由 | 画素形式別の取り込み経路（float 直読み / RGBA64） |
| [HIGH-32](HIGH-32-linear-ingest-powf-per-pixel.md) | 線形 ingest が画素ごとに f64 の transfer function を評価し、デコードが 1 フレーム数十 ms に落ちる | #378 |
| [HIGH-29](HIGH-29-no-menu-bar-outside-macos.md) | Windows / Linux にメニューが 1 つも出ない | 実機フィードバック（Linux は未確認） |
| [HIGH-26](HIGH-26-ravprj-saves-deeper-than-it-loads.md) | 保存できた `.ravprj` が二度と開けない（保存側と読み込み側で上限が違う） | 上限の一本化（`MAX_SUBNET_DEPTH` 16 + `RON_RECURSION_LIMIT`） |
| [HIGH-34](HIGH-34-offline-media-renders-silently-transparent.md) | オフラインの素材がレンダー結果を黙って透明にする（機械可読な警告が無い） | `WARN-2`（`media-offline` / `media-unreadable`） |
| [HIGH-35](HIGH-35-identifier-parameters-can-be-driven-by-a-wire.md) | 参照 ID のパラメータをフレームごとに動かせ、ID の予約が外れる | `WARN-1`（読み口を `ParameterValue::identifier` へ集約） |
| [HIGH-36](HIGH-36-dev-profile-optimizes-86-percent-of-workspace.md) | `dev` プロファイルがワークスペースの 85.8% を最適化ビルドし、コミットごとに全件 clippy | `SWEEP-0-05`（#653） |
| [HIGH-40](HIGH-40-docs-sprawl-and-manual-sync-tax.md) | ドキュメントの完了履歴肥大と手動同期の負担 | `SWEEP-0-01`〜`03` / `0-13` / `0-14`（#650〜#652, #655, #658） |
| [HIGH-48](HIGH-48-ui-screenshot-and-element-inspection-tooling.md) | アプリ UI のスクリーンショットと要素検査の経路が無い | `SWEEP-0-10`〜`12`（#656, #663, #664） |
| [HIGH-42](HIGH-42-comp-matte-cpu-only-forces-double-readback.md) | `CompMatteProcessor` が CPU 専用でトラックマットごとに GPU リードバック 2 回と再アップロードを強制 | `OVERHAUL-2-05` / `SWEEP-2-01`（#673） |
| [HIGH-43](HIGH-43-gpu-uniform-and-bind-group-cache-thrashing.md) | GPU ディスパッチの Uniform / BindGroup キャッシュがアニメーション時に 100% ミスし、3D パスも毎フレーム未プールバッファを生成 | `OVERHAUL-4-01` / `SWEEP-2-02`, `2-03`（#675） |
| [HIGH-37](HIGH-37-ravel-core-monolith-and-split-node-registry.md) | `ravel-core` の 10.4 万行モノリス化と、ノード定義・実装のクレート分断 | `OVERHAUL-1-01`（#668）, `OVERHAUL-1-03`（#676） |
| [HIGH-41](HIGH-41-unmaintained-and-fragmented-dependencies.md) | 保守終了の `im 15`・旧世代依存・個人フォークのズレによる 100 クレート重複ビルド | `SWEEP-1-01`（#665）, `1-06`（#667）, `OVERHAUL-0-04`（#668, #677） |
| [HIGH-39](HIGH-39-global-state-proliferation-and-split-selection.md) | 39 個の GPUI `Global` 乱立と選択状態の 5 分割が手動同期チェーンと二重通知を生んでいる | `OVERHAUL-3-01` / `SWEEP-3-08`〜`3-10`（#679） |
| [HIGH-38](HIGH-38-monolithic-panels-and-project-state-god-entity.md) | `ProjectState` の 6 責務混在と主要 4 パネルの巨大化 | `OVERHAUL-3-02`（#680）, `OVERHAUL-3-03`（#681） |
| [HIGH-44](HIGH-44-render-export-strictly-serialized-single-thread.md) | 書き出しパイプラインが単一スレッド直列実行で、GPU 評価・色変換・エンコード・ディスク I/O が一切重ならない | `OVERHAUL-4-02` / `SWEEP-2-11`（#683） |
| [HIGH-45](HIGH-45-node-editor-and-viewer-quad-explosion-and-ui-thread-field-eval.md) | NodeEditor グリッド・Viewer チェッカーボード・FieldOverlay の描画ボトルネック | `OVERHAUL-4-03` / `SWEEP-2-16`, `2-18`, `2-19`（#684） |
| [HIGH-46](HIGH-46-properties-panel-deep-clones-every-render.md) | `PropertiesGpuiPanel::render` が毎レンダーで全セクションと 12 種以上のウィジェット配列をディープクローン | `OVERHAUL-4-03` / `SWEEP-2-20`（#684） |

## medium（117件）

- [medium-app-shell.md](medium-app-shell.md) — `MED-APP-01` `02` `03` `04` `05` `06` `07` `08` `09` `10` `11` `12` `13` `14` `15` `16` `17` `18` `19` `20` `21` `22` `23` `24` `25` `26` `27` `28` `29` `30` `31` `32` `33` `34` `35` `36` `37` `38` `39` `40` `41` `42` `43` `44` `45` `46` `47` `48` `49` `50` `51`（起票分すべて解決。`MED-APP-44` は起票時 `MED-APP-30` で、`30` と衝突していたので振り直した）
- [medium-core-evaluator.md](medium-core-evaluator.md) — `MED-CORE-01` `02` `03` `04` `05` `06` `07` `08` `09`（2 件） `10` `11` `12` `13` `14` `15` `16` `17` `18` `19` `20`（起票分すべて解決）
  （`MED-CORE-04` は 2026-08-03 に一度未解決へ戻し、2026-10-06 に評価ワーカーの
  スタック固定で閉じた）
- [medium-gpu-nodes.md](medium-gpu-nodes.md) — `MED-GPU-01` `02` `03` `04` `05` `06` `07` `08` `09` `10` `11` `12`（起票分すべて解決）
- [medium-ui-rendering.md](medium-ui-rendering.md) — `MED-UI-01` `02` `03` `04` `05` `06` `07` `08` `09`
  （起票分すべて解決。[`../medium/ui-rendering.md`](../medium/ui-rendering.md) は
  「問題なしと確認した箇所」だけが残る）
- [medium-media-audio.md](medium-media-audio.md) — `MED-MED-02` `03` `04` `05` `06` `07` `08` `09` `10` `11` `12` `13` / `MED-AUD-01` `02` `03` `04`（起票分すべて解決）
- [medium-build-ci-deps.md](medium-build-ci-deps.md) — `MED-BLD-01` `02` `04` `05` `06`
- [medium-docs-repo.md](medium-docs-repo.md) — `MED-DOC-01` `02` `03` `04`（起票分すべて解決）

## low（63件）

[low.md](low.md) — `LOW-GPU-01` `02` `03` `04` `05` `06` `07` / `LOW-AUD-01` / `LOW-CORE-01` `02` `03` `04` `05` `06` `07` `08` `09` `10` / `LOW-APP-01` `02` `03` `04` `05` `06` `07` `08` `09` `10` `11` `12` `13` `14` `15` `16` `17` `18` `19` `20` `21` `22` `23`（2 件） `24` `25` `27` `28` `29` `30` `32` `34` / `LOW-MED-01` `02` / `LOW-AUD-02` `03` `04` / `LOW-UI-01` `02` `03` `04` `05` `06` / `LOW-BLD-01` `02`
