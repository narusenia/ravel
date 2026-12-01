# M1: 正しさ

状態: 進行中。吸収するフェーズ: フェーズ A / A2 / A3 / A4 / A5 / A6 / B3。保存が壊れない・出た音や絵が間違っていない・触っているものが分かる。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M1-correctness/audio.md`](audio.md)

## UI 応答性（`issues/README.md` 第1段）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| RESP-1 | 評価結果到着をパネル notify から切り離す（CRIT-01） | — | — | ✅ | #191 |
| RESP-2 | ドキュメント世代でパネル再構築をゲートする（HIGH-07） | — | — | ✅ | #192 |
| RESP-3 | パラメータ編集で GPU パイプラインを再コンパイルしない（HIGH-06） | — | — | ✅ | #193 |

第1段は完了（`M1-correctness/ui-responsiveness.md`）。ただし**実測では体感の主因は
第2段**だった — HIGH-05（シェル合成の CPU per-pixel）と HIGH-04（リードバック）。
第2段は `M3-responsiveness/gpu-compositing.md` に降りている（下表）。第3段は
`responsiveness-stage3-plan.md` に降りた（下表 `RESP3-*`）。

## ポインタフィードバック（フェーズ A5）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PTR-1 | 判定不要の静的カーソル（ツール中 Viewer / ルーラー / NodeEditor 空白、PR #213） | — | — | ✅ | — |
| PTR-2 | ヒント機構とドラッグ中の保持（Timeline で導入、PR #213） | — | — | ✅ | — |
| PTR-3 | Timeline の割り当て（トリムエッジ / バー / ロック / キーフレーム / グラフ、PR #213） | — | PTR-2 | ✅ | — |
| PTR-4 | NodeEditor の割り当て（ポート / ノード / エッジ / パン、PR #213） | — | PTR-2 | ✅ | — |
| PTR-5 | Viewer の割り当て（レイヤー移動 / パスハンドル / パン / ペン閉合、PR #213） | — | PTR-2 | ✅ | — |
| PTR-6 | Outliner の並べ替えと文書（`ui-spec.md` / `gpui-ui-guide.md`、PR #213） | — | PTR-3〜5 | ✅ | — |

hover 判定は既存ヒットテストの再利用に限り、新しいレイアウト走査を作らない
（`MED-APP-13` を悪化させない）。Hand / Zoom（`MED-APP-15`）と Viewer bbox の
8 ハンドルは**操作が未実装なのでカーソルを付けない** — フェーズ E で機能と
同じ単位に入れる。

## インスタンス配置の厳密な合成（フェーズ A6、`M1-correctness/instance-transform-shear.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| IXF-1 | #585 `InstanceTransform` の厳密な合成と予約属性 `shear`、ops.rs の配置の読み書きを 1 関数へ（ravel-core） | — | — | ✅ | — |
| IXF-2 | #586 rasterize の CPU / GPU / WGSL を厳密な配置へ。画像の逆 2×2 を `stroke_color` に（`DrawItem` は広げない） | — | IXF-1 | ✅ | — |
| IXF-3 | #586 `geometry.transform` の instance ドメインを `compose` 経由に（`text.on_path` → 非一様 transform の穴） | — | IXF-1 | ✅ | — |
| IXF-4 | #586 文書・スプレッドシートの列順・`MED-GPU-09` と計画のクローズ | — | IXF-1〜3 | ✅ | — |

せん断は予約属性 `shear`（F32、無ければ 0）で持つ（2026-09-30 決定）。無い列を 0 と読むので既存の書き手の意味は変わらず、`merge` のゼロ埋めもそのまま正しい。計画時、`expand_instances` は既に厳密で、描画・バウンズ・ピースだけが近似だった。IXF-1〜4 で全経路が厳密な合成になった。

