# closed / low — 解決済みの軽微な項目

未解決分は [`../low/backlog.md`](../low/backlog.md)。

---

**LOW-GPU-01 | bug | `read_texture` の容量計算が 16384×16384 RGBA32F で u32 オーバーフロー**
（**解決済み**: フェーズ A2。容量計算は `u64` に広げ、`checked_mul` を通す
（`crates/ravel-gpu/src/transfer.rs:160-163`））
`crates/ravel-gpu/src/transfer.rs:210`
`Vec::with_capacity((unpadded_bpr * key.height) as usize)` が u32 同士を掛ける。
16384px × 16B = 262144 bpr × 16384 行 = ちょうど 2³² → debug ビルドで overflow panic、
release では容量ヒントが 0。直上の `buffer_size` は正しく u64 を使っている。
クレートは「人為的な解像度制限なし」を謳い、アダプタの `max_texture_dimension_2d` を
そのまま要求する（`device.rs:72`）ので到達可能。
→ `unpadded_bpr as usize * key.height as usize`

**LOW-AUD-01 | debt | prep スレッドのコメントが存在しない送信タイムアウトを約束している**
（**解決済み**: フェーズ A3。`chunk_tx.send` は `select_biased!` の 1 ブランチになり、
キューが満杯でもコマンド受信が先に成立する）
`crates/ravel-audio/src/engine.rs:284-291`
`chunk_tx.send` のコメントは「コマンドに応答できるようタイムアウトを使う」と書くが、
呼び出しはブロッキングの `send`。キューが満杯の間 Pause / Seek / SetTrack が
最大1チャンク（約 21ms）待つ。現状は無害だが、コードが持たない挙動を文書化しており、
将来キュー深さやチャンクサイズを増やすとコマンドレイテンシが無言で増える。
→ コメントどおり `send_timeout` にしてタイムアウト時にコマンドチャネルを再チェックする。
またはコメントを直す。

**LOW-APP-01 | bug | Duplicate がコピー用クリップボードを破壊する**
（**解決済み**: フェーズ A2。回帰テストは
`duplicate_does_not_replace_the_copy_clipboard`（`crates/ravel-app/src/panels/node_editor.rs:4396`））
`crates/ravel-app/src/panels/node_editor.rs:1107-1114`
Duplicate = copy + paste の実装なので、A をコピー → B を Duplicate → Paste で B が貼られる。
→ `self.clipboard` に触らず一時的な `ClipboardContent` から paste する。

**LOW-APP-14 | debt | 分離ウィンドウの配置永続化が未達の契約**
（**解決済み**: PR #242（2026-08-01）。各ウィンドウホストが `observe_window_bounds` で
自分の配置をレイアウトへ記録し（I/O なし）、`layout_persist` が
`<config>/ravel/layout.toml` へ書き出す。復元は `window_host::window_bounds_for` の
1 箇所で、`WindowPlacement::is_usable()`（有限値・最小サイズ）を通り、かつ
**接続中のディスプレイに掛かる**記録だけを信用する（サイズ 0・非有限値、および
外部モニタを外した後の画面外の記録は既定サイズで中央に開く）。設計は
`docs/implementation/M3-responsiveness/free-pane-docking.md` の `DOCK-9`）
`crates/ravel-ui/src/window.rs:20-33`, `:100-113`
`WindowPlacement` / `set_placement`（「セッション間で復元される」）に呼び出し元がゼロ。
配置を記録も復元もしていない。
→ 配線するか削除する。

**LOW-APP-17 | debt | ログの不整合**
（**解決済み**: PR #236（2026-08-01）。該当関数ごと消えた。分離ウィンドウの生成と
クローズは `window_host` に移り、失敗経路はすべて `tracing::error!` /
`tracing::warn!`。`ravel-app` に残る `eprintln!` は `main.rs` の i18n 初期化失敗
（tracing の subscriber を入れる前）と `examples/` だけ。計画上は
`DOCK-8` の削除範囲だったが、`DOCK-6` が旧 detach 経路を置き換えた時点で
到達不能になったのでそこで消えた）
`crates/ravel-app/src/workspace.rs:603`, `:1228` が分離ウィンドウ失敗に `eprintln!` を使う
（他はすべて `tracing`）。
→ `tracing::error!` に変更。

**LOW-APP-15 | debt | ユーザーのキーバインドカスタマイズが読み込めない**
（**解決済み**: PR #277（2026-08-03）。起動時に `<config_base>/ravel/keybindings.toml` を
埋め込み既定へ重ねて読む（`crates/ravel-app/src/keybindings.rs`）。寛容な入り口
`overlay_user_toml` を `parser.rs` に足し、壊れた 1 行はその行だけ捨てて起動を止めない。
バインドは `AppShell` 経由で登録されるのでユーザー由来も `!Input` コンテキストが付き
（`MED-APP-16` の回帰枠は `crates/ravel-app/tests/keybinding_overrides.rs` の 3 本）、
環境設定に読み取り専用の一覧が出る。画面からの割り当て編集は `SET-12`）
`crates/ravel-ui/src/keybindings/parser.rs:71-146`, `crates/ravel-app/src/main.rs:70`
パーサーは TOML / JSON ファイルをサポートし、ドキュメントは完全なカスタマイズを謳うが、
アプリは `AppShell::default()` 経由で埋め込みの `default.toml` のみを読む。ユーザーパスを読まない。
→ 起動時に設定ディレクトリのユーザーキーバインドファイルをデフォルトに重ねて読み込む。

**LOW-APP-11 | debt | i18n の穴 — ハードコードされたユーザー向け英語**
（**解決済み**: PR #308（2026-08-06）。語で名づけられるもの
（`Network (N nodes)` / `Audio` / `Null` / `{n} frames` / `Edge Style` /
チャネル名 `Value`・回転・不透明度・ゲイン）をロケールキー化し、
**記法**（単位記号 `f` / `fps`、トグルグリフ `S`/`M`/`L`/`F`、軸と
カラーチャネルの `X`/`Y`/`R`/`G`/`B`/`A`）は訳さないものとして
`docs/specifications/ui/timeline.md` の「翻訳しない表記」節に規約化した
— issue 本文が許していた 2 択の後者。数を含む行は `ravel-ui` が
i18n に依存しないため `properties::counted_value` でキーと数を一緒に載せ、
表示境界が `{count}` を埋める（**保存値はキーのまま**なので言語切替が
編集結果を変えない）。複数形機構は入れないと決め、その規約を
`docs/dev/add-locale.md` に明記した — 英語の `1 nodes` / `1 frames` は
現行表示の保存を優先して残っている。en / ja とも 595 キーで差分ゼロ）
機構は存在するが以下が迂回している。
- `crates/ravel-ui/src/properties/layer.rs:195-199`, `:325` — Properties に出る
  "Network (N nodes)" / "Audio" / "Null" / "{n} frames"
  （このファイルは `VALUE_ON` / `VALUE_OFF` でロケールキーのパターンを既に定義している）
- `crates/ravel-app/src/panels/node_editor.rs:2145` — `.submenu("Edge Style", …)` の生リテラル。
  子項目はローカライズ済みでキーも存在する
- `crates/ravel-app/src/panels/timeline.rs:2237`, `:2244-2246`, `:3137/3157/3177`, `:3541` —
  "{playhead}f"、"{fps} fps · {n}f" の単位リテラルと S/M/L/F トグルのグリフ
  （ツールチップはローカライズ済み、グリフは未）。
  `ravel-ui/keyframes.rs:688-703` 由来のチャンネル名 "Value"/"X"/"Y"… も未翻訳で描画される

→ ロケールキーを追加する（または軸の文字は意図的な記法として文書化する）。

**LOW-APP-07 | bug | デバウンスされた色コミットが破棄され、ライブプレビューが無関係な undo ステップに畳み込まれる**
（**解決済み**: PR #344。`HIGH-28` / `MED-APP-30` と同じ規律でまとめて解いた。
`flush_pending_color_commit` がスロットのクリア・上書きの前に走り、
ターゲット切替では `end_gestures` が旧ターゲットのまま確定する）
`crates/ravel-app/src/panels/properties.rs:566-571`, `:1002-1028`
300ms の静穏ウィンドウ内でターゲット切替または2回目の色ジェスチャーが起きると、
`apply_document` は既に行われた後で pending コミットが破棄される。
→ スロットをクリア / 上書きする前に pending コミットを flush。

**LOW-APP-24 | bug | Collapse to Subnet が `net.out` の予約名 `frame` を採番から除外していない**
（**解決済み**: PR #348（2026-08-09）。`outbound_names` を `[PORT_FRAME]` で seed し、
inbound 側と対称にした。衝突した pin は `frame_2` になる）
`crates/ravel-core/src/network.rs:1566`（`outbound_names` が空の `HashSet` で始まる）
入力ポート名が `frame` のノードへ抜けるエッジを畳むと、`net.out` に `frame` という
名前の入力ポートが作られる。`is_fixed_port`（`:441`）がそれを fixed と判定するので、
**ユーザーは削除もリネームもできない**。型も本来の `frame` と違いうる。
inbound 側（`:1561-1565`）は `PORT_BASE_GEOMETRY` / `PORT_TIME` /
`PORT_FRAME_INDEX` / `PORT_SOURCE` で正しく seed され、コメントもその理由を
書いている。**outbound だけが対称性を欠いている。**
→ `outbound_names` を `[PORT_FRAME]` で seed する。1 行。

