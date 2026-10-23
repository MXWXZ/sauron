use std::{collections::HashMap, time::Duration};

use actix_cloud::{anyhow, tokio::task::spawn_blocking};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use sea_orm::{DatabaseTransaction, TransactionTrait, prelude::*};

use crate::core::setting::{
    ADMIN_PASSWORD_KEY, ADMIN_USERNAME_KEY, ADMIN_USERNAME_MAX_LEN, TOKEN_TTL_DEFAULT,
    TOKEN_TTL_KEY, repo::SettingRepo,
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
    #[error("missing `auth.token_ttl` setting")]
    MissingTokenTTL,
    #[error("invalid `auth.token_ttl` setting: {0}")]
    InvalidTokenTTL(anyhow::Error),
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

    /// Get the login token TTL.
    pub async fn get_token_ttl(&self) -> Result<Duration, SettingServiceError> {
        let value = SettingRepo::get(self.db, TOKEN_TTL_KEY)
            .await?
            .ok_or(SettingServiceError::MissingTokenTTL)?;
        Self::parse_token_ttl(&value)
    }

    /// Parse a raw login token TTL value.
    fn parse_token_ttl(value: &str) -> Result<Duration, SettingServiceError> {
        let secs = value
            .parse::<u64>()
            .map_err(|e| SettingServiceError::InvalidTokenTTL(e.into()))?;
        Ok(Duration::from_secs(secs))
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
            .ok_or(SettingServiceError::MissingTokenTTL)
            .and_then(|value| Self::parse_token_ttl(value))?;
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
        if !settings.contains_key(TOKEN_TTL_KEY) {
            let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
            SettingRepo::get_or_init(&tx, TOKEN_TTL_KEY, &TOKEN_TTL_DEFAULT.to_string()).await?;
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
        let value = SettingRepo::set(self.db, TOKEN_TTL_KEY, &ttl.to_string()).await?;
        Self::parse_token_ttl(&value)
    }
}
