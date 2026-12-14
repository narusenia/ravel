// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lightweight i18n system for Ravel.
//!
//! Loads TOML locale files, resolves dotted keys via the [`t!`] macro,
//! and supports runtime language switching with English fallback.
//!
//! ## Snapshot architecture (`SWEEP-4-08`, `MED-APP-51`)
//!
//! Active catalogs are published as immutable `Arc<LocaleStore>` snapshots
//! stamped with a monotonically increasing generation number. Each thread
//! caches the last snapshot it saw and only takes the global read lock when
//! `GLOBAL_GENERATION` advances (startup and runtime language switches), so
//! the thousands of `t!()` calls in UI `render` paths run lock-free.
//!
//! Tests that need independent locales in parallel can bind a
//! [`LocaleSnapshot`] to the current thread with [`enter_scope`] or
//! [`with_snapshot`]. While a scope is active on a thread, every read and
//! write (`translate`, `current_locale`, `set_locale`, `init`) on that thread
//! resolves against the thread-local snapshot without touching the process
//! global or interfering with other threads.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::{Context, Result};

/// A flattened locale catalog: `"menu.file.new"` → `"New"`.
type Catalog = HashMap<String, String>;

/// Monotonic generator for every snapshot (both global and thread-scoped) so
/// callers comparing [`generation`] always see a distinct value after any
/// locale or catalog change.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Generation of the currently published process-global [`LocaleStore`].
/// `0` denotes the initial empty store installed before [`init`].
static GLOBAL_GENERATION: AtomicU64 = AtomicU64::new(0);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// Process-global locale store, published as copy-on-write `Arc<LocaleStore>`
/// snapshots. Writers hold the write lock only to install a new `Arc` and
/// bump `GLOBAL_GENERATION`.
fn global_store() -> &'static RwLock<Arc<LocaleStore>> {
    static STORE: OnceLock<RwLock<Arc<LocaleStore>>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(Arc::new(LocaleStore::empty(0))))
}

struct ThreadLocaleState {
    /// Thread-local override installed by [`enter_scope`]. When `Some`, all
    /// reads and writes on this thread target this snapshot instead of the
    /// process-global store.
    scoped: Option<Arc<LocaleStore>>,
    /// Generation of `cached_global`.
    cached_gen: u64,
    /// Cached `Arc<LocaleStore>` of the process-global snapshot.
    cached_global: Option<Arc<LocaleStore>>,
}

thread_local! {
    static THREAD_STATE: RefCell<ThreadLocaleState> = const {
        RefCell::new(ThreadLocaleState {
            scoped: None,
            cached_gen: u64::MAX,
            cached_global: None,
        })
    };
}

#[derive(Debug)]
struct LocaleStore {
    generation: u64,
    current: String,
    catalogs: Arc<HashMap<String, Catalog>>,
    locale_dir: Option<PathBuf>,
}

impl LocaleStore {
    fn empty(generation: u64) -> Self {
        Self {
            generation,
            current: String::new(),
            catalogs: Arc::new(HashMap::new()),
            locale_dir: None,
        }
    }

