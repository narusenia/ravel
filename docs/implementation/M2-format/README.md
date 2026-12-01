# M2: フォーマット

状態: 完了。吸収するフェーズ: フェーズ B / B2。永続化フォーマットを触る単位を、世に出た `.ravprj` が少ないうちに済ませる。

完了条件: 表の全行が ✅ か ❌ になること。各単位の完了条件は計画書にある。

凡例（状態）: ✅ マージ済み / 🟡 着手可能（依存が解決済み） / ⬜ 依存待ち / ❓ 前提条件の判断待ち / ❌ やらないことにした。 状態はこの表だけで管理する（`docs/adr/0001-docs-structure.md`）。

## 計画

- [`M2-format/network-interface-editing.md`](network-interface-editing.md)

## ネットワークインターフェース編集（REQ-LAYER-002 / 003）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| NETIF-1 | 出力ポートの再インデックス API（入力側は既存） | REQ-LAYER-002 | — | ✅ | — |
| NETIF-2 | In / Out のカスタムポート編集 API + 型の文脈依存 | REQ-LAYER-002 | NETIF-1 | ✅ | — |
| NETIF-3 | Properties の Ports セクション | REQ-LAYER-002 | NETIF-2 | ✅ | — |
| NETIF-4 | ポート右クリック（Rename / Delete） | REQ-LAYER-002 | NETIF-2 | ✅ | — |
| NETIF-5 | Subnet の生成と `sync_subnet_pins` | REQ-LAYER-002 | NETIF-1 | ✅ | — |
| NETIF-6 | Collapse / Extract（#304） | REQ-LAYER-002 | NETIF-5 | ✅ | — |
| NETIF-7 | レジストリ / ロケール / 文書（#307） | REQ-LAYER-002 | NETIF-1〜6 | ✅ | — |

評価側は完成しており（`net.in` のカスタムポート、`net.out` の
`PortRecord`、`subnet` の再帰評価）、**コア側の編集 API も揃った**。

- `NETIF-1`: 出力ポートの再インデックス（`Graph::remove_output_port` /
  `insert_output_port` / `rename_port` / `reorder_ports`）。`Edge::source_port`
  と、グラフから見える `ChannelSource::NodeOutput`（`Node::parameter_sources`
  で辿れるもの）をまとめて remap する。`Layer` の殻チャンネルが持つ
  バインディングは `Graph` から見えないので追従しない — 計画書の単位 1 を見よ
- `NETIF-2`: `network::add_custom_port` / `remove_custom_port` /
  `rename_custom_port` と、`NetworkContext` による許可型の文脈依存判定、
  固定ポートの保護、未接続ポートの型付きゼロ
- `NETIF-3`: Properties の Ports セクション（追加・改名・型変更・並び替え・
  削除、1 操作 1 undo）と、それが要求した `set_custom_port_type` /
  `move_custom_port`。**カスタムポートはこれでテストフィクスチャと
  デモデータの外に出た**

- `NETIF-4`: ノードエディタのポート右クリック（Rename / Delete）。項目は
  隠さず無効化し、判定は `is_fixed_port` と In / Out 判定だけ。ポート一覧が
  変わったら進行中のワイヤードラッグと改名エディタを畳む（`PortHit` が
  持つ port index が古くなると、`add_edge` が検証しないので黙って死ぬエッジが
  できる）
- `NETIF-5`: `create_node` が Subnet に内部グラフを与え、`sync_subnet_pins` が
  ピンを内部 In / Out から導出する。ロード時のドリフト修復付き。
  **Add Node から作った Subnet がそのまま評価できるようになった**

- `NETIF-6`: Collapse to Subnet / Extract Subnet。境界を横切るエッジからピンを
  導出し、外側の端点ごとに 1 ピンへ束ねる（外側から見た配線本数が変わらない）。
  **既にあるグラフを畳む / 展開する手段が開いた**

残るのは `NETIF-7`（掃き寄せ — レジストリ / ロケール / 文書）だけ。
`NETIF-6` が残した既知の制限（境界を越えるパラメータ束縛の未追従など）は
計画書の単位 6 に記録してある。

## 離散パラメータのキーフレーム（`M2-format/discrete-keyframes.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| DISK-1 | `IntChannel` と解決層（フォーマット上げ。`.ravprj` v10） | — | — | ✅ | #457 |
| DISK-2 | `StepCurve<String>` と `StringSteps` | — | DISK-1 ✅ | ✅ | #462 |
| DISK-3 | Properties のキーフレームトグルと再型付け | — | DISK-1, DISK-2 | ✅ | #462 |
| DISK-4 | Timeline の行とキーフレーム編集 | — | DISK-3 ✅ | ✅ | #465 |
| DISK-5 | カーブエディタの階段描画（Int のみ） | — | DISK-4 ✅ | ✅ | #465 |
| DISK-6 | ロケール / 文書 | — | DISK-1〜5 ✅ | ✅ | #465 |

## 素材の同一性（`asset-identity-plan.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| AID-1 | `AssetId` 型と `MediaAssetEntry` の分離（フォーマット上げ + 移行。`.ravprj` v9） | — | — | ✅ | #456 |
| AID-2 | 参照 3 系統の切り替え | — | AID-1 ✅ | ✅ | #456 |
| AID-3 | インポートの採番と MediaBin の改名 UI（**露出宣言の所有権をここで決める** — 計画書参照） | — | AID-2 ✅ | ✅ | #460 |
| AID-4 | ロケール / 文書 | — | AID-1〜3 | ✅ | #460 |

