# [HIGH-41] 保守終了クレート（`im`）・旧世代依存・個人フォークのズレにより `Cargo.lock` で 100 クレートが重複ビルドされている

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | deps / build |
| 領域 | Cargo.toml / Cargo.lock / 依存管理 |
| 該当 | `Cargo.toml:48-190`, `Cargo.lock` (966 パッケージ / 830 ユニーク名) |

> **解決済み**: `SWEEP-1-01`（#665）で `tokio` / `bincode` を外し、`SWEEP-1-06`（#667）で `toml` / `sha2` / `base64` / `zip` / `indicatif` / `criterion` を更新、`OVERHAUL-0-04` の `SWEEP-1-07`・`SWEEP-1-08`（#668）で `cpal 0.18` / `rubato 5.1` および `im` → `imbl` 移行を完了。さらに `SWEEP-1-09`（#677）で `gpui-kit-ravel` 側の `notify`（7→8）・`resvg`（0.45→0.48）・`windows`（0.58→0.62）を `gpui-ce-ravel` に揃え、`resvg` / `usvg` / `tiny-skia` / `notify` / `windows 0.58` の重複を解消した（`Cargo.lock`: 965 → 944 パッケージ、重複クレート名 98 → 82、`gpui-ce` は単一版、3 OS CI 緑）。

## 現状

### 1. コアデータモデルが保守停止・旧世代クレートに依存している

- **`im 15.1.0`**（`crates/ravel-core/src/` の 8 ファイル — `graph.rs`, `composition/mod.rs`, `scene/mod.rs`, `network.rs`, `undo/mod.rs` 等）: 2022 年 5 月を最後に更新停止。`sized-chunks` 系を含め長期的な保守リスクを抱えたままコアデータ構造の根幹に組み込まれている。
- **`bincode 1.3.3`**（`crates/ravel-core/src/undo/journal.rs`, `eval/sim.rs:1310-1356`）: 2021 年で凍結された 1.x 系。位置依存レイアウトの制約が `graph.rs` 全体の serde 設計を縛り続けているにもかかわらず、実利用は未配線ジャーナルと sim パラメータのハッシュ化のみ。

### 2. Ravel 側が直接古いメジャー/マイナー版を固定し、重複と脆弱性リスクを生んでいる

| クレート | 現行ロック版 | 状況 |
|---|---:|---|
| `cpal` | `0.15.3` | 0.16+ あり。`windows 0.54.0` を引き込み 4 重複の一因 |
| `rubato` | `0.14.1` | 0.16+ あり |
| `toml` | `0.8.23` | 0.9 / 1.x あり。`Cargo.lock` 内の `toml 1.1.3` と重複 |
| `sha2` | `0.10.9` | `Cargo.lock` 内の `sha2 0.11.0` と重複 |
| `base64` | `0.22.1` | `Cargo.lock` 内の `base64 0.23.1` と重複 |
| `zip` | `2.4.2` | 後続バージョン（セキュリティ修正含む）あり |
| `indicatif` | `0.17.11` | 0.18+ あり。`console 0.15` を引き込み `dialoguer 0.12` の `console 0.16` と重複 |
| `criterion` | `0.5.1` | 0.6 / 0.7+ あり（dev-dep） |

### 3. 2 つの個人フォークと `[patch]` テーブルの脆さ、および 100 クレートの重複

- 5 つの UI クレートが 2 つの個人フォークのコミット SHA に固定されている（`narusenia/gpui-ce-ravel@7a52224f`、`narusenia/gpui-kit-ravel@b751abf5`）。`Cargo.toml:186-190` の 2 箇所の `[patch]` テーブルが 1 文字でもずれると黙って 2 つの `gpui` が解決される構造。
- `gpui-kit-ravel` 側の推移依存が `gpui-ce-ravel` より遅れている（`resvg`/`usvg` 0.45 vs 0.48、`windows` 0.58 vs 0.62、`notify` 7 vs 8）。
- 結果として `Cargo.lock` は **966 パッケージ中 830 ユニーク名 = 100 クレートが複数版並存（余剰 136 パッケージ）**:
  - `windows-sys` **6 版**、`windows` / `windows-core` / `hashbrown` / `itertools` **各 4 版**、`getrandom` / `rand` / `read-fonts` / `skrifa` **各 3 版**、`syn`（2.x + 3.x）/ `objc2` 群 / `resvg` / `usvg` / `tiny-skia` / `toml` / `sha2` / `base64` / `notify` / `console` / `wasm_thread` **各 2 版**。

## 影響

- cold ビルド・CI キャッシュミス時のコンパイル時間とバイナリサイズが膨張している。
- `im 15` と `bincode 1` がコアデータモデルの変更自由度を継続的に制約している。

## 修正方針

1. **即効性の高い整理**: Ravel 側で制御可能な古い依存（`toml`, `sha2`, `base64`, `cpal`, `rubato`, `zip`, `indicatif`, `criterion`）を更新し、直接の重複を解消する。未使用の `tokio` / `bincode` 依存も削除する（`MED-CORE-08`, `MED-BLD-05`）。
2. **`im 15` の移行計画**: `im::HashMap` / `im::Vector` を `Arc` ベースの永続/コピーオンライト構造または現役フォーク（例: `imbl`）へ段階的に移行する。
3. **フォーク依存の整合と上流追従**: `gpui-kit-ravel` の推移依存を `gpui-ce-ravel` と揃え、将来的に `gpui-component` 依存自体を段階撤去する（`MED-APP-48`）。
