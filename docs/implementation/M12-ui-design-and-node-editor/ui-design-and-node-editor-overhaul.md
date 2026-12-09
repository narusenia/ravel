# UI デザインシステム・`gpui-component` 脱却・Properties / ContextMenu / NodeEditor 全面刷新計画（M12）

## 目的とビジュアル・UX 方針

2026-12-10 のコードベース監査と設計合意に基づき、Ravel 全体の UI コンポーネント品質・デザインの一貫性・Properties パネル・コンテキストメニュー・Node Editor をプロ用モーショングラフィックス／プロシージャル DCC ツール水準へ全面刷新する。

- **ビジュアル指針**: **Linear 的なモダンさ × Houdini 的なプロ感**
  - 静かな低彩度ダークサーフェスの多段ステップ、繊細な 1px ボーダー、等幅数字（`tnum`）、統一された角丸・余白・フォーカスリングで視覚ノイズを削ぐ。
  - 情報密度と操作効率は Houdini 級のプロツールとして妥協しない（レンジ付きスクラブバー、数式入力、チャネル状態色、高速なキーボード操作とワイヤー操作）。
- **`gpui-component` 完全脱却**: 段階的に全ウィジェットを `ravel-widgets` / `ravel-dock` へ移管し、最終的に `gpui-component` 依存と二重テーマパイプラインを撤去して単一のデザイン言語・単一のテーマ系にする。
- **M10 / M11 との関係**: M10 の構造解体（`ProjectState` 分割・巨大 4 パネル解体）完了直後に M12 を先行実施し、M11（3D / 座標系 / Field / Viewer / Timeline / Wrangle）は最初から刷新済みのデザインシステムと新ウィジェット上で構築する。旧 `OVERHAUL-4-04` の UI 見た目項目（`SWEEP-4-01`〜`4-07`, `HIGH-47`）は本計画へ発展統合する。

---

## 各単位の詳細と完了条件

### UIDS-01: デザインシステム＆多段サーフェストークン刷新（`SWEEP-4-01`）
- **対象**: `crates/ravel-widgets/src/{tokens,fonts,theme}.rs`, `assets/themes/ravel.json`, `crates/ravel-app/src/theme_tokens.rs`
- **内容**:
  - 10 色フラット構成を多段 DCC トークンへ拡張: `canvas`, `panel`, `surface`, `surface_raised`, `input`, `input_hover`, `border`, `border_strong`, `foreground`, `muted_foreground`, `subtle_foreground`, `primary`, `primary_foreground`, `danger`, `warning`, `success`, `info`, `drop_target` + チャネル状態色（`channel_keyed`, `channel_animated`, `channel_expression`, `channel_driven`, `channel_modified`）。
  - `Colors::raised_surface()` のダークモード明度逆転を修正（背景より明確に持ち上がったサーフェスに）。
  - `ui_font()` へ tabular numerals（`tnum`）サポート、型スケール（`micro` 10-11px / `compact` 12px / `body` 13-14px / `mono` 12px）、`radius_sm / radius_md / radius_lg` を定義。
  - `gpui-component` が残る過渡期も新トークンから自動派生させ、`primary` ボタン文字色やポップアップ背景色の食い違いを解消。
- **完了条件**: ダーク／ライト両パレットで全サーフェス段差と WCAG AA コントラスト比をユニットテストで検証。`examples/gallery` で全トークンが描画確認できる。

