use std::{collections::HashMap, sync::Arc, time::Duration};

use actix_cloud::{memorydb::MemoryDB, tokio::task::spawn_blocking, tracing::warn};
use anyhow::Result as AnyResult;
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use sea_orm::{DatabaseTransaction, TransactionTrait, prelude::*};

use crate::core::setting::{
    ADMIN_PASSWORD_KEY, ADMIN_USERNAME_KEY, ADMIN_USERNAME_MAX_LEN, AUTH_TOKEN_TTL, AuthSettings,
    BILLING_CURRENCY, BillingSettings, CACHE_MAX_CEL_ITEMS, CACHE_MAX_REQUEST_BODY_BUFFER,
    CacheSettings, DEFAULT_BILLING_CURRENCY, DEFAULTS, REQUEST_LOG_DATA, REQUEST_SESSION_TTL,
    RequestSettings, SettingDef, SettingMeta, SettingValue, SettingsRespData, repo::SettingRepo,
};

#[derive(Debug, thiserror::Error)]
pub enum SettingServiceError {
    #[error("missing admin user, use `admin init` first")]
    MissingAdminUser,
    #[error("admin user already exists, use `--force` to overwrite")]
    AdminUserExists,
    #[error("admin username or password cannot be empty")]
    EmptyAdminCredential,
    #[error("admin username cannot exceed {} characters", ADMIN_USERNAME_MAX_LEN)]
    AdminUsernameTooLong,
    #[error("missing `{0}` setting")]
    MissingSetting(&'static str),
    #[error("invalid `{0}` setting: {1}")]
    InvalidSetting(&'static str, anyhow::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct SettingService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> SettingService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// Read typed setting `def`.
    pub async fn get<T>(&self, def: &SettingDef<T>) -> Result<T, SettingServiceError>
    where
        T: SettingValue,
    {
        let value = SettingRepo::get(self.db, def.key)
            .await?
            .ok_or(SettingServiceError::MissingSetting(def.key))?;
        Self::parse_setting(def.key, &value)
    }

    /// Read typed setting `def`, serving it from its memory db cache when
    /// possible and caching the database value on a miss.
    ///
    /// Cache failures fall back to the database; a failed cache fill is
    /// reported and does not fail the read.
    pub async fn get_cached<T>(
        &self,
        memorydb: &Arc<dyn MemoryDB>,
        def: &SettingDef<T>,
    ) -> Result<T, SettingServiceError>
    where
        T: SettingValue,
    {
        let Some(cache_key) = def.cache_key else {
            return self.get(def).await;
        };
        match memorydb.get(cache_key).await {
            Ok(Some(value)) => {
                if let Ok(value) = T::parse(&value) {
                    return Ok(value);
                }
            }
            Ok(None) => {}
            Err(err) => {
                warn!(
                    setting = def.key,
                    error = %err,
                    "setting cache read failed, falling back to database"
                );
            }
        }

        // Read the generation before the database read: a concurrent settings
        // update bumps it, and the fill below is then dropped.
        let generation = match SettingCache::generation(memorydb).await {
            Ok(generation) => Some(generation),
            Err(err) => {
                warn!(
                    setting = def.key,
                    error = %err,
                    "setting cache generation read failed, skipping cache fill"
                );
                None
            }
        };
        let value = self.get(def).await?;
        if let Some(generation) = generation
            && let Err(err) =
                SettingCache::set_checked(memorydb, cache_key, &value.format(), generation).await
        {
            warn!(
                setting = def.key,
                error = %err,
                "setting cache fill failed"
            );
            let _ = memorydb.del(cache_key).await;
        }
        Ok(value)
    }

    /// Read every setting returned by the settings endpoints in one query.
    pub async fn get_values(&self) -> Result<SettingsRespData, SettingServiceError> {
        let settings = self.read_settings().await?;
        let currency = Self::parse_map::<String>(&settings, BILLING_CURRENCY.key)?;
        Ok(SettingsRespData {
            auth: AuthSettings {
                token_ttl: Self::parse_map::<Duration>(&settings, AUTH_TOKEN_TTL.key)?.as_secs(),
            },
            cache: CacheSettings {
                max_cel_items: Self::parse_map(&settings, CACHE_MAX_CEL_ITEMS.key)?,
                max_request_body_buffer: Self::parse_map(
                    &settings,
                    CACHE_MAX_REQUEST_BODY_BUFFER.key,
                )?,
            },
            request: RequestSettings {
                log_data: Self::parse_map(&settings, REQUEST_LOG_DATA.key)?,
                session_ttl: Self::parse_map::<Duration>(&settings, REQUEST_SESSION_TTL.key)?
                    .as_secs(),
            },
            billing: BillingSettings {
                // An empty stored value means the default currency.
                currency: if currency.is_empty() {
                    DEFAULT_BILLING_CURRENCY.to_owned()
                } else {
                    currency
                },
            },
        })
    }

    /// Parse a raw typed setting value.
    fn parse_setting<T>(key: &'static str, value: &str) -> Result<T, SettingServiceError>
    where
        T: SettingValue,
    {
        T::parse(value).map_err(|e| SettingServiceError::InvalidSetting(key, e))
    }

    /// Parse the typed setting `key` from an already-read settings map.
    fn parse_map<T>(
        settings: &HashMap<String, String>,
        key: &'static str,
    ) -> Result<T, SettingServiceError>
    where
        T: SettingValue,
    {
        let value = settings
            .get(key)
            .ok_or(SettingServiceError::MissingSetting(key))?;
        Self::parse_setting(key, value)
    }

    /// Read all settings in one query.
    async fn read_settings(&self) -> Result<HashMap<String, String>, SettingServiceError> {
        Ok(SettingRepo::get_all(self.db).await?)
    }

    /// Verify the admin credentials, returning the login token TTL on success
    /// and `None` when they do not match.
    ///
    /// The password is always verified, even when the username does not
    /// match, so that a failed check takes the same time either way.
    pub async fn authenticate_admin(
        &self,
        username: &str,
        password: &str,
    ) -> Result<Option<Duration>, SettingServiceError> {
        let settings = self.read_settings().await?;
        let (Some(admin_username), Some(admin_password)) = (
            settings.get(ADMIN_USERNAME_KEY),
            settings.get(ADMIN_PASSWORD_KEY),
        ) else {
            return Err(SettingServiceError::MissingAdminUser);
        };
        let admin_password = admin_password.clone();
        let password = password.to_owned();
        let password_ok = spawn_blocking(move || {
            let hash = PasswordHash::new(&admin_password).map_err(anyhow::Error::from)?;
            Ok::<_, anyhow::Error>(
                Argon2::default()
                    .verify_password(password.as_bytes(), &hash)
                    .is_ok(),
            )
        })
        .await
        .map_err(anyhow::Error::from)??;
        if username != admin_username.as_str() || !password_ok {
            return Ok(None);
        }
        Ok(Some(Self::parse_map::<Duration>(
            &settings,
            AUTH_TOKEN_TTL.key,
        )?))
    }
}

impl<'a, C> SettingService<'a, C>
where
    C: ConnectionTrait + TransactionTrait<Transaction = DatabaseTransaction>,
{
    /// Ensure built-in settings exist: the admin user must already be
    /// initialized (see [`Self::init_admin`]), and missing built-in settings
    /// are created with their default values.
    pub async fn init_setting(&self) -> Result<(), SettingServiceError> {
        let settings = self.read_settings().await?;
        if !settings.contains_key(ADMIN_USERNAME_KEY) || !settings.contains_key(ADMIN_PASSWORD_KEY)
        {
            return Err(SettingServiceError::MissingAdminUser);
        }
        if DEFAULTS.iter().any(|def| !settings.contains_key(def.key())) {
            let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
            for def in DEFAULTS {
                SettingRepo::get_or_init(&tx, def.key(), &def.default_value()).await?;
            }
            tx.commit().await.map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    /// Initialize the admin user with `username` and `password`.
    ///
    /// Fails with [`SettingServiceError::AdminUserExists`] when an admin user
    /// already exists, unless `force` is set to overwrite it.
    pub async fn init_admin(
        &self,
        username: &str,
        password: &str,
        force: bool,
    ) -> Result<(), SettingServiceError> {
        if username.is_empty() || password.is_empty() {
            return Err(SettingServiceError::EmptyAdminCredential);
        }
        if username.chars().count() > ADMIN_USERNAME_MAX_LEN as usize {
            return Err(SettingServiceError::AdminUsernameTooLong);
        }
        let settings = self.read_settings().await?;
        let exists =
            settings.contains_key(ADMIN_USERNAME_KEY) || settings.contains_key(ADMIN_PASSWORD_KEY);
        if exists && !force {
            return Err(SettingServiceError::AdminUserExists);
        }

        let password = password.to_owned();
        let hash = spawn_blocking(move || {
            Argon2::default()
                .hash_password(password.as_bytes())
                .map(|hash| hash.to_string())
                .map_err(anyhow::Error::from)
        })
        .await
        .map_err(anyhow::Error::from)??;
        let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
        SettingRepo::set(&tx, ADMIN_USERNAME_KEY, username).await?;
        SettingRepo::set(&tx, ADMIN_PASSWORD_KEY, &hash).await?;
        tx.commit().await.map_err(anyhow::Error::from)?;
        Ok(())
    }
}

impl<'a> SettingService<'a, DatabaseTransaction> {
    /// Set typed setting `def` to `value` on the underlying transaction, and
    /// return the latest value.
    ///
    /// Only available when the service is built over a
    /// [`DatabaseTransaction`]; the caller decides when the transaction is
    /// committed.
    pub async fn set<T>(&self, def: &SettingDef<T>, value: T) -> Result<T, SettingServiceError>
    where
        T: SettingValue,
    {
        let value = SettingRepo::set(self.db, def.key, &value.format()).await?;
        Self::parse_setting(def.key, &value)
    }
}

/// Memory db key of the settings cache generation counter.
const SETTING_GENERATION_KEY: &str = "setting:gen";

/// Generation-guarded cache fills for cached settings.
struct SettingCache;

impl SettingCache {
    /// Current settings cache generation; `0` when it was never bumped.
    async fn generation(memorydb: &Arc<dyn MemoryDB>) -> AnyResult<i64> {
        let Some(value) = memorydb.get(SETTING_GENERATION_KEY).await? else {
            return Ok(0);
        };
        value
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid setting cache generation: {value:?}"))
    }

    /// Bump the settings cache generation.
    async fn bump_generation(memorydb: &Arc<dyn MemoryDB>) -> AnyResult<()> {
        memorydb
            .incr(SETTING_GENERATION_KEY)
            .await
            .map(|_| ())
            .map_err(anyhow::Error::from)
    }

    /// Cache `value` under `key` unless the generation changed since
    /// `generation` was read; delete the entry when it did.
    async fn set_checked(
        memorydb: &Arc<dyn MemoryDB>,
        key: &str,
        value: &str,
        generation: i64,
    ) -> AnyResult<()> {
        memorydb.set(key, value).await?;
        if Self::generation(memorydb).await? != generation {
            memorydb.del(key).await?;
        }
        Ok(())
    }
}

/// Drop the memory db cache of setting `def`.
pub async fn invalidate_cached(
    memorydb: &Arc<dyn MemoryDB>,
    def: &dyn SettingMeta,
) -> Result<(), SettingServiceError> {
    let Some(cache_key) = def.cache_key() else {
        return Ok(());
    };
    // The bump must happen before the delete: a filler that read the old
    // generation before its database read deletes its entry after caching when
    // the generation changed. Both operations are attempted so a failed bump
    // still drops the entry; the bump error is returned first.
    let bumped = SettingCache::bump_generation(memorydb).await;
    let deleted = memorydb
        .del(cache_key)
        .await
        .map(|_| ())
        .map_err(anyhow::Error::from);
    bumped?;
    deleted?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use actix_cloud::{
        memorydb::{MemoryDB, default::DefaultBackend},
        tokio,
    };
    use sea_orm::{DbBackend, MockDatabase};

    use super::{SettingCache, SettingService, invalidate_cached};
    use crate::core::{entity::settings, setting::REQUEST_LOG_DATA};

    fn memory() -> Arc<dyn MemoryDB> {
        Arc::new(DefaultBackend::new())
    }

    #[actix_cloud::tokio::test]
    async fn stale_cache_fill_is_dropped_after_invalidation() {
        let memorydb = memory();
        let generation = SettingCache::generation(&memorydb).await.unwrap();

        // The invalidation happens between the generation read and the fill.
        SettingCache::bump_generation(&memorydb).await.unwrap();
        SettingCache::set_checked(&memorydb, "setting:test", "old", generation)
            .await
            .unwrap();

        assert_eq!(memorydb.get("setting:test").await.unwrap(), None);
    }

    #[actix_cloud::tokio::test]
    async fn fresh_cache_fill_is_kept() {
        let memorydb = memory();
        let generation = SettingCache::generation(&memorydb).await.unwrap();

        SettingCache::set_checked(&memorydb, "setting:test", "value", generation)
            .await
            .unwrap();

        assert_eq!(
            memorydb.get("setting:test").await.unwrap().as_deref(),
            Some("value")
        );
    }

    #[actix_cloud::tokio::test]
    async fn get_cached_prefers_the_cached_value() {
        let memorydb = memory();
        memorydb
            .set("setting:request.log_data", "true")
            .await
            .unwrap();
        let db = MockDatabase::new(DbBackend::Postgres).into_connection();

        assert!(
            SettingService::new(&db)
                .get_cached(&memorydb, &REQUEST_LOG_DATA)
                .await
                .unwrap()
        );
        assert!(db.into_transaction_log().is_empty());
    }

    #[actix_cloud::tokio::test]
    async fn get_cached_fills_the_cache_on_a_miss() {
        let memorydb = memory();
        let db = MockDatabase::new(DbBackend::Postgres)
            .append_query_results([vec![settings::Model {
                name: "request.log_data".into(),
                value: "true".into(),
                ..Default::default()
            }]])
            .into_connection();

        assert!(
            SettingService::new(&db)
                .get_cached(&memorydb, &REQUEST_LOG_DATA)
                .await
                .unwrap()
        );
        assert_eq!(
            memorydb
                .get("setting:request.log_data")
                .await
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[actix_cloud::tokio::test]
    async fn invalidation_bumps_the_generation_and_drops_the_value() {
        let memorydb = memory();
        memorydb
            .set("setting:request.log_data", "true")
            .await
            .unwrap();

        invalidate_cached(&memorydb, &REQUEST_LOG_DATA)
            .await
            .unwrap();

        assert_eq!(
            memorydb.get("setting:request.log_data").await.unwrap(),
            None
        );
        assert_eq!(SettingCache::generation(&memorydb).await.unwrap(), 1);
    }
}
