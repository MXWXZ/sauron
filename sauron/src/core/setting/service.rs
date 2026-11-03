use std::{collections::HashMap, sync::Arc, time::Duration};

use actix_cloud::{anyhow, memorydb::MemoryDB, tokio::task::spawn_blocking};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use sea_orm::{DatabaseTransaction, TransactionTrait, prelude::*};

use crate::core::setting::{
    ADMIN_PASSWORD_KEY, ADMIN_USERNAME_KEY, ADMIN_USERNAME_MAX_LEN, LOG_DATA_CACHE_KEY,
    LOG_DATA_DEFAULT, LOG_DATA_KEY, MAX_CEL_ITEMS_DEFAULT, MAX_CEL_ITEMS_KEY,
    SESSION_TTL_CACHE_KEY, SESSION_TTL_DEFAULT, SESSION_TTL_KEY, TOKEN_TTL_DEFAULT, TOKEN_TTL_KEY,
    repo::SettingRepo,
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

/// Typed values returned by the settings endpoints.
pub struct SettingsValues {
    pub token_ttl: Duration,
    pub max_cel_items: u64,
    pub log_data: bool,
    pub session_ttl: Duration,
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

    /// Get the login token TTL.
    pub async fn get_token_ttl(&self) -> Result<Duration, SettingServiceError> {
        Ok(Duration::from_secs(self.get_parsed(TOKEN_TTL_KEY).await?))
    }

    /// Get the maximum number of cached CEL programs.
    pub async fn get_max_cel_items(&self) -> Result<u64, SettingServiceError> {
        self.get_parsed(MAX_CEL_ITEMS_KEY).await
    }

    /// Read every setting returned by the settings endpoints in one query.
    pub async fn get_values(&self) -> Result<SettingsValues, SettingServiceError> {
        let settings = self.read_settings().await?;
        Ok(SettingsValues {
            token_ttl: Duration::from_secs(Self::parse_map(&settings, TOKEN_TTL_KEY)?),
            max_cel_items: Self::parse_map(&settings, MAX_CEL_ITEMS_KEY)?,
            log_data: Self::parse_map(&settings, LOG_DATA_KEY)?,
            session_ttl: Duration::from_secs(Self::parse_map(&settings, SESSION_TTL_KEY)?),
        })
    }

    /// Read and parse the typed setting `key`.
    async fn get_parsed<T>(&self, key: &'static str) -> Result<T, SettingServiceError>
    where
        T: std::str::FromStr,
        T::Err: std::error::Error + Send + Sync + 'static,
    {
        let value = SettingRepo::get(self.db, key)
            .await?
            .ok_or(SettingServiceError::MissingSetting(key))?;
        Self::parse_setting(key, &value)
    }

    /// Parse a raw typed setting value.
    fn parse_setting<T>(key: &'static str, value: &str) -> Result<T, SettingServiceError>
    where
        T: std::str::FromStr,
        T::Err: std::error::Error + Send + Sync + 'static,
    {
        value
            .parse::<T>()
            .map_err(|e| SettingServiceError::InvalidSetting(key, e.into()))
    }

    /// Parse the typed setting `key` from an already-read settings map.
    fn parse_map<T>(
        settings: &HashMap<String, String>,
        key: &'static str,
    ) -> Result<T, SettingServiceError>
    where
        T: std::str::FromStr,
        T::Err: std::error::Error + Send + Sync + 'static,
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
        let ttl = settings
            .get(TOKEN_TTL_KEY)
            .ok_or(SettingServiceError::MissingSetting(TOKEN_TTL_KEY))
            .and_then(|value| Self::parse_setting::<u64>(TOKEN_TTL_KEY, value))
            .map(Duration::from_secs)?;
        Ok(Some(ttl))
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
        let defaults = [
            (TOKEN_TTL_KEY, TOKEN_TTL_DEFAULT.to_string()),
            (MAX_CEL_ITEMS_KEY, MAX_CEL_ITEMS_DEFAULT.to_string()),
            (LOG_DATA_KEY, LOG_DATA_DEFAULT.to_string()),
            (SESSION_TTL_KEY, SESSION_TTL_DEFAULT.to_string()),
        ];
        if defaults.iter().any(|(key, _)| !settings.contains_key(*key)) {
            let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
            for (key, default) in defaults {
                SettingRepo::get_or_init(&tx, key, &default).await?;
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
    /// Set the login token TTL, in seconds, on the underlying transaction,
    /// and return the latest value.
    ///
    /// Only available when the service is built over a [`DatabaseTransaction`];
    /// the caller decides when the transaction is committed.
    pub async fn set_token_ttl(&self, ttl: u64) -> Result<Duration, SettingServiceError> {
        Ok(Duration::from_secs(
            self.set_parsed(TOKEN_TTL_KEY, ttl).await?,
        ))
    }

    /// Set the maximum number of cached CEL programs, on the underlying
    /// transaction, and return the latest value.
    pub async fn set_max_cel_items(&self, max_cel_items: u64) -> Result<u64, SettingServiceError> {
        self.set_parsed(MAX_CEL_ITEMS_KEY, max_cel_items).await
    }

    /// Set whether raw request/response bodies are captured, on the underlying transaction, and
    /// return the latest value.
    pub async fn set_request_log_data(&self, enable: bool) -> Result<bool, SettingServiceError> {
        self.set_parsed(LOG_DATA_KEY, enable).await
    }

    /// Set the gateway session route cache TTL, in seconds, on the underlying
    /// transaction, and return the latest value.
    pub async fn set_session_ttl(&self, ttl: u64) -> Result<Duration, SettingServiceError> {
        Ok(Duration::from_secs(
            self.set_parsed(SESSION_TTL_KEY, ttl).await?,
        ))
    }

    /// Set typed `key` to `value`, and return the latest value.
    async fn set_parsed<T>(&self, key: &'static str, value: T) -> Result<T, SettingServiceError>
    where
        T: std::str::FromStr + std::fmt::Display,
        T::Err: std::error::Error + Send + Sync + 'static,
    {
        let value = SettingRepo::set(self.db, key, &value.to_string()).await?;
        Self::parse_setting(key, &value)
    }
}

/// Get the raw body capture switch, caching it in the memory db.
pub async fn get_log_data_cached<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<bool, SettingServiceError>
where
    C: ConnectionTrait,
{
    get_cached(db, memorydb, LOG_DATA_KEY, LOG_DATA_CACHE_KEY).await
}

/// Drop the cached raw body capture switch.
pub async fn invalidate_log_data_cache(
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<(), SettingServiceError> {
    invalidate_cached(memorydb, LOG_DATA_CACHE_KEY).await
}

/// Get the gateway session route TTL, caching it in the memory db.
pub async fn get_session_ttl_cached<C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<Duration, SettingServiceError>
where
    C: ConnectionTrait,
{
    let seconds = get_cached(db, memorydb, SESSION_TTL_KEY, SESSION_TTL_CACHE_KEY).await?;
    Ok(Duration::from_secs(seconds))
}

/// Drop the cached gateway session route TTL.
pub async fn invalidate_session_ttl_cache(
    memorydb: &Arc<dyn MemoryDB>,
) -> Result<(), SettingServiceError> {
    invalidate_cached(memorydb, SESSION_TTL_CACHE_KEY).await
}

/// Read typed setting `db_key`, serving it from `cache_key` when possible and
/// caching the database value on a miss.
async fn get_cached<T, C>(
    db: &C,
    memorydb: &Arc<dyn MemoryDB>,
    db_key: &'static str,
    cache_key: &str,
) -> Result<T, SettingServiceError>
where
    C: ConnectionTrait,
    T: std::str::FromStr + ToString,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    if let Some(value) = memorydb.get(cache_key).await?
        && let Ok(value) = value.parse::<T>()
    {
        return Ok(value);
    }
    let value: T = SettingService::new(db).get_parsed(db_key).await?;
    memorydb.set(cache_key, &value.to_string()).await?;
    Ok(value)
}

/// Drop the cached setting stored under `cache_key`.
async fn invalidate_cached(
    memorydb: &Arc<dyn MemoryDB>,
    cache_key: &str,
) -> Result<(), SettingServiceError> {
    memorydb.del(cache_key).await.map(|_| ())?;
    Ok(())
}
