use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use watchip_server::config::{Config, Paths, default_data_dir};
use watchip_server::shutdown::Outcome;

/// Watchip, a self-hosted media server.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Path to a TOML configuration file. Defaults to watchip.toml in the
    /// data directory, if it exists.
    #[arg(long, short, env = "WATCHIP_CONFIG")]
    config: Option<PathBuf>,

    /// Directory for the database, caches and transcodes.
    #[arg(long, env = "WATCHIP_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Address to listen on, e.g. 0.0.0.0:8460.
    #[arg(long, env = "WATCHIP_BIND")]
    bind: Option<SocketAddr>,

    /// Directory with the built web client.
    #[arg(long, env = "WATCHIP_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// TMDB API key (v3 key or v4 read access token).
    #[arg(long, env = "WATCHIP_TMDB_API_KEY", hide_env_values = true)]
    tmdb_api_key: Option<String>,

    /// OpenSubtitles.com API key, for builds that don't include one
    /// (OPENSUBTITLE_API_KEY works too).
    #[arg(long, env = "WATCHIP_OPENSUBTITLES_API_KEY", hide_env_values = true)]
    opensubtitles_api_key: Option<String>,

    /// SubDL API key, for builds that don't include one (SUBDL_KEY works too).
    #[arg(long, env = "WATCHIP_SUBDL_API_KEY", hide_env_values = true)]
    subdl_api_key: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the server (the default).
    Serve,
    /// Set a new password for a user, e.g. a forgotten admin password.
    ResetPassword {
        username: String,
        /// The new password. Read from the WATCHIP_NEW_PASSWORD environment
        /// variable when not given.
        #[arg(long, env = "WATCHIP_NEW_PASSWORD", hide_env_values = true)]
        password: String,
    },
}

fn load_config(cli: &Cli) -> anyhow::Result<Config> {
    let config_path = match &cli.config {
        Some(path) => Some(path.clone()),
        None => {
            let data_dir = match &cli.data_dir {
                Some(dir) => dir.clone(),
                None => default_data_dir()?,
            };
            Some(data_dir.join("watchip.toml")).filter(|p| p.is_file())
        }
    };
    let mut config = match &config_path {
        Some(path) => Config::from_file(path)?,
        None => Config::default(),
    };
    if let Some(dir) = &cli.data_dir {
        config.server.data_dir = Some(dir.clone());
    }
    if let Some(bind) = cli.bind {
        config.server.bind = bind;
    }
    if let Some(dir) = &cli.web_dir {
        config.server.web_dir = Some(dir.clone());
    }
    if let Some(key) = &cli.tmdb_api_key {
        config.metadata.tmdb_api_key = Some(key.clone());
    }
    if let Some(key) = cli
        .opensubtitles_api_key
        .clone()
        .or_else(|| std::env::var("OPENSUBTITLE_API_KEY").ok())
    {
        config.subtitles.opensubtitles_api_key = Some(key);
    }
    if let Some(key) = cli
        .subdl_api_key
        .clone()
        .or_else(|| std::env::var("SUBDL_KEY").ok())
    {
        config.subtitles.subdl_api_key = Some(key);
    }
    Ok(config)
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("watchip_server=info,tower_http=warn")),
        )
        .init();

    let cli = Cli::parse();
    let config = load_config(&cli)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let outcome = runtime.block_on(watchip_server::serve(config))?;
            runtime.shutdown_timeout(Duration::from_secs(5));
            match outcome {
                Outcome::Stop => Ok(()),
                // An update was installed: run the new version.
                Outcome::Restart(program) => watchip_server::update::restart::restart(&program),
            }
        }
        Command::ResetPassword { username, password } => runtime.block_on(async {
            watchip_server::auth::validate_credentials(&username, &password)
                .map_err(|err| anyhow::anyhow!("{err}"))?;
            let paths = Paths::resolve(&config)?;
            let db = watchip_server::db::connect(&paths.database).await?;
            let user = watchip_server::db::users::find_with_hash(&db, &username)
                .await?
                .with_context(|| format!("no user named {username:?}"))?;
            let hash = watchip_server::auth::hash_password(password).await?;
            watchip_server::db::users::set_password(&db, user.id, &hash).await?;
            watchip_server::db::users::delete_sessions_for_user(&db, user.id).await?;
            println!("Password for {username} updated. Existing sessions were signed out.");
            Ok(())
        }),
    }
}