### UIDS-02: コアウィジェット刷新（`SWEEP-4-02`）
- **対象**: `crates/ravel-widgets/src/`
- **内容**:
  - **`ScrubInput` 再構築**: 通常時の凹み入力枠（`colors.input` + 1px 枠）、`ui_range` 付き塗りつぶしバー、ホバー／ドラッグ／キーボードフォーカス（`tab_stop(true)` + Enter 編集 + 矢印ステップ）／無効の全状態、先頭軸色ピル（`X/Y/Z/W`）、末尾単位サフィックス（`px`/`%`/`°`/`dB`/`f`）、`step` 量子化、確定時数式評価（`1920/2`, `+10` 等）、`Alt+クリック` デフォルトリセット、チャネル状態ティント。
  - **新規自前ウィジェット**: `Select`（コンパクト 20px / デフォルト 24px・キーボード検索対応）、`CollapsibleSection`（永続開閉対応・バブリング誤動作なし）、`Slider`（塗りつぶしバー型）、`Radio`、`Progress`、`IconToggle`（キーボードフォーカス対応）。
  - **既存ウィジェット洗練**: `ColorPicker`（トリガにスウォッチ＋Hex＋ホバー/フォーカス枠、`render()` 内状態変更の除去、SV 面拡大・RGB/HSV スクラバー・アルファ市松背景）、`Checkbox`（フォーカスリング余白と `radius_sm`）、`Tooltip`（コンパクト 12px・ショートカットキーキャップ対応）、`ParamCurveEditor` / `ParamRampEditor`（生 `div().on_mouse_down()` を `Button` 化、狭幅で折り返して溢れないツールバー、Ramp 市松背景・ストップ色 UI 統合）。
- **完了条件**: 全ウィジェットが `examples/gallery` に登録され、キーボード到達・数式評価・状態遷移テストが通る。

### UIDS-03: 自前 `ravel-dock` タブバー＆ペインクローム刷新（`SWEEP-4-03`, `SWEEP-4-04`）
- **対象**: `crates/ravel-dock/src/`, `crates/ravel-app/src/panels/`
- **内容**:
  - `gpui_component::TabBar` / `Tab` を撤去し、`ravel-dock` 自前の Linear 風タブバーを実装（`surface` 背景、アクティブタブは `panel` へシームレス接続＋**フォーカス中ペインのみ 2px 上端 `primary` ライン**、非フォーカス時は控えめな境界）。
  - `PaneContent::is_focused` を追加し、フォーカス中ペインを一目で識別可能に。
  - タブ閉じる（`×`）・中クリック閉じ・`+` パネル追加、カーソルをホバー時 `PointingHand` / ドラッグ中 `ClosedHand` に修正。
  - 6 パネルのルート `.border_t_1()` を撤去して 2px 二重ボーダーを解消。
  - スプリッタに明確なホバー／ドラッグ強調、ドロップハイライトを `colors.drop_target` + 2px `colors.primary` 枠＆実分割と同じ 50% プレビューへ修正。
- **完了条件**: `ravel-dock` から `gpui-component` 依存を除去し、フォーカス切替・ドロップ領域計算テストが通る。

### UIDS-04: コンパクトなコンテキストメニュー刷新（見た目＋全パネル内容棚卸し）
- **対象**: `crates/ravel-widgets/src/`（`context_menu.rs`, `popover.rs`）, `crates/ravel-dock/src/menu.rs`, 全パネルの右クリック／ドロップダウンメニュー構築箇所
- **内容**:
  - **見た目の刷新**: `ravel-widgets` に高密度・コンパクトな自前 `ContextMenu` / `Popover` を実装（行高 22px、12px テキスト、`surface_raised` 背景＋1px `border_strong` 枠＋微影、右寄せ等幅ショートカットキーキャップ、チェックマーク・サブメニュー矢印・危険操作の `danger` 色・セクション区切り・キーボード ↑↓→←/Enter/Esc 完全対応）。
  - **全パネルのメニュー項目棚卸し＆再設計**:
    - **Node Editor**: `context.is_none()` ガード追加、Edge Style の `.checked(...)` 付与、デッド `EditCut` 解消、ノード向け（Rename / Bypass / Collapse / Color / Save as Subnet Template / Align / Delete）・ワイヤー向け（Insert Reroute / Cut）・キャンバス向け（Add Node / Add Backdrop / Add Sticky Note / Auto Layout / Fit View）を階層整理。
    - **Properties（新設）**: パラメータ行右クリックメニュー（Reset to Default / Copy Value / Paste Value / Add・Remove Keyframe / Add・Remove Expression / Toggle Port / Expose Project Parameter）。
    - **Timeline / Outliner / Viewer / Media Bin / Dock タブ**: 冗長・重複項目を削減し、操作頻度順のセクション構成と一貫したショートカット表示へ統一。
- **完了条件**: 全パネルのコンテキストメニューが自前 `ContextMenu` で動作し、空コンテキスト・チェック状態・キーボード操作・項目整合のテストが通る。

