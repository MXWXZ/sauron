use actix_cloud::tracing::info;
use anyhow::Result;
use migration::Migrator;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait as _;

/// Everything the server needs after the database is initialized.
pub struct DBInfo {
    pub conn: DatabaseConnection,
}

/// Connect the database, run pending migrations and bootstrap built-in data.
pub async fn init(dsn: &str) -> Result<DBInfo> {
    let mut opt = ConnectOptions::new(dsn);
    opt.sqlx_logging(false);
    let db = Database::connect(opt).await?;
    Migrator::up(&db, None).await?;
    info!("database initialized");

    Ok(DBInfo { conn: db })
}