**LOW-APP-08 | bug | 音声のリリンク / オフライン staleness（**latent ではなくなった** — #469 で到達可能）**
（**解決済み**: `CacheKey` / `TrackSpec` に解決済みパスを持たせた。
`AudioMixdown::desired_tracks` が `Document` から各アセットの `resolved` を引き、
キー・spec の等価性・`build_key` の 3 つ全部にパスが乗る。オフラインは
`resolved: None` のキーになるので、リリンクすると別キーとして再試行される。
古いパスのエントリは `AudioService::drop_superseded` が捨てる。回帰テストは
`relinking_the_asset_replaces_the_cached_audio`
（`crates/ravel-app/tests/audio_playback.rs`）、
`the_resolved_file_comes_from_the_document_and_keys_the_cache`
（`crates/ravel-audio/src/mixdown.rs`）、
`a_relink_drops_only_the_previous_files_entries`
（`crates/ravel-app/src/audio/mod.rs`））
`crates/ravel-audio/src/mixdown.rs:53`（`CacheKey`）、`crates/ravel-app/src/audio/mod.rs:106`・`:177`・`:386`
`CacheKey` が `(asset_id, stream_index)` で**解決済みパスを含まない**。
起票時は「将来リリンクを実装すると」という latent な指摘だったが、
**`MEDIA-6`（#469）で Relink が入ったので今日到達する**:
音声素材を Relink しても、そのセッションの間は**古いデコード結果が
キャッシュから返り続ける**（映像側は `FrameKey::image(path, …)` が
パス鍵なので影響を受けない — 音声だけが例外）。
一度オフラインになったアセットはセッション中に再試行されない
（モジュールコメントは逆のことを書いている）。
**深刻度は low のままにしてあるが、実質「利用者の操作のあとに出る音が
古い」= 出力の誤り**なので、着手順は low の並びではなく
`roadmap.md` の基準 0 として扱う。
→ キーに解決済みパスを含める / `resolved` の変更時に失敗エントリを消す。
コメントを直す。**`ravel-audio` 側の `CacheKey` に手が入るので、
`ravel-app` の 3 箇所と合わせて 1 単位**。

**LOW-APP-02 | bug | クリックによる前面移動（z 変更）がコミットされず、無関係な undo ステップに混入する**
（**解決済み**: `UIX-6`。`raised_to_front` は押下時ではなく「ドラッグが実際に
動いた最初の移動」で適用されるので、単クリックは z を触らない。ドラッグの
マウスアップは移動と raise を 1 ステップでコミットし、取り消し
（`cancel_drag`）は `NodeMoveOrigin` の位置と z を戻す。回帰 pin は
`a_node_click_raises_nothing_until_the_drag_moves`
（`crates/ravel-app/src/panels/node_editor.rs`））
`crates/ravel-app/src/panels/node_editor.rs:1744`
`raised_to_front` がマウスダウン時に表示グラフを変更する。
単なるクリックではコミットされないので refresh で元に戻る、
または次の無関係な `commit_graph` に相乗りする。
→ ドラッグが実際に動くまで raise を遅延させる。または z が変わったならマウスアップでコミット。

**LOW-CORE-05 | bug | レイヤー id 0 は保存できるが `layer.ref` からは「対象なし」になる**
（**解決済み**: `Document::validate` がレイヤー id 0 を拒否する
（`DocumentValidationError::ReservedLayerId`）。個票が推した前者の向きで、
`AssetId::UNSET` の規約と揃う。`id.rs` の `LayerId::new` は据え置き —
`composition/compile.rs:158` が Background 合成ノードの決定的 id の材料として
`LayerId::new(0)` を本番で使っている（レイヤーとしてではなくハッシュの入力として）。
回帰テストは `validate_rejects_the_reserved_layer_id`
（`crates/ravel-core/src/composition/mod.rs`）で、2 枚目以降にある 0 も拒否する。
**代償**: ロードは `document.validate()` を無条件に通す
（`crates/ravel-project/src/lib.rs:346`）ので、**レイヤー id 0 を持つ
手編集済みの `.ravprj` はもう開かない** — 「開くが参照が黙って何もしない」が
「開かない」に変わる。不変条件にするとはそういうことで、`ReservedLayerId` は
どのコンポジションのどのレイヤーかを名指しする）

**該当**: `crates/ravel-core/src/id.rs` の `LayerId::new` と
`crates/ravel-nodes/src/layer_ref.rs` の対象解決

`LAYER_ID_COUNTER` は 1 始まりなので `LayerId::next()` は 0 を返さないが、
`LayerId::new(0)` は公開されていて serde も 0 を受け取り、`Document::validate`
も 0 を拒否しない。つまり**手編集した `.ravprj` にはレイヤー id 0 が居られる**。

一方 `layer.ref` は 0 を必ず「対象なし」として扱う。そうせざるを得ない理由が
あって、`eval::identifier_overlay` が「静止していない識別子」に
`AssetId::UNSET`（= 0）を代入するので、評価側は 0 を未設定と読むしかない。

結果、id 0 のレイヤーは**候補ドロップダウンには出るのに参照できない**
（UX 不変条件 6「動かない制御は無効化し、無効に見せる」に触る）。

直す向きは 2 つ。`Document::validate` がレイヤー id 0 を拒否して
「0 は存在しない」を不変条件にするか、未設定の綴りを 0 と別にする
（`identifier_overlay` の代入値を変える）。前者の方が小さく、
`AssetId::UNSET` の規約（「0 は未設定のために空けてある」と
`id.rs:24` のコメントが言っている）とも揃う。

到達には手編集が要るので low。`.ravprj` v13 の `layer.ref` 移行
（`contextual-parameter-options-plan.md` の `CPO-5`）の独立レビューで見つけた。

**LOW-CORE-06 | bug | v12 以前の `layer.ref` は、移行後も出力型が `port` に追随しないまま残る**
（**解決済み**: 前者（移行パスに retype を通す）を採った。
`Document::retype_layer_ref_outputs`（`composition/layer_ref_retype.rs`）が
v13 の String 化の直後・同じ `source_version < 13` の内側で走り、
`dependent_port_updates` の答えを `set_params_and_output_types` で適用する。
コンポジションだけを歩く（型は別レイヤーの `net.out` から来るので
`Composition` が要る。平坦グラフは所有コンポジションが無く、
`dependent_port_updates` が空を返すので歩かない）。新しい型を受理しない
入力へのエッジは落ち、ノード id と前後の型を添えて `tracing::warn!` に出る
— 個票が書くとおり、そのエッジは元から壊れていた（宣言が `FRAME_BUFFER`
だから繋げただけで、評価は参照先ポートの値を渡していた）。値は書き換えず、
既に正しい型のノードと解決できない参照は触らないので冪等。回帰テストは
`crates/ravel-core/src/composition/layer_ref_retype.rs` の 6 件と、
`a_pre_v13_layer_ref_output_opens_declaring_the_port_it_references`
（`crates/ravel-project/src/lib.rs`））

**該当**: `crates/ravel-core/src/composition/layer_ref_upgrade.rs`（v12 → v13 の
型付きパス）と `crates/ravel-core/src/registry/builtin.rs` の
`dependent_port_updates`

`port` は v13 より前は自由文字列だったので、**`"frame"` 以外を打ち込んだ文書が
あり得る**。その文書の `layer.ref` ノードの出力型はテンプレート既定の
`FRAME_BUFFER` のまま保存されている（追随の機構が無かったので）。

出力型の追随は**パラメータ編集の経路にしか入っていない**
（`apply_property_change` → `dependent_port_updates` →
`set_params_and_output_types`）。v13 の移行パスは `set_params` を呼ぶので
retype しない。したがって旧文書を開くと:

- 評価は `port` の指すポートの値（例: ジオメトリ）を返す
- 宣言された出力型は `FRAME_BUFFER` のまま

という **`MED-APP-29` の症状がその 1 ノードにだけ残る**。`layer` か `port` を
一度触れば直る（そこで追随が走る）ので自己修復するが、触るまでは型が嘘をつく。

実害は小さい。旧文書は出力型が `FRAME_BUFFER` だったので**ジオメトリ入力へ
繋いだエッジは存在し得ない**（型が受理しない）ため、絵が変わる経路は無く、
繋ごうとしたときに拒否されるだけ。

**UI は評価器と同じ答えを出す。** `layer_ref_out_node` は数値綴りを読まない
（`static_text_identifier`）ので、この状態のノードでは `port` の候補も空、
出力型の追随も起きない。つまり「UI では解決しているのに評価が落ちる」には
ならず、単に**移行が済むまで何も動かない**。

直す向きは 2 つ。移行パスに retype を通す（`Document` 側で走るので
`Composition` は見えるが、ロード時にエッジを落とす可能性を持ち込む）か、
ロード後に「型が嘘をついているノード」を警告として出す
（`ColorMigrationReport` の前例）。**世に出た `.ravprj` が少ないうちは後者でも
足りる。**

`CPO-3` / `CPO-4` の独立レビューで見つけた残余。

**LOW-BLD-01 | deps | `tracing` 標準化後も `ravel-gpu`（11 箇所）と `ravel-nodes`（2 箇所）が `log` クレートを直接呼んでいる**
（**解決済み**: `SWEEP-0-09`（#660）。13 箇所を `tracing::*` に置き換え、`ravel-gpu` / `ravel-nodes` から `log` を外した）
`crates/ravel-gpu/src/{device,buffer_pool,staging,texture_pool,transfer}.rs`, `crates/ravel-nodes/src/rasterize/mod.rs:1264, 1703`
ワークスペース標準は `tracing` だが、計 13 箇所だけ `log::*` が残っているため直接依存が残っている。
→ 13 箇所を `tracing::*` へ置換し、`ravel-gpu` / `ravel-nodes` から `log` 直接依存を外す。

**LOW-BLD-02 | deps | `ravel-app` が macOS でも無条件に `wgpu` へ直接依存している**
（**解決済み**: `SWEEP-0-09`（#660）。`wgpu` を Linux / FreeBSD / Windows のターゲット依存へ移した）
`crates/ravel-app/Cargo.toml:60`, `crates/ravel-app/src/workspace.rs:1327`
macOS では GPUI が Metal ネイティブのため wgpu ホストデバイスを採用しないにもかかわらず、`ravel-app` の `wgpu` 依存が `cfg(not(target_os = "macos"))` でゲートされていない。
→ 非 macOS ターゲット依存へ移す（または実際に不要か精査して整理する）。

**LOW-APP-18 | debt | `ViewStates<T>` が呼び出し元ゼロの公開 API**
（**解決済み**: `OVERHAUL-0-03` / `SWEEP-1-04`（#668）。`crates/ravel-ui/src/view_state.rs` と `ravel_ui::ViewStates` の再公開を削除した）
`crates/ravel-ui/src/lib.rs`（再公開）
多重インスタンスのビュー状態はインスタンスごとに別エンティティであることで
成立していて、この型は誰も使っていない。`LOW-APP-14` の
`WindowPlacement`（配線されていない契約）と同じ形の負債。
→ 配線するか削除する。

