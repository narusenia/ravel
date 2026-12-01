# Ravel

不変のノードグラフを軸にした、動画編集とプロシージャルなモーショングラフィックスのデスクトップアプリケーション。

## ビジョン

Ravel は、Houdini / Cavalry に着想を得たプロシージャルなコンテンツ生成を動画編集に持ち込む。エフェクト・合成・シェイプ・テキストはすべてノードの DAG（有向非巡回グラフ）として評価される。タイムラインは After Effects 型の `Composition`（順序付きの `Layer` の並び）で、見慣れた操作とノードグラフが同じデータを扱う。

### レイヤーネットワークモデル

各レイヤーは「殻」（時間配置・トランスフォーム・不透明度・ブレンドモード）と、殻が持つ**1 つのノードネットワーク**でできている。殻の合成チェーンは合成用の DAG ノードへコンパイルされ、レイヤーのネットワークはネットワーク境界ノードを通じて再帰的に評価される。要件は [REQ-LAYER](docs/requirements/REQ-LAYER.md)。

### 機能

- **プロシージャルモーショングラフィックス** — シェイプ生成、リピーター、スキャッター、フィールド、ジオメトリ属性。
- **プロシージャルタイポグラフィ** — テキストをジオメトリとして扱い、文字単位の加工に使う。
- **オーディオ** — ミキシング、波形表示、書き出し用のオフラインミックスダウン。
- **WGSL カスタムシェーダ** — GPU エフェクトを WGSL で記述。
- **カラーマネジメント** — 内蔵のパイプライン（[REQ-RENDER](docs/requirements/REQ-RENDER.md)）。
- **ヘッドレス利用** — レンダー、ノードの列挙、アプリの操作をスクリプトや MCP クライアントから行える。

パネルごとの現在の動作は [docs/ui-impl-status.md](docs/ui-impl-status.md)。予定中の作業はロードマップにあり、この README には書かない。

## 技術スタック

| コンポーネント | 技術 |
|-------------|------|
| 言語 | Rust |
| UI フレームワーク | GPUI-CE（Zed の GPUI のコミュニティ版） |
| GPU 計算 | wgpu（UI バックエンドと共有） |
| メディア I/O | FFmpeg（ダイナミックリンク） |
| オーディオ | CPAL + rubato |

## バイナリ

リリースは 2 つのバイナリを配布する。

- `ravel` — GUI アプリケーション。
- `ravel-cli` — ヘッドレスレンダー（`ravel-cli render`）、列挙（`ravel-cli list comps | params | codecs`）、`ravel-cli interactive`、stdio の MCP サーバ（`ravel-cli mcp`）。

## アーキテクチャ

ワークスペースは複数のクレート（`ravel-core`、`ravel-nodes`、`ravel-gpu`、`ravel-media`、`ravel-audio`、`ravel-project`、`ravel-ui`、`ravel-dock`、`ravel-widgets`、`ravel-app`、`ravel-cli` ほか）に分かれる。設計は [docs/specifications/architecture.md](docs/specifications/architecture.md)、クレートの一覧は [AGENTS.md](AGENTS.md) を参照。

## プロジェクトファイル

`.ravprj` 形式 — zip コンテナの中に RON（グラフ定義）、JSON（メタデータ）、TOML（設定）を格納する。テキストベースで git 管理に向く。詳細は [docs/specifications/data-model.md](docs/specifications/data-model.md)。

## プラットフォーム対応

| プラットフォーム | 状況 |
|---------------|------|
| macOS | 主要開発対象（Metal） |
| Windows | CI でビルド。実機は未検証 |
| Linux | CI でビルド。実機は未検証 |

## ライセンス

オープンコア — コアエンジン・ビルトインノード・プラグイン API は OSS（Apache 2.0 / MIT）。プレミアム機能・テンプレート・エンタープライズサポートは商用提供。

## ドキュメント

[docs/README.md](docs/README.md) が、どの文書がどの役割を持つかの索引。

- [要件定義](docs/requirements/overview.md)
- [アーキテクチャ仕様](docs/specifications/architecture.md)
- [データモデル仕様](docs/specifications/data-model.md)
- [UI 仕様](docs/specifications/ui-spec.md)
- [ロードマップ](docs/implementation/roadmap.md)
- [開発者向け手順書](docs/dev/)