### UIDS-05: Properties パネル全面刷新（`HIGH-47`, `SWEEP-4-05`〜`4-07`）
- **対象**: `crates/ravel-app/src/panels/properties/`, `crates/ravel-ui/src/properties/`
- **内容**:
  - **スクロール固定ヘッダ**: 対象アイコン＋種別バッジ（Layer / Node / Comp / Asset / Project / `N Selected`）＋インライン名前変更＋型/説明表示（切り詰めないサブタイトル）。
  - **検索＆クイックフィルタバー**: パラメータ名フィルタ＋`All / Animated / Modified` トグル＋セクション単位リセット。
  - **2 カラム整列＆ガター整理**: 左ラベル列（~38%、アニメ可能行は左端 18px キーフレーム専用スロット固定・3 状態［未キー / 他フレーム / 現フレーム］＋ホバー `< >` 移動）＋右コントロール列（`flex-1`、全フィールド高さ 20px / 12px 統一）。
  - **二次操作の集約**: Port 露出・Project 公開・Expression・Reset を 56px 左ガターから撤去し、有効状態のみ控えめなピル表示＋ホバー `…` ボタン／右クリックメニューへ集約。
  - **各フィールド修正**: Enum 二重表示撤去、`String`/`Bool`/`Expression` の `.compact()` 徹底、`Layer` Transform の Position/Scale/Anchor を `Vector` 統合＋Scale 縦横ロックトグル、単位表示対応、`custom_port_row` の 2 段コンパクトカード化。
  - **安全な複数選択一括編集**: 複数ノード・複数レイヤーともに共通フィールドを混合値 `"—"` 付きで安全に一括編集可能に。
  - **全ターゲットのセクション折りたたみ永続化**と `render()` からの状態ミューテーション・毎フレームディープクローン排除。
- **完了条件**: `HIGH-47` の全指摘が解消され、複数選択編集・検索フィルタ・リセット・折りたたみ永続化のテストが通る。

### UIDS-06: 残存 `gpui-component` 依存の完全撤去
- **対象**: `crates/ravel-widgets/src/`, `crates/ravel-app/src/`, `Cargo.toml`
- **内容**:
  - 残る `Dialog`, `Notification`（トースト）, `DataTable`（Attribute Spreadsheet）, `Settings` ダイアログ, `TitleBar`, `AppMenuBar`, `Root` オーバレイを `ravel-widgets` の単一トークン系で自前実装。
  - `crates/ravel-app/src/theme_tokens.rs` の二重テーマ変換と `gpui-component` ワークスペース依存を削除。
- **完了条件**: ワークスペース全体から `gpui_component` 参照が 0 件になり、全テスト・`docs:check`・`lint:patterns` が通る。

### UIDS-07: Node Editor マウス操作・ワイヤー操作・グラデーションワイヤー・自動レイアウト刷新（`NGR-4/6/7`）
- **対象**: `crates/ravel-app/src/panels/node_editor/`, `crates/ravel-ui/src/node_editor*`, `crates/ravel-core/src/graph.rs`
- **内容**:
  - **マウス＆ナビゲーション統一**: 空きキャンバス左ドラッグ＝ボックス選択（Shift+ドラッグは選択追加に修正、`LOW-APP-03`）、パンは中ドラッグ / `Alt+左ドラッグ` / `Space+左ドラッグ` / トラックパッド。乗算ホイールズーム、`F` 選択優先フレーム（上限 1.25x）、`1`/`Cmd+0` 100% リセット。
  - **ワイヤー操作フル装備**: 接続済み入力ポートからの引き抜き/繋ぎ直し、ナイフカット（`Y`+ドラッグ / `Alt+右ドラッグ`、1 undo）、Reroute ドットノード（`NGR-6`）、ノードをワイヤー上へドロップして自動挿入（`NGR-7`）、入力スワップ（`Shift+S`）、エッジホバー強調、入力側からの逆ドラッグベジェ折れ修正＋アクティブ `EdgeStyle` 追従。
  - **型色グラデーションワイヤー（`NGR-4`）**: ソースポート型色→ターゲット側（方向・型変換が視覚的に分かるグラデーション）＋スナップ候補ポートのハロー強調＋ズーム連動矢印サイズ。
  - **DAG 自動レイアウト刷新**: Sugiyama 系レイヤ割当＋バリセンタ交差最小化、実描画サイズ反映、ポート順に沿った上下/左右整列、独立連結成分のコンパクト配置。
