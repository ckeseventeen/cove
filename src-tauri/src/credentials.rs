use crate::{
    direct,
    error::{NimbusError, Result},
    model::StoredAccount,
    proxy::CredentialCache,
    store::Store,
};
use keyring::Entry;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};
use uuid::Uuid;
use zeroize::Zeroizing;

static REFRESH: LazyLock<parking_lot::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);

fn account_lock(id: &str) -> Arc<tokio::sync::Mutex<()>> {
    REFRESH
        .lock()
        .entry(id.to_owned())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

pub fn forget_lock(id: &str) {
    REFRESH.lock().remove(id);
}

/// The service account secrets are saved under (named before Cove was Cove).
pub(crate) const SERVICE: &str = "app.nimbus.desktop";

/// A Windows credential holds 2,560 bytes, stored as UTF-16: 1,280 characters, fewer than a OneDrive
/// sign-in. Longer secrets are kept in numbered parts there; the Keychain takes them whole.
const PART: usize = if cfg!(windows) { 1000 } else { usize::MAX };
const PARTS_MARK: &str = "cove-parts:";
const PARTS_V2_MARK: &str = "cove-parts-v2:";

/// `value` cut into pieces of at most `limit` UTF-16 units, never inside a character.
fn split_secret(value: &str, limit: usize) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut units = 0;
    for character in value.chars() {
        if units + character.len_utf16() > limit {
            parts.push(String::new());
            units = 0;
        }
        units += character.len_utf16();
        parts.last_mut().expect("one part at least").push(character);
    }
    parts
}

fn part_name(user: &str, index: usize) -> String {
    format!("{user}#{index}")
}

fn part_v2_name(user: &str, gen: &str, index: usize) -> String {
    format!("{user}#g{gen}#{index}")
}

enum SavedLayout {
    Single,
    V1(usize),
    V2 { gen: String, count: usize },
}

fn parse_layout(value: &str) -> SavedLayout {
    if let Some(rest) = value.strip_prefix(PARTS_V2_MARK) {
        if let Some((gen, count)) = rest.split_once(':') {
            if let Ok(count) = count.parse::<usize>() {
                return SavedLayout::V2 {
                    gen: gen.to_owned(),
                    count,
                };
            }
        }
    }
    if let Some(count) = value
        .strip_prefix(PARTS_MARK)
        .and_then(|count| count.parse::<usize>().ok())
    {
        return SavedLayout::V1(count);
    }
    SavedLayout::Single
}

trait SecretBackend {
    fn get(&self, key: &str) -> keyring::Result<String>;
    fn set(&mut self, key: &str, value: &str) -> keyring::Result<()>;
    fn delete(&mut self, key: &str) -> keyring::Result<()>;
}

struct KeyringBackend<'a>(&'a str);

impl SecretBackend for KeyringBackend<'_> {
    fn get(&self, key: &str) -> keyring::Result<String> {
        Entry::new(self.0, key)?.get_password()
    }

    fn set(&mut self, key: &str, value: &str) -> keyring::Result<()> {
        Entry::new(self.0, key)?.set_password(value)
    }

    fn delete(&mut self, key: &str) -> keyring::Result<()> {
        Entry::new(self.0, key)?.delete_credential()
    }
}

fn secret_get_with(backend: &dyn SecretBackend, user: &str) -> keyring::Result<String> {
    let value = backend.get(user)?;
    match parse_layout(&value) {
        SavedLayout::Single => Ok(value),
        SavedLayout::V1(count) => {
            let mut joined = String::new();
            for index in 1..=count {
                joined.push_str(&backend.get(&part_name(user, index))?);
            }
            Ok(joined)
        }
        SavedLayout::V2 { gen, count } => {
            let mut joined = String::new();
            for index in 1..=count {
                joined.push_str(&backend.get(&part_v2_name(user, &gen, index))?);
            }
            Ok(joined)
        }
    }
}

