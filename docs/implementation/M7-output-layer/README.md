# M7: 出力とレイヤー機能

状態: 進行中。吸収するフェーズ: フェーズ G。レイヤー殻の未配線フィールド、モーションブラー、レイヤーの内容サイズ。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M7-output-layer/layer-shell-wiring.md`](layer-shell-wiring.md)
- [`M7-output-layer/motion-blur.md`](motion-blur.md)

## レイヤー殻の未配線フィールド

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| SHELL-1 | `time_remap` の配線 | — | （BLUR-1 完了済みなので分数時刻が正しく出る） | ✅ | #629 |
| SHELL-2 | `track_matte` の配線 | — | — | ✅ | #629 |
| SHELL-3 | UI 露出 | — | SHELL-1, SHELL-2 | ✅ | #629 |
| SHELL-5 | `parent` の設定 UI（Properties の Parent ドロップダウン、循環候補を除外）（#303） | — | — | ✅ | — |
| SHELL-4 | 文書更新 | — | SHELL-3, SHELL-5 | ✅ | #629 |
| SHELL-6 | レイヤー殻プロパティの式入力 UI | — | EXPR-4 ✅ | 🟡 | — |

SHELL-6 は SHELL-5 と**同じ向きの取り残し**。殻のチャネル（位置・スケール・
回転・不透明度・アンカー）は**既に式を評価する**のに、式を付け外しする経路が
ノードパラメータ側にしか無い（`EXPR-4`、#320）。作業は `EXPR-4` が作った
draft / attach / detach の機構を殻のコミット経路へ載せ替えることで、
`EXPR-4` 本体とは独立に閉じられる。**AE 的には位置と不透明度こそ式の主戦場**
なので、REQ-MOGRAPH-001 を実質満たしたと言えるのはこの単位が入ってから。

SHELL-5 は他の 3 つと**向きが逆の取り残し** — `parent` は評価では効くのに
設定 UI がどこにも無い（基準 4「評価はできるが編集できない」）。Viewer の
親子リンク線は `OVL-7` が持つので、この単位は設定手段だけ。

## モーションブラー（REQ-RENDER-004）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| BLUR-1 | アニメーションチャネルの連続時間化 | REQ-RENDER-004 | — | ✅ | #187 |
| BLUR-2 | **`M3-responsiveness/cache.md` の CACHE-2 に統合** | REQ-RENDER-004 | — | — | — |
| BLUR-3 | 品質段階 `EvalContext.quality` | REQ-RENDER-004 | — | ✅ | #311 |
| BLUR-4 | `comp.motion_blur` と殻フィールド | REQ-RENDER-004 | BLUR-3 ✅ | 🟡 | — |
| BLUR-5 | 文書更新 | REQ-RENDER-004 | BLUR-4 | ⬜ | — |

BLUR-2（キャッシュ有効性を `time` 基準へ）は `M3-responsiveness/cache.md` の CACHE-2 に
統合し、そこで実装した。同じ有効判定を 2 計画で別々に書き換えると衝突するため。
これが無いと BLUR-3〜5 は「実装したのにブレない」形で静かに壊れていた
（キャッシュが整数 frame を見ているため 2 サンプル目以降がヒットする）。
BLUR-3 の `quality` は CACHE-2 の `CacheIdentity` に軸として足す。

## レイヤーの内容サイズと `auto`（`M7-output-layer/layer-content-size.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| EXT-1 | `shape.rect` の `sizing` と `auto` の解決（コアと nodes、#552） | — | — | ✅ | — |
| EXT-2 | 宣言で駆動された行を read-only にする（`ColorParam::When` の一般化、#552） | — | EXT-1 | ✅ | — |
| EXT-3 | `solid.ron` を `shape.rect` へ差し替え（#552） | — | EXT-1 | ✅ | — |
| EXT-4 | ロケール / 文書（#552） | — | EXT-1〜3 | ✅ | — |

Solid の bbox がコンプ解像度分あるのは bbox の計算のせいではなく、**内容が
`base_quad(ctx.comp_resolution)`**（`crates/ravel-nodes/src/net.rs:137`）だから。
`shape.rect` が既に `center` + `width` / `height` を持っているので新ノードは作らず、
`sizing`（`auto` / `fixed`、**既定 `fixed`**）を足して `solid.ron` が `auto` を
明示する。**フォーマット版は上げない**（既存文書を 1 バイトも触らない）。
ラスタの範囲（RoD）は別の計画書（`FrameBuffer` に原点が無く、全ピクセルノードが
`ctx.resolution` で確保している）。bbox の取りこぼし 3 件は本計画から外し、
`MED-APP-45` / `MED-CORE-11` / `LOW-APP-33` として独立で回す。

## 完了した計画

単位は上の表にある。計画書:

- [`layer-content-size.md`](layer-content-size.md)
