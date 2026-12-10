# [HIGH-46] `PropertiesGpuiPanel::render` が毎レンダーで全セクションと 12 種以上のウィジェット配列をディープクローンしている

> **解決済み**: `OVERHAUL-4-03` / `SWEEP-2-20`（#684）。`PortWidgets` / `ExposedWidgets` と `render` 内の `sections`・12 種以上のウィジェット配列のディープクローンを撤去し、`&self` 借用のままセクション要素を構築してから `accordion.item(...)` へ渡す形に整理した。さらに `PropertiesRenderMeta` を導入し、再生中のフレーム移動では `key_states` を in-place 更新のみ行い、構造メタデータ（`port_states` / `exposed_states` / `param_group_keys`）は `DocumentState::revision` 変化またはターゲット切替時だけ再構築する（`playback_refresh_updates_key_states_in_place_without_rebuilding_structural_meta`、定常 `render` アロケーション 3,054 → 1,636、`properties_steady_state_render_allocations_are_bounded` で固定）。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / ui |
| 領域 | ravel-app / panels/properties |
| 該当 | `crates/ravel-app/src/panels/properties.rs:5162-5260, 5299-5340` |

## 現状

`PropertiesGpuiPanel` はウィジェットエンティティの再生成自体は `needs_rebuild` でゲートしているものの、実際の **`render()` メソッド本体が毎回の描画で大量のクローンとヒープ確保を行っている**（`crates/ravel-app/src/panels/properties.rs:5162-5340`）:

- `self.sections.clone()` — 全セクション・全フィールド・ラベル文字列を丸ごとディープクローン
- 12 本以上の `Vec<(String, Entity<...>)>`（`scrubs`, `strings`, `selects`, `colors`, `curves`, `ramps`, `expressions` 等）を毎回新規確保し、すべてのキー文字列をクローン
- `expanded_rows`, `expressions`, `expression_drafts` をクローン
- `key_states: HashMap<String, bool>`（`:5299-5340`）を毎レンダーでゼロから再構築

アニメーション付きレイヤー/ノードを選択した状態での再生中やスライダースクラブ中は、毎フレーム `render()` が走るためこれらの確保・クローンが 60 FPS で繰り返される。

## 影響

- パラメータ数が多いノード（シェイプ、3D、パーティクル、テキスト等）を選択した状態での再生・スクラブ時に UI スレッドのフレームタイムとアロケータ負荷を押し上げる。
- `HIGH-38`（`PropertiesGpuiPanel` の 45 フィールド巨大化）と根が同じで、状態を `Arc` 共有や小コンポーネントへ分けていないためにクロージャ取り込み用の大量クローンが発生している。

## 修正方針

1. `sections` やウィジェットバインディング一覧を `Arc` / `Rc` でラップして `render()` 時のクローンを `O(1)` 参照カウント増減にする（変更時のみ差し替え）。
2. `key_states` は `sync` / フレーム変更時だけ差分更新し、`render()` 内の毎フレーム `HashMap` 再構築を廃止する。
3. セクション・行単位で小さな `RenderOnce` コンポーネントまたは借用ベース描画へ整理し、不要な `String` キーの複製をなくす。