fn delete_layout(backend: &mut dyn SecretBackend, user: &str, layout: SavedLayout) {
    match layout {
        SavedLayout::Single => {}
        SavedLayout::V1(count) => {
            for index in 1..=count {
                let _ = backend.delete(&part_name(user, index));
            }
        }
        SavedLayout::V2 { gen, count } => {
            for index in 1..=count {
                let _ = backend.delete(&part_v2_name(user, &gen, index));
            }
        }
    }
}

fn secret_set_with(
    backend: &mut dyn SecretBackend,
    user: &str,
    value: &str,
    limit: usize,
) -> keyring::Result<()> {
    let previous = backend
        .get(user)
        .ok()
        .map(|existing| parse_layout(&existing))
        .unwrap_or(SavedLayout::Single);
    let parts = split_secret(value, limit);
    if parts.len() == 1 {
        backend.set(user, value)?;
        delete_layout(backend, user, previous);
        return Ok(());
    }
    let gen = Uuid::new_v4().simple().to_string();
    for (index, part) in parts.iter().enumerate() {
        let key = part_v2_name(user, &gen, index + 1);
        if let Err(err) = backend.set(&key, part) {
            for written in 1..=index {
                let _ = backend.delete(&part_v2_name(user, &gen, written));
            }
            return Err(err);
        }
    }
    if let Err(err) = backend.set(user, &format!("{PARTS_V2_MARK}{gen}:{}", parts.len())) {
        for written in 1..=parts.len() {
            let _ = backend.delete(&part_v2_name(user, &gen, written));
        }
        return Err(err);
    }
    delete_layout(backend, user, previous);
    Ok(())
}

fn secret_delete_with(backend: &mut dyn SecretBackend, user: &str) {
    if let Ok(existing) = backend.get(user) {
        delete_layout(backend, user, parse_layout(&existing));
    }
    let _ = backend.delete(user);
}

/// A saved secret from the Keychain (macOS) or the Credential Manager (Windows).
pub(crate) fn secret_get(service: &str, user: &str) -> keyring::Result<String> {
    secret_get_with(&KeyringBackend(service), user)
}

/// Save a secret, replacing what was saved; parts the new one no longer needs are removed after.
pub(crate) fn secret_set(service: &str, user: &str, value: &str) -> keyring::Result<()> {
    secret_set_with(&mut KeyringBackend(service), user, value, PART)
}

/// Forget a secret and any parts of it; nothing saved is not an error.
pub(crate) fn secret_delete(service: &str, user: &str) {
    secret_delete_with(&mut KeyringBackend(service), user);
}

// One per-account refresh boundary shared by commands and the streaming proxy.
pub async fn get(
    store: &Arc<Store>,
    cache: &CredentialCache,
    id: &str,
) -> Result<(StoredAccount, Zeroizing<String>)> {
    let lock = account_lock(id);
    let _guard = lock.lock().await;
    let stored = store.get_account(id)?;
    if stored.account.provider == "local" {
        return Ok((stored, Zeroizing::new(String::new())));
    }
    let cached = cache.read().await.get(id).cloned();
    let credential = if let Some(value) = cached {
        value
    } else {
        let reference = stored.secret_ref.clone();
        let value = tokio::task::spawn_blocking(move || secret_get(SERVICE, &reference))
            .await
            .map_err(|e| NimbusError::Internal(e.to_string()))??;
        let value = Zeroizing::new(value);
        cache.write().await.insert(id.to_owned(), value.clone());
        value
    };
    let (token, updated) = direct::access_token(&stored.account.provider, credential.as_str()).await?;
    if let Some(updated) = updated {
        let reference = stored.secret_ref.clone();
        let secret = updated.clone();
        tokio::task::spawn_blocking(move || secret_set(SERVICE, &reference, secret.as_str()))
            .await
            .map_err(|e| NimbusError::Internal(e.to_string()))??;
        cache.write().await.insert(id.to_owned(), updated);
    }
    Ok((stored, token))
}

