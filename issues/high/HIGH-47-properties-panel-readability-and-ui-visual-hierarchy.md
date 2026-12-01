# [HIGH-47] Properties パネルの視認性・整列・密度の不統一と、ダークモードのサーフェス階層破綻

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | ux / ui |
| 領域 | ravel-app / panels/properties, ravel-widgets / tokens, scrub_input, ravel-dock |
| 該当 | `crates/ravel-app/src/panels/properties.rs:226-265, 480-517, 1214-1420, 5137-5639`, `crates/ravel-widgets/src/scrub_input.rs:400-434`, `crates/ravel-widgets/src/tokens.rs:208-303, 480-488`, `crates/ravel-dock/src/dock.rs:635-650, 818, 938-951` |

## 現状

### 1. Properties パネルの視認性・レイアウト崩れ

1. **編集対象を示す固定ヘッダが無い（`properties.rs:5137-5639`）**:
   スクロール領域直下に `Accordion` が置かれており、現在「レイヤーシェル」「ノード」「コンポジション」「素材」「プロジェクト」のどれを編集しているかが最初の折りたたみセクション内の通常 `kv_row` として埋もれ、スクロールすると即座に見えなくなる。
2. **左ガターの 0〜4 個トグルによるラベル列のガタつき（`properties.rs:5571-5593, 1490-1893`）**:
   公開・ポート・キーフレーム・エクスプレッションの 4 ボタン（各 `14px` 幅・`12px` アイコン・**ギャップ 0px**・ホバー背景なし）が存在する分だけ左に並ぶため、行ごとにラベル開始位置が **0 / 14 / 28 / 42 / 56px** でジグザグにずれる。さらに `wrapper` が `.items_center()` のため、2 段組み行（`Vector` / `String` / `Enum`）では 12px アイコン群がラベル行と入力欄の中間に浮く。`expression_editor_body` も `.pl(px(18.0))` 固定で 56px ガターと揃わない。既定値へのリセット操作も無い。
3. **行レイアウト・ウィジェット高さ・フォント密度の混在（`properties.rs:226-265, 1214-1420`）**:
   - 固定ラベル列幅が無く、同じセクション内で「2 段全幅（Vector/String/Enum）」と「1 段右寄せ（Float/Int/Color/Bool、`min_w(64px)` で広幅時に中央が空白）」が交互に混在する。
   - `PropertyField::Enum`（`:1273-1300`）は現在値をラベル行右端と直下の `Select` の **2 箇所に重複表示**している。
   - `String`（`:1253`）と `Bool`（`:1227`）が `.compact()` を付け忘れて **24px 高 / 14px フォント**なのに対し、`ScrubInput`・`ColorPicker`・ポート行は **20px 高 / 12px フォント**。`Select` も `.small()` と `.xsmall()` が混在する。
   - 行間は `.py(px(1.0))` のみ（`container` に `gap` 無し）で極端に詰まっている。
   - `custom_port_row`（`:480-517`）の固定幅合計が **250px** あり、既定レイアウト `edit.toml` の Properties 幅（18% ≈ 230px@1280px）で名前入力欄が潰れる。
4. **`ScrubInput` に通常時の入力欄アフォーダンスが無い（`scrub_input.rs:400-434`）**:
   非ホバー時は背景色も枠線もゼロの素のテキストで、読み取り専用 `kv_row` と見分けがつかない。ホバー時も `colors.accent`（ダーク `#282629`）の `alpha: 0.15` を `#131313` に載せるため `#161616` にしかならずほぼ視認できない。

### 2. テーマトークン・ドック・他パネルの視覚的破綻

- **サーフェス階層が平坦、かつダークモードの `raised_surface()` が逆転している（`tokens.rs:208-303, 480-488`）**:
  `Colors` に `panel` / `surface` / `input` の階層トークンが無く全面 `#131313` で平坦。さらに `Colors::raised_surface()` が `background` を黒方向へ 3% 混ぜるため、ダークモードでは `#131313` → `#121212` と「浮いた面の方が暗い」状態になっている。
- **ドックのドロップハイライトがダークモードで見えない（`dock.rs:818, 938-951`）**:
  `colors.drop_target` ではなく `accent.opacity(0.25)` を使っているため、ダーク背景上でほぼ識別できない。
- **タブバー直下の二重 2px ボーダー**: `DockRoot::render_area`（`dock.rs:635-650`）の `.border_b_1()` に加え、`outliner.rs:1311` / `media_bin.rs:1113` / `timeline.rs:5359,5404` / `viewer.rs:4375` が `.border_t_1()` を重ねて 2px になっている（`properties.rs` だけ 1px）。
- **ツールバーの折り返し無し・クリップ**: Viewer 下部ツールバー（14 項目以上、`viewer.rs:3247-3580`）と Timeline ツールバー（`timeline.rs:3804-3865`）が `.flex_wrap()` 無しで溢れ、Timeline のタイムコード編集 `Input`（24px）が `h(px(22.0))` 枠で下端 2px クリップされる。

## 影響

- 最も操作頻度の高い Properties パネルで「どれが編集可能か」「どの行がどの値か」「今何を編集しているか」の視認性が著しく落ちている。

## 修正方針

1. **Properties パネルのレイアウト再設計**:
   - スクロール外に固定ターゲットヘッダ（対象種別バッジ + 名前 + パス）を置く。
   - 2 カラムグリッド（左: 固定比率ラベル、右: 入力コントロール + 必要なトグルを右端または固定幅ガターに整列）へ統一し、2 段行ではトグルをラベル行上端揃え（`items_start`）にする。
   - `PropertyField::Enum` の値重複表示を削り、`String` / `Bool` を `.compact()`（20px / 12px）に統一する。
   - `ScrubInput` に通常時の控えめな入力サーフェス背景/枠線と、ダークモードでも視認できるホバー/フォーカス状態を付ける。
2. **トークンとドックの修正**:
   - `Colors` に `surface` / `input_bg` 階層を足し、`raised_surface()` はダークテーマで白方向（明るく）へ混ぜる。
   - `DockRoot::render_drop_highlight` に `colors.drop_target` を使い、4 パネルの重複 `.border_t_1()` を削る。
   - Viewer / Timeline / MediaBin のツールバー折り返しとタイムコード入力の 2px クリップを直す。
