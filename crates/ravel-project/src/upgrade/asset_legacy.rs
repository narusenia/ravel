// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pre-v9 asset keys and explicit-context deserialization without `thread_local!`.
//!
//! Before `.ravprj` v9, media assets were keyed by display strings in
//! `Document::media_assets` and referenced by display strings in
//! `AudioSource::asset_id`. Since v9 both sites hold numeric [`AssetId`] values.
//!
//! Rather than teaching `ravel-core`'s `AssetId::deserialize` to accept strings
//! through a `thread_local!` table, this module wraps the RON deserializer via
//! [`serde::de::DeserializeSeed`] with an explicit `&mut LegacyAssetKeys`
//! context when loading a pre-v9 archive. Only the two legacy `AssetId` sites
//! (`Document::media_assets` tuple keys and `Layer::audio -> AudioSource::asset_id`)
//! have strings interned into minted `AssetId`s; everything else delegates
//! directly to the underlying RON deserializer.

use std::collections::HashMap;
use std::fmt;

use ravel_core::composition::Document;
use ravel_core::id::AssetId;
use serde::Deserialize;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};

/// The pre-v9 asset keys seen during one deserialization, and the ids minted
/// for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyAssetKeys {
    by_name: HashMap<String, AssetId>,
}

impl LegacyAssetKeys {
    /// The id minted for the pre-v9 key `name`, if the document carried one.
    pub fn id_of(&self, name: &str) -> Option<AssetId> {
        self.by_name.get(name).copied()
    }

    /// The pre-v9 key that produced `id`.
    pub fn name_of(&self, id: AssetId) -> Option<&str> {
        self.by_name
            .iter()
            .find_map(|(name, minted)| (*minted == id).then_some(name.as_str()))
    }

    /// Whether the deserialization saw no pre-v9 key at all.
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// Mint — or reuse — the [`AssetId`] standing in for the pre-v9 key `name`.
    ///
    /// The empty string is the pre-v9 spelling of "no asset", so it maps to
    /// [`AssetId::UNSET`] without consuming an id.
    pub(crate) fn intern(&mut self, name: &str) -> AssetId {
        if name.is_empty() {
            return AssetId::UNSET;
        }
        *self
            .by_name
            .entry(name.to_string())
            .or_insert_with(AssetId::next)
    }
}

/// Deserialize a pre-v9 [`Document`] from RON using `options`, interning any
/// legacy string asset keys into the returned [`LegacyAssetKeys`] table with
/// zero thread-local state.
pub fn deserialize_legacy_document(
    options: &ron::Options,
    text: &str,
) -> Result<(Document, LegacyAssetKeys), ron::error::SpannedError> {
    let mut keys = LegacyAssetKeys::default();
    let doc = options.from_str_seed(text, LegacyDocumentSeed { keys: &mut keys })?;
    Ok((doc, keys))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RewriteMode {
    Document,
    CompositionsSeq,
    CompositionPair,
    Composition,
    LayersSeq,
    Layer,
    AudioOption,
    AudioSource,
    MediaAssetsSeq,
    MediaAssetPair,
    InterceptAssetId,
}

struct LegacyDocumentSeed<'a> {
    keys: &'a mut LegacyAssetKeys,
}

impl<'de> DeserializeSeed<'de> for LegacyDocumentSeed<'_> {
    type Value = Document;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        Document::deserialize(LegacyAssetDeserializer {
            inner: deserializer,
            keys: self.keys,
            mode: RewriteMode::Document,
        })
    }
}

struct ModeSeed<'a, S> {
    inner: S,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for ModeSeed<'_, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        self.inner.deserialize(LegacyAssetDeserializer {
            inner: deserializer,
            keys: self.keys,
            mode: self.mode,
        })
    }
}