    fn load_from_dir(locale_dir: &Path, default_locale: &str, generation: u64) -> Result<Self> {
        let mut catalogs = HashMap::new();
        let entries = std::fs::read_dir(locale_dir)
            .with_context(|| format!("reading locale dir: {}", locale_dir.display()))?;

        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "toml")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                let catalog = load_toml_catalog(&path)?;
                tracing::info!(locale = stem, keys = catalog.len(), "loaded locale");
                catalogs.insert(stem.to_string(), catalog);
            }
        }

        if !catalogs.contains_key(default_locale) {
            anyhow::bail!(
                "default locale '{}' not found in {}",
                default_locale,
                locale_dir.display()
            );
        }

        Ok(Self {
            generation,
            current: default_locale.to_string(),
            catalogs: Arc::new(catalogs),
            locale_dir: Some(locale_dir.to_path_buf()),
        })
    }

    fn switch_locale(&self, locale: &str, generation: u64) -> Result<Self> {
        if self.catalogs.contains_key(locale) {
            return Ok(Self {
                generation,
                current: locale.to_string(),
                catalogs: Arc::clone(&self.catalogs),
                locale_dir: self.locale_dir.clone(),
            });
        }

        if let Some(dir) = &self.locale_dir {
            let path = dir.join(format!("{locale}.toml"));
            if path.exists() {
                let catalog = load_toml_catalog(&path)?;
                tracing::info!(locale, keys = catalog.len(), "loaded locale on demand");
                let mut catalogs = (*self.catalogs).clone();
                catalogs.insert(locale.to_string(), catalog);
                return Ok(Self {
                    generation,
                    current: locale.to_string(),
                    catalogs: Arc::new(catalogs),
                    locale_dir: self.locale_dir.clone(),
                });
            }
            anyhow::bail!("locale '{locale}' not found");
        }

        anyhow::bail!("locale '{locale}' not loaded and no locale dir configured");
    }

    fn get_str<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(catalog) = self.catalogs.get(&self.current)
            && let Some(val) = catalog.get(key)
        {
            return val.as_str();
        }
        if self.current != "en"
            && let Some(en) = self.catalogs.get("en")
            && let Some(val) = en.get(key)
        {
            return val.as_str();
        }
        key
    }

    fn get(&self, key: &str) -> String {
        self.get_str(key).to_string()
    }

    /// Count-aware lookup using the `*_one` singular convention (`LOW-APP-28` / `SWEEP-5-15`).
    ///
    /// When `count == 1`, looks up `{key}_one` in the active locale first, then
    /// `{key}` in the active locale (so languages without singular/plural
    /// inflection such as Japanese keep one entry and never fall back to English
    /// for `count == 1`), then English `{key}_one`, then English `{key}`, then
    /// the raw `key`. Replaces `{count}` with the decimal count.
    fn get_count(&self, key: &str, count: u64) -> String {
        let singular_key = (count == 1).then(|| format!("{key}_one"));
        let template = if let Some(catalog) = self.catalogs.get(&self.current) {
            singular_key
                .as_deref()
                .and_then(|k| catalog.get(k))
                .or_else(|| catalog.get(key))
                .map(String::as_str)
        } else {
            None
        }
        .or_else(|| {
            if self.current != "en" {
                self.catalogs.get("en").and_then(|en| {
                    singular_key
                        .as_deref()
                        .and_then(|k| en.get(k))
                        .or_else(|| en.get(key))
                        .map(String::as_str)
                })
            } else {
                None
            }
        })
        .unwrap_or(key);
        template.replace("{count}", &count.to_string())
    }

    fn display_name(&self, locale: &str) -> Option<&str> {
        self.catalogs
            .get(locale)?
            .get("language.name")
            .map(String::as_str)
    }
}

/// Runs `f` against the active [`LocaleStore`] on this thread.
///
/// Fast path: zero locks when either a thread-local scope is active or the
/// thread-local cache's generation matches `GLOBAL_GENERATION`.
fn with_active_store<R>(f: impl FnOnce(&LocaleStore) -> R) -> R {
    THREAD_STATE.with(|cell| {
        let state = cell.borrow();
        if let Some(ref scoped) = state.scoped {
            return f(scoped);
        }
        let global_gen = GLOBAL_GENERATION.load(Ordering::Acquire);
        if state.cached_gen == global_gen
            && let Some(ref cached) = state.cached_global
        {
            return f(cached);
        }
        drop(state);

        let snapshot = Arc::clone(&global_store().read().expect("i18n lock poisoned"));
        let result = f(&snapshot);
        let mut state = cell.borrow_mut();
        state.cached_gen = snapshot.generation;
        state.cached_global = Some(snapshot);
        result
    })
}

/// Returns a cheap `Arc` clone of the active [`LocaleStore`] on this thread.
fn active_store_arc() -> Arc<LocaleStore> {
    THREAD_STATE.with(|cell| {
        let state = cell.borrow();
        if let Some(ref scoped) = state.scoped {
            return Arc::clone(scoped);
        }
        let global_gen = GLOBAL_GENERATION.load(Ordering::Acquire);
        if state.cached_gen == global_gen
            && let Some(ref cached) = state.cached_global
        {
            return Arc::clone(cached);
        }
        drop(state);

        let snapshot = Arc::clone(&global_store().read().expect("i18n lock poisoned"));
        let mut state = cell.borrow_mut();
        state.cached_gen = snapshot.generation;
        state.cached_global = Some(Arc::clone(&snapshot));
        snapshot
    })
}

