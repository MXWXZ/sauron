use std::{sync::Arc, time::Duration};

use actix_cloud::{anyhow::Result, memorydb::MemoryDB};
use sha2::{Digest, Sha256};

use crate::api::TokenCache;

/// Login token storage on top of the shared memory db.
pub(super) struct AuthRepo;

impl AuthRepo {
    /// Memory db key of a login token: `token:<sha256(token)>` in lowercase hex.
    ///
    /// Both issuing and checking tokens must use this key.
    fn token_key(token: &str) -> String {
        format!("token:{}", hex::encode(Sha256::digest(token.as_bytes())))
    }

    /// Store `token` with its cache data and `ttl`.
    pub async fn set_token(
        memorydb: &Arc<dyn MemoryDB>,
        token: &str,
        cache: &TokenCache,
        ttl: &Duration,
    ) -> Result<()> {
        let data = serde_json::to_string(cache)?;
        memorydb.set_ex(&Self::token_key(token), &data, ttl).await
    }

    /// Get the cache data of `token`, or `None` if it does not exist or has
    /// expired.
    pub async fn get_token(
        memorydb: &Arc<dyn MemoryDB>,
        token: &str,
    ) -> Result<Option<TokenCache>> {
        let Some(data) = memorydb.get(&Self::token_key(token)).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&data)?))
    }

    /// Delete the cache data of `token`.
    pub async fn delete_token(memorydb: &Arc<dyn MemoryDB>, token: &str) -> Result<()> {
        memorydb.del(&Self::token_key(token)).await.map(|_| ())
    }
}
