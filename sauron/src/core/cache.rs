//! Typed JSON helpers shared by the memory-db backed repos.

use std::{sync::Arc, time::Duration};

use actix_cloud::memorydb::MemoryDB;
use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};

/// Get the JSON value of `key`, or `None` on a cache miss.
pub(crate) async fn get_json<T>(memorydb: &Arc<dyn MemoryDB>, key: &str) -> Result<Option<T>>
where
    T: DeserializeOwned,
{
    let Some(data) = memorydb.get(key).await? else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_str(&data)?))
}

/// Cache `value` as JSON under `key`.
pub(crate) async fn set_json<T>(memorydb: &Arc<dyn MemoryDB>, key: &str, value: &T) -> Result<()>
where
    T: Serialize + ?Sized,
{
    let data = serde_json::to_string(value)?;
    memorydb.set(key, &data).await.map_err(anyhow::Error::from)
}

/// Cache `value` as JSON under `key` with `ttl`.
pub(crate) async fn set_json_ex<T>(
    memorydb: &Arc<dyn MemoryDB>,
    key: &str,
    value: &T,
    ttl: &Duration,
) -> Result<()>
where
    T: Serialize + ?Sized,
{
    let data = serde_json::to_string(value)?;
    memorydb
        .set_ex(key, &data, ttl)
        .await
        .map_err(anyhow::Error::from)
}

/// Delete `key`.
pub(crate) async fn delete(memorydb: &Arc<dyn MemoryDB>, key: &str) -> Result<()> {
    memorydb
        .del(key)
        .await
        .map(|_| ())
        .map_err(anyhow::Error::from)
}

/// Delete every key in `keys`. Empty lists are a no-op.
pub(crate) async fn delete_many(memorydb: &Arc<dyn MemoryDB>, keys: &[String]) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    memorydb
        .dels(keys)
        .await
        .map(|_| ())
        .map_err(anyhow::Error::from)
}