**LOW-GPU-02 | bug | `merge.wgsl` の最終 mix が直線アルファで動作する**
（**解決済み**: `OVERHAUL-2-03` / `SWEEP-5-20`（#672）。`merge.wgsl` に `premultiplied.wgsl` を前置し、最終 mix を `un_premultiply(mix(premultiply(b), premultiply(result), params.mix_val))` に変更。回帰テスト `partial_mix_over_transparent_b_preserves_rgb` を追加）
`crates/ravel-nodes/src/shaders/merge.wgsl:56`
`result = mix(b, result, params.mix_val)` が直線アルファの色を線形補間する。
`b` と `result` のアルファが異なる場合（透明な黒 B の下に不透明な result など）、
透明側の無意味な RGB で暗くなる。
CPU の adjustment merge（`comp/merge.rs:190-200`）は等価な mix の前に正しく premultiply しており、
2つの mix セマンティクスが乖離している。
→ 両オペランドを premultiply → mix → un-premultiply（`merge_adjustment` に合わせる）。

**LOW-GPU-06 | bug | `blur` の半径がプレビュー縮尺に追従しない**
（**解決済み**: `OVERHAUL-2-03` / `SWEEP-5-20`（#672）。`BlurProcessor::process` で `composition_scale(ctx)` の幾何平均を `radius` に乗算し、`image.sharpen` / `image.glow` / `image.drop_shadow` 側の重複補正を撤去。回帰テスト `blur_radius_scales_with_preview_resolution` を追加）
`crates/ravel-nodes/src/blur.rs`（`process` が `params.f32_or("radius", 5.0)` を
そのまま `sanitized_radius` に渡す）
半径を評価解像度のピクセル数として使うので、`ViewerResolution` が `Half` /
`Quarter` のとき（既定は `Half`）、同じ半径が合成座標で 2 倍 / 4 倍ぼけて見える。
フル解像度の書き出しとプレビューで絵が変わる。
→ `process` で `radius` に `composition_scale` の幾何平均を掛ける。
その際 `comp.sharpen` 側の補正を外す（二重に掛かる）。

**LOW-GPU-07 | bug | `comp.radial_blur`（zoom）で中心の縦線に継ぎ目が出る**
（**解決済み**: `OVERHAUL-2-03` / `SWEEP-5-20`（#672）。`comp_distort.wgsl` のズームサンプリング式が中心線で厳密に左右対称であることを確認（ショーケースの縦線はチェッカー境界がちょうど `x = W/2` に乗る反対称入力によるもの）。偶数幅・奇数幅とも対称であることを `radial_blur_zoom_is_symmetric_across_the_center_line` で固定）
`comp.radial_blur`（`mode = zoom`、`zoom = 0.4`）
チェッカー入力で、中心を通る縦線に沿って左右の絵が食い違う。仕様か未確認
（ショーケース生成器の FX Blur & Distort コンプで目視確認、2026-10-07）。
→ サンプル方向の計算で中心の左右に符号の扱いの差が無いかを確かめる。

**LOW-GPU-03 | perf | `transparent()` が呼び出しごとに全解像度のゼロ f32 フレームを確保**
（**解決済み**: `OVERHAUL-2-05` / `SWEEP-2-05`（#673）。`comp::transparent_frame` に解像度ごとの有界 LRU キャッシュ（最大 8 解像度）を設けて `Arc<FrameBuffer>` を共有し、`comp::transparent` と `MediaProcessor::fallback_frame` の双方で再利用するようにした）
`crates/ravel-nodes/src/comp/mod.rs:62-64`, `:121-129`（`media.rs:126` も同様）
範囲外レイヤー、merge の入力欠落、オフラインメディアがそれぞれ
`FrameBuffer::new_zeroed`（4K で約 33MB）をノードごと・フレームごとに確保する。
`FrameBuffer.data` は `Arc<[f32]>` なので、解像度ごとに共有ゼロフレームを持てば clone は無料。
→ 解像度ごとに1枚キャッシュ（thread-local か hooks 上）して Arc を clone。

**LOW-GPU-04 | debt | TexturePool の帳簿: `by_key` エントリが削除されない、LRU 走査が O(n)、usage 完全一致キーで共有が制限される**
（**解決済み**: `OVERHAUL-4-01` / `SWEEP-2-04`（#675）。`LruBudget` を `HashMap` + `BTreeMap` による O(log n) 実装へ置き換え、`TexturePool` / `BufferPool` の acquire・evict 時に空になった `by_key` バケットを削除するようにした。多数解像度通過時にバケット数が有界に留まるテストを追加）
`crates/ravel-gpu/src/texture_pool.rs:137-167`, `:240-293`
`by_key` は distinct な `TextureKey` ごとのエントリを永久保持する（空になった Vec も drop されない）
ため、多様な解像度に触れる長時間セッションでマップが無制限に増える（小さいがリーク）。
`LruBudget::remove` は線形走査、`evict_overflow` は最悪 O(n²)。
プーリングは usage フラグの完全一致を要求するため、Rgba16Float RENDER_ATTACHMENT のラスタターゲットと
rw コンピュートテクスチャは同サイズでも別サブプールになる（仕様通りだが 512MiB 予算の調整時に留意）。
（再利用自体は正しく動作することを確認済み: acquire は LIFO で pop、
acquire/release/evict で LRU / idle / by_key が整合、`GpuFrameBuffer` は最後の drop で
リースをちょうど1回返す。）
→ 空になった `by_key` エントリを削除。プールが大きくなるなら `LruBudget` を順序付きマップか
intrusive list に変更。

**LOW-APP-12 | debt | パネル間で重複したヘルパー（乖離リスク）**
（**解決済み**: `OVERHAUL-3-02` / `SWEEP-3-13`（#680）。`crates/ravel-app/src/panels/shared.rs` へ `field_label` / `hsla_from_linear_rgba` / `linear_rgba_from_hsla` / `with_active_node_editor` を統合し、`viewer.rs` のシェイプ/パス生成を `create_shape_layer_with` に、`timeline.rs::duplicate_layer` を `ravel_ui::document::duplicate_layers` に一本化）
- `field_label` のロケールフォールバック: `panels/properties.rs:75-87` = `composition_form.rs:33-41`
- `hsla_from_rgba`: `properties.rs:500-502` = `composition_form.rs:226-233`
- `with_node_editor`（クロスウィンドウ遅延ヘルパー）: `properties.rs:905-922` = `outliner.rs:555-572`（バイト単位で同一）
- シェイプ / ペンのノード生成 + 配線 約40行: `viewer.rs:2218-2263` vs `:2311-2355`（+ 2つのレイヤーラッパー）
- パネルの `duplicate_layer` が `ravel_ui::document::duplicate_layers` を再実装: `timeline.rs:585-609`

→ それぞれ共有モジュール / ヘルパーへ引き上げる。

**LOW-APP-13 | debt | 文字列型のノード / パラメータキーがリテラルで散在**
（**解決済み**: `OVERHAUL-3-02` / `SWEEP-3-13`（#680）。`crates/ravel-core/src/network.rs` に `SHAPE_TYPE_PREFIX` / `PARAM_CENTER`、新設 `crates/ravel-nodes/src/keys.rs` に `TYPE_SHAPE_*` / `TYPE_IMAGE_RASTERIZE` / `PORT_*` / `PARAM_*` を集約し、`ravel-app/src/` 本番コードの散在リテラルを置換）
`crates/ravel-app/src/panels/viewer.rs:2319`, `:2389` vs `node_editor.rs:53`
（`CUSTOM_PATH_TYPE_KEY` が存在するのに viewer がリテラルを繰り返す）。
`"points"`, `"closed"`, `"center_x"/"center_y"`（`ravel-ui/src/document.rs:335-338` にも）、
`"rasterize"`, `"output"` に共有定数が無い — ravel-core でのリネームが無言で bounds / 配線を壊す。
→ ravel-core または共通モジュールに共有キー定数を置く。

**LOW-APP-34 | debt | 3 パネルに `Rc<Cell<...>>` の prepaint 捕捉セルが 10 個重複し、`ravel-ui` のクレート doc も古い**
（**解決済み**: `OVERHAUL-0-03` / `SWEEP-1-04`（#668）で `ravel-ui/src/lib.rs` を更新済み、`OVERHAUL-3-02` / `SWEEP-3-13`（#680）で `crates/ravel-app/src/panels/shared.rs` に `CapturedCell<T>` を追加して 3 パネル 10 箇所の `Rc<Cell<...>>` を置換完了）
`crates/ravel-app/src/panels/{timeline.rs, node_editor.rs, viewer.rs}`, `crates/ravel-ui/src/lib.rs:14`
`timeline.rs`（5 個）・`node_editor.rs`（3 個）・`viewer.rs`（2 個）で prepaint ジオメトリをイベントハンドラへ渡す `Rc<Cell<...>>` パターンが重複している。また `ravel-ui/src/lib.rs:14` が今も「built on `gpui_component`'s dock/sheet」と旧構成を記述している。
→ 共通ヘルパーへ集約し、クレート doc を `ravel-dock` / `ravel-widgets` 構成へ更新する。

**LOW-APP-20 | debt | 設定フィールドの書き込み配線がテストから叩けない**
（**解決済み**: `OVERHAUL-3-04` / `SWEEP-3-21`（#682）。フォーク `gpui-kit-ravel` `54e13abb` で `SettingField::{get_value, set_value}` と `AnySettingField::{value_any, set_value_any}` を公開し、`crates/ravel-app/src/settings_dialog.rs` に全 11 フィールドの書き込み配線を検証する `every_setting_field_writes_to_its_own_setting_and_reads_back` を追加・変異注入で検出力を確認済み）
`crates/ravel-app/src/settings_dialog.rs`（`fields_for` の各フィールド）
`gpui_component` の `SettingField::set_value` は `pub(crate)` で、公開トレイト
`AnySettingField` にも出ていない（`is_resettable` / `reset` は出ている）。
このため **「その dropdown を選ぶとその設定が書かれる」配線だけが無カバレッジ**で、
フィールドが別の設定へ書いていても気づけない。reset 側は
`AnySettingField::reset` を実際に呼ぶテストで配線ごと固定できているので、
非対称はライブラリ側にある。書き込みのロジック自体は `app_settings::update` を
直接呼ぶテストが覆っている。
→ fork（`narusenia/gpui-kit-ravel`）の `AnySettingField` に値の取得 / 設定を
足して配線をテストする。**pinned git dependency の変更**なので着手前に要確認
（`.agents/rules/rust.md`）。`SET-12`（キーバインドの割り当て編集）が同じ
seam を必要とするので、その前が自然なタイミング。