/// Immutable, `Arc`-backed snapshot of loaded locale catalogs and an active
/// locale code.
///
/// Cloning a snapshot is an O(1) reference-count increment. Bind a snapshot
/// to the current thread with [`enter_scope`] or [`with_snapshot`] to isolate
/// tests or background work from the process-global locale.
#[derive(Clone, Debug)]
pub struct LocaleSnapshot(Arc<LocaleStore>);

impl LocaleSnapshot {
    /// Creates an empty snapshot with no loaded catalogs and no active locale.
    pub fn empty() -> Self {
        Self(Arc::new(LocaleStore::empty(next_generation())))
    }

    /// Loads all `*.toml` catalogs from `locale_dir` into a standalone
    /// snapshot without modifying the process-global store.
    pub fn load(locale_dir: &Path, default_locale: &str) -> Result<Self> {
        let store = LocaleStore::load_from_dir(locale_dir, default_locale, next_generation())?;
        Ok(Self(Arc::new(store)))
    }

    /// Captures the snapshot currently active on this thread (thread-local
    /// scope if one is entered, otherwise the process-global snapshot).
    pub fn current() -> Self {
        Self(active_store_arc())
    }

    /// Returns a new snapshot sharing the loaded catalogs with `locale`
    /// selected as active (loading `<locale>.toml` on demand if needed).
    pub fn with_locale(&self, locale: &str) -> Result<Self> {
        if self.0.current == locale && self.0.catalogs.contains_key(locale) {
            return Ok(self.clone());
        }
        let store = self.0.switch_locale(locale, next_generation())?;
        Ok(Self(Arc::new(store)))
    }

    /// Monotonic generation stamp of this snapshot.
    pub fn generation(&self) -> u64 {
        self.0.generation
    }

    /// Active locale code of this snapshot (e.g. `"en"`, `"ja"`).
    pub fn current_locale(&self) -> &str {
        &self.0.current
    }

    /// Looks up `key` in this snapshot's active locale, falling back to
    /// English and then the raw key.
    pub fn translate(&self, key: &str) -> String {
        self.0.get(key)
    }

    /// Count-aware translation using the `*_one` singular convention,
    /// substituting `{count}` with `count`.
    pub fn translate_count(&self, key: &str, count: u64) -> String {
        self.0.get_count(key, count)
    }

    /// Returns the loaded locale codes in arbitrary order.
    pub fn available_locales(&self) -> Vec<String> {
        self.0.catalogs.keys().cloned().collect()
    }

    /// Returns the self-name (`language.name`) of `locale` in this snapshot.
    pub fn locale_display_name(&self, locale: &str) -> Option<&str> {
        self.0.display_name(locale)
    }
}

/// RAII guard restoring the previous thread-local locale scope when dropped.
///
/// Intentionally `!Send` so the scope is always unwound on the thread that
/// entered it.
pub struct ScopedLocaleGuard {
    previous: Option<Arc<LocaleStore>>,
    _not_send: PhantomData<*const ()>,
}

impl Drop for ScopedLocaleGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        THREAD_STATE.with(|cell| {
            cell.borrow_mut().scoped = previous;
        });
    }
}

/// Installs `snapshot` as the active locale store for the current thread until
/// the returned [`ScopedLocaleGuard`] is dropped.
///
/// Nested scopes are supported; dropping an inner guard restores the outer
/// scope. While scoped, [`init`] and [`set_locale`] mutate only the current
/// thread's scope so parallel tests never interfere with each other or the
/// process-global store.
pub fn enter_scope(snapshot: LocaleSnapshot) -> ScopedLocaleGuard {
    let previous = THREAD_STATE.with(|cell| cell.borrow_mut().scoped.replace(snapshot.0));
    ScopedLocaleGuard {
        previous,
        _not_send: PhantomData,
    }
}

/// Runs `f` with `snapshot` installed as the current thread's active locale
/// store, restoring the previous scope even if `f` panics.
pub fn with_snapshot<R>(snapshot: LocaleSnapshot, f: impl FnOnce() -> R) -> R {
    let _guard = enter_scope(snapshot);
    f()
}

