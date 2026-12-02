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

### ICON-2 置き換え

ICON-1 の表どおりに SVG を差し替える。

完了条件:

- `assets/icons/` に Lucide 由来の SVG が残っていない（独自グリフを除く）
- `assets/icons/LICENSE` が Remix Icon のものになっている
- `assets.rs` のモジュール文書、`ui-design-impl` skill（`.agents/` と `.claude/` の両方）の
  vendoring 手順、`docs/` と `docs/requirements/REQ-UI.md` の Lucide への言及が更新されている
- 埋め込み検査のテスト（`every_panel_icon_is_embedded` など）が通る
- `examples/gallery` と実機で、明暗両パレットのスクリーンショットを PR に貼っている