**LOW-APP-21 | bug | `is_default` を持つテーマファイルは 2 回目以降のホットリロードで自分自身がスキップされる**
（**解決済み**: `OVERHAUL-3-04` / `SWEEP-3-19`（#682）。フォーク `gpui-kit-ravel` `54e13abb` で `ThemeRegistry::replace_themes` を追加し、`reload()` でも組み込みデフォルトへリセットしてからファイル由来テーマを上書き適用するよう修正。`crates/ravel-app/src/themes.rs` に 2 回連続編集の回帰テスト `an_is_default_theme_updates_across_two_consecutive_edits` を追加済み）
`assets/themes/ravel.json`（`"Ravel Light"` / `"Ravel Dark"` の `is_default: true`）
gpui-component の `ThemeRegistry::reload()` は `themes` を clear → `default_themes` を
先に挿入 → **ファイル由来のうち同名のものを `continue` でスキップ**という順序。
`is_default: true` のテーマは初回 reload で `default_themes` に昇格するため、
2 回目の reload では自分の名前が既に `themes` にあり、**ファイルの変更が捨てられる**。
テーマファイルを編集しながら見た目を詰める作業が 1 回しか効かない形になる。
**コードを読んで辿った筋道で、実機では未確認。**
→ まず実機で再現を確認する。再現するなら (a) 資産から `is_default` を外す
（既定テーマが gpui-component のものに戻るので、`app_settings` 側の
フォールバックが同梱テーマを名前で拾えることを確認したうえで）か、
(b) fork の `reload()` の順序を直す。開発時のみの影響で、リリース版の挙動には
出ない。

**LOW-APP-25 | bug | 環境設定のキーバインド一覧が Windows / Linux でも `Cmd+` と表示する**
（**解決済み**: `OVERHAUL-3-04` / `SWEEP-3-18`（#682）。`KeyChord::display_for_platform(is_macos)` と `KeyChord::display_label()` を追加し、保存形の `Display` は `Cmd+` のまま維持しつつ環境設定のキーバインド一覧 `chord_chips` では macOS で `Cmd+`・Windows / Linux で `Ctrl+` を表示するよう修正）
`crates/ravel-ui/src/keybindings/mod.rs:190-198`（`impl Display for KeyChord`）
`KeyChord::command` は「macOS では Cmd、Windows / Linux では Ctrl」と型の
docstring が定義しているのに、`Display` はどのプラットフォームでも `Cmd+` と
書く。アセットの表記でもあるので**この形自体は正しい**（`default.toml` は
`Cmd+S` と書く）が、環境設定のキーバインド一覧はこの `Display` をそのまま
画面に出しているため、**Windows のユーザーは押せないキーの名前を読む**。
gpui へ渡す側は `chord_to_gpui_string` が `secondary-` へ変換して解決済み
（`fix/windows-primary-modifier`）。残っているのは表示だけ。
→ 保存形（`Display`）と表示形を分ける。表示側で `cfg!(target_os = "macos")` に
応じて `Cmd+` / `Ctrl+` を出す。**`Display` を触ると資産の書式が変わる**ので、
そちらは動かさないこと。

---

**LOW-AUD-02 | perf | 音声チャンクの収集バッファが要求長ぶんの容量を常に前借りする**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-13`（#683）。`initial_collector_capacity` がストリーム長の見積り（duration × rate）から初期容量を決め、上限は打ち切り条件としてのみ使う。3 秒のステレオ素材で 2 MiB 未満になることをテストで固定）
`crates/ravel-media/src/decoder.rs:610-618`, `crates/ravel-app/src/audio/mixdown.rs:300-305`
`AudioChunkCollector::new` は `sample_count × channels` の容量を確保する。
`decode_full_audio` は上限（`MAX_DECODE_BYTES` 相当のフレーム数）を `sample_count` に渡すため、
**3 秒のファイルでも 128MiB を確保する**。`AudioBuffer` の `Arc<[f32]>` 化で
実サイズへコピーし直すので恒久的な浪費ではないが、ピークメモリと全長コピーは残る。
→ 上限は打ち切り条件としてのみ使い、容量はストリーム長の見積り（`duration × rate`）で確保する。
`HIGH-23` の準備経路の作り直しと同時に触るのが安い。

---

**LOW-AUD-03 | debt | オフラインミックスダウンの「1 アセット 1 デコード」が失敗時に成立しない**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-15`（#683）。`mix_range` の `decoded` を `HashMap<CacheKey, Result<…>>` にし、失敗も覚えるようにした（`failed_prepare_is_cached_across_layers_sharing_an_asset` が prepare 1 回を固定））
`crates/ravel-audio/src/offline.rs:113-115`（doc）・`:139-157`
`mix_range` の `decoded` マップは**成功したデコードだけ**を覚える。
同じ asset + stream を 2 レイヤーが使い、その素材が上限超過なら
`prepare` が**レイヤーごとに全長デコードを試みる**（オフライン・不読なら
デコードはしないが `prepare` は 2 回走る）。doc コメントは
「どれだけのレイヤーが使っても 1 回」と書いており、事実と違う。
書き出し 1 回ぶんなので実害は小さいが、上限超過素材では 2 倍の
デコードコストになる。
→ 失敗も `HashMap<CacheKey, Result<…>>` として覚えるか、doc を実装に合わせる。

---

**LOW-AUD-04 | debt | 合成の mute / solo 規則が `ravel-audio` に 3 つ目のコピーとして残っている**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-15`（#683）。`desired_tracks` の mute/solo を `!comp.composites(layer) || audio.audio_muted` に置き換え、`any_solo` の自前計算を落とした。判定の権威は `Composition::composites` 1 つ）
`crates/ravel-audio/src/mixdown.rs:249, 276`
`desired_tracks` は `layer.muted || audio.audio_muted || (any_solo && !layer.solo)` を
自前で組む。doc は「コンポジタの `active_layers` 規則に従う」と明言しているのに、
**規則の実体を持っている**のがこの食い違いの本体。
`TOOLX-3`（PR #489）で Viewer のヒットテストが同じ規則を要求したとき、
`Composition::composites(&layer)` を公開して `compile.rs` の `active_layers` も
それを引く形に寄せた（**判定の権威は 1 つ**）。音声だけが取り残されている。
`!comp.composites(layer) || audio.audio_muted` は現在の式と厳密に等価
（`!composites` = `muted || (any_solo && !solo)`）なので置き換えは 1 行だが、
**別クレートの音声テスト群が動く**ので `TOOLX-3` の範囲外として見送った。
→ 音声側を `composites` に寄せ、`any_solo` の自前計算を落とす。
`desired_tracks` の doc から「規則に従う」を「規則を引く」に直す。

---

---

**LOW-CORE-03 | perf | Bézier キーフレームサンプリングが常に 60 回の二分探索を回す**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-08`（#683）。`solve_t_for_x` / `solve_t_for_x_f64` に収束判定の早期終了（x の許容誤差と区間幅）を入れ、60 回は上限として残した。`bezier_bisection_exits_early_while_meeting_precision` が 1e-4 精度を保ちつつ平均反復回数が 60 を大きく下回ることを固定）
`crates/ravel-core/src/animation/interpolation.rs:62-76`
`solve_t_for_x` はサンプルごとに固定 60 回二分する（約 240 flops の3次評価）。
f32 出力では約 24 回で仮数を使い切り、文書化された要件 1e-4 なら約 14 回で足りる。
シェルトランスフォームはレイヤーごと・フレームごとに最大7つの Bézier チャンネルをサンプルし、
加えて全アニメーションノードパラメータも通る。
→ `hi - lo < 1e-6` で早期終了（または Newton + 二分フォールバック）。60 は病的ケースの上限にする。

---

**LOW-CORE-09 | perf | `Evaluator::eval_node` が全訪問ノードで小 `Vec` 確保と `ResolvedParams` 線形走査を行う**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-06`（#683）。`ResolvedParams` をソート済み `SmolStr` の `Vec` にし `get`/`set` を二分探索に、`eval_node` の入力スロット `Vec` は Evaluator 所有のスクラッチプールから借りて返すようにした）
`crates/ravel-core/src/eval.rs:860-878, 3200, 3324-3326, 4178-4200`
キャッシュヒット時を含むすべての訪問ノードで `input_values: Vec<Option<Arc<dyn NodeData>>>` と `overlays: Vec<(String, ResolvedValue)>` を確保し、`ResolvedParams::get`/`set` が `Vec<(String, ResolvedValue)>` を毎回線形走査する。
→ `SmallVec` 化またはスクラッチバッファ再利用にし、パラメータ検索を小配列/インデックス化する。

---

**LOW-CORE-10 | perf | `to_output_space` が 4K 書き出しごとに 132 MB 確保と単一スレッド色変換を行う**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-11`（#683）。`to_output_space` を rayon で画素並列化し、書き出しループが使う `to_output_space_into` はスクラッチ `FrameBuffer` をフレーム間で再利用する（`to_output_space_into_reuses_scratch_allocation_and_matches_to_output_space`））
`crates/ravel-core/src/media/encode.rs:213-231`
非 EXR 書き出し（PNG / MP4 / MOV）の毎フレームで `width * height * 4 * 4` バイト（4K で 132 MB）を確保し、シングルスレッドのスカラループで CPU 色変換している（GPU 側には既に `crates/ravel-nodes/src/display.rs` の変換パイプラインがある）。
→ GPU リードバック前にディスプレイ変換を通すか、最低限 `rayon` 並列化 + バッファ再利用にする（`HIGH-44` と連動）。

