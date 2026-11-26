use std::{sync::Arc, time::Duration};

use actix_cloud::memorydb::MemoryDB;
use anyhow::{Result, anyhow};
use sha2::{Digest, Sha256};

use crate::{api::TokenCache, core::cache};

/// Memory db key of the token cache generation counter, bumped whenever a
/// virtual key is changed or deleted.
const GENERATION_KEY: &str = "auth:gen:vk";

/// Login token storage on top of the shared memory db.
pub(super) struct AuthRepo;

impl AuthRepo {
    /// Memory db key of a login token: `token:<sha256(token)>` in lowercase hex.
    ///
    /// Both issuing and checking tokens must use this key.
    fn token_key(token: &str) -> String {
        format!("token:{}", hex::encode(Sha256::digest(token.as_bytes())))
    }

    /// Current token cache generation; `0` when it was never bumped.
    pub async fn generation(memorydb: &Arc<dyn MemoryDB>) -> Result<i64> {
        let Some(value) = memorydb.get(GENERATION_KEY).await? else {
            return Ok(0);
        };
        value
            .parse()
            .map_err(|_| anyhow!("invalid auth cache generation: {value:?}"))
    }

    /// Bump the token cache generation.
    pub async fn bump_generation(memorydb: &Arc<dyn MemoryDB>) -> Result<()> {
        memorydb
            .incr(GENERATION_KEY)
            .await
            .map(|_| ())
            .map_err(anyhow::Error::from)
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

    /// Store `token` unless the token cache generation changed since
    /// `generation` was read; delete the entry when it did.
    ///
    /// A concurrent virtual key change bumps the generation before deleting
    /// the token entry, so a stale database read can never be cached after its
    /// invalidation.
    pub async fn set_token_checked(
        memorydb: &Arc<dyn MemoryDB>,
        token: &str,
        cache: &TokenCache,
        ttl: &Duration,
        generation: i64,
    ) -> Result<()> {
        Self::set_token(memorydb, token, cache, ttl).await?;
        match Self::generation(memorydb).await {
            Ok(current) if current == generation => Ok(()),
            Ok(_) => {
                Self::delete_token(memorydb, token).await?;
                Ok(())
            }
            Err(err) => {
                // The generation could not be verified; do not leave an
                // entry that an invalidation may have missed.
                let _ = Self::delete_token(memorydb, token).await;
                Err(err)
            }
        }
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

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use actix_cloud::{
        memorydb::{MemoryDB, default::DefaultBackend},
        tokio,
    };
    use actix_cloud_extra::HyUuid;

    use super::AuthRepo;
    use crate::api::{TokenCache, UserLevel};

    fn cache() -> TokenCache {
        TokenCache {
            vkid: Some(HyUuid::new()),
            level: UserLevel::User,
            vkname: Some("vk".into()),
            priority: 0,
            quota: Default::default(),
        }
    }

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    #[actix_cloud::tokio::test]
    async fn generation_starts_at_zero_and_bumps() {
        let memorydb = memory();
        assert_eq!(AuthRepo::generation(&memorydb).await.unwrap(), 0);
        AuthRepo::bump_generation(&memorydb).await.unwrap();
        assert_eq!(AuthRepo::generation(&memorydb).await.unwrap(), 1);
    }

    #[actix_cloud::tokio::test]
    async fn stale_token_fill_is_dropped_after_invalidation() {
        let memorydb = memory();
        let token = "sk-test";
        let cache = cache();
        let generation = AuthRepo::generation(&memorydb).await.unwrap();

        // The invalidation happens between the generation read and the fill.
        AuthRepo::bump_generation(&memorydb).await.unwrap();
        AuthRepo::set_token_checked(
            &memorydb,
            token,
            &cache,
            &Duration::from_secs(60),
            generation,
        )
        .await
        .unwrap();

        assert!(
            AuthRepo::get_token(&memorydb, token)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[actix_cloud::tokio::test]
    async fn fresh_token_fill_is_cached() {
        let memorydb = memory();
        let token = "sk-test";
        let cache = cache();
        let generation = AuthRepo::generation(&memorydb).await.unwrap();

        AuthRepo::set_token_checked(
            &memorydb,
            token,
            &cache,
            &Duration::from_secs(60),
            generation,
        )
        .await
        .unwrap();

        let cached = AuthRepo::get_token(&memorydb, token)
            .await
            .unwrap()
            .expect("token cached");
        assert_eq!(cached.vkid, cache.vkid);
        assert_eq!(cached.vkname.as_deref(), Some("vk"));
    }
}