## 不在属性の埋め値（フェーズ A6、`M1-correctness/absent-attribute-fill.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| FILL-1 | #591 `geometry::absent`: 予約属性が「無い」ときの値の正、型ゼロ、行ごとの解決（`stroke_color` → `Cd`、Point の `Cd` → 所属プリミティブ）と予約名の走査テスト（ravel-core） | — | — | ✅ | — |
| FILL-2 | #591 `expand_instances` の `ColumnAccumulator` と `attach_piece_attributes` を不在値で埋める。`pscale` を型ゼロで固定したテストの書き換え（ravel-core） | — | FILL-1 | ✅ | — |
| FILL-3 | #591 `geometry.merge` の連結を不在値で埋める（`scale` で潰れる・`style` 済みと素のマージで消える、`MED-CORE-13`）。固定テストの書き換え | — | FILL-1 | ✅ | — |
| FILL-4 | #591 `field.apply` の `created_column` と `style` の `UNSET_*` を `absent` へ | — | FILL-1 | ✅ | — |
| FILL-5 | #591 `rasterize` の既定値の直書き（`DEFAULT_POINT_RADIUS`、`unwrap_or(1.0)` ほか）を `absent` の定数へ（挙動不変） | — | FILL-1 | ✅ | — |
| FILL-6 | #592 仕様の予約属性表に「無いとき」列、API 地図、個票と計画のクローズ | — | FILL-1〜5 | ✅ | — |

連結の 3 箇所（`merge` / 展開 / ピース）は欠けた行を型ゼロで埋めていたが、読み手は `scale` を `(1, 1)`、`alpha` を 1、`pscale` を 2、Instance の `Cd` を白と読む。`fill` / `stroke_width` / Primitive の `Cd` / `stroke_color` の「無い」は `rasterize` のパラメータや囲むインスタンスからの継承で、密な列では表せない — テンプレート既定で埋め、他の属性へのフォールバックは同じ側の参照先を行ごとに写す。`field.apply` の作成も同じ不在値を使う（2026-10-05 決定）。

## 結果の前提照合（フェーズ A6、`M1-correctness/result-provenance.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PROV-1 | #575 コンプ切替・表示チャンネル・ピクセル読み取り・プロジェクトを開くときに `published_generation` を fence（`MED-APP-37`） | — | — | ✅ | — |
| PROV-2 | #577 キャッシュ帯の鍵を `(frame cache version, comp, 要求文脈)` にする。`VRES-4` の降格解除とコンプ切替も塞ぐ（`MED-APP-39`） | — | — | ✅ | — |
| PROV-3 | #573 `SharedFrameCache` の insert epoch。ワーカーが取り出し時の ticket で insert し、`clear` / `invalidate_comp` 後の古い insert を捨てる（`MED-APP-38`） | — | — | ✅ | — |
| PROV-4 | #574 `MediaAssetEntry::content_revision`（セッション限り）を `FrameKey` と `OpenReader` に反映（ヘッドレス） | — | — | ✅ | — |
| PROV-5 | #578 素材パスの `notify` 監視 → `rederive` で版を進める（undo 段なし・dirty にしない）。音声デコードキャッシュとサムネイルも捨てる（`MED-MED-08`） | — | PROV-4 | ✅ | — |
| PROV-6 | #579 「受け入れ地点で前提を照合する」規則を `architecture.md` へ、計画を `done/` へ | — | PROV-1〜5 | ✅ | — |

4 件は別々の場所にあるが欠陥は 1 つ（結果にもキャッシュ行にも「どの前提で作ったか」が無い）。規則は 1 つ、識別子は受け入れ地点ごと（単一 epoch にしない理由は計画書）。`PROV-5` の検知はファイル監視、素材の変更でキャッシュを全部捨てるのは許容（2026-09-30 決定）。

## Viewer の表示オプションと検査

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| INSP-1 | `background_color` の配線とチェッカーボード（MED-CORE-09、PR #213） | — | — | ✅ | — |
| INSP-2 | チャンネル単独表示（R / G / B / A / マット、PR #479） | — | INSP-1 | ✅ | — |
| INSP-3 | ピクセル値の読み取り（PR #480） | — | OVL-1 | ✅ | — |
| INSP-4 | 再生とキャッシュの状態表示（PR #482） | — | （キャッシュ表示のみ CACHE-6 ✅） | ✅ | — |
| INSP-5 | スコープ 4 種の引き取り判断 → 引き取らず `M5-ux/viewer-scopes.md` へ | — | — | ✅ | — |