struct LegacyAssetDeserializer<'a, D> {
    inner: D,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for LegacyAssetDeserializer<'_, D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.mode {
            RewriteMode::InterceptAssetId => self.inner.deserialize_any(AssetIdInterceptVisitor {
                inner: visitor,
                keys: self.keys,
            }),
            _ => self.inner.deserialize_any(visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.mode {
            RewriteMode::Document
            | RewriteMode::Composition
            | RewriteMode::Layer
            | RewriteMode::AudioSource => self.inner.deserialize_struct(
                name,
                fields,
                StructVisitor {
                    inner: visitor,
                    keys: self.keys,
                    mode: self.mode,
                },
            ),
            _ => self.inner.deserialize_struct(name, fields, visitor),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.mode {
            RewriteMode::CompositionsSeq | RewriteMode::LayersSeq | RewriteMode::MediaAssetsSeq => {
                self.inner.deserialize_seq(SeqVisitor {
                    inner: visitor,
                    keys: self.keys,
                    mode: self.mode,
                })
            }
            _ => self.inner.deserialize_seq(visitor),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.mode {
            RewriteMode::CompositionPair | RewriteMode::MediaAssetPair => {
                self.inner.deserialize_tuple(
                    len,
                    SeqVisitor {
                        inner: visitor,
                        keys: self.keys,
                        mode: self.mode,
                    },
                )
            }
            _ => self.inner.deserialize_tuple(len, visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.mode {
            RewriteMode::AudioOption => self.inner.deserialize_option(OptionVisitor {
                inner: visitor,
                keys: self.keys,
            }),
            _ => self.inner.deserialize_option(visitor),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct newtype_struct tuple_struct map enum
        identifier ignored_any
    }
}

struct OptionVisitor<'a, V> {
    inner: V,
    keys: &'a mut LegacyAssetKeys,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for OptionVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.inner.visit_none()
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        self.inner.visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        self.inner.visit_some(LegacyAssetDeserializer {
            inner: deserializer,
            keys: self.keys,
            mode: RewriteMode::AudioSource,
        })
    }
}

struct SeqVisitor<'a, V> {
    inner: V,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for SeqVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        self.inner.visit_seq(ModeSeqAccess {
            inner: seq,
            keys: self.keys,
            mode: self.mode,
            index: 0,
        })
    }
}

struct ModeSeqAccess<'a, A> {
    inner: A,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
    index: usize,
}

impl<'de, A: SeqAccess<'de>> SeqAccess<'de> for ModeSeqAccess<'_, A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        let idx = self.index;
        self.index += 1;
        let child_mode = match (self.mode, idx) {
            (RewriteMode::CompositionsSeq, _) => Some(RewriteMode::CompositionPair),
            (RewriteMode::CompositionPair, 1) => Some(RewriteMode::Composition),
            (RewriteMode::LayersSeq, _) => Some(RewriteMode::Layer),
            (RewriteMode::MediaAssetsSeq, _) => Some(RewriteMode::MediaAssetPair),
            (RewriteMode::MediaAssetPair, 0) => Some(RewriteMode::InterceptAssetId),
            _ => None,
        };
        match child_mode {
            Some(mode) => self.inner.next_element_seed(ModeSeed {
                inner: seed,
                keys: self.keys,
                mode,
            }),
            None => self.inner.next_element_seed(seed),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

struct StructVisitor<'a, V> {
    inner: V,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for StructVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.inner.visit_map(ModeMapAccess {
            inner: map,
            keys: self.keys,
            mode: self.mode,
            last_field: None,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        // Positional struct syntax fallback (rare in RON; AudioSource has
        // `asset_id` at position 0).
        if self.mode == RewriteMode::AudioSource {
            self.inner.visit_seq(ModeSeqAccess {
                inner: seq,
                keys: self.keys,
                mode: RewriteMode::MediaAssetPair,
                index: 0,
            })
        } else {
            self.inner.visit_seq(seq)
        }
    }
}

struct ModeMapAccess<'a, A> {
    inner: A,
    keys: &'a mut LegacyAssetKeys,
    mode: RewriteMode,
    last_field: Option<String>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ModeMapAccess<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        self.last_field = None;
        self.inner.next_key_seed(PeekingKeySeed {
            inner: seed,
            captured: &mut self.last_field,
        })
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        let child_mode = match (self.mode, self.last_field.as_deref()) {
            (RewriteMode::Document, Some("compositions")) => Some(RewriteMode::CompositionsSeq),
            (RewriteMode::Document, Some("media_assets")) => Some(RewriteMode::MediaAssetsSeq),
            (RewriteMode::Composition, Some("layers")) => Some(RewriteMode::LayersSeq),
            (RewriteMode::Layer, Some("audio")) => Some(RewriteMode::AudioOption),
            (RewriteMode::AudioSource, Some("asset_id")) => Some(RewriteMode::InterceptAssetId),
            _ => None,
        };
        match child_mode {
            Some(mode) => self.inner.next_value_seed(ModeSeed {
                inner: seed,
                keys: self.keys,
                mode,
            }),
            None => self.inner.next_value_seed(seed),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

struct PeekingKeySeed<'a, S> {
    inner: S,
    captured: &'a mut Option<String>,
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for PeekingKeySeed<'_, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        self.inner.deserialize(PeekingKeyDeserializer {
            inner: deserializer,
            captured: self.captured,
        })
    }
}

struct PeekingKeyDeserializer<'a, D> {
    inner: D,
    captured: &'a mut Option<String>,
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for PeekingKeyDeserializer<'_, D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_any(PeekingKeyVisitor {
            inner: visitor,
            captured: self.captured,
        })
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_identifier(PeekingKeyVisitor {
            inner: visitor,
            captured: self.captured,
        })
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_str(PeekingKeyVisitor {
            inner: visitor,
            captured: self.captured,
        })
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_string(PeekingKeyVisitor {
            inner: visitor,
            captured: self.captured,
        })
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum ignored_any
    }
}

