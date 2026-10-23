use std::{io, path::PathBuf};

use actix_cloud::{
    logger::LogItem,
    tracing::{Level, error},
};
use actix_cloud_extra::logger::start_logger;
use clap::{Parser, Subcommand};

use crate::cmd::{admin, check, run};
use crate::core::setting::ADMIN_USERNAME_MAX_LEN;

mod api;
mod cmd;
mod config;
mod core;
mod db;

// Response codes generated from `response/` by `build.rs`.
include!(concat!(env!("OUT_DIR"), "/response.rs"));

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    /// Config file.
    #[arg(
        short,
        long,
        global = true,
        value_name = "FILE",
        default_value = "conf.yml"
    )]
    config: PathBuf,

    /// Show verbose/debug log.
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Do not print any log.
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Use JSON to format log.
    #[arg(long, global = true)]
    log_json: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Run sauron.
    Run {
        /// Use daemon mode, auto restart on shutdown.
        #[arg(short, long)]
        daemon: bool,
    },
    /// Check config file.
    Check,
    /// Manage admin user.
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Initialize the admin user.
    Init {
        /// Admin username.
        #[arg(value_parser = parse_admin_username)]
        username: String,
        /// Admin password.
        password: String,
        /// Overwrite the existing admin user.
        #[arg(short, long)]
        force: bool,
    },
}

/// Parse the admin username, capped to [`ADMIN_USERNAME_MAX_LEN`] characters.
fn parse_admin_username(value: &str) -> Result<String, String> {
    if value.chars().count() > ADMIN_USERNAME_MAX_LEN as usize {
        Err(format!(
            "admin username cannot exceed {ADMIN_USERNAME_MAX_LEN} characters"
        ))
    } else {
        Ok(value.to_owned())
    }
}

fn filter(item: &LogItem) -> bool {
    // ignore lots of https log
    if (item.target.starts_with("h2::") || item.target.starts_with("rustls::"))
        && item.level > Level::INFO
    {
        return false;
    }

    // ignore middleware log, use our own
    if item.target.starts_with("tracing_actix_web::middleware")
        || item.target.starts_with("actix_files::service")
        || item.target.starts_with("actix_http::h1")
        || item.target.starts_with("actix_web_validator::")
    {
        return false;
    }
    true
}

#[actix_cloud::main]
async fn main() -> io::Result<()> {
    let cli = Cli::parse();
    let (logger, _guard) = start_logger(!cli.quiet, cli.log_json, cli.verbose, filter);

    let mut restart = false;
    match &cli.command {
        Commands::Run { daemon } => {
            restart = *daemon;
            run::command(&cli, logger).await
        }
        Commands::Check => check::command(&cli),
        Commands::Admin(command) => admin::command(&cli, command).await,
    }
    if restart && let Err(e) = actix_cloud::utils::restart() {
        error!(error = %e, "failed to restart program");
    }
    Ok(())
}