---

**LOW-MED-01 | bug | `hw_get_format` のフォールバックが先頭の提示フォーマットを返す（別の HW フォーマットの可能性）**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-12`（#683）。純関数 `select_hw_or_sw_format` に切り出し、要求 HW フォーマットが無いときは `av_pix_fmt_desc_get` の HWACCEL フラグで最初の**ソフトウェア**フォーマットを返す（`hw_format_fallback_picks_first_software_format_from_mixed_list`））
`crates/ravel-media/src/decoder.rs:103-122`
コメントは「HW フォーマットが提示されていない → 最初の SW フォーマットを返す」と書くが、
コードは `*pix_fmts`（リスト先頭）を返す。混在リストでは通常ハードウェアフォーマット
（ターゲットが見つからなかったので別種）になる。
デコーダはソフトウェアに降格せず open に失敗する。特殊なコーデック / ドライバ組み合わせでのみ到達。
→ `av_pix_fmt_desc_get` のフラグ等でハードウェアでない最初のエントリを探して返す。

---

**LOW-MED-02 | debt | 意図的に !Send な FFmpeg ラッパーに対する包括的 `unsafe impl Send`**
（**解決済み**: `OVERHAUL-4-02` / `SWEEP-2-10`（#683）。`unsafe impl Send` を FFI ハンドル専用の newtype（`SendFfi<T>` / `SendAvBufferRef`）へ狭め、外側の構造体は `Send` を構造的に導出する。`ffmpeg_encoder_is_structurally_send` が型で固定）
`crates/ravel-media/src/encoder.rs:50`, `crates/ravel-media/src/hwaccel/device.rs:30`
`unsafe impl Send for FfmpegEncoder` は構造体の現在および将来の全フィールドを覆い、
ffmpeg-the-third が意図的に付けた !Send マーカーを上書きする。
安全性の論拠（「単一所有者の逐次ライター」）は型レベルの保証ではなく使用上の慣習。
現状は健全だが、本当にスレッド親和性のあるフィールドを追加しても（あるいは `Arc` で共有しても）
コンパイルが通ってしまう。
→ impl は残しつつ範囲を狭める。生の FFI ハンドルを専用 newtype に包み、
そこに unsafe impl と不変条件コメントを置いて、外側の構造体は構造的に Send を導出する。

---

**LOW-UI-01 | perf | ノードエディタがノードごと・フレームごとにシェイプテキストとパラメータ文字列を整形、エッジは未カリング**
（**解決済み**: `OVERHAUL-4-03` / `SWEEP-2-17`（#684）。`paint_edges` に端点 AABB によるビューポートカリングを導入し、整形済みパラメータ値文字列を `GraphRenderCache::param_value_labels`（`Arc<HashMap<NodeId, Arc<[String]>>>`）でグラフ変更時のみ構築して描画時の毎フレーム整形を撤去した）
`crates/ravel-app/src/node_editor/painting.rs:157-239`（`paint_edges` にカリング無し）、
`:556`, `:605-655`（ポート / パラメータごとの `shape_line` + `format!`）
`paint_nodes` は画面外ノードをカリングしている（`:353`、良好）が、
`paint_edges` は完全に画面外のエッジも含め全エッジのベジエ `PathBuilder` を構築する。
`paint_single_node` は描画ごとにパラメータ値文字列を再整形（`format!("{v:.2}")` 等）し、
ラベル・各ポート・各パラメータで `shape_line` を呼ぶ。
GPUI の行レイアウトキャッシュが再シェイプを吸収するが、文字列確保とルックアップは
ノードごと・フレームごとに繰り返される。
→ エッジを端点 AABB でカリング。整形済みパラメータ文字列をノードリビジョンでキャッシュ。

---

**LOW-UI-02 | perf | `NodeEvalTimings` の HashMap が評価更新ごとに2回 clone される**
（**解決済み**: `OVERHAUL-4-03` / `SWEEP-2-17`（#684）。`NodeEvalTimings(pub Arc<HashMap<NodeId, Duration>>)` へ変更して変更時のみ `Arc::make_mut` で更新し、`NodeEditorPanel` 側も `displayed_timings` を `Arc` 共有して非表示時の更新を `timings_dirty_while_hidden` で遅延する（`hidden_node_editor_skips_timings_updates_until_visible` / `hidden_node_editor_applies_pending_timings_after_unrelated_doc_edit`））
`crates/ravel-app/src/project_state.rs:908-916`, `crates/ravel-app/src/panels/node_editor.rs:1638-1641`
評価結果ごとに `HashMap<NodeId, Duration>` グローバル全体を clone → extend → 再設定し、
ノードエディタの render がもう一度 clone する。
→ グローバルを `im::HashMap` か `Arc<HashMap>` にする。ノードエディタ非表示時は更新をスキップ。

---

**LOW-UI-03 | perf | Viewer の render が毎フレーム選択 bbox / パスオーバーレイをドキュメントから再計算**
（**解決済み**: `OVERHAUL-4-03` / `SWEEP-2-18`（#684）。`SelectionOverlayCache` を導入し、文書リビジョン・解像度・fps・選択リビジョン・ツール種別・選択スコープ内ジオメトリ `Arc` 同一性（時間依存シェル選択時はフレームも含む）で選択 bbox / パスオーバーレイをキャッシュし、ツールバー側の重複 `overlay_context` 構築も排除した）
`crates/ravel-app/src/panels/viewer.rs:1528-1577`
各 `render()` が Document を clone（`im` なので安価）し、`selection_comp_rects`、
レイヤー bbox の union（レイヤーごとに `world_matrix`）、パスオーバーレイを再計算する。
paint クロージャの外に正しく置かれているが、再生中はフレームごとに再レンダーされるため
選択が変わっていなくてもこのジオメトリ計算が 30〜60 回 / 秒走る。
→ (ドキュメントリビジョン, プレイヘッドフレーム, 選択) をキーに計算結果をキャッシュ。

---

**LOW-UI-06 | perf | `OutlinerGpuiPanel::render` が全行クローン＆非仮想化で要素ツリーを構築する**
（**解決済み**: `OVERHAUL-4-03` / `SWEEP-2-22`（#684）。`OutlinerGpuiPanel::rows` を `Arc<[OutlinerRow]>` 化し、`gpui::uniform_list`（`ListHorizontalSizingBehavior::FitList` + `UniformListScrollHandle`）で可視行だけを仮想化構築するようにした（`outliner_virtualizes_thousand_rows_proportional_to_viewport`））
`crates/ravel-app/src/panels/outliner.rs:1301-1304`
Timeline と異なり、`OutlinerGpuiPanel::render` は毎回 `self.rows` を丸ごとクローンし、スクロール領域外の行も含めて全行分の GPUI 要素を生成している。
→ `Arc` 共有と可視範囲のみの仮想化（または `uniform_list`）にする。

---

**LOW-APP-19 | debt | detach した窓がドロップ位置ではなく画面中央に開く**
（**解決済み**: `OVERHAUL-4-04` / `SWEEP-4-10`（#685）。`window_host.rs` に純粋関数 `detach_placement_for_drop` を追加し、新規 detach ではタイトルバーがドロップ位置の下に来るよう初期 `WindowPlacement` を設定し、接続ディスプレイ内（画面外ドロップ時は最寄りディスプレイ内）へクランプするようにした（`detach_placement_*` の 4 テスト））
`crates/ravel-app/src/window_host.rs`（`open` / `window_bounds_for`）
`DockEvent::TabDetachRequested` はリリース位置を画面座標で運んでいるが、
`open` は**復元された** placement しか尊重しないので、タブをどこで離しても
新しい窓は 640×480 で中央に出る。掴んだものが手元から飛ぶ挙動になる。
→ 新規 detach ではドロップ位置を初期 placement に使う。

---

**LOW-APP-23 | bug | ノードの評価時間の表示がノード直下に出て、下のノードに被る**
（**解決済み**: `OVERHAUL-4-04` / `SWEEP-4-09`, `SWEEP-5-23`（#685）。評価時間の描画を 2 パス目に分離し、`should_paint_eval_readout` で可視ノード矩形（フロー軸方向のポート突出を含む）との重なりと極端な縮小（`MIN_READOUT_ZOOM = 0.5` 未満）を判定して非表示にする（`eval_readout_suppresses_when_overlapping_neighbor_node` / `eval_readout_respects_vertical_port_clearance_and_min_zoom`）。仕様書 `docs/specifications/ui/node-editor.md` も更新。なお重複 ID のもう 1 件であるスプラッシュ後の `window not found` は引き続き未解決）
`crates/ravel-app/src/node_editor/painting.rs:495-508`
評価時間の読み出しを**ノードごとに、ノードの直下**（`wy + sh + 2`）へ描く。
ノードを縦に詰めると下のノードに重なる。再生していないときも出続ける。
→ 位置を固定（キャンバス左上）にするか、少なくとも下のノードと重なるときは
出さない。再生中だけ出す案も実機報告に含まれている。

---

**LOW-CORE-01 | bug | `deterministic_node_id` の ID 切り詰めと `deterministic_edge_id` の非単射ハッシュ**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-07`（#686）。`MAX_ENCODABLE_COMP_ID` / `MAX_ENCODABLE_LAYER_ID`・`try_deterministic_node_id`・`CompileError::{CompIdOutOfRange, LayerIdOutOfRange, EdgeIdCollision}` を追加して範囲外 ID と非空グラフでの衝突を明示エラー化し、`deterministic_edge_id` を単射な 64-bit packed エンコードへ置換した。`Evaluator::set_document` の無効化ループも `try_deterministic_node_id` で未エンコード可能なミュートレイヤーを安全に飛ばす）
`crates/ravel-core/src/composition/compile.rs:51-79`
エンコードは `comp << 32 | layer << 8 | role` でマスク無し、デコードは layer を 24bit にマスクする。
`LayerId ≥ 2^24`（ID はグローバル単調増加で再利用されない）や `CompId ≥ 2^32` で
別レイヤーの合成ノードと無言でエイリアスし、`set_document` の無効化が誤り、
コンパイルが duplicate-node で失敗する。
`deterministic_edge_id` は `source*0x9E3779B9 ^ target` で、
異なるエッジ対が衝突して `compile_composition` が偽の `DuplicateEdge` で失敗しうる。
（コンパイル済みグラフは ephemeral — `project_state.rs:865` の `compile_composition(comp, Graph::new())` —
なので合成 ID が ID ウォーターマークに漏れないことは確認済み。）
→ エンコード側の範囲を debug_assert し、違反時は明示的に失敗 / ログ。
エッジ ID はハッシュではなく両端点の構造から衝突しない packed 方式で導出。

