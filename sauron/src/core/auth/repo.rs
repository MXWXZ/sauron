use std::{sync::Arc, time::Duration};

use actix_cloud::memorydb::MemoryDB;
use anyhow::Result;
use sha2::{Digest, Sha256};

use crate::{api::TokenCache, core::cache};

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
        cache::set_json_ex(memorydb, &Self::token_key(token), cache, ttl).await
    }

    /// Get the cache data of `token`, or `None` if it does not exist or has
    /// expired.
    pub async fn get_token(
        memorydb: &Arc<dyn MemoryDB>,
        token: &str,
    ) -> Result<Option<TokenCache>> {
        cache::get_json(memorydb, &Self::token_key(token)).await
    }

    /// Delete the cache data of `token`.
    pub async fn delete_token(memorydb: &Arc<dyn MemoryDB>, token: &str) -> Result<()> {
        cache::delete(memorydb, &Self::token_key(token)).await
    }
}
