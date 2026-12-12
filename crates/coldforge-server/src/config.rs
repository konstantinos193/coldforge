use std::io;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU16;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;

/// Settings loaded from `coldforge.toml` and the process environment.
#[derive(Debug)]
pub struct ServerConfig {
    address: SocketAddr,
    mode: Mode,
    pub(crate) shutdown_timeout: Duration,
    pub(crate) request_timeout: Duration,
    pub(crate) max_concurrent_requests: usize,
    pub(crate) max_upload_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Development,
    Production,
}

impl FromStr for Mode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "development" => Ok(Self::Development),
            "production" => Ok(Self::Production),
            _ => Err("expected development or production"),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    server: FileServer,
    /// Read at build time (`tailwind`, the Tailwind CLI), not by the server.
    #[serde(rename = "styles")]
    _styles: FileStyles,
}

/// `[styles]`: build settings, checked here only so a typo is still an error.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileStyles {
    #[serde(rename = "tailwind")]
    _tailwind: Option<String>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileServer {
    host: String,
    port: u16,
    mode: Mode,
    shutdown_timeout_seconds: u32,
    request_timeout_seconds: u32,
    max_concurrent_requests: NonZeroU16,
    max_upload_bytes: u64,
}

impl Default for FileServer {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 3000,
            mode: Mode::Development,
            shutdown_timeout_seconds: 30,
            request_timeout_seconds: 60,
            max_concurrent_requests: NonZeroU16::new(64).unwrap_or(NonZeroU16::MIN),
            max_upload_bytes: crate::multipart::UPLOAD_LIMIT as u64,
        }
    }
}

impl ServerConfig {
    /// Read the optional `coldforge.toml` in `directory` and apply environment overrides.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or a setting is invalid.
    pub fn load(directory: &Path) -> io::Result<Self> {
        let path = directory.join("coldforge.toml");
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str::<ConfigFile>(&text).map_err(|error| {
                invalid(format_args!("{}: {}", path.display(), error.message()))
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => ConfigFile::default(),
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("cannot read {}: {error}", path.display()),
                ));
            }
        };
        Self::resolve(file.server, |name| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => Err(invalid(format!("{name} must be UTF-8"))),
        })
    }

    /// The IP address and port for the HTTP listener.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Whether this deployment requires a shared secret and secure cookies.
    #[must_use]
    pub fn is_production(&self) -> bool {
        self.mode == Mode::Production
    }

    fn resolve(
        file: FileServer,
        env: impl Fn(&str) -> io::Result<Option<String>>,
    ) -> io::Result<Self> {
        let host = env("HOST")?.unwrap_or(file.host);
        let host = host.trim();
        let ip = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host)
            .parse::<IpAddr>()
            .map_err(|_| invalid("HOST (server.host) must be an IPv4 or IPv6 address"))?;
        let port = override_value(&env, "PORT", file.port)?;
        let mode = override_value(&env, "COLDFORGE_ENV", file.mode)?;
        let max_upload_bytes =
            override_value(&env, "COLDFORGE_MAX_UPLOAD_BYTES", file.max_upload_bytes)?;
        if max_upload_bytes == 0 {
            return Err(invalid("COLDFORGE_MAX_UPLOAD_BYTES must be positive"));
        }
        let max_upload_bytes = usize::try_from(max_upload_bytes)
            .map_err(|_| invalid("COLDFORGE_MAX_UPLOAD_BYTES is too large for this machine"))?;
        Ok(Self {
            address: SocketAddr::new(ip, port),
            mode,
            shutdown_timeout: timeout(
                &env,
                "COLDFORGE_SHUTDOWN_TIMEOUT",
                file.shutdown_timeout_seconds,
            )?,
            request_timeout: timeout(
                &env,
                "COLDFORGE_REQUEST_TIMEOUT",
                file.request_timeout_seconds,
            )?,
            max_concurrent_requests: usize::from(
                override_value(
                    &env,
                    "COLDFORGE_MAX_CONCURRENT_REQUESTS",
                    file.max_concurrent_requests,
                )?
                .get(),
            ),
            max_upload_bytes,
        })
    }
}

fn timeout(
    env: &impl Fn(&str) -> io::Result<Option<String>>,
    name: &str,
    default: u32,
) -> io::Result<Duration> {
    let seconds = override_value(env, name, default)?;
    if seconds == 0 {
        return Err(invalid(format!("{name} must be positive")));
    }
    Ok(Duration::from_secs(u64::from(seconds)))
}

fn override_value<T: FromStr>(
    env: &impl Fn(&str) -> io::Result<Option<String>>,
    name: &str,
    default: T,
) -> io::Result<T>
where
    T::Err: std::fmt::Display,
{
    match env(name)? {
        Some(value) => value
            .trim()
            .parse()
            .map_err(|error| invalid(format!("invalid {name}: {error}"))),
        None => Ok(default),
    }
}

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_overrides_file_and_unspecified_settings_keep_defaults() {
        let file =
            toml::from_str::<ConfigFile>("[server]\nport = 9000\nmode = 'production'").unwrap();
        let config = ServerConfig::resolve(file.server, |name| {
            Ok(match name {
                "HOST" => Some("::1".to_owned()),
                "PORT" => Some("8080".to_owned()),
                _ => None,
            })
        })
        .unwrap();
        assert_eq!(config.address().to_string(), "[::1]:8080");
        assert!(config.is_production());
        assert_eq!(config.shutdown_timeout, Duration::from_secs(30));
        assert_eq!(config.max_upload_bytes, crate::multipart::UPLOAD_LIMIT);
    }

    #[test]
    fn the_upload_limit_comes_from_the_file_or_the_environment() {
        let file = toml::from_str::<ConfigFile>(
            "[server]
max_upload_bytes = 1048576",
        )
        .unwrap();
        let config = ServerConfig::resolve(file.server, |_| Ok(None)).unwrap();
        assert_eq!(config.max_upload_bytes, 1_048_576);
        let file = toml::from_str::<ConfigFile>(
            "[server]
max_upload_bytes = 1048576",
        )
        .unwrap();
        let config = ServerConfig::resolve(file.server, |name| {
            Ok((name == "COLDFORGE_MAX_UPLOAD_BYTES").then(|| "52428800".to_owned()))
        })
        .unwrap();
        assert_eq!(config.max_upload_bytes, 50 * 1024 * 1024);
        for value in ["0", "-1", "ten"] {
            assert!(
                ServerConfig::resolve(FileServer::default(), |name| {
                    Ok((name == "COLDFORGE_MAX_UPLOAD_BYTES").then(|| value.to_owned()))
                })
                .is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn the_build_settings_under_styles_do_not_stop_the_server() {
        let file = toml::from_str::<ConfigFile>(
            "[server]
port = 9000

[styles]
tailwind = \"bin/tailwindcss\"",
        )
        .unwrap();
        assert_eq!(file.server.port, 9000);
        assert!(
            toml::from_str::<ConfigFile>(
                "[styles]
tailwnd = \"x\""
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_settings_fail_instead_of_falling_back() {
        assert!(toml::from_str::<ConfigFile>("[server]\nprot = 42").is_err());
        assert!(toml::from_str::<ConfigFile>("[server]\nmode = 'staging'").is_err());
        assert!(
            ServerConfig::resolve(FileServer::default(), |name| {
                Ok((name == "COLDFORGE_SHUTDOWN_TIMEOUT").then(|| "0".to_owned()))
            })
            .is_err()
        );
    }
}