INSP-1 は**設定できるのに効かない**フィールドの解消なので、他の検査機能より
先に入れる（`roadmap.md` フェーズ A5）。表示オプションは `.ravprj` にも
`ui_state.json` にも保存しない（セッション内のパネル状態）。

**この計画は閉じた**。`INSP-5` は 4 種を引き取らず
`M5-ux/viewer-scopes.md` に切る判断で終わっている。

## レンダーの警告経路（`M1-correctness/render-warning-channel.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| WARN-1 | 識別子パラメータの解決を 1 経路に畳む（`HIGH-35`。予約と評価の一致） | — | — | ✅ | #467 |
| WARN-2 | `ravel-cli render` の映像側 `Warning` と静的走査（`HIGH-34`） | — | WARN-1 ✅ | ✅ | #467 |
| WARN-3 | ロケール / 文書 / issue の決着 | — | WARN-1, WARN-2 ✅ | ✅ | #467 |

## メディア / オーディオ（進行中）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| A3-1 | epoch 付き再生キュー | — | — | ✅ | #207 |
| A3-2 | SetTrack の非同期準備とリサンプラ終端 | — | — | ✅ | #207 |
| A3-3 | sample-accurate audio decode | — | — | ✅ | #207 |
| A3-4 | encoder の channel layout と固定 frame 化 | — | — | ✅ | #207 |
| A3-5 | 出力デバイス能力の採用 | — | — | ✅ | #207 |
| A3-6 | 文書と完了ゲート | — | — | ✅ | #207 |
| A4-1 | 出力レート音声のアセットキャッシュ | — | — | ✅ | #212 |
| A4-2 | Composition 終端の Pause 公開 | — | — | ✅ | #212 |
| A4-3 | 音声準備状態と失敗の可視化 | — | — | ✅ | #212 |
| A4-4 | 文書更新と完了ゲート | — | — | ✅ | #212 |
| MEDIA-1〜5 | ✅ | アセットモデル / media ノード / インポート / MediaBin / サムネイル | #167, #173, #176, #177, #169 |
| MEDIA-6 | Properties + 再リンク（`Save As` の参照付け替えを含む） | — | — | ✅ | #469 |
| MEDIA-7 | オフライン表示 + 文書（Outliner / Timeline のレイヤー行に印） | — | MEDIA-6 ✅ | ✅ | #470 |
| AUDIO-1〜4 | ✅ | データモデル / ミキサ / 再生配線 / 動画音声 | #172, #168, #174, #178 |
| AUDIO-5 | 波形表示 | — | — | 🟡 | — |
| AUDIO-6 | 解析ノード（RMS / ピーク） | — | — | 🟡 | — |
| AUDIO-7 | バンクのタグ・試聴 | — | AUDIO-5 | ⬜ | — |

## 完了した計画

単位表を持たない完了計画。

| 計画 | 題名 | 状態 | PR |
|---|---|---|---|
| [`data-safety.md`](data-safety.md) | データ保全・失敗可視化計画 | ✅ | #205 |

単位は上の表にある。計画書:

- [`audio-correctness.md`](audio-correctness.md)
- [`audio-editing-readiness.md`](audio-editing-readiness.md)
- [`pointer-feedback.md`](pointer-feedback.md)
- [`result-provenance.md`](result-provenance.md)
- [`render-warning-channel.md`](render-warning-channel.md)
- [`ui-responsiveness.md`](ui-responsiveness.md)
- [`absent-attribute-fill.md`](absent-attribute-fill.md)
- [`instance-transform-shear.md`](instance-transform-shear.md)
- [`viewer-inspection.md`](viewer-inspection.md)
- [`media-import.md`](media-import.md)