/// Returns the generation stamp of the active locale snapshot on this thread.
///
/// Changes monotonically whenever [`init`], [`set_locale`], or a thread-local
/// scope swaps the active locale or catalogs, allowing UI caches to detect
/// runtime language switches in O(1).
pub fn generation() -> u64 {
    THREAD_STATE.with(|cell| {
        let state = cell.borrow();
        if let Some(ref scoped) = state.scoped {
            return scoped.generation;
        }
        GLOBAL_GENERATION.load(Ordering::Acquire)
    })
}

/// Looks up a translation key in the current locale.
///
/// Falls back to English, then to the raw key.
pub fn translate(key: &str) -> String {
    with_active_store(|store| store.get(key))
}

/// Returns the currently active locale code (e.g. `"en"`, `"ja"`).
pub fn current_locale() -> String {
    with_active_store(|store| store.current.clone())
}

/// Returns the list of loaded locale codes.
///
/// The order is that of a `HashMap`'s keys and therefore arbitrary: a caller
/// that shows the list has to sort it.
pub fn available_locales() -> Vec<String> {
    with_active_store(|store| store.catalogs.keys().cloned().collect())
}

/// The name a locale gives itself, from the `language.name` key of its own
/// catalog (`"English"`, `"日本語"`).
///
/// A language picker labels each choice in that language rather than in the one
/// currently active, so a reader who cannot read the current UI can still find
/// their own — the usual reason someone opens the picker at all. Returns `None`
/// when the locale is not loaded or its catalog omits the key, which leaves the
/// caller to fall back to the bare code.
pub fn locale_display_name(locale: &str) -> Option<String> {
    with_active_store(|store| store.display_name(locale).map(str::to_owned))
}

/// Initializes the i18n system by loading all `*.toml` files from `locale_dir`.
///
/// Sets the active locale to `default_locale`. Call this once at startup before
/// any `t!()` invocations. If a thread-local scope is active via
/// [`enter_scope`], updates only that scope.
pub fn init(locale_dir: &Path, default_locale: &str) -> Result<()> {
    // Load and parse TOML files outside any lock.
    let mut new_store = LocaleStore::load_from_dir(locale_dir, default_locale, 0)?;

    let scoped = THREAD_STATE.with(|cell| cell.borrow().scoped.is_some());
    if scoped {
        new_store.generation = next_generation();
        THREAD_STATE.with(|cell| {
            cell.borrow_mut().scoped = Some(Arc::new(new_store));
        });
        return Ok(());
    }

    let mut guard = global_store().write().expect("i18n lock poisoned");
    let generation = next_generation();
    new_store.generation = generation;
    *guard = Arc::new(new_store);
    GLOBAL_GENERATION.store(generation, Ordering::Release);
    Ok(())
}

/// Switches the active locale at runtime.
///
/// Returns an error if the locale has not been loaded and cannot be loaded on
/// demand from the configured locale directory. If a thread-local scope is
/// active via [`enter_scope`], switches only that thread's scope.
pub fn set_locale(locale: &str) -> Result<()> {
    let scoped = THREAD_STATE.with(|cell| cell.borrow().scoped.clone());
    if let Some(current) = scoped {
        if current.current == locale && current.catalogs.contains_key(locale) {
            return Ok(());
        }
        let updated = current.switch_locale(locale, next_generation())?;
        THREAD_STATE.with(|cell| {
            cell.borrow_mut().scoped = Some(Arc::new(updated));
        });
        return Ok(());
    }

    let mut guard = global_store().write().expect("i18n lock poisoned");
    if guard.current == locale && guard.catalogs.contains_key(locale) {
        return Ok(());
    }
    let generation = next_generation();
    let updated = guard.switch_locale(locale, generation)?;
    *guard = Arc::new(updated);
    GLOBAL_GENERATION.store(generation, Ordering::Release);
    Ok(())
}

/// Loads a TOML file and flattens nested tables into dot-separated keys.
fn load_toml_catalog(path: &Path) -> Result<Catalog> {
    let content =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let table: toml::Table = content
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    let mut catalog = Catalog::new();
    flatten_toml(&table, &mut String::new(), &mut catalog);
    Ok(catalog)
}

