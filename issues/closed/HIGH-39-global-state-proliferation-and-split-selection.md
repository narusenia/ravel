# [HIGH-39] 39 個の GPUI `Global` 乱立と選択状態の 5 分割が手動同期チェーンと二重通知を生んでいる

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | arch / data |
| 領域 | ravel-app / panels, globals |
| 該当 | `crates/ravel-app/src/panels/mod.rs` (1,708 LOC, 19 Globals), `crates/ravel-app/src/workspace.rs:222`, `crates/ravel-app/src/panels/properties.rs:2330-2338` |

## 現状

### 1. ワークスペース全体で 39 個の `impl Global` がサービスロケータ兼イベントバス化している

- `ravel-app` に 37 個、`ravel-widgets` に 2 個、計 **39 個の `impl Global`** が存在する（うち **19 個が `crates/ravel-app/src/panels/mod.rs`** に集中）。
- `crates/ravel-app/src` 全体で `set_global` が **200 箇所**、`global` / `try_global` が **210 箇所**、`observe_global` が **34 箇所**に散在している。
- 7 個の Global は `WeakEntity` のシングルトンラッパー（`MainWorkspace`, `ProjectStateHandle`, `PlaybackControllerHandle`, `AudioServiceHandle`, `RenderServiceHandle`, `TimelinePanelHandle`, `NodeEditorHandle`）。
- 特に `TimelinePanelHandle` と `NodeEditorHandle`（`panels/mod.rs:115-132, 1301-1310`）は複数ペインを開ける設計に対して「最後に生成/フォーカスされた 1 個」で上書きされるグローバルハンドルであり、マルチインスタンス時に暗黙の結合を生む。

### 2. 選択・コンテキスト状態が 5 つの独立 Global に分裂している

`ActiveComposition`（`panels/mod.rs:463`）、`LayerSelection`（`:481`）、`CanvasSelection`（`:275`）、`MediaSelection`（`:335`）、`SelectedPropertiesTarget`（`:193`）が互いに独立した Global として更新されるため:

- 更新順と整合性を保つための手動ガード関数（`publish_node_properties_target` `:294-320`、`drop_stale_layer_properties_target`、`set_active_composition` での `LayerSelection` リセット `:458`）が必須になっている。
- ノードパラメータの 1 回のドラッグで `SelectedPropertiesTarget` と `ProjectState` の**二重通知**が走るため（`properties.rs:2330-2338`）、全パネルが `MirrorEpoch` と `VisiblePanels`（`panels/mod.rs:87, 1403`）を手動チェックして過剰再構築を抑える対症療法になっている。
- 主要パネルは同期維持だけで **6〜12 本の `Subscription`**（Viewer 7、Properties 6、NodeEditor 10、Timeline 12）を抱えている。

## 影響

- 「誰がいつどの Global を書き換えるか」が型システムから見えず、新機能やパネル追加のたびに予期しない通知連鎖・選択不整合を踏みやすい。
- 複数ウィンドウ・複数同一パネル（2 つの Timeline / 2 つの NodeEditor）での挙動が脆い。

## 修正方針

1. 5 つの選択・アクティブコンテキスト Global を 1 つの `SelectionState`（単一 `Entity` または単一 `Global`）に統合し、コンポジション切替・レイヤー選択・ノード選択・プロパティ対象決定をアトミックな状態遷移メソッドとして表現する。
2. パネル固有のシングルトンハンドル（`TimelinePanelHandle`, `NodeEditorHandle`）を廃止し、フォーカス経路・ドックレイアウト経由の明示的ルーティングに統一する。
3. サービスロケータ用 Global の数を絞り、依存する `Entity` ハンドルは生成時の引数（DI）で渡す方針へ寄せる。

**解決済み**（`OVERHAUL-3-01` / `SWEEP-3-08`〜`3-10`, PR #679）: 5 つの選択系 Global（`ActiveComposition` / `LayerSelection` / `CanvasSelection` / `MediaSelection` / `SelectedPropertiesTarget`）を単一のアトミック Global `SelectionState`（スライス別 revision 付き、`crates/ravel-app/src/panels/selection.rs`）へ統合し、同一値の再発行を無通知化してノードパラメータドラッグ時の二重通知を解消した。あわせてシングルトンハンドル `TimelinePanelHandle` と `NodeEditorHandle` を廃止し、`TimelineGpuiPanel` は `PlaybackPosition` 購読、`PropertiesGpuiPanel` は `node_ops` による `ProjectState` 直接編集、`Outliner` からのナビゲーションは `FocusedPanelGlobal` のフォーカス履歴ルーティングへ移行した（ワークスペース全体の `impl Global` は 37 → 31）。