---

**LOW-CORE-02 | debt | シェルの transform / opacity チャンネルが `NodeOutput` / `Expression` を受理して黙って 0.0 になる**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-08`（#686）。`ChannelSource::has_node_output()`・`evaluate_shell_channel`・`layer_matrix_in_scope`・`world_matrix_in_scope` を追加し、`comp.transform` / `comp.opacity` / `comp.merge`（調整レイヤー強度）/ `layer.info` が `EvalScope` 経由で `ChannelSource::NodeOutput` を解決するようにした。同一スコープの複数消費者（`comp.network` + シェルノード）を `scope_owners: HashMap<PathId, Vec<NodeKey>>` で保持しネットワーク編集時の無効化も保証）
`crates/ravel-core/src/animation/channel.rs:96-100`（消費側 `composition/transform.rs:101-125`）
`layer_matrix` / `world_matrix` は `AnimationChannel::evaluate` 経由で評価するが、
そこで `NodeOutput` と `Expression` はプレースホルダ `DEFAULT_VALUE`(0.0) を返す。
一方モデルはこれらを積極的にサポートしている —
`Layer::duplicate_with_fresh_ids`（`composition/mod.rs:243-259`）は
`transform` / `opacity` / `audio.gain` の `NodeOutput` バインディングを丁寧に再マップし、
`Evaluator::set_document` もシェル状態として扱う。
位置をノード出力にバインドしたレイヤーは診断なしで原点に描画される（スケールなら 0 に潰れる）。
ネットワーク内のパラメータ経路は `NodeOutput` を正しく解決する（`eval.rs:1260-1301`）。
シェル経路だけが無言のスタブ。
→ 実装までは検証時にシェルチャンネルの `NodeOutput` / `Expression` を拒否する。
または `resolve_source` 同様に評価器経由で解決する。最低限プレースホルダ到達時に警告ログ。

---

**LOW-CORE-07 | debt | `Graph::set_params` が存在しないキーを黙って無視する**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-09`（#686）。`Graph::set_params_and_output_types` が存在しないパラメータキーに対して `Err(GraphError::ParamNotFound { node, key })` を返すようにした）
`crates/ravel-core/src/graph.rs:1431`（`find` が `None` なら `continue`）
タイポしたキーが何もしない更新になる。編集操作の層は「未知のキーはエラー」
（`UnknownParameter`、`M8-platform/edit-operations.md`）なので、規則が 2 つになる。
→ `AI-2c` で書き込みを `edit` に寄せるとき、`set_params` を使う他の箇所も
未知のキーを `Err` にするか、意図して無視する箇所を名指しする。

---

**LOW-UI-05 | debt | `remove_layers` がロック済みレイヤーを黙って飛ばす**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-09`（#686）。`ravel_ui::document::remove_layers` の戻り値を `RemoveLayersOutcome::{Removed { document, skipped_locked }, LayerLocked(Vec<LayerId>), NotFound}` に変更し、ロックによる拒否と一部スキップを明示的に呼び出し側へ返すようにした）
`crates/ravel-ui/src/document.rs:319`（`remove_layers` の `continue`）
UI では選択からロック済みを除く意図で妥当だが、理由を返さないので、呼び出し側は
「消えなかった」ことしか分からない。編集操作の層（`AI-2a`、
`M8-platform/edit-operations.md`）へ移すときに `LayerLocked` エラーにする予定。
→ `AI-2a` で解消する。それまで MCP や自動化から使わない。

---

**LOW-APP-32 | debt | 色として宣言されていない `Channel4` が、公開パラメータ宣言では `color` 型になる**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-17`（#686）。`seed_value(document, registry, binding, frame)` が単一の `is_color_parameter` 判定を見て非色の `Channel4` を `ExposedValue::Vec4` として生成するようにし、`.ravprj` フォーマットを v16→v17 へ上げて `upgrade_exposed_vec4_declarations`（存在かつ `Channel4` かつ登録済み非色パラメータのみ再型付け、`linearize_colors` より前で実行）を追加した）
`crates/ravel-core/src/exposed/apply.rs:462`（`seed_value` の
`ParameterValue::Channel4` の腕）
`UIX-7` B（`MED-APP-19`）で、Properties と Timeline は
`registry::is_color_parameter` を見て「色か、4 成分のベクタか」を描き分ける
ようになった。一方**公開パラメータ宣言の型は `ParameterValue` だけで決まる**:
`seed_value` は `Channel4` を無条件に `ExposedValue::Color` にする。
結果、`constant.vec4` の `value` や `attribute.set` の `type = "vec4"` は
画面では 4 成分のベクタなのに、公開トグルを押すと `color` 型の宣言になる
（CLI の `--param` も色として解釈する）。

`UIX-7` B では**意図して直していない**。`docs/dev/add-node.md` が
「`ParameterValue` → 公開契約型の対応は `seed_value` の 1 箇所だけが持つ。
UI 側で種別判定を書き足すな」と書いており、`is_color_parameter` を
`seed_value` から読ませると 2 つ目の対応表になる（`apply` が書き戻せない
宣言を作れるようになる）。

**修正方針**: `ExposedValue` に `Vec4` を足し、`seed_value` が
`is_color_parameter` ではなく**同じ宣言を単一の入口で**読むようにする
（`seed_value` にレジストリを渡し、対応表は 1 つのまま `Channel4` の行だけを
2 分岐にする）。`ExposedValue` は `.ravprj` と CLI の外部契約なので
フォーマット移行を伴う — Design gate に当たる。

---


**LOW-CORE-08 | perf | 負荷下で取った計測値を静かな機械で取り直す**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-11`（#687）。他ビルド停止下で `eval_bench`・`field_apply_cpu_gpu_crossover`・`particle_step_time` の 3 項目を再計測し、`docs/dev/perf-baseline.md` と `crates/ravel-nodes/src/field/gpu.rs` を更新。`GPU_MIN_ELEMENTS = 1 << 16`（65,536）と `PARTICLE_MAX_POINTS_DEFAULT = 100_000` の妥当性を確認し据え置き）
`docs/dev/perf-baseline.md`（ステートレス評価パスの退行確認）、
`crates/ravel-nodes/src/field/gpu.rs` の `GPU_MIN_ELEMENTS`
どちらも並行ビルド中（loadavg ≒ 10）に取った値で、方向は正しいが絶対値は
信用できない。

1. **sim 導入後のステートレス評価パス**（#639）。退行なしと判断したが、
   ばらつきが差より大きい
2. **`field.apply` を GPU へ回す要素数の閾値** `1 << 16`（GPU-2）。CPU と
   GPU の交差が 5 万前後という測定から決めた
3. **`particle.simulate` の step 時間**（PART-1）。10 万点で 0.45〜0.54 ms
   （loadavg ≒ 11）。フォース無しの値で、フィールドをサンプルする分の
   上乗せは未測定。`max_points` の既定値 100000 の根拠

→ loadavg を確認してから `docs/dev/perf-baseline.md` の手順で取り直し、表と定数を
更新する。閾値がずれていたら定数だけ直す（規則は変えない）。

---

**LOW-GPU-05 | bug | `perf_baseline` が評価 0 回でも「1 回」として平均を出す**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-11`（#687）。`crates/ravel-nodes/examples/perf_baseline.rs` の `.max(1)` を廃止して `format_per_eval` / `Option<Duration>` ベースにし、成功 0 回のときは `N/A` を出してラベルも `/ successful evaluation` に統一。回帰テスト `zero_successful_evaluations_reports_na_instead_of_faking_denominator_one` を追加）
`crates/ravel-nodes/examples/perf_baseline.rs`（`evaluations.max(1)` / `evals.max(1)`、複数箇所）
`evaluations` は**成功した**評価だけを数えるが、完了チャネルは失敗した結果も報告する。
最終評価が失敗すると `evaluations` が 0 になり、`.max(1)` が
「1 回完了した」ものとして submits / パス数の平均を割る。
つまり**全部失敗した実行が、1 回成功した実行と同じ形の数字を出す** —
0 除算を避けるための `.max(1)` が、避けたついでに嘘の分母を作っている。
影響は計測ハーネスの出力だけで製品コードには無いが、
**この数字は `docs/dev/perf-baseline.md` に記録され性能判断の根拠になる**ので、
黙って妥当に見える値が出るのは害。
（`GPUBK-14` / `GPUBK-9` の計測で `.max(1)` の行に触れた際に発見。
既存の挙動で、それらの変更が入れた退行ではない。当該計測は評価が成功していたので
記録された数字自体は影響を受けていない。）
→ 成功 0 回のときは平均を `N/A` として出す。または完了した評価を全部数えて
分母の意味をラベルに書く（`/ completed evaluation` を `/ successful evaluation` と
区別する）。どちらでも「0 を 1 と書かない」ことが要点。

---

**LOW-APP-03 | bug | Shift + ドラッグのボックス選択が既存選択を拡張せず置換する**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-14`（#687）。`DragMode::SelectBox` に押下時の選択集合 `initial` を保持し、ドラッグ中は `initial ∪ ボックス内容` を publish するよう修正。回帰テスト `shift_box_select_extends_existing_selection` を追加）
`crates/ravel-app/src/panels/node_editor.rs:1760-1764`, `:1923-1949`
バンド開始に Shift を要求するのに、publish するのはボックス内容のみで、
Shift セマンティクスが保つはずの既存選択を捨てる。
→ 開始時点でキャプチャした選択 ∪ ボックス内容を publish。

---

**LOW-APP-04 | bug | Timeline のラバーバンドが負のコンポジションフレームにある不可視キーフレームを選択する**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-13`（#687）。`keyframes_in_rect` で `comp_frame < 0` の不可視キーフレームをスキップするよう修正。回帰テスト `rubber_band_ignores_negative_comp_frame_keyframes_and_sync_clamps_playhead` を追加）
`crates/ravel-app/src/panels/timeline.rs:1744-1791`（描画側は `:2696` でカリング、ヒットテストはしない）
Delete でユーザーが見たことのないキーを削除する。
→ バンドの `min_x` を 0 でクランプ、または描画側のカリングを適用。