- **完了条件**: ボックス選択・引き抜き・ナイフカット・Reroute・ワイヤー挿入・スワップ・自動レイアウト交差減少・逆ドラッグベジェの回帰テストが通る。

### UIDS-08: Node Editor 未接続コア機能・状態表示・検索パレット・ショートカット完備
- **対象**: `crates/ravel-app/src/panels/node_editor/`, `crates/ravel-ui/src/node_search.rs`, `crates/ravel-app/src/project_state.rs`
- **内容**:
  - **未接続コア機能の配線**: ノード名インラインリネーム（ヘッダダブルクリック / Properties）、個別折りたたみ（`NodeMetadata::collapsed`）、個別カラー（`NodeMetadata::color`）、`SubgraphTemplate`（サブネットをテンプレート保存・Tab パレットから呼び出し）。
  - **ノード状態・視認性**: `EvalError(NodeId)` とオフライン素材警告をノード別の赤/黄枠＋バッジ＋ツールチップで可視化。Subnet の二重枠・子数バッジ、`net.in`/`net.out` の終端スタイル。ボディパラメータ値の現在フレーム連動表示＋横ノードのポート名衝突解消（省略または動的拡幅）。
  - **パレット＆ショートカット**: マルチトークン曖昧検索（`"g blur"`, `"shprct"`）＋1 行説明＋永続履歴/お気に入り、作成時自動選択、カーソル位置ペースト（連続ペースト時ずらし）、`Cmd+X`（カット実装）、`Cmd+A`（全選択）、Bypass ショートカット（`B`）、サブネット出入り（`Enter` / `U`）＋ネットワーク別カメラ記憶。
- **完了条件**: リネーム・折りたたみ・カラー・テンプレート・エラーバッジ・曖昧検索・`Cmd+X`/`Cmd+A`/`B`/`Enter`/`U` のテストが通る。

### UIDS-09: Node Editor グラフ整理ツール一式
- **対象**: `crates/ravel-core/src/graph.rs`（または `.ravprj` メタデータ）, `crates/ravel-app/src/panels/node_editor/`, `crates/ravel-project/`
- **内容**:
  - **Backdrop（フレームグループ）**: リサイズ可能な色付きラベル枠。ドラッグで内包ノードごと一括移動、リサイズ・リネーム・色変更すべて 1 undo、`.ravprj` 永続化。
  - **Sticky Note（付箋）**: グラフ上のフリーテキスト注釈（リサイズ・色・永続化）。
  - **Align / Distribute**: 選択ノードの上下左右中央揃え・等間隔整列（1 undo）。
  - **グラフ内検索ジャンプ（`Cmd+F`）**: ノード名・型名で即座に検索し `center_on_node` でジャンプ。
  - **折りたたみ式ミニマップ**: キャンバス右下に全体俯瞰と現在ビューポート枠を表示（クリック/ドラッグでパン、トグル可能）。
- **完了条件**: Backdrop 移動/リサイズ/永続化、Sticky Note、Align/Distribute、`Cmd+F` ジャンプ、ミニマップ座標変換のテストが通る。

### UIDS-10: Node Editor 画像系ノード内ミニサムネイル表示
- **対象**: `crates/ravel-app/src/panels/node_editor/`, `crates/ravel-core/src/runtime/`
- **内容**:
  - 画像（`FrameBuffer`）出力を持つノードに対し、ON/OFF トグル可能なノード内ミニサムネイル表示を追加（ノード個別トグル＋グラフ全体トグル）。
  - 評価ワーカーのキャッシュ結果から非同期・低解像度（例: 最大 128px 幅）でサムネイルを生成し、UI スレッドをブロックせず `RenderImage` を適切に管理・破棄。
  - 低ズーム時（例: `< 0.5x`）は自動でサムネイル描画をスキップする LOD 連動。
- **完了条件**: トグル切替・非同期更新・`RenderImage` リーク防止・低ズーム LOD のテストが通る。
