use std::io::BufRead;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use priscus_server::alerts;
use priscus_server::auth::link::{self, Purpose};
use priscus_server::auth::{self, Access, password};
use priscus_server::config::{Config, LogFormat};
use priscus_server::db::{self, Db};
use priscus_server::drift;
use priscus_server::ecosystem::upstream::Http;
use priscus_server::housekeeping;
use priscus_server::mail;
use priscus_server::resolve::Resolver;
use priscus_server::{AppState, app, health_app, now};
use rusqlite::{OptionalExtension, named_params};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tracing::info;

const MAX_BLOCKING_THREADS: usize = 8;

#[derive(Parser)]
#[command(version, about = "Priscus server")]
struct Cli {
    #[arg(long, global = true, default_value = "/etc/priscus/server.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server
    Serve,
    /// Apply pending database migrations
    Migrate,
    /// Write a consistent copy of the database to PATH
    Backup { path: PathBuf },
    /// Check the database file: integrity, schema version and rows per table
    CheckDb,
    /// Print the effective configuration
    CheckConfig,
    #[command(subcommand)]
    User(UserCommand),
    #[command(subcommand)]
    Host(HostCommand),
}

#[derive(Subcommand)]
enum UserCommand {
    /// Create a user; the password is read from one line of stdin
    Add {
        email: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        admin: bool,
    },
    /// List users, one per line
    List,
    /// Print a one-hour password reset link for the user
    Reset { email: String },
}