struct PeekingKeyVisitor<'a, V> {
    inner: V,
    captured: &'a mut Option<String>,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for PeekingKeyVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        *self.captured = Some(v.to_string());
        self.inner.visit_str(v)
    }

    fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
        *self.captured = Some(v.to_string());
        self.inner.visit_borrowed_str(v)
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        *self.captured = Some(v.clone());
        self.inner.visit_string(v)
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
        if let Ok(s) = std::str::from_utf8(v) {
            *self.captured = Some(s.to_string());
        }
        self.inner.visit_bytes(v)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        self.inner.visit_u64(v)
    }
}

struct AssetIdInterceptVisitor<'a, V> {
    inner: V,
    keys: &'a mut LegacyAssetKeys,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for AssetIdInterceptVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(formatter)
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        self.inner.visit_u64(value)
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        self.inner.visit_i64(value)
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        let id = self.keys.intern(value);
        self.inner.visit_u64(id.raw())
    }

    fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
        let id = self.keys.intern(value);
        self.inner.visit_u64(id.raw())
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        let id = self.keys.intern(&value);
        self.inner.visit_u64(id.raw())
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        self.inner.visit_newtype_struct(LegacyAssetDeserializer {
            inner: deserializer,
            keys: self.keys,
            mode: RewriteMode::InterceptAssetId,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        self.inner.visit_seq(seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ravel_core::composition::{AudioSource, Composition, Layer};
    use ravel_core::graph::Graph;
    use ravel_core::id::{CompId, LayerId};
    use ravel_core::types::FrameRate;

    #[test]
    fn the_same_legacy_key_interns_to_one_id() {
        let mut keys = LegacyAssetKeys::default();
        let first = keys.intern("plate");
        let second = keys.intern("plate");
        assert_eq!(first, second, "one key, one asset");
        assert_eq!(keys.id_of("plate"), Some(first));
        assert_eq!(keys.name_of(first), Some("plate"));
    }

    #[test]
    fn different_legacy_keys_intern_to_different_ids() {
        let mut keys = LegacyAssetKeys::default();
        assert_ne!(keys.intern("plate"), keys.intern("still"));
    }

    #[test]
    fn the_empty_key_is_the_unset_id_and_is_not_recorded() {
        let mut keys = LegacyAssetKeys::default();
        let id = keys.intern("");
        assert_eq!(id, AssetId::UNSET);
        assert!(keys.is_empty(), "\"no asset\" is not an asset");
    }

    #[test]
    fn separate_tables_do_not_share_ids() {
        let mut a = LegacyAssetKeys::default();
        let mut b = LegacyAssetKeys::default();
        assert_ne!(a.intern("plate"), b.intern("plate"));
    }

    #[test]
    fn legacy_document_deserialization_matches_audio_and_asset_table_keys() {
        let mut layer = Layer::new(LayerId::new(10), "Audio", Graph::new());
        layer.audio = Some(AudioSource::new(AssetId::new(999), 0));
        let comp = Composition::new(CompId::new(1), "Comp", (64, 64), FrameRate::new(30, 1), 60)
            .add_layer(layer);
        let doc = Document::new()
            .with_composition(comp)
            .with_media_asset(AssetId::new(999), "/tmp/clip.wav");
        let v9_ron = crate::document_to_ron(&doc).unwrap();
        // Rewrite both numeric AssetId(999) sites back to pre-v9 string `"clip"`.
        let v8_ron = v9_ron
            .replace("asset_id: AssetId(999)", "asset_id: \"clip\"")
            .replace("(AssetId(999),", "(\"clip\",")
            .replace("asset_id: (999)", "asset_id: \"clip\"")
            .replace("((999),", "(\"clip\",")
            .replace("asset_id: 999", "asset_id: \"clip\"")
            .replace("(999,", "(\"clip\",");
        assert!(
            v8_ron.contains("\"clip\""),
            "fixture rewritten to v8: {v8_ron}"
        );

        let (parsed, keys) =
            deserialize_legacy_document(&crate::ron_options(), &v8_ron).expect("parse v8");
        let minted = keys.id_of("clip").expect("minted id for clip");
        assert_ne!(minted, AssetId::UNSET);
        assert!(parsed.get_media_asset(minted).is_some());
        let audio_id = parsed.get_composition(CompId::new(1)).unwrap().layers[0]
            .audio
            .as_ref()
            .unwrap()
            .asset_id;
        assert_eq!(audio_id, minted);
    }
}
