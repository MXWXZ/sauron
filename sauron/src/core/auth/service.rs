use std::sync::Arc;

use actix_cloud::{
    chrono::{Duration, Utc},
    memorydb::MemoryDB,
    tracing::warn,
    utils,
};
use sea_orm::ConnectionTrait;

use crate::{
    api::{TokenCache, UserLevel},
    core::{
        auth::{SigninReqData, SigninRespData, repo::AuthRepo},
        setting::{
            AUTH_TOKEN_TTL,
            service::{SettingService, SettingServiceError},
        },
        virtual_key::service::{VirtualKeyService, VirtualKeyServiceError},
    },
};

/// Length of generated login tokens in hex characters (256-bit entropy).
const TOKEN_LEN: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum AuthServiceError {
    #[error("invalid username or password")]
    WrongCredentials,
    #[error(transparent)]
    Setting(#[from] SettingServiceError),
    #[error(transparent)]
    VirtualKey(#[from] VirtualKeyServiceError),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct AuthService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
    memorydb: Arc<dyn MemoryDB>,
}

impl<'a, C> AuthService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C, memorydb: Arc<dyn MemoryDB>) -> Self {
        Self { db, memorydb }
    }

    /// Verify the sign-in data, then issue and return a login token with its
    /// expiration time.
    ///
    /// Only the token hash is stored in the memory db; the raw token is
    /// returned to the caller.
    pub async fn signin(&self, data: &SigninReqData) -> Result<SigninRespData, AuthServiceError> {
        let setting = SettingService::new(self.db);
        let Some(ttl) = setting
            .authenticate_admin(&data.username, &data.password)
            .await?
        else {
            return Err(AuthServiceError::WrongCredentials);
        };
        let token = utils::rand_string_hex(TOKEN_LEN);
        let expired_at = Utc::now()
            .checked_add_signed(Duration::from_std(ttl).map_err(anyhow::Error::from)?)
            .ok_or_else(|| anyhow::Error::msg("token ttl out of range"))?;
        let cache = TokenCache {
            vkid: None,
            level: UserLevel::Admin,
            vkname: None,
            priority: 0,
            quota: Default::default(),
        };
        AuthRepo::set_token(&self.memorydb, &token, &cache, &ttl).await?;
        Ok(SigninRespData { token, expired_at })
    }

    /// Look up `token` and return its cache data, or `None` if the token is
    /// unknown or expired.
    ///
    /// Cache failures fall back to the database. On a cache miss the token is
    /// looked up as a virtual key; an enabled match is cached with the login
    /// token TTL, guarded against concurrent virtual key invalidation.
    pub async fn check_token(&self, token: &str) -> Result<Option<TokenCache>, AuthServiceError> {
        match AuthRepo::get_token(&self.memorydb, token).await {
            Ok(Some(cache)) => return Ok(Some(cache)),
            Ok(None) => {}
            Err(err) => {
                warn!(error = %err, "token cache read failed, falling back to database");
            }
        }

        // Read the generation before the database read: a virtual key changed
        // concurrently bumps it, and the fill below is then dropped.
        let generation = match AuthRepo::generation(&self.memorydb).await {
            Ok(generation) => Some(generation),
            Err(err) => {
                warn!(
                    error = %err,
                    "token cache generation read failed, skipping cache fill"
                );
                None
            }
        };

        let vkey = VirtualKeyService::new(self.db).find_by_key(token).await?;
        let Some(vkey) = vkey.filter(|x| x.enable) else {
            return Ok(None);
        };
        let ttl = SettingService::new(self.db).get(&AUTH_TOKEN_TTL).await?;
        let cache = TokenCache {
            vkid: Some(vkey.id),
            level: UserLevel::User,
            vkname: Some(vkey.name),
            priority: vkey.priority,
            quota: vkey.quota,
        };
        if let Some(generation) = generation
            && let Err(err) =
                AuthRepo::set_token_checked(&self.memorydb, token, &cache, &ttl, generation).await
        {
            warn!(error = %err, "failed to cache virtual key token");
        }
        Ok(Some(cache))
    }
}