---

**LOW-APP-05 | bug | フレームレートが minor ステップで割り切れないとルーラーの major tick / ラベルが消える**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-13`（#687）。`tick_intervals` で `major` を `minor` の正の倍数へ切り上げるよう修正し、23.976fps / 24fps を含む全ズーム段の回帰テスト `tick_intervals_major_is_always_a_multiple_of_minor_for_23976_and_24_fps` を追加）
`crates/ravel-app/src/panels/timeline.rs:4524-4535`（`curve_grid_canvas` も同様）
24fps で minor=5 なら major は 120 フレームごと、23.976 で minor=240 / major=1439 なら実質描かれない。
→ major を minor の倍数に丸める、または major を別ループで反復。

---

**LOW-APP-06 | bug | コンポジション切替 / 短縮時にプレイヘッドがクランプされない**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-13`（#687）。`TimelinePanel::set_composition` で `self.playhead` を `comp.duration_frames.saturating_sub(1)` 以下にクランプするよう修正。回帰テスト `rubber_band_ignores_negative_comp_frame_keyframes_and_sync_clamps_playhead` を追加）
`crates/ravel-app/src/panels/timeline.rs:354-401`, `:2342-2346`
短いコンポジションへ切り替える（または設定 / undo で短縮する）と、
次のスクラブまでミラーされたプレイヘッドが終端を超えたまま残る。
→ `sync_from_project` でクランプ。

---

**LOW-APP-09 | bug | `format_duration` が分境界で `0:60.0` を出す**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-15`（#687）。`ravel_ui::panels::media_bin::format_duration` が先に 0.1 秒単位へ丸めてから分・秒へ桁上げするよう修正し、`format_duration_rolls_over_minute_boundaries_cleanly` テストを追加）
`crates/ravel-app/src/panels/media_bin.rs:481-485`
→ 先に 0.1 秒単位へ丸めてから分へ桁上げする。

---

**LOW-APP-10 | bug | ジェスチャー終了時のコミットが、外部から削除された対象に no-op undo ステップを記録する**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-12`（#687）。`ViewerPanel` の `selection_sub` に `shape_drag` の stale クリーンアップを追加し、`move_ended` / `shape_ended` / `handle_drag_ended` / `guide_drag_ended` で対象存在確認と `commit_document_if_changed` を通すよう修正。回帰テスト `stale_shape_drag_clears_on_external_delete_and_skips_noop_commit` を追加）
`crates/ravel-app/src/panels/viewer.rs:850-873`, `:226-252`,
`crates/ravel-app/src/panels/node_editor.rs:2089-2098`
Viewer の stale ジェスチャークリーンアップに `shape_drag` が漏れている。
コンテキストメニューの削除は全削除が失敗してもコミットする。
→ 対象が解決できない場合はコミットをスキップ。`selection_sub` のクリーンアップに `shape_drag` を追加。

---

**LOW-APP-16 | debt | Timeline の壊れやすい panic 箇所**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-13`（#687）。`timeline/paint.rs` の `.expect("builtin layer command")` を `filter_map` へ置換し、`timeline/interaction.rs` の `TrimIn` クランプを `max(0).min(baseline.out_frame.saturating_sub(1) as i64)` にして `out_frame == 0` での panic を防止（`let _ = changed;` は先の分割で解消済み）。回帰テスト `clamped_trim_at_zero_records_no_undo_step_and_zero_out_frame_does_not_panic` を追加）
- `crates/ravel-app/src/panels/timeline.rs:3940` — `.expect("builtin layer command")`。
  現状は安全だが、コマンド配列が `layer_template_key` と乖離するとメニュー展開時に panic。
  `filter_map` にする
- `timeline.rs:1356` — `clamp(0, origin_out-1)` は `out_frame == 0` が起きると panic。
  現在の書き込み側はすべて ≥1 を保つが `Layer::with_time` は 0 を受理する。`min`/`max` を使う
- `timeline.rs:1423` — dead な `let _ = changed;`

---

**LOW-APP-28 | debt | 数を埋め込むロケール文字列に単数形が無く「1 audio streams」と出る**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-15`（#687）。`ravel_i18n::translate_count` / `t_count!` と `*_one` 単数規約を導入し、`assets/locales/en.toml` の全 `{count}` / `{frames}` キーへ `*_one` を追加して `(s)` ハックを一掃。UI・CLI の全呼び出し箇所を切り替え、`every_count_key_follows_singular_plural_convention` 統合テストで規約逸脱を検出するようにした）
`assets/locales/{en,ja}.toml`（`properties.media.audio_streams` /
`kind_sequence` / `duration_frames` ほか `{count}` を持つキー）、
`crates/ravel-ui/src/properties/media_asset.rs`（`probe_fields`）
`ravel_i18n::translate` はキーを引いて `{count}` を置換するだけで、
**複数形の選択機構が無い**。英語では「1 audio streams」「1 frames」のように
出る（日本語は影響なし）。`duration_frames` は以前から同じ形なので、
**新しいキーだけ単数形を足すと規約が 2 つになる**。
→ 判断が要る: (a) `translate` に複数形の選択を足す（ICU MessageFormat 相当か、
`*.one` / `*.other` の 2 キー規約）、(b) 数を含む文言を「Audio streams: 1」の
形に寄せて単数複数の問題を回避する。
**(b) は文言の作り直しだが機構を増やさない**。どちらもロケール全体に効く
判断なので、キー単位で場当たりに直さないこと。
**備考**: #469（`MEDIA-6`）の CodeRabbit レビューで指摘された。

---

**LOW-APP-30 | bug | ノードを動かして元の位置へ戻したドラッグが、z だけを変える undo ステップを残す**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-12`（#687）。`NodeEditorPanel` の `DragMode::MoveNodes` が `NodeMoveOrigin::position` に対する純移動量で判定し、起点へ戻ったら位置と `z` を復元して `moved: false` に戻すよう修正。回帰テスト `roundtrip_node_drag_restores_z_and_leaves_no_undo_step` を追加）
`crates/ravel-app/src/panels/node_editor.rs`（`canvas_mouse_moved` の
`DragMode::MoveNodes` 腕と、マウスアップの `moved: true` ゲート）
`LOW-APP-02` / `UIX-6` で raise は「ドラッグが実際に動いたら」に遅延したが、
`moved` は**そのイベントで位置が変わったか**を `self.graph`（＝直前の
プレビュー）と比べて決めるので、押下点へ戻ってきたフレームでも
`moved: true` になり、しかも `DragMode` の `moved` は sticky。
結果、**外へ出して元へ戻したドラッグはマウスアップで `commit_graph` に入り、
位置は起点と同一で z だけが上がった undo ステップ**が残る
（`cancel_drag` は `NodeMoveOrigin` の位置と z を戻すので、Escape や
ボタン喪失の経路では起きない）。
`LOW-APP-29` と同じ「デルタでは検出できない no-op」で、症状も同じ
（見た目に何も起きない Ctrl+Z が増える）。

**修正方針**: `moved` を「このイベントで変わったか」ではなく
**`NodeMoveOrigin::position` に対する純移動量**で判定し、純移動が 0 の
ときはマウスアップで `commit_graph` せず `NodeMoveOrigin`（位置 + z）へ
戻す（`cancel_drag` と同じ復元）。`LOW-APP-29` の文書比較を入れるなら
そちらでまとめて閉じてもよい。往復のドラッグの回帰テストを併せて追加する。

---

**LOW-APP-29 | bug | フレームデルタでは検出できない no-op ジェスチャが undo ステップを積む（クランプで飽和したトリム）**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-12`（#687）。`DocumentStore::commit_if_changed` と `ProjectState::commit_document_if_changed`（ライブプレビューがベースラインと異なっていた場合は観測者へ通知しつつ undo は積まない）を追加し、Timeline / Viewer のドラッグ終了経路をすべて経由させて、文書変化ゼロの no-op コミットを防止。回帰テスト `clamped_trim_at_zero_records_no_undo_step_and_zero_out_frame_does_not_panic` を追加）
`crates/ravel-app/src/panels/timeline.rs`（`drag_moved` の `TrimIn` / `TrimOut`
の腕、および `GraphTangent` の腕）
`MED-APP-07` / `UIX-6` で、バー・キーフレーム・カーブの各ジェスチャは
**フレームデルタが 0 に戻ったらプレビューを捨てて `changed: false` に戻す**
ようになった。残るのは「**デルタは 0 でないのに文書が変わらない**」形:
- `TrimIn` は `new_in` を `[0, out-1)` にクランプするので、in が既に 0 の
  レイヤーで in 端をさらに左へ引くとデルタは負のまま `new_in == 0` で、
  文書は変わらないのに `changed: true` になる。`TrimOut` の
  `max(in+1)` 側も同じ。
- `GraphTangent` は `delta == Vec2(0,0)` でも `coupling`（Alt の有無で
  Symmetric / Separated）だけが変わりうるので、**デルタ 0 を no-op と
  みなせない**（非対称なキーに Symmetric をデルタ 0 で当てると反対側の
  ハンドルが実際に動く）。逆に「デルタ 0 かつ押下時と同じ coupling」は
  no-op だが、押下時の coupling は記録されていない。
症状は `MED-APP-07` と同じで、`UndoStack::push` は重複排除しないので
見た目に何も起きない Ctrl+Z が増え、200 件上限から実履歴を追い出す。