## パラメータのグループ（`M2-format/parameter-groups.md`）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| PGRP-1 | `NodeTemplate::param_groups` と Properties の分割（挙動不変） | — | — | ✅ | #466 |
| PGRP-2 | 組み込みノードへのグループ宣言（6 個以上の 9 テンプレート） | — | PGRP-1 ✅ | ✅ | #466 |
| PGRP-3 | 開閉状態の永続化（`ui_state.json`。版は据え置き） | — | PGRP-1 ✅ | ✅ | #466 |
| PGRP-4 | In ノードのインスタンスグループ（`.ravprj` v12 / journal v11） | — | PGRP-1 ✅ | ✅ | #466 |
| PGRP-5 | ノードエディタのパラメータ値表示トグル（`ui_state.json`） | — | — | ✅ | #468 |
| PGRP-6 | ロケール / 文書 | — | PGRP-2〜5 ✅ | ✅ | #468 |

## 文脈依存のパラメータ候補と出力型（`M2-format/contextual-parameter-options.md`）**完了**

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| CPO-1 | `ParamOptions` と `contextual_options`（`SiblingLayer`） | — | — | ✅ | #542 |
| CPO-2 | Properties が文脈付きで候補を引く（`layer.ref` の `layer` が兄弟レイヤーの Select になった） | — | CPO-1 ✅ | ✅ | #544 |
| CPO-3 | `LayerOutputPort` 候補と `port` の Select 化 | — | CPO-2 ✅ | ✅ | #546 |
| CPO-4 | `dependent_port_updates` と `set_params` での適用（出力型が `port` に追随する） | — | CPO-3 ✅ | ✅ | #546 |
| CPO-5 | `layer` の Int → String 移行（**`.ravprj` v13**、ロード後の型付きパス。`CPO-2` と 1 PR） | — | CPO-2 ✅ | ✅ | #544 |
| CPO-6 | Parent ドロップダウンを `ParamOption` へ寄せる。表示名が `"3: Background"`（レイヤー id）から `"1. Background"`（Timeline の行番号）になった | — | CPO-1 ✅ | ✅ | #542 |
| CPO-7 | ロケール / 文書（`MED-APP-29` をクローズ） | — | CPO-1〜6 ✅ | ✅ | #546 |

`MED-APP-29`（`layer.ref` が数値スクラブ、出力型が `port` に追随しない）が
きっかけだが、直す対象は 1 ノードではなく**文脈から候補と型が決まる機構**。
数値スクラブは #544 で消えた（`layer` は兄弟レイヤーの Select、`.ravprj` **v13**）。
出力型の追随は #546 で入った（`port` も Select）。**`MED-APP-29` はクローズ済み**
（`issues/closed/medium-app-shell.md`）。**7 単位すべて完了、計画書は完了。**

**`CPO-2` と `CPO-5` は 1 PR で入れた。** 計画書の依存表は `CPO-5` が `CPO-2` に
依存すると書いているが、実装順は逆（先に記憶の型を String にし、その上に Select を
載せる）。`edited_string_param` が既存の型を見ずに `ParameterValue::String` を
返すので、`layer` が Int のまま Select になるとフォーマット版を上げないまま
`.ravprj` の中身が変わってしまう。

**移行は id 予約より前に走らせること。** `layer_ref_targets` はテキスト綴りを
読むので、`Int` のままの文書では参照が 1 つも見えない。`advance_id_counters()`
より後に移行すると、予約されていない生きた参照が残り、dangling な参照が
新しいレイヤーへ黙って繋がる（`AID-1` / `AID-2` と同じ壊れ方）。#544 の
独立レビューで見つかった。

## 公開パラメータ宣言（REQ-PROJ-006）

| ID | 単位 | REQ | 依存 | 状態 | PR |
|---|---|---|---|---|---|
| EXPO-1 | 宣言の型と永続化（フォーマット上げ + マイグレーション） | REQ-PROJ-006 | — | ✅ | #294 |
| EXPO-2 | 束縛の解決と適用 | REQ-PROJ-006 | — | ✅ | #315 |
| EXPO-3 | 宣言の機械可読な列挙 | REQ-PROJ-006 | — | ✅ | #315 |
| EXPO-4 | 素材参照の宣言と差し替え | REQ-PROJ-006 | — | ✅ | #315 |
| EXPO-5 | 宣言の編集 UI | REQ-PROJ-006 | — | ✅ | #321 |
| EXPO-6 | サブグラフテンプレートで同じ宣言を使う | REQ-PROJ-006 | — | ✅ | #321 |
| EXPO-7 | 文書更新 | REQ-PROJ-006 | — | ✅ | #321 |

## 完了した計画

単位は上の表にある。計画書:

- [`asset-identity.md`](asset-identity.md)
- [`discrete-keyframes.md`](discrete-keyframes.md)
- [`parameter-groups.md`](parameter-groups.md)
- [`exposed-parameters.md`](exposed-parameters.md)
- [`contextual-parameter-options.md`](contextual-parameter-options.md)
