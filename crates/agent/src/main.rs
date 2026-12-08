#[macro_use]
mod log;
mod apps;
mod config;
mod host;
mod report;
mod root;
mod send;
mod system;

use std::fs::{self, File};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};

use config::Config;
use root::Root;

const USAGE: &str = "usage: priscus-agent [--config PATH] <run [--print] | check | version>";
const CAP_DAC_READ_SEARCH: u32 = 2;
const CAP_SYS_PTRACE: u32 = 19;
const DEFAULT_SOCKETS: [&str; 3] = [
    "/run/docker.sock",
    "/var/run/docker.sock",
    "/run/podman/podman.sock",
];

enum Command {
    Run { print: bool },
    Check,
    Version,
}

struct Cli {
    command: Command,
    config_path: PathBuf,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Cli> {
    let mut args = args;
    let mut config_path = PathBuf::from(config::DEFAULT_PATH);
    let mut print = false;
    let mut command = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => config_path = args.next().context("--config needs a path")?.into(),
            "--print" => print = true,
            "run" | "check" | "version" if command.is_none() => command = Some(arg),
            other => bail!("unexpected argument {other:?}"),
        }
    }
    let command = match command.as_deref() {
        Some("run") => Command::Run { print },
        Some("check") if !print => Command::Check,
        Some("version") if !print => Command::Version,
        Some(_) => bail!("--print only applies to run"),
        None => bail!("missing command"),
    };
    Ok(Cli {
        command,
        config_path,
    })
}

fn main() -> ExitCode {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("priscus-agent: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if matches!(cli.command, Command::Version) {
        println!("priscus-agent {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let config = match Config::load(&cli.config_path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("priscus-agent: {error:#}");
            return ExitCode::from(2);
        }
    };
    let result = match cli.command {
        Command::Run { print } => run(&config, print),
        Command::Check => check(&config),
        Command::Version => unreachable!("handled before the config is loaded"),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log!("error", "run failed", error = format!("{error:#}"));
            ExitCode::from(1)
        }
    }
}

fn run(config: &Config, print: bool) -> Result<()> {
    let root = Root::host().context("opening /")?;
    let report = report::build(config, &root)?;
    if print {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let json = serde_json::to_vec(&report)?;
    send::send_report(
        &config.server,
        &config.read_token()?,
        config.ca_file.as_deref(),
        &json,
        &send::BACKOFF,
    )?;
    log!("info", "report sent", sources = report.sources.len());
    Ok(())
}

fn check(config: &Config) -> Result<()> {
    config.read_token().context("token is not usable")?;
    println!("{}", toml::to_string(&config.with_masked_token())?);
    let missing = missing_privileges(config);
    if missing.is_empty() {
        println!("no privileges missing");
    }
    for line in missing {
        println!("missing: {line}");
    }
    Ok(())
}

fn missing_privileges(config: &Config) -> Vec<String> {
    let mut missing = Vec::new();
    if let Some(ca_file) = &config.ca_file
        && let Err(error) = File::open(ca_file)
    {
        missing.push(format!(
            "cannot read ca_file {}: {error}",
            ca_file.display()
        ));
    }
    for path in &config.apps.paths {
        if let Err(error) = fs::read_dir(path) {
            missing.push(format!("cannot read app path {}: {error}", path.display()));
        }
    }
    if !config.containers.enabled {
        return missing;
    }
    let sockets: Vec<PathBuf> = if config.containers.sockets.is_empty() {
        DEFAULT_SOCKETS
            .iter()
            .map(PathBuf::from)
            .filter(|socket| socket.exists())
            .collect()
    } else {
        config.containers.sockets.clone()
    };
    if sockets.is_empty() {
        missing.push("no container runtime socket found".to_owned());
    }
    for socket in sockets {
        match UnixStream::connect(&socket) {
            Ok(stream) => drop(stream.shutdown(Shutdown::Both)),
            Err(error) => missing.push(format!(
                "cannot read {} (need group docker or root): {error}",
                socket.display()
            )),
        }
    }
    let capabilities = effective_capabilities();
    for (bit, name, why) in [
        (
            CAP_SYS_PTRACE,
            "CAP_SYS_PTRACE",
            "reading /proc/<pid>/root of containers",
        ),
        (
            CAP_DAC_READ_SEARCH,
            "CAP_DAC_READ_SEARCH",
            "reading files owned by other users",
        ),
    ] {
        if capabilities & (1 << bit) == 0 {
            missing.push(format!("not running with {name} ({why})"));
        }
    }
    missing
}

fn effective_capabilities() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let hex = status
                .lines()
                .find_map(|line| line.strip_prefix("CapEff:"))?;
            u64::from_str_radix(hex.trim(), 16).ok()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli> {
        parse_args(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn config_flag_works_before_and_after_the_command() {
        for args in [&["--config", "/x", "run"][..], &["run", "--config", "/x"]] {
            assert_eq!(parse(args).unwrap().config_path, PathBuf::from("/x"));
        }
    }

    #[test]
    fn bad_command_lines_are_rejected() {
        for args in [
            &[][..],
            &["check", "--print"],
            &["fly"],
            &["--config"],
            &["run", "check"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