**修正方針**: デルタ比較を腕ごとに増やすのではなく、**押下時に捕まえた文書と
`drag_ended` 時点の文書を比較する**。`ProjectState::restore_document_snapshot`
が既に「ジェスチャ開始時のスナップショット」の仕組みを持っている
（`CRIT-04` で入った）ので、そのスナップショットを `drag_ended` で
現在の文書と比べ、等しければコミットせずプレビューを捨てるだけでよい。
文書比較 1 箇所でこの種の穴が全部閉じる（クランプ飽和・coupling・
将来の腕）。`Document` の比較は `HIGH-02` の ptr_eq 高速路があるので
ジェスチャ終了時 1 回なら安い。
**注意**: これは `MED-APP-07` の方針（デルタ比較）を越える設計変更なので、
`UIX-6` では実施していない。

---

**LOW-APP-22 | debt | rustdoc の警告が誰にも見られていない（ワークスペース 30 件）**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-21`（#687）。ワークスペース全体の rustdoc 警告 155 件を 0 にし、`mise.toml` に `doc` タスク（`RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`）を追加して `mise run check` と `.github/workflows/ci.yml` の `check` ジョブへ組み込んだ（pre-commit には入れていない））
`mise run check` は fmt / パターン lint / clippy / テストを回すが **`cargo doc` を
回さない**。pre-commit も CI も同じなので、rustdoc の警告は積まれる一方になる。

実測（2026-08-05、`cargo doc --workspace --no-deps`）:

| クレート | 件数 |
|---|---|
| `ravel-app` | 13 |
| `ravel-core` | 9 |
| `ravel-media` | 4 |
| `ravel-nodes` | 2 |
| `ravel-ui` | 2 |
| `ravel-gpu` | 0（`MED-GPU-07` の PR で潰した） |

内訳は 4 種類で、上 2 つが 27 件を占める。**リンク切れ**
（`unresolved link to AppShell` / `NodeProcessor` / `Document` /
`EvalService` など、型名だけ書いて import もパスも無いもの）、
**private 化した項目への public doc からのリンク**、
`write` がマクロと関数で曖昧（`project/atomic_write.rs` に 2 件）、
冗長な明示リンク先（`widgets/param_curve_editor.rs` に 1 件）。
後者は `GPUBK-4`（#291）が façade を閉じたときに 8 件生んでいて、
**誰も気づかないまま main に入った**のがこの issue の直接の動機。

害は「壊れたリンクが出荷される」ことだけでなく、**リファクタで可視性を
変えたときに doc が置き去りになったことを機械的に検出できない**こと。

→ 判断が要る。選択肢は 3 つ:

1. **`cargo doc` を `mise run check` に足す**（`RUSTDOCFLAGS="-D warnings"`）。
   再発は止まるが、**先に 30 件を潰す必要がある**うえ CI 時間が増える
   （ワークスペースの doc ビルドは実測で clippy と同程度）
2. **CI のみに足す**（pre-commit には入れない）。ローカルの往復は増えないが
   落ちるのが遅い
3. **やらない。** 定期的に手で見る

`ravel-gpu` の 0 件は `MED-GPU-07` のついでに潰したもので、他は手つかず。
1 を採るなら残り 30 件の掃除が前提作業になる。**件数が少ないうちに決めた方が
安い**（`ravel-app` が 13 件で最多、パネルが増えるほど伸びる）。

---


**LOW-CORE-04 | bug | `a_load_time_pin_removal_is_logged` が稀に落ちる（機構未特定）**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-10`（#687）・`SWEEP-5-24`（2026-12-25 利用者判断）。`a_load_time_pin_removal_is_logged` の失敗メッセージに `tracing` サブスクライバの `LevelFilter`・`warn_enabled_inside`・スレッド ID・残存ピン/エッジ数を出す診断を追加し、非再現のためこの区切りで閉じた。将来再発した場合は診断ログを添えて再起票する）
`crates/ravel-core/src/composition/mod.rs`（`warnings_from` と
`a_load_time_pin_removal_is_logged`）
`mise run check` の workspace テストで **1 回だけ**、捕まえた警告文が空で落ちた。
その後 `ravel-core --lib` 全体を 6 回、`composition::` を 3 回、
`mise run check` を計 4 回回して再現していない。
機構の候補は潰してある: `sync_subnet_pins` は単一スレッド（`rayon` も
`thread::spawn` も無い）、`warnings_from` は `tracing::subscriber::with_default`
＝スレッドローカルなので並列テストに奪われない、警告に warn-once の
ガードは無い、`ravel-core` のテストは環境変数を触らない。
→ **CI で赤を見たらこの項目に追記する。**再現の筋道が立つまで直せない。
1 回の観測だけで消すには惜しいので記録だけ残す（次に見た人が同じ 20 分を
使わないため）。

---

**LOW-APP-27 | bug | `ui_state.json` に載る UI 状態を変えてもプロジェクトが dirty にならず、保存確認も出ずに失われる**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-16`（2026-12-25 利用者判断）。`ui_state.json` に載る UI 状態の変更はプロジェクトを dirty にせず、明示的な Save（および自動保存）に付随して保存される仕様と確定し、`docs/specifications/data-model.md` の `ui_state.json` 節へ明記した）
`crates/ravel-app/src/project_state.rs:659`（`is_dirty` は `revision != saved_revision` だけを見る）
`ui_state.json` に永続化される状態 — Timeline の BPM グリッド、コンポジションごとの
ループ範囲、Properties で畳んだパラメータグループ（`PGRP-3`）、ノード本体の
パラメータ値表示（`PGRP-5`）— はどれも Global を書くだけで `revision` を
動かさない。したがって:
- 保存済みプロジェクトで畳んだ / トグルしたあと**明示的に Save せずに**
  終了・File ▸ New・File ▸ Open すると、**保存確認が出ない**
- 次に開くと既定値に戻っている（利用者からは「覚えてくれない」に見える）
**永続化そのものは動いている**（明示的に Save → Load で残る）。欠けているのは
「UI 状態も未保存の変更である」という扱い。
→ 判断が要る: (a) UI 状態の変更も dirty にする（`revision` とは別のフラグでも
よい。保存確認の条件に足す）、(b) UI 状態は明示保存の対象外と割り切って
文書にそう書く。**(a) なら「保存しますか」が UI 設定の変更でも出る**ので、
どちらが望ましいかはプロダクトの判断。
**備考**: #468（`PGRP-5`）の独立レビューで指摘された。`PGRP-3` から在る形で、
`bpm_grid` / `loop_ranges` まで遡る。

---


**LOW-UI-04 | bug | Windows の wgpu レンダラが初回サーフェスサイズに 2^31 を要求する（上流）**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-04`（#688）。原因は `gpui_windows/src/window.rs` の `CreateWindowExW` が `WM_NCCREATE` へ渡す `CW_USEDEFAULT`（`-2^31`）がそのまま `WgpuSurfaceConfig.size` に渡り `u32` キャストで `2147483648` になっていたこと。`narusenia/gpui-ce-ravel` の `50686be0` で `WindowsWindowState::new` の `CW_USEDEFAULT` / 負サイズを 0 へ正規化し、`WgpuRenderer::{new,update_drawable_size}` も `DevicePixels` を `.max(0) as u32` で防御したうえでピンを更新（Windows CI ビルド・テスト緑。Windows 実機 GPU での起動ログ目視は手元が macOS のため未実施））
gpui-ce フォーク `gpui_wgpu/src/wgpu_renderer.rs`（Ravel 側にコードは無い）
`ZC-7` の実機確認（PR #390）で、ウィンドウ生成のたびに次が出る:
`Requested surface size (2147483648, 2147483648) exceeds maximum texture dimension 16384.`
`2147483648` は 2^31 ちょうどで、実サイズではなく**未初期化ないし
プレースホルダの値**が伝わっている。レンダラが 16384 にクランプするため
描画は正常で、実害は確認されていない（実機でテキスト・パネル・Viewer とも
問題なし）。**Windows で `gpui_platform` の `wgpu` feature を有効にした
場合のみ**現れる（macOS の Metal レンダラ、Linux の既定経路では出ない）。
→ フォーク側の問題なので上流 gpui-ce に投げるのが筋。クランプが効いている
うちは実害が無いため優先度は低いが、**ウィンドウサイズ計算の初期化順序に
本当のバグがあるなら他の症状も出る**ので、`ZC-7` ステップ 2 で Windows を
触るときに一度追うこと。

---

**LOW-APP-23 | debt | スプラッシュを閉じた直後に gpui が毎起動 1 回 `window not found` を ERROR で出す**
（**解決済み**: `OVERHAUL-4-05` / `SWEEP-5-04`（#688）。`narusenia/gpui-ce-ravel` の `50686be0`（`gpui/src/window.rs`）で `Window` に削除ガード `WindowRemovedGuard`（`Arc<AtomicBool>`）を導入し、`remove_window()`・`on_close`・`Drop` 後に届くプラットフォームコールバックおよび `on_appearance_changed` の遅延タスクが `handle.update(...).log_err()` を呼ばず静かに抜けるよう修正。macOS 実機で `ravel` 起動ログを確認し、スプラッシュ終了後の `window not found` が 0 件になったことを確認済み）
`crates/ravel-app/src/splash.rs`（`dismiss`）、fork の
`gpui/src/window.rs`（`on_resize` / `on_moved` / `on_appearance_changed` の
`handle.update(...).log_err()`）

スプラッシュを閉じた直後、gpui 側のプラットフォームコールバックが**既に削除
済みのウィンドウ**を更新しようとして `ERROR gpui::window: window not found` を
1 行吐く。`remove_window()` は `removed` フラグを立てるだけで、コールバックの
後続処理は正常に終わるので**動作には影響しない**。

`cx.defer` で囲んでも消えない（コールバックはプラットフォーム側の都合で
発火するので、アプリ側に発火順を決める手がない）。既存の分離ウィンドウの
close 経路（`window_host::close`）も同じ形なので、**元からある挙動が
起動時に毎回到達可能になった**もの。

→ ERROR レベルなので**毎起動ログが 1 行汚れる**。直すなら fork 側で
`log_err()` を「削除済みウィンドウなら黙る」形にする（`removed` フラグは
既にあるので条件は書ける）。アプリ側では塞げない。

---
