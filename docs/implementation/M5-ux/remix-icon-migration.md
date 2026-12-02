# Remix Icon 移行計画

単位の状態と依存は [`README.md`](README.md) の表だけで管理する。

## 問題

`assets/icons/` の 95 個の SVG は、ほぼ全部が Lucide の vendoring
（`crates/ravel-app/src/assets.rs` の `RavelIcon`）。Lucide は数が限られ、
映像・モーショングラフィックス固有の概念（補間の種類、ジオメトリのオーバーレイ、
パネルの種類など）に合うアイコンが無く、近い別物で代用している箇所がある。

[Remix Icon](https://github.com/Remix-Design/RemixIcon) は数が多く、
line / fill の対を持つ。1 個ずつ見直して、より合うものへ置き換える。

## 目標

- `RavelIcon` の全 variant と、ノードカテゴリ / パネルのアイコンが Remix Icon になる
- 機械的な名前の写像ではなく、**意味で選び直す**
- 対の状態（`Diamond` / `DiamondFilled`、`Circle` / `CircleDot`、再生 / 一時停止）は
  Remix の line / fill の対で表せるなら揃える
- Remix に無い概念だけ、プロジェクト独自のグリフとして残す
- `ui-design-impl` skill の vendoring 手順が Remix 前提になり、以後の追加も Remix から取る

## やらないこと

- アイコンのサイズ・色・配置の見直し（`HIGH-47` の 4 ボタンのガターは M9 側）
- `RavelIcon` の variant 名と呼び出し側の変更。差し替えは SVG ファイルの中身と
  `icon_path` の写像に閉じる

## 単位

### ICON-1 対応表

`assets/icons/` の全 SVG と、Ravel の画面に出る gpui-component 側のアイコン
（シェブロン、チェックなど。`RavelAssets` が同じパスで上書きできる）を並べ、
用途・現行 Lucide 名・Remix の候補（1〜3 個）・推奨を表にする。表はこの計画書に
追記する。

完了条件:

- `assets/icons/` の全ファイルが表に載っている
- line / fill の使い分け規則が 1 段落で書かれている
- Remix に無く独自グリフで残すものが列挙されている
- gpui-component 側のアイコンを上書きするかどうかが決まっている
- Remix Icon の現行ライセンスを確認し、同梱と表記の方法が書かれている
- **推奨を利用者が確認している**（見直しが目的なので、表の承認をもって ICON-2 へ進む）

結果は下の「対応表」節。

### ICON-2 置き換え

ICON-1 の表どおりに SVG を差し替える。

完了条件:

- `assets/icons/` に Lucide 由来の SVG が残っていない
- 対応表の「独自」の行が、その列の形・指示どおりに描かれている
- `assets/icons/LICENSE` が Remix Icon License v1.0 になり、独自グリフは
  リポジトリと同じ Apache-2.0 OR MIT であることが書かれている
- `assets.rs` のモジュール文書、`ui-design-impl` skill（`.agents/` と `.claude/` の両方）の
  vendoring 手順、`docs/` と `docs/requirements/REQ-UI.md` の Lucide への言及が更新されている
- 埋め込み検査のテスト（`every_panel_icon_is_embedded` など）が通る
- `examples/gallery` と実機で、明暗両パレットのスクリーンショットを PR に貼っている

## 対応表

ICON-1 の結果。全候補を描画して見比べ、利用者が選んだ（2026-12-02）。

### 決めたこと

- **版**: Remix Icon 4.9.1（npm `remixicon`）。ライセンスは 4.9.0 から
  Remix Icon License v1.0。アプリへの組み込みは許可されていて、禁止されているのは
  アイコン単体の販売・競合アイコンセットの作成・ロゴとしての使用だけ。
  `assets/icons/` はリポジトリの Apache-2.0 OR MIT ではなくこのライセンスの下に置く（§9）
- **line / fill**: 既定は `-line`。fill は状態トグルの「オン」側
  （`CircleFilled`・`SquareFilled`・`DiamondFilled`）だけ。`-mini` / `-large` の
  縮小・拡大版は使わない（並べると大きさが揃わない）
- **用途ごとに選ぶ**: 1 つの SVG を複数の用途で使い回していたこと
  （`spline` 8 用途、`circle-dot` 6 用途）が合わない主因だったので、用途単位で選び直した。
  同じ概念の用途（Vec2 の定数・構築・合成など）は同じアイコンにする
- **独自グリフ**: 合う Remix アイコンが無い用途は、Remix の作り（24 グリッド、
  線幅 2 相当の塗りの輪郭、角の処理）に合わせて描く。Lucide をそのまま混ぜない
  （線端と角が揃わない）。表の「独自の形・指示」列が描く形
- **gpui-component 側**: `UiIcon` とウィジェット内部が使うパス
  （`icons/chevron-down.svg` など）に Remix の SVG を同名で置き、
  `RavelAssets` の先勝ちで上書きする。表に無い内部アイコンは ICON-2 で洗い出す

#### パネル

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `Outliner` | `list-tree` | `node-tree` |  |
| `NodeGraph` | `workflow` | `flow-chart` |  |
| `Timeline` | `layers` | `stack-line` |  |
| `Viewer` | `monitor-play` | `slideshow-3-line` |  |
| `Dopesheet` | `diamond` | **独自** | キーフレームの菱形（Diamond と同じ形） |
| `Properties` | `sliders-horizontal` | `equalizer-3-line` |  |
| `MediaBin` | `clapperboard` | `folder-video-line` |  |
| `CurveEditor` | `spline` | **独自** | 指示: もっとeaseInOutCubicっぽく |
| `Waveform` | `audio-waveform` | `voiceprint-line` |  |
| `Vectorscope` | `radar` | `focus-3-line` |  |
| `Histogram` | `chart-column` | `bar-chart-line` |  |
| `Parade` | `chart-bar-big` | `bar-chart-grouped-line` |  |
| `TextEditor` | `type` | `text` |  |
| `ShaderEditor` | `braces` | `code-s-slash-line` |  |
| `LuaConsole` | `terminal` | `terminal-box-line` |  |
| `RenderQueue` | `list-video` | `movie-2-line` |  |
| `AttributeSpreadsheet` | `table-properties` | `table-line` |  |

#### Viewer ツールバー

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `ZoomFit` | `maximize` | `fullscreen-line` |  |
| `ZoomActualSize` | `square-square` | `aspect-ratio-line` |  |
| `GridOverlay` | `grid-3x3` | `grid-line` |  |
| `SafeAreas` | `frame` | `artboard-2-line` |  |
| `Rulers` | `ruler` | `ruler-line` |  |
| `GeometryBounds` | `square-square` | `shape-line` |  |
| `GeometryPoints` | `circle-dot` | `record-circle-line` |  |
| `GeometryPaths` | `spline` | **独自** | 指示: LucideのSplineっぽいの |
| `GeometryAttributes` | `tag` | `price-tag-3-line` |  |
| `FieldOverlay` | `waves` | `windy-line` |  |

#### 再生操作

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `SkipBack` | `skip-back` | `rewind-start-line` |  |
| `StepBack` | `step-back` | `skip-back-line` |  |
| `Play` | `play` | `play-line` |  |
| `Pause` | `pause` | `pause-line` |  |
| `Stop` | `square` | `stop-line` |  |
| `StepForward` | `step-forward` | `skip-forward-line` |  |
| `SkipForward` | `skip-forward` | `forward-end-line` |  |
| `TimelineFit` | `maximize-2` | `expand-horizontal-line` |  |
| `TimelineBars` | `chart-no-axes-gantt` | **独自** | 指示: align-item-leftをもとに少し差をつけて |

#### カーブ・ノードエディタのツールバー

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `InterpolationBezier` | `interpolation-bezier` | **独自** | 現行の独自グリフを Remix の線幅で描き直す; 指示: もっとQuintっぽく |
| `InterpolationLinear` | `interpolation-linear` | **独自** | 現行の独自グリフを Remix の線幅で描き直す |
| `InterpolationStep` | `interpolation-step` | **独自** | 現行の独自グリフを Remix の線幅で描き直す |
| `FlowHorizontal` | `arrow-right-left` | `arrow-left-right-line` |  |
| `FlowVertical` | `arrow-down-up` | `arrow-up-down-line` |  |
| `AlignNodes` | `align-horizontal-distribute-center` | `align-item-horizontal-center-line` |  |
| `ParamValues` | `table-properties` | `list-view` |  |

#### 状態トグル

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `Diamond` | `diamond` | **独自** | キーフレームの菱形・輪郭 |
| `DiamondFilled` | `diamond-filled` | **独自** | キーフレームの菱形・塗り |
| `Circle` | `circle` | `circle-line` |  |
| `CircleDot` | `circle-dot` | `record-circle-line` |  |
| `CircleFilled` | `circle-filled` | `circle-fill` |  |
| `Square` | `square` | `square-line` |  |
| `SquareFilled` | `square-filled` | `square-fill` |  |

#### ツール

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `ToolSelect` | `mouse-pointer` | `cursor-line` |  |
| `ToolPen` | `pen-tool` | `pen-nib-line` |  |
| `ToolRect` | `square` | `rectangle-line` |  |
| `ToolEllipse` | `circle` | `circle-line` |  |
| `ToolHand` | `hand` | `hand` |  |
| `ToolZoom` | `zoom-in` | `zoom-in-line` |  |
| `MediaStill` | `image` | `image-line` |  |
| `AlwaysOnTop` | `pin` | `pushpin-2-line` |  |

#### ノード: 定数・入出力

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeConstant` | `equal` | `equal-line` |  |
| `NodeConstantColor` | `palette` | `palette-line` |  |
| `NodeConstantVec2` | `move` | **独自** | 点 2 つ（Vec4 の apps-2 と同じ並びで 2 個） |
| `NodeConstantVec3` | `axis-3d` | **独自** | 点 3 つ（同上で 3 個） |
| `NodeConstantVec4` | `boxes` | `apps-2-line` |  |
| `NodeMedia` | `film` | `film-line` |  |
| `NodeLayerRef` | `layers` | **独自** | 重なった層に参照の矢印（Lucide layers を下敷き） |
| `NodeLayerInfo` | `table-properties` | **独自** | 重なった層に i（情報ノード共通の i を添える） |
| `NodeCompInfo` | `frame` | **独自** | コンポの枠に i（情報ノード共通の i を添える） |
| `NodeSubnet` | `network` | `instance-line` |  |
| `NodeMerge` | `merge` | `git-merge-line` |  |

#### ノード: 数学・ベクトル

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeMathScalar` | `calculator` | `calculator-line` |  |
| `NodeMathRemap` | `arrow-right-left` | **独自** | 2 本の範囲バーを矢印でつなぐ（入力範囲 → 出力範囲） |
| `NodeMathCurve` | `spline` | **独自** | CurveEditor と同じ曲線 |
| `NodeVectorConstructVec2` | `move` | **独自** | 点 2 つ |
| `NodeVectorConstructVec3` | `axis-3d` | **独自** | 点 3 つ |
| `NodeVectorConstructVec4` | `boxes` | `apps-2-line` |  |
| `NodeVectorSplit` | `route` | `git-fork-line` |  |
| `NodeVectorSwizzle` | `replace` | `shuffle-line` |  |
| `NodeVectorLength` | `sigma` | `expand-width-line` |  |
| `NodeVectorNormalize` | `circle-dashed` | **独自** | 指示: ちゃんとNormalizeっぽいアイコンで |
| `NodeVectorDot` | `circle-dot` | `record-circle-line` |  |
| `NodeVectorCross` | `orbit` | `close-line` |  |

#### ノード: ジオメトリ

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeGeometryTransform` | `move-3d` | `drag-move-line` |  |
| `NodeGeometryMerge` | `combine` | **独自** | 指示: Lucideのcombineっぽく |
| `NodeGeometryConnect` | `network` | `share-line` |  |
| `NodeGeometrySort` | `arrow-down-up` | `sort-asc` |  |
| `NodeGeometryGroupIndex` | `hash` | `hashtag` |  |
| `NodeGeometryRepeat` | `layers` | `file-copy-line` |  |
| `NodeGeometryDistribute` | `align-horizontal-distribute-center` | **独自** | 等間隔に並んだ縦棒と両端の線（Lucide distribute の形） |
| `NodeGeometryBend` | `spline` | `arrow-turn-forward-line` |  |
| `NodeGeometryTwist` | `orbit` | `clockwise-line` |  |
| `NodeGeometryTaper` | `maximize-2` | **独自** | 指示: Triangleの向きを変えよりTaperっぽく |
| `NodeGeometryBlast` | `eraser` | **独自** | 指示: Blastっぽいアイコンをちゃんと作る |
| `NodeGeometryResample` | `waypoints` | **独自** | 指示: waypointsっぽく |
| `NodeGeometryMeasure` | `ruler` | `ruler-2-line` |  |
| `NodeGeometrySwitch` | `arrow-right-left` | `toggle-line` |  |
| `NodeGeometryNull` | `circle-dashed` | `indeterminate-circle-line` |  |
| `NodeGeometryIterate` | `repeat` | `loop-right-line` |  |
| `NodeGeometryFromImage` | `image` | `landscape-line` |  |

#### ノード: メッシュ・シーン

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeMeshBox` | `boxes` | `box-3-line` |  |
| `NodeMeshSphere` | `circle-dot` | **独自** | 赤道の楕円を持つ球 |
| `NodeMeshCylinder` | `layers` | **独自** | 指示: ちゃんとcylinder。database-2が近い |
| `NodeMeshPlane` | `square-square` | **独自** | 斜めから見た平面（平行四辺形） |
| `NodeMeshImport` | `boxes` | `import-line` |  |
| `NodeSceneAdd` | `box` | **独自** | 指示: boxの右上に+ |
| `NodeSceneMerge` | `group` | **独自** | 指示: boxが合わさってる感じで |
| `NodeSceneCamera` | `video` | `vidicon-line` |  |
| `NodeSceneLight` | `lightbulb` | `lightbulb-line` |  |
| `NodeSceneRender` | `clapperboard` | `clapperboard-line` |  |

#### ノード: 画像・色

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeBlur` | `droplet` | `drop-line` |  |
| `NodeTransform` | `scaling` | `drag-move-2-line` |  |
| `NodeColorCorrect` | `contrast` | `contrast-2-line` |  |
| `NodeCompSolid` | `square-filled` | `square-fill` |  |
| `NodeCompFill` | `replace` | `paint-line` |  |
| `NodeCompTint` | `palette` | `palette-line` |  |
| `NodeCompAlpha` | `blend` | **独自** | 指示: Lucideを参考に |
| `NodeCompBrightnessContrast` | `sliders-horizontal` | `contrast-line` |  |
| `NodeCompHueSaturation` | `palette` | `color-filter-line` |  |
| `NodeCompLevels` | `chart-column` | `bar-chart-line` |  |
| `NodeCompCurves` | `spline` | **独自** | CurveEditor と同じ曲線 |
| `NodeCompLiftGammaGain` | `circle-dot` | `equalizer-line` |  |
| `NodeCompHslCurves` | `activity` | `pulse-line` |  |
| `NodeCompDirectionalBlur` | `arrow-right-left` | **独自** | 1 方向に流れる残像の線 |
| `NodeCompRadialBlur` | `orbit` | `loader-line` |  |
| `NodeCompSharpen` | `sparkles` | **独自** | 輪郭が立った菱形（中心から外へ尖る） |
| `NodeCompWarp` | `waypoints` | **独自** | 歪んだ格子 |
| `NodeCompLensDistortion` | `target` | `camera-lens-line` |  |
| `NodeCompRipple` | `waves` | **独自** | 波線 3 本（Lucide waves の形） |
| `NodeCompMirror` | `combine` | `flip-horizontal-line` |  |
| `NodeCompTile` | `grid-3x3` | `layout-grid-line` |  |
| `NodeCompMask` | `shapes` | `crop-line` |  |
| `NodeCompKey` | `eraser` | `filter-line` |  |
| `NodeCompTimeRemap` | `clock` | `speed-line` |  |
| `NodeCompFreezeFrame` | `pause` | `snowflake-line` |  |
| `NodeCompFrameBlend` | `film` | `film-line` |  |
| `NodeCompGradient` | `contrast` | **独自** | 濃→淡に並ぶ縞の四角 |
| `NodeCompNoise` | `audio-waveform` | **独自** | 不規則な粒の四角 |
| `NodeCompFractal` | `hexagon` | **独自** | 自己相似の三角形（シェルピンスキー風） |
| `NodeCompCheckerboard` | `square-square` | **独自** | 市松模様の四角 |
| `NodeCompGlow` | `sparkles` | `sparkling-line` |  |
| `NodeCompDropShadow` | `droplet` | `shadow-line` |  |
| `NodeCompStroke` | `paintbrush` | `brush-line` |  |
| `NodeCompEmboss` | `diamond` | `contrast-drop-line` |  |
| `NodeRasterize` | `image-down` | `image-download-line` |  |

#### ノード: シェイプ・配置・パーティクル

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeShapeRect` | `square` | `rectangle-line` |  |
| `NodeShapeEllipse` | `circle` | `circle-line` |  |
| `NodeShapePolygon` | `hexagon` | `pentagon-line` |  |
| `NodeShapeStar` | `star` | `star-line` |  |
| `NodeShapeLine` | `interpolation-linear` | **独自** | 端点 2 つを持つ直線（InterpolationLinear の線だけ） |
| `NodeShapeGrid` | `grid-3x3` | `grid-line` |  |
| `NodeShapeCustomPath` | `pen-tool` | `pen-nib-line` |  |
| `NodeScatterGrid` | `grid-3x3` | `grid-line` |  |
| `NodeScatterCircular` | `circle-dashed` | **独自** | 円周上に並んだ点 |
| `NodeScatterPathArray` | `waypoints` | `route-line` |  |
| `NodeScatterScatter` | `sparkles` | `bubble-chart-line` |  |
| `NodeScatterPoints` | `circle-dot` | `git-commit-line` |  |
| `NodeParticleSimulate` | `wind` | **独自** | 軌跡の尾を引く粒 |

#### ノード: 属性・スタイル

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeAttributeSet` | `tag` | `price-tag-3-line` |  |
| `NodeAttributeDelete` | `eraser` | `eraser-line` |  |
| `NodeAttributePromote` | `chevrons-up` | `arrow-up-double-line` |  |
| `NodeAttributeTransfer` | `replace` | **独自** | 指示: Lucideの方がイメージに近い |
| `NodeAttributePathSample` | `route` | **独自** | 曲線上に等間隔の点（Resample の点を 1 点強調） |
| `NodeAttributeCurveU` | `interpolation-bezier` | **独自** | 曲線上の 1 点に印（CurveEditor の曲線 + 点） |
| `NodeStyleFill` | `paintbrush` | `paint-line` |  |
| `NodeStyleStroke` | `pen-tool` | `mark-pen-line` |  |
| `NodeStyleDash` | `circle-dashed` | `separator` |  |

#### ノード: フィールド

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeFieldNoise` | `waves` | **独自** | NodeCompNoise と同じ |
| `NodeFieldDirectionTo` | `target` | `navigation-line` |  |
| `NodeFieldCurlNoise` | `orbit` | **独自** | 渦を巻く流線 |
| `NodeFieldGradient` | `spline` | **独自** | NodeCompGradient と同じ |
| `NodeFieldRadial` | `radar` | `focus-2-line` |  |
| `NodeFieldFalloff` | `target` | **独自** | 中心から外へ薄くなる同心円 |
| `NodeFieldCurveRemap` | `spline` | **独自** | CurveEditor と同じ曲線 |
| `NodeFieldRamp` | `palette` | **独自** | NodeCompGradient と同じ |
| `NodeFieldExpression` | `sigma` | `formula` |  |
| `Expression` | `sigma` | `formula` |  |
| `NodeFieldAdd` | `plus` | `add-line` |  |
| `NodeFieldMultiply` | `x` | `close-line` |  |
| `NodeFieldMax` | `arrow-up-to-line` | `skip-up-line` |  |
| `NodeFieldBlend` | `blend` | `contrast-line` |  |
| `NodeFieldLength` | `sigma` | `expand-width-line` |  |
| `NodeFieldAngle` | `radar` | `compasses-2-line` |  |
| `NodeFieldComponent` | `route` | `git-fork-line` |  |
| `NodeFieldComposeVec2` | `move` | **独自** | 点 2 つ |
| `NodeFieldComposeVec3` | `axis-3d` | **独自** | 点 3 つ |
| `NodeFieldComposeVec4` | `boxes` | `apps-2-line` |  |
| `NodeFieldAttribute` | `hash` | `price-tag-3-line` |  |
| `NodeFieldTime` | `clock` | `timer-line` |  |
| `NodeFieldConstant` | `equal` | `equal-line` |  |
| `NodeFieldApply` | `paintbrush` | **独自** | 点群にフィールドをかける矢印（フィールドの波 → 点） |

#### ノード: テキスト

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `NodeTextFont` | `type` | `font-size` |  |
| `NodeTextLayout` | `align-left` | `align-left` |  |
| `NodeTextToPath` | `spline` | **独自** | T の輪郭が曲線になる（T + 制御点） |
| `NodeTextOnPath` | `route` | `route-line` |  |

#### カテゴリの既定

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `CategoryGeometry` | `shapes` | `shapes-line` |  |
| `CategoryScene` | `orbit` | `box-3-line` |  |
| `CategoryField` | `activity` | `windy-line` |  |
| `CategoryImage` | `image` | `image-line` |  |
| `CategoryColor` | `palette` | `color-filter-line` |  |
| `CategoryTime` | `clock` | `time-line` |  |
| `CategoryUtility` | `wrench` | `wrench-line` |  |

#### gpui-component 側（UiIcon とウィジェット内部）

| 用途 | 現行（Lucide） | Remix 4.9.1 | 独自の形・指示 |
|---|---|---|---|
| `UiIcon::Check` | `check（gpui-component）` | `check-line` |  |
| `UiIcon::ChevronDown` | `chevron-down（gpui-component）` | `arrow-down-s-line` |  |
| `UiIcon::ChevronLeft` | `chevron-left（gpui-component）` | `arrow-left-s-line` |  |
| `UiIcon::ChevronRight` | `chevron-right（gpui-component）` | `arrow-right-s-line` |  |
| `UiIcon::ChevronUp` | `chevron-up（gpui-component）` | `arrow-up-s-line` |  |
| `UiIcon::Copy` | `copy（gpui-component）` | `file-copy-line` |  |
| `UiIcon::Delete` | `delete（gpui-component）` | `delete-bin-line` |  |
| `UiIcon::Ellipsis` | `ellipsis（gpui-component）` | `more-line` |  |
| `UiIcon::ExternalLink` | `external-link（gpui-component）` | `external-link-line` |  |
| `UiIcon::FolderClosed` | `folder-closed（gpui-component）` | `folder-line` |  |
| `UiIcon::Frame` | `frame（gpui-component）` | `artboard-2-line` |  |
| `UiIcon::Minus` | `minus（gpui-component）` | `subtract-line` |  |
| `UiIcon::Network` | `network（gpui-component）` | `node-tree` |  |
| `UiIcon::Plus` | `plus（gpui-component）` | `add-line` |  |
| `UiIcon::Settings` | `settings（gpui-component）` | `settings-3-line` |  |
| `UiIcon::TriangleAlert` | `triangle-alert（gpui-component）` | `alert-line` |  |
| `UiIcon::ZoomFit` | `maximize（gpui-component）` | `fullscreen-line` |  |
| 内部 `close` | `close（gpui-component）` | `close-line` |  |
| 内部 `search` | `search（gpui-component）` | `search-line` |  |
| 内部 `info` | `info（gpui-component）` | `information-line` |  |
| 内部 `circle-check` | `circle-check（gpui-component）` | `checkbox-circle-line` |  |
| 内部 `circle-x` | `circle-x（gpui-component）` | `close-circle-line` |  |
| 内部 `inbox` | `inbox（gpui-component）` | `inbox-line` |  |
| 内部 `chevrons-up-down` | `chevrons-up-down（gpui-component）` | `expand-up-down-line` |  |
| 内部 `sort-ascending` | `sort-ascending（gpui-component）` | `sort-asc` |  |
| 内部 `sort-descending` | `sort-descending（gpui-component）` | `sort-desc` |  |
| 内部 `eye` | `eye（gpui-component）` | `eye-line` |  |
| 内部 `eye-off` | `eye-off（gpui-component）` | `eye-off-line` |  |
| 内部 `loader` | `loader（gpui-component）` | `loader-4-line` |  |
| 内部 `undo-2` | `undo-2（gpui-component）` | `arrow-go-back-line` |  |
| 内部 `book-open` | `book-open（gpui-component）` | `book-open-line` |  |
| 内部 `asterisk` | `asterisk（gpui-component）` | `asterisk` |  |
| 内部 `case-sensitive` | `case-sensitive（gpui-component）` | `font-size` |  |
| 内部 `replace` | `replace（gpui-component）` | `find-replace-line` |  |
| 内部 `window-close` | `window-close（gpui-component）` | `close-line` |  |
| 内部 `window-minimize` | `window-minimize（gpui-component）` | `subtract-line` |  |
| 内部 `window-maximize` | `window-maximize（gpui-component）` | `checkbox-blank-line` |  |
| 内部 `window-restore` | `window-restore（gpui-component）` | `checkbox-multiple-blank-line` |  |

内部アイコンは、Ravel が使うウィジェット（notification・dialog・select・table・
setting・tab・button・input・menu・`TitleBar`）が `IconName` で引くものを洗い出し、
`assets/icons/` に同名で置いて上書きした（`RavelAssets` が先勝ち）。`replace.svg` は
input の置換ボタン用の Remix `find-replace-line` で、`NodeAttributeTransfer` は
独自の `ravel-attribute-transfer.svg` に移した。
