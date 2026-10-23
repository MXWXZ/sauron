use actix_cloud::{expect_fatal, tracing::info, unwrap_fatal};

use crate::{AdminCommand, Cli, config, core::setting::service::SettingService, db};

pub async fn command(cli: &Cli, command: &AdminCommand) {
    match command {
        AdminCommand::Init {
            username,
            password,
            force,
        } => init(cli, username, password, *force).await,
    }
}

async fn init(cli: &Cli, username: &str, password: &str, force: bool) {
    let (config, _) = config::load_file(cli.config.to_str().unwrap());
    let db = expect_fatal!(
        db::init(&config.database.dsn).await,
        "database connect failed"
    );
    unwrap_fatal!(
        SettingService::new(&db.conn)
            .init_admin(username, password, force)
            .await
    );
    info!(username, "admin user initialized");
}