/// Recursively flattens a TOML table into dot-separated keys.
///
/// `[menu.file] new = "New"` becomes `"menu.file.new"` → `"New"`.
/// Keys named `_self` are stored without the suffix, so
/// `[panel.properties] _self = "Properties"` becomes `"panel.properties"`.
fn flatten_toml(table: &toml::Table, prefix: &mut String, out: &mut Catalog) {
    for (key, value) in table {
        let full_key = if prefix.is_empty() {
            key.clone()
        } else if key == "_self" {
            prefix.clone()
        } else {
            format!("{prefix}.{key}")
        };

        match value {
            toml::Value::String(s) => {
                out.insert(full_key, s.clone());
            }
            toml::Value::Table(sub) => {
                flatten_toml(sub, &mut full_key.clone(), out);
            }
            _ => {
                tracing::warn!(key = %full_key, "ignoring non-string/table value in locale");
            }
        }
    }
}

/// Translates a dotted i18n key using the current locale.
///
/// Falls back to the English locale, then to the raw key.
///
/// # Examples
///
/// ```ignore
/// use ravel_i18n::t;
/// let label = t!("menu.file.new"); // "New" (en) or "新規" (ja)
/// ```
#[macro_export]
macro_rules! t {
    ($key:expr) => {
        $crate::translate($key)
    };
}

/// Count-aware translation using the `*_one` singular convention (`LOW-APP-28`).
///
/// When `count == 1`, resolves `{key}_one` in the active locale before falling
/// back to `{key}` in the active locale (so locales without singular/plural
/// inflection keep one key), then English `{key}_one`, then English `{key}`.
/// Replaces `{count}` with the decimal count.
pub fn translate_count(key: &str, count: u64) -> String {
    with_active_store(|store| store.get_count(key, count))
}

