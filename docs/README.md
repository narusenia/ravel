# Ravel ドキュメント索引

Ravel は Rust 製のデスクトップアプリケーション（動画編集 + プロシージャル
モーショングラフィックス）。コアモデルは不変ノード DAG で、タイムラインは
After Effects 型の `Composition` / `Layer`。

リポジトリ全体の地図と規約は [`../AGENTS.md`](../AGENTS.md)。

## 役割で引く

| 知りたいこと | 場所 |
|---|---|
| **何かを追加する手順**（ノード / パネル / コマンド / ロケール） | [dev/](dev/) |
| **何を変えたらどの文書を直すのか** | [dev/doc-checklist.md](dev/doc-checklist.md) |
| **守るべき規約**（Rust / GPUI / 文書） | [`../.agents/rules/`](../.agents/rules/) |
| **クレート / モジュールの入口索引** | [agent-api-reference.md](agent-api-reference.md) |
| **GPUI のパターン集** | [gpui-ui-guide.md](gpui-ui-guide.md) |
| **どう振る舞うべきか**（設計意図） | [specifications/](specifications/) |
| **今どこまで動くか** | [ui-impl-status.md](ui-impl-status.md) |
| **何をどの順で作るか** | [implementation/](implementation/) |
| **何が壊れているか** | [`../issues/`](../issues/) |

同じ内容を 2 箇所に書かない。実装と食い違うときは**実装が正**で、
気づいた文書をその変更で直す。

## 探す

```bash
scripts/docs.sh <keyword>      # 役割別にグループ化して検索
scripts/docs.sh id PTR-3       # 実装単位（M*/README.md の表 / 計画書）
scripts/docs.sh id MED-CORE-09 # issue（個票 / 引受先）
scripts/docs.sh panel viewer   # 仕様 + 実装状況 + 未実装 + 関連計画 + issue
scripts/docs.sh map            # 役割の地図
mise run docs:check            # リンク切れ / 索引漏れ / issue 件数の一致
```

エージェントは `ravel-docs` スキル（`.agents/skills/ravel-docs/`）を使う。

実装単位と issue は Plane（project `RAVEL`）にも写してあるが、**正本はこの
リポジトリ**。Plane への反映は `plane-sync` スキル（`scripts/plane-sync.py`）で、
向きはリポジトリ → Plane だけ。

## 要件

[requirements/](requirements/) — プロダクト要件。ID は `REQ-<領域>-<番号>`。

| ファイル | 領域 |
|---|---|
| [overview.md](requirements/overview.md) | 全体像 |
| [REQ-CORE.md](requirements/REQ-CORE.md) | 評価器・グラフ・データ型 |
| [REQ-LAYER.md](requirements/REQ-LAYER.md) | Composition / Layer・レイヤーネットワーク |
| [REQ-UI.md](requirements/REQ-UI.md) | パネル・ツール・テーマ・キーバインド |
| [REQ-MOGRAPH.md](requirements/REQ-MOGRAPH.md) | モーショングラフィックス |
| [REQ-MEDIA.md](requirements/REQ-MEDIA.md) | メディア入出力・音声 |
| [REQ-RENDER.md](requirements/REQ-RENDER.md) | レンダリング・書き出し |
| [REQ-GPU.md](requirements/REQ-GPU.md) | GPU |
| [REQ-3D.md](requirements/REQ-3D.md) | 3D |
| [REQ-DATA.md](requirements/REQ-DATA.md) / [REQ-PROJ.md](requirements/REQ-PROJ.md) | データ・プロジェクト |
| [REQ-CODE.md](requirements/REQ-CODE.md) / [REQ-PLUGIN.md](requirements/REQ-PLUGIN.md) | スクリプト・プラグイン |
| [REQ-INFRA.md](requirements/REQ-INFRA.md) | インフラ |

## 仕様

[specifications/](specifications/) — アーキテクチャとデータモデル、UI。

| ファイル | 内容 |
|---|---|
| [architecture.md](specifications/architecture.md) | クレート構成、評価パイプライン |
| [data-model.md](specifications/data-model.md) | Document / Composition / Layer / Graph |
| [procedural-geometry.md](specifications/procedural-geometry.md) | ジオメトリと属性の設計原則 |
| [color-management.md](specifications/color-management.md) | 作業空間・入力/表示/出力の変換点・量子化の規則 |
| [expression-language.md](specifications/expression-language.md) | 式言語の字句・文法・意味論・組み込み関数・変数の語彙 |
| [ui-spec.md](specifications/ui-spec.md) | **UI 仕様の索引**（設計原則・パネル一覧・制約） |
| [ui/](specifications/ui/) | ビューごとの仕様（viewer / timeline / node-editor / outliner / properties / media-bin / render-queue / theme / keybindings / settings / workspaces） |

## 実装

[implementation/](implementation/) — 計画と順序。

| ファイル | 役割 |
|---|---|
| [roadmap.md](implementation/roadmap.md) | **マイルストーンと完了条件**（1 画面） |
| `M{n}-*/README.md` | マイルストーンごとの**単位表。状態と依存はここだけで管理する** |
| `M{n}-*/` の計画書 | 機能ごとの計画書（設計の正） |
| [backlog.md](implementation/backlog.md) | 予定の決まっていない項目だけ |
| [dev/perf-baseline.md](dev/perf-baseline.md) | 評価とレンダーの測定値 |
| [handoff/](handoff/) | セッション引き継ぎ（日付付き。古いものは削除する） |
| `M0-foundation/task-*.md` | 旧 TASK-ID 世代。**由来の記録であって現行設計ではない** |

## 設計判断（ADR）

[adr/](adr/) — 設計判断の記録。雛形は [0000-template.md](adr/0000-template.md)。

| ファイル | 内容 |
|---|---|
| [0001-docs-structure.md](adr/0001-docs-structure.md) | `docs/implementation/` をマイルストーン単位で整理する |
| [0002-remove-crash-journal.md](adr/0002-remove-crash-journal.md) | クラッシュ復旧ジャーナルと未使用スレッドプールを削除する |
| [0003-architecture-and-node-overhaul.md](adr/0003-architecture-and-node-overhaul.md) | コードベース・ノード設計・CI の全体見直しと M9 の再編 |
| [0004-ravel-core-crate-split.md](adr/0004-ravel-core-crate-split.md) | `ravel-core` のクレート分割境界とレガシー移行の `ravel-project` 集約 |

## 課題

[`../issues/`](../issues/) — 深刻度別（critical / high / medium / low）の台帳。
索引は [`../issues/README.md`](../issues/README.md)。**着手順は持たない**
（順序は roadmap が決める）。バグ・性能問題・技術的負債はここで、実装単位は
各マイルストーンの README 表で追う。
