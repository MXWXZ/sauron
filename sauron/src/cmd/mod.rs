use std::sync::Arc;

use actix_cloud::{
    expect_fatal,
    i18n::{Locale, i18n},
    memorydb::{MemoryDB, default::DefaultBackend, redis::RedisBackend},
    state::{GlobalState, ServerHandle},
    tracing::debug,
};

use crate::{
    Cli,
    config::{self, Config},
    db::{self, DBInfo},
};

pub mod admin;
pub mod check;
pub mod run;

/// Shared resources built by [`init`] and consumed by each subcommand.
struct InitInfo {
    db: DBInfo,
    config: Config,
    state: GlobalState,
}

/// Load config, locale, database and cache backend.
async fn init(cli: &Cli, logger: Option<actix_cloud::logger::Logger>) -> InitInfo {
    // init config
    let (config, state_config) = config::load_file(cli.config.to_str().unwrap());
    debug!("config file {:?} loaded", cli.config);

    // init locale
    let locale = Locale::new(&config.lang).add_locale(i18n!("locales"));
    debug!("locale loaded: {}", locale.locale.len());

    // init db
    let db = expect_fatal!(
        db::init(&config.database.dsn).await,
        "database connect failed"
    );

    // init memory/redis cache backend
    let memorydb: Arc<dyn MemoryDB> = match config.cache.r#type {
        config::CacheType::Memory => Arc::new(
            DefaultBackend::new().max_bytes(Some(config.cache.max_size.try_into().unwrap())),
        ),
        config::CacheType::Redis => Arc::new(
            RedisBackend::new(&config.cache.dsn.clone().unwrap())
                .await
                .unwrap(),
        ),
    };
    memorydb.flush().await.unwrap();

    let state = GlobalState {
        config: state_config,
        locale,
        logger,
        server: ServerHandle::default(),
        memorydb,
    };

    InitInfo { db, config, state }
}
