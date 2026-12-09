# M11: 座標系統一・3D 再設計・Viewport / Field / Timeline 体験刷新

状態: 計画済み（M10 完了後に着手）。

完了条件: 表の全行が ✅ か ❌ になること。各単位の設計・完了条件は [`3d-viewport-timeline-overhaul.md`](3d-viewport-timeline-overhaul.md) が正。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`3d-viewport-timeline-overhaul.md`](3d-viewport-timeline-overhaul.md)（2026-12-10 のコード調査と設計合意に基づく、中央原点 Y-up 統一・3D パイプライン刷新・Field/Viewer/Timeline 視認性刷新・NodeEditor ワイヤーグラデーション・Wrangle の実装計画）

## 単位

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| UX3D-01 | Ravel 全体の座標系を中央原点・Y-up 右手系（`+X` 右 / `+Y` 上 / `+Z` 手前）へ統一（`.ravprj` 移行含む） | REQ-CORE-001, REQ-3D-001 | OVERHAUL-4-05 | ⬜ | — |
| UX3D-02 | `net.out`・途中ノード Viewer プレビューの暗黙デフォルト描画（`Geometry` / `Scene` 直結対応） | REQ-LAYER-001, REQ-3D-001 | UX3D-01 | ⬜ | — |
| UX3D-03 | 3D ノード設計刷新（`scene.merge` 可変長化・`scene.render` 簡素化とカメラ選択・`scene.camera` `roll`/`up`・`Scene::flatten` 階層変換・`geometry.extrude`） | REQ-3D-001, REQ-3D-003 | UX3D-01 | ⬜ | — |
| UX3D-04 | 3D レンダリング品質刷新（4x MSAA・`scene.material` 実用 PBR/Flat/Matcap/Wireframe・テクスチャ開通・既定スタジオライト・`mesh.import` UV/マテリアル保持） | REQ-3D-001, REQ-GPU-001 | UX3D-03 | ⬜ | — |
| UX3D-05 | Viewer の 3D インタラクティブビューモード（Active Camera / Perspective / Top / Front / Right 切替・オービット/パン/ドリー・グリッド/XYZ 軸・3D ギズモ・カメラ/ライト表示） | REQ-UI-001, REQ-3D-001 | UX3D-04 | ⬜ | — |
| UX3D-06 | FieldOverlay 視認性・UX 刷新（型別 Auto・Vector 矢じり＋95% 正規化＋色強度・Color 直接描画・Viridis/Coolwarm＋凡例＆プローブ値・ピン留め・`field.apply` target 補完） | REQ-UI-001, REQ-MOGRAPH-001 | OVERHAUL-4-04 | ⬜ | — |
| UX3D-07 | Viewer 視認性刷新（キャンバス境界枠・Fit 余白・HUD 暗色ピル・ダークチェッカーボード・適応グリッド/SafeArea/ルーラー数値・ツールバー整理） | REQ-UI-001 | OVERHAUL-4-04 | ⬜ | — |
| UX3D-08 | Timeline & カーブエディタ視認性刷新（ルーラー上プレイヘッドキャップ＆色分離・高コントラスト種別バー＋ラベルクリップ・階層背景＆要約ドット・キーフレーム形状差・デュレーション外暗転・カーブ高さ潰れ修正＋RGB 軸色） | REQ-UI-001 | OVERHAUL-4-04 | ⬜ | — |
| UX3D-09 | NodeEditor ワイヤーグラデーション（ポート型・方向可視化）と `geometry.wrangle` ノード導入 | REQ-UI-001, REQ-CODE-001 | OVERHAUL-4-04 | ⬜ | — |
| UX3D-10 | 3D 拡張レンダリング（シャドウマップ・IBL 環境マップ・法線/ラフネスマップ・SSAO・被写界深度） | REQ-3D-001, REQ-GPU-001 | UX3D-05 | ⬜ | — |
