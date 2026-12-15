use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context as _, Result, bail};
use host::{ClaudeCode, FakeHarness, Host, HostConfig, HostError, PAIRING_CODE_TTL, RelayConfig};
use identity::Identity;
use serde::Deserialize;

const USAGE: &str = "\
Runs this device's Kune host without the app, so other devices can reach it.
The app uses it while it runs instead of starting its own.

Usage: kune-host [--relay-url <url>] [--pairing-code]

  --relay-url <url>  The relay to listen on (wss://…/relay); defaults to
                     relay_url in device.json
  --pairing-code     Print a one-time code for pairing a device
  -h, --help         Print this
";

#[derive(Default)]
struct Args {
    relay_url: Option<String>,
    pairing_code: bool,
}

// The app's device settings, read without GPUI; only what the host needs.
#[derive(Default, Deserialize)]
#[serde(default)]
struct DeviceSettings {
    claude_path: Option<PathBuf>,
    relay_url: Option<String>,
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("kune-host: {error:#}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = paths::ensure_dirs() {
        eprintln!("kune-host: failed to create Kune's data folders: {error}");
        return ExitCode::FAILURE;
    }
    let _log_guard = logging::init("kune-host");
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            eprintln!("kune-host: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Option<Args>> {
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--pairing-code" => parsed.pairing_code = true,
            "--relay-url" => {
                let url = args.next().context("--relay-url needs a URL")?;
                parsed.relay_url = Some(url);
            }
            other => match other.strip_prefix("--relay-url=") {
                Some(url) => parsed.relay_url = Some(url.to_owned()),
                None => bail!("unknown argument {other}"),
            },
        }
    }
    Ok(Some(parsed))
}

fn run(args: Args) -> Result<()> {
    let identity = Identity::load_or_create().context("failed to load the device identity")?;
    let (id, name) = (identity.id(), identity.name().to_owned());
    let device = device_settings();
    let relay_url = args.relay_url.or(device.relay_url);
    if args.pairing_code && relay_url.is_none() {
        bail!("--pairing-code needs a relay: pass --relay-url or set relay_url in device.json");
    }

    let mut config = HostConfig::new(identity, paths::host_db_file())
        .harness(ClaudeCode::new(device.claude_path.as_deref()));
    if cfg!(debug_assertions) {
        config = config.harness(FakeHarness::new());
    }
    let host = match Host::start(config) {
        Err(HostError::Locked(_)) => {
            bail!("this device's host is already running, in the app or another kune-host")
        }
        started => started.context("failed to start the host")?,
    };
    let _local = host
        .listen_locally(paths::host_socket_path())
        .context("failed to listen for the app")?;
    let _relay = (relay_url.clone()).map(|url| host.listen_on_relay(RelayConfig::new(url)));

    println!("Kune host for {name} ({id}) is running. Ctrl-C stops it.");
    match &relay_url {
        Some(url) => println!("Listening on the relay at {url}."),
        None => println!("No relay set, so only this device can reach it."),
    }
    if args.pairing_code {
        let minutes = PAIRING_CODE_TTL.as_secs() / 60;
        println!(
            "Pairing code, for the next {minutes} minutes:\n{}",
            host.pairing_code()
        );
    }

    wait_for_stop()?;
    println!("Stopping…");
    futures::executor::block_on(host.shutdown());
    Ok(())
}

fn device_settings() -> DeviceSettings {
    let path = paths::device_settings_file();
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Default::default(),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "couldn't read the device settings");
            return Default::default();
        }
    };
    serde_json::from_str(&text).unwrap_or_else(|error| {
        tracing::warn!(path = %path.display(), %error, "couldn't parse the device settings");
        Default::default()
    })
}

fn wait_for_stop() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to wait for a stop signal")?;
    runtime.block_on(async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut terminate = signal(SignalKind::terminate())?;
            tokio::select! {
                result = tokio::signal::ctrl_c() => result,
                _ = terminate.recv() => Ok(()),
            }
        }
        #[cfg(not(unix))]
        {
            tokio::signal::ctrl_c().await
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Args>> {
        parse_args(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn parses_flags() {
        let args = parse(&["--relay-url", "wss://r/relay", "--pairing-code"])
            .unwrap()
            .unwrap();
        assert_eq!(args.relay_url.as_deref(), Some("wss://r/relay"));
        assert!(args.pairing_code);
        let args = parse(&["--relay-url=wss://r/relay"]).unwrap().unwrap();
        assert_eq!(args.relay_url.as_deref(), Some("wss://r/relay"));
        assert!(parse(&["--help"]).unwrap().is_none());
        assert!(parse(&["--relay-url"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }

    #[test]
    fn device_settings_read_only_what_the_host_needs() {
        let settings: DeviceSettings = serde_json::from_str(
            r#"{ "relay_url": "wss://r/relay", "tabs": { "open": [] }, "claude_path": "/bin/claude" }"#,
        )
        .unwrap();
        assert_eq!(settings.relay_url.as_deref(), Some("wss://r/relay"));
        assert_eq!(settings.claude_path, Some(PathBuf::from("/bin/claude")));
    }
}
