# [HIGH-43] GPU ディスパッチの Uniform / BindGroup キャッシュがアニメーション時に 100% ミスし、3D パスも毎フレーム未プールバッファを生成する

> **解決済み**: `OVERHAUL-4-01` / `SWEEP-2-02`, `SWEEP-2-03`（#675）。`BindingKind::UniformBuffer` を `has_dynamic_offset: true` とし、`DispatchState` に動的オフセット付き `UniformSlab` を導入して `BindGroupKey` から Uniform の生バイト列を除外した。3D パス（`scene_pass::record`）にも grow-only の `SceneScratch` バッファ群とキャッシュ済み BindGroup（ライト数減少時の末尾ゼロクリアとテクスチャ退避連動付き）を導入し、アニメーション再生・連続 3D 描画で 2 フレーム目以降のバッファ／BindGroup 生成が 0 になる回帰テストを追加した。

| 項目 | 内容 |
| --- | --- |
| 深刻度 | high |
| 種別 | perf / gpu |
| 領域 | ravel-gpu / dispatch, scene_pass |
| 該当 | `crates/ravel-gpu/src/dispatch.rs:69, 75, 335-434`, `crates/ravel-gpu/src/scene_pass.rs:518-609` |

## 現状

### 1. `DispatchState` の Uniform / BindGroup キャッシュが生バイト列をキーにしており、アニメーションで全ミスする

- `DispatchState::uniform_buffer`（`crates/ravel-gpu/src/dispatch.rs:335-362`）は `self.uniforms` を**Uniform の生バイト列そのもの**でキーイングしている（`UNIFORM_CACHE_CAPACITY = 256`）。
- アニメーション中のパラメータ（transform、opacity、blur、color、time 等）は毎フレーム異なるバイト列になるため**100% キャッシュミス**し、ディスパッチごとに `device.create_buffer_init(...)` で GPU バッファを新規確保し、上限到達後は毎回 `O(256)` の `.min_by_key` 線形走査で退避している。
- `DispatchState::bind_group`（`:365-435`）も `BindGroupKey` に `uniform: dispatch.uniform.into()`（生バイト列、`BIND_GROUP_CACHE_CAPACITY = 64`）を含めているため、同様に毎ディスパッチで `Box<[u8]>` + `Vec<u64>` を確保して `device.create_bind_group(...)` を新規作成し、`O(64)` 線形走査で退避する。

### 2. 3D シーン描画（`scene_pass::record`）が毎フレーム未プールの GPU バッファと BindGroup を生成する

- `crates/ravel-gpu/src/scene_pass.rs:518-609` は `scene.render` の実行ごとに `pass.objects.to_vec()` / `pass.lights.to_vec()` をコピーして `device.create_buffer_init` + `create_bind_group` を呼ぶ（`:523-546`）。
- さらに `pass.quads` の各スライスで未プールのストレージバッファを作成し（`:570-580`）、`SceneCall::Quads` の**ドローコールごと**に新規 Uniform バッファと `BindGroup` を確保している（`:581-609`）。`BufferPool` を一切経由しない。

## 影響

- 複数レイヤー・複数エフェクトを再生/スクラブすると、フレームあたり数十〜数百回の GPU バッファ生成・BindGroup 生成・破棄が走り、ドライバオーバーヘッドとフレームタイムのスパイクを引き起こす。

## 修正方針

1. `DispatchState` の Uniform をリング/スラブ型の動的オフセット付き Uniform バッファ（`has_dynamic_offset: true`）へ移行し、Uniform 値の変化でバッファ生成も BindGroup 再作成も起きない構造にする（BindGroup キーは `(pipeline, inputs, output, uniform_slot_layout)` のみにする）。
2. `scene_pass::record` のオブジェクト/ライト/クワッド用ストレージバッファおよび Uniform バッファを `BufferPool` またはフレーム単位の再利用ステージングバッファへ移行する。