#[derive(Subcommand)]
enum HostCommand {
    /// Create a host and print its token, once
    Add {
        name: String,
        #[arg(long)]
        owner: String,
        #[arg(long)]
        public: bool,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    match cli.command {
        Command::CheckConfig => println!("{config:#?}"),
        Command::Serve => serve(config)?,
        Command::Backup { path } => {
            let health = db::backup_file(&database_path(&config), &path)?;
            println!(
                "wrote {} (schema version {})",
                path.display(),
                health.schema_version
            );
        }
        Command::CheckDb => {
            let health = db::inspect(&database_path(&config))?;
            println!("integrity_check: {}", health.integrity.join("; "));
            println!("schema_version: {}", health.schema_version);
            for (table, rows) in &health.row_counts {
                println!("{table}: {rows}");
            }
            if !health.is_intact() {
                bail!("the database failed its integrity check");
            }
        }
        command => {
            let runtime = Builder::new_current_thread().build()?;
            runtime.block_on(run_admin_command(command, config))?;
        }
    }
    Ok(())
}

async fn run_admin_command(command: Command, config: Config) -> anyhow::Result<()> {
    let db = Db::open(&database_path(&config))?;
    match command {
        Command::Migrate => {
            let version: i64 = db
                .read(|conn| conn.query_row("PRAGMA user_version", [], |row| row.get(0)))
                .await?;
            println!("database is at schema version {version}");
        }
        Command::User(UserCommand::Add { email, name, admin }) => {
            let password = read_password()?;
            let hash = password::hash(&password)?;
            let user_email = email.clone();
            db.write(move |conn| auth::create_user(conn, &user_email, &name, &hash, admin, now()))
                .await
                .with_context(|| format!("creating user {email}"))?;
        }
        Command::User(UserCommand::List) => {
            let users = db
                .read(|conn| {
                    conn.prepare(
                        "SELECT email, name, is_admin, disabled_at IS NOT NULL, password_hash IS NULL
                         FROM users
                         ORDER BY email",
                    )?
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, bool>(2)?,
                            row.get::<_, bool>(3)?,
                            row.get::<_, bool>(4)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await?;
            for (email, name, is_admin, is_disabled, invite_pending) in users {
                let flags: Vec<_> = [
                    (is_admin, "admin"),
                    (is_disabled, "disabled"),
                    (invite_pending, "invited"),
                ]
                .into_iter()
                .filter_map(|(set, label)| set.then_some(label))
                .collect();
                println!("{email}\t{name}\t{}", flags.join(","));
            }
        }
        Command::User(UserCommand::Reset { email }) => {
            let user_email = email.clone();
            let reset_token = db
                .write(move |conn| {
                    let user_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM users WHERE email = :email",
                            named_params! { ":email": user_email },
                            |row| row.get(0),
                        )
                        .optional()?;
                    user_id
                        .map(|id| link::issue(conn, id, Purpose::Reset, now()))
                        .transpose()
                })
                .await
                .with_context(|| format!("creating a reset link for {email}"))?;
            let Some(reset_token) = reset_token else {
                bail!("no user with email {email}")
            };
            println!("{}", link::url(&config, Purpose::Reset, &reset_token));
        }
        Command::Host(HostCommand::Add {
            name,
            owner,
            public,
        }) => {
            let access = if public {
                Access::Public
            } else {
                Access::Owned
            };
            let owner_email = owner.clone();
            let host_name = name.clone();
            let token = db
                .write(move |conn| {
                    let owner_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM users WHERE email = :email",
                            named_params! { ":email": owner_email },
                            |row| row.get(0),
                        )
                        .optional()?;
                    let Some(owner_id) = owner_id else {
                        return Ok(None);
                    };
                    auth::create_host(conn, &host_name, owner_id, access, now())
                        .map(|(_, token)| Some(token))
                })
                .await
                .with_context(|| format!("creating host {name}"))?;
            let Some(token) = token else {
                bail!("no user with email {owner}")
            };
            println!("{token}");
        }
        Command::Serve | Command::CheckConfig | Command::Backup { .. } | Command::CheckDb => {
            unreachable!("handled in main")
        }
    }
    Ok(())
}

fn read_password() -> anyhow::Result<String> {
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("reading password from stdin")?;
    let password = line.trim_end_matches(['\r', '\n']);
    password::check_length(password).map_err(anyhow::Error::msg)?;
    Ok(password.to_owned())
}

fn serve(config: Config) -> anyhow::Result<()> {
    if config.tls.is_some() {
        bail!(
            "built-in TLS is not available yet; remove [tls] and terminate TLS in a reverse proxy"
        );
    }
    init_logging(config.runtime.log_format);
    let runtime = Builder::new_multi_thread()
        .worker_threads(config.runtime.worker_threads)
        .max_blocking_threads(MAX_BLOCKING_THREADS)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let db = Db::open(&database_path(&config))?;
        let listener = TcpListener::bind(config.listen)
            .await
            .with_context(|| format!("listening on {}", config.listen))?;
        let health_listener = match config.health_listen {
            Some(addr) => Some(
                TcpListener::bind(addr)
                    .await
                    .with_context(|| format!("listening on {addr}"))?,
            ),
            None => None,
        };
        info!(listen = %config.listen, public_url = %config.public_url, "serving");
        let state = AppState::new(db, config);
        let resolver = Resolver::new(
            state.db.clone(),
            &state.config,
            Http::new(&state.config.resolver.contact)?,
        );
        tokio::spawn(resolver.run(state.resolver_wake.clone()));
        tokio::spawn(drift::recompute_hourly(state.db.clone()));
        tokio::spawn(alerts::run(state.db.clone(), state.config.clone()));
        tokio::spawn(mail::run(state.db.clone(), mail::channels(&state.config)?));
        tokio::spawn(housekeeping::run(
            state.db.clone(),
            state.config.retention.changes,
        ));
        if let Some(listener) = health_listener {
            tokio::spawn(axum::serve(listener, health_app(state.clone())).into_future());
        }
        axum::serve(
            listener,
            app(state).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await?;
        info!("stopped");
        Ok(())
    })
}

fn database_path(config: &Config) -> PathBuf {
    config.data_dir.join("priscus.db")
}

fn init_logging(format: LogFormat) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    match format {
        LogFormat::Text => builder.init(),
        LogFormat::Json => builder.json().init(),
    }
}

async fn shutdown_signal() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("installing the SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    info!("shutting down");
}