/// Replaces an account's saved password or token in place (reconnecting), inside the same
/// boundary so a refresh in flight cannot write the old login back.
pub async fn replace(
    cache: &CredentialCache,
    stored: &StoredAccount,
    secret: Zeroizing<String>,
) -> Result<()> {
    let lock = account_lock(&stored.account.id);
    let _guard = lock.lock().await;
    let reference = stored.secret_ref.clone();
    let value = secret.clone();
    tokio::task::spawn_blocking(move || secret_set(SERVICE, &reference, value.as_str()))
        .await
        .map_err(|e| NimbusError::Internal(e.to_string()))??;
    cache.write().await.insert(stored.account.id.clone(), secret);
    Ok(())
}

#[tauri::command]
pub(crate) async fn ai_key_load() -> Result<Option<String>> {
    tokio::task::spawn_blocking(|| {
        match secret_get("app.cove.desktop.ai", "last-used") {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}
#[tauri::command]
pub(crate) async fn ai_key_save(value: String) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let secret = Zeroizing::new(value);
        secret_set("app.cove.desktop.ai", "last-used", secret.as_str())?;
        Ok(())
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MemoryBackend {
        map: HashMap<String, String>,
        fail_after_writes: Option<usize>,
        writes: usize,
    }

    impl SecretBackend for MemoryBackend {
        fn get(&self, key: &str) -> keyring::Result<String> {
            self.map.get(key).cloned().ok_or(keyring::Error::NoEntry)
        }

        fn set(&mut self, key: &str, value: &str) -> keyring::Result<()> {
            self.writes += 1;
            if self.fail_after_writes.is_some_and(|limit| self.writes > limit) {
                return Err(keyring::Error::Invalid("write".into(), "simulated failure".into()));
            }
            self.map.insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn delete(&mut self, key: &str) -> keyring::Result<()> {
            self.map.remove(key);
            Ok(())
        }
    }

    #[test]
    fn long_secrets_split_without_breaking_characters() {
        assert_eq!(split_secret("short", 1000), vec!["short"]);
        let token = "a".repeat(2500);
        let parts = split_secret(&token, 1000);
        assert_eq!(parts.iter().map(String::len).collect::<Vec<_>>(), vec![1000, 1000, 500]);
        assert_eq!(parts.concat(), token);
        // "𝄞" takes two UTF-16 units and stays whole.
        assert_eq!(split_secret("ab𝄞c", 3), vec!["ab", "𝄞c"]);
        assert_eq!(split_secret("", 3), vec![""]);
    }

    #[test]
    fn v2_atomic_swap_preserves_old_value_on_failure_and_cleans_up_on_success() {
        let mut store = MemoryBackend::default();
        secret_set_with(&mut store, "acc", "initial-long-secret", 5).unwrap();
        assert_eq!(secret_get_with(&store, "acc").unwrap(), "initial-long-secret");
        let keys_before = store.map.len();

        // Simulate failure halfway through writing parts of the new secret.
        store.writes = 0;
        store.fail_after_writes = Some(1);
        assert!(secret_set_with(&mut store, "acc", "replacement-secret", 5).is_err());
        assert_eq!(secret_get_with(&store, "acc").unwrap(), "initial-long-secret");
        assert_eq!(store.map.len(), keys_before);

        // Once writes succeed, new secret is active and old generation parts are deleted.
        store.fail_after_writes = None;
        secret_set_with(&mut store, "acc", "replacement", 5).unwrap();
        assert_eq!(secret_get_with(&store, "acc").unwrap(), "replacement");
        assert_eq!(store.map.len(), 4); // pointer + 3 parts ("repla", "cemen", "t")

        // Reads legacy v1 and upgrades cleanly on rewrite.
        store.map.clear();
        store.map.insert("legacy".into(), "cove-parts:2".into());
        store.map.insert("legacy#1".into(), "old-".into());
        store.map.insert("legacy#2".into(), "val".into());
        assert_eq!(secret_get_with(&store, "legacy").unwrap(), "old-val");
        secret_set_with(&mut store, "legacy", "short", 10).unwrap();
        assert_eq!(secret_get_with(&store, "legacy").unwrap(), "short");
        assert_eq!(store.map.len(), 1);

        secret_delete_with(&mut store, "acc");
        assert!(!store.map.keys().any(|k| k.starts_with("acc")));
    }
}