/// Macro shorthand for [`translate_count`].
#[macro_export]
macro_rules! t_count {
    ($key:expr, $count:expr) => {
        $crate::translate_count($key, $count)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Barrier, Mutex};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn setup_test_locales(dir: &Path) {
        let en = dir.join("en.toml");
        let ja = dir.join("ja.toml");

        let mut f = std::fs::File::create(&en).unwrap();
        writeln!(
            f,
            r#"
[language]
name = "English"

[menu.file]
new = "New"
open = "Open…"

[panel]
outliner = "Outliner"

[panel.properties]
_self = "Properties"
empty = "No node selected"
"#
        )
        .unwrap();

        let mut f = std::fs::File::create(&ja).unwrap();
        writeln!(
            f,
            r#"
[language]
name = "日本語"

[menu.file]
new = "新規"
open = "開く…"

[panel]
outliner = "アウトライナー"

[panel.properties]
_self = "プロパティ"
empty = "ノード未選択"
"#
        )
        .unwrap();
    }

    #[test]
    fn translate_english() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "en").unwrap();

        assert_eq!(translate("menu.file.new"), "New");
        assert_eq!(translate("panel.outliner"), "Outliner");
        assert_eq!(translate("panel.properties"), "Properties");
        assert_eq!(translate("panel.properties.empty"), "No node selected");
    }

    #[test]
    fn translate_japanese_with_fallback() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "ja").unwrap();

        assert_eq!(translate("menu.file.new"), "新規");
        assert_eq!(translate("nonexistent.key"), "nonexistent.key");
    }

    #[test]
    fn set_locale_switches_language() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "en").unwrap();

        let gen_en = generation();
        assert_eq!(translate("menu.file.new"), "New");
        set_locale("ja").unwrap();
        let gen_ja = generation();
        assert_ne!(gen_en, gen_ja);
        assert_eq!(translate("menu.file.new"), "新規");
        set_locale("en").unwrap();
        assert_ne!(gen_ja, generation());
        assert_eq!(translate("menu.file.new"), "New");
    }

    #[test]
    fn self_key_flattens_correctly() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "en").unwrap();

        assert_eq!(translate("panel.properties"), "Properties");
        assert_eq!(translate("panel.properties.empty"), "No node selected");
    }

    #[test]
    fn t_macro_works() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "en").unwrap();

        let val = t!("menu.file.new");
        assert_eq!(val, "New");
    }

    /// A language picker labels each locale in its own language, so the name
    /// comes from the target catalog and not from the active one.
    #[test]
    fn locale_display_name_reads_the_target_catalog() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        init(dir.path(), "en").unwrap();

        assert_eq!(locale_display_name("ja").as_deref(), Some("日本語"));
        assert_eq!(locale_display_name("en").as_deref(), Some("English"));
        // Switching the active locale does not change what a locale calls
        // itself.
        set_locale("ja").unwrap();
        assert_eq!(locale_display_name("en").as_deref(), Some("English"));
        // A locale that is not loaded has no name to give, and neither does a
        // catalog without the key: the caller falls back to the code.
        assert_eq!(locale_display_name("fr"), None);
    }

    #[test]
    fn missing_locale_errors() {
        let _lock = TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        assert!(init(dir.path(), "fr").is_err());
    }

    /// Two threads running concurrently with different scoped locales — and
    /// switching locales via `set_locale` inside their scopes — must never
    /// observe each other's locale or mutate the process-global store
    /// (`SWEEP-4-08`).
    #[test]
    fn parallel_scoped_locales_do_not_interfere() {
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        let en_snap = LocaleSnapshot::load(dir.path(), "en").unwrap();
        let ja_snap = en_snap.with_locale("ja").unwrap();

        let barrier = Arc::new(Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let snap1 = en_snap.clone();
        let t1 = std::thread::spawn(move || {
            let _guard = enter_scope(snap1);
            for round in 0..32 {
                assert_eq!(current_locale(), "en");
                assert_eq!(t!("menu.file.new"), "New");
                b1.wait();
                if round % 2 == 0 {
                    set_locale("ja").unwrap();
                    assert_eq!(current_locale(), "ja");
                    assert_eq!(t!("menu.file.new"), "新規");
                }
                b1.wait();
                if round % 2 == 0 {
                    set_locale("en").unwrap();
                }
                assert_eq!(current_locale(), "en");
                assert_eq!(t!("panel.properties"), "Properties");
                b1.wait();
            }
        });

        let b2 = Arc::clone(&barrier);
        let snap2 = ja_snap.clone();
        let t2 = std::thread::spawn(move || {
            let _guard = enter_scope(snap2);
            for _ in 0..32 {
                assert_eq!(current_locale(), "ja");
                assert_eq!(t!("menu.file.new"), "新規");
                b2.wait();
                // Even while thread 1 flips between en and ja, thread 2 stays on ja.
                assert_eq!(current_locale(), "ja");
                assert_eq!(t!("panel.outliner"), "アウトライナー");
                b2.wait();
                assert_eq!(current_locale(), "ja");
                assert_eq!(t!("panel.properties"), "プロパティ");
                b2.wait();
            }
        });

        t1.join().expect("thread 1 panicked");
        t2.join().expect("thread 2 panicked");
    }

    /// Nested scopes restore the outer scope on drop — including across a
    /// panic unwind.
    #[test]
    fn nested_scoped_locales_unwind_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        setup_test_locales(dir.path());
        let en_snap = LocaleSnapshot::load(dir.path(), "en").unwrap();
        let ja_snap = en_snap.with_locale("ja").unwrap();

        with_snapshot(en_snap, || {
            assert_eq!(t!("menu.file.new"), "New");
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_snapshot(ja_snap.clone(), || {
                    assert_eq!(t!("menu.file.new"), "新規");
                    panic!("simulated failure inside inner scope");
                });
            }));
            assert!(caught.is_err());
            assert_eq!(current_locale(), "en");
            assert_eq!(t!("menu.file.new"), "New");
        });
    }

    /// Quoted compound table names (node type keys like `field.noise`)
    /// flatten into single dot-separated keys — the contract
    /// `ravel-ui::node_locale` builds its `node.<type_key>.*` keys against.
    #[test]
    fn quoted_compound_keys_flatten_correctly() {
        let table: toml::Table = r#"
[node."field.noise"]
label = "Noise Field"

[node."field.noise".params]
frequency = "Spatial frequency."
"#
        .parse()
        .expect("valid TOML");
        let mut catalog = Catalog::new();
        flatten_toml(&table, &mut String::new(), &mut catalog);

        assert_eq!(
            catalog.get("node.field.noise.label").map(String::as_str),
            Some("Noise Field")
        );
        assert_eq!(
            catalog
                .get("node.field.noise.params.frequency")
                .map(String::as_str),
            Some("Spatial frequency.")
        );
    }
}
