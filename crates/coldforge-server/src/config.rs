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
    pub(crate) rate_limits: crate::rate_limit::RateLimits,
    pub(crate) streaming: StreamOrder,
    pub(crate) links: crate::links::Links,
    /// The app's own address, without a slash at the end.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    pub(crate) url: Option<String>,
    /// Who emails are from.
    #[cfg_attr(not(feature = "mail"), allow(dead_code))]
    pub(crate) mail_from: Option<String>,
}

/// How a page's `<Await>` blocks are sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StreamOrder {
    /// The page first with every fallback, then each block as it resolves, put in place by a
    /// small script. The page shows sooner; readers without JavaScript keep the fallbacks.
    #[default]
    OutOfOrder,
    /// The page in document order, each block written where it stands once it resolves (all of
    /// them run at once). Needs no script; the page stops at a slow block until it is done.
    InOrder,
}

impl FromStr for StreamOrder {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "out-of-order" => Ok(Self::OutOfOrder),
            "in-order" => Ok(Self::InOrder),
            _ => Err("expected out-of-order or in-order"),
        }
    }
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
    /// Read at build time (`framework`, `esbuild`, `budget_kb`), by the npm bridge.
    #[serde(rename = "js")]
    _js: FileJs,
    rate_limit: FileRateLimit,
    links: FileLinks,
    mail: FileMail,
}

/// `[mail]`. The server to send through is only in the environment: its URL holds a password.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileMail {
    from: Option<String>,
}

/// `[links]`: prefetching and page transitions.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileLinks {
    prefetch: crate::links::Prefetch,
    exclude: Vec<String>,
    transitions: bool,
}

/// `[js]`: build settings for npm components, checked here only so a typo is still an error.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileJs {
    #[serde(rename = "framework")]
    _framework: Option<String>,
    #[serde(rename = "esbuild")]
    _esbuild: Option<String>,
    #[serde(rename = "budget_kb")]
    _budget_kb: Option<u64>,
}

/// `[rate_limit]`: per-client limits on action posts and `route.rs` handlers.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct FileRateLimit {
    action_burst: u32,
    action_per_second: f64,
    handler_burst: u32,
    handler_per_second: f64,
}

impl Default for FileRateLimit {
    fn default() -> Self {
        Self {
            action_burst: crate::rate_limit::BURST as u32,
            action_per_second: crate::rate_limit::PER_SECOND,
            handler_burst: 0,
            handler_per_second: crate::rate_limit::PER_SECOND,
        }
    }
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
    streaming: StreamOrder,
    url: Option<String>,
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
            streaming: StreamOrder::OutOfOrder,
            url: None,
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
        Self::resolve(file, |name| match std::env::var(name) {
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
        file: ConfigFile,
        env: impl Fn(&str) -> io::Result<Option<String>>,
    ) -> io::Result<Self> {
        let ConfigFile {
            server: file,
            rate_limit,
            links,
            mail,
            ..
        } = file;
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
        let url = match env("COLDFORGE_URL")?.or(file.url) {
            Some(url) => Some(own_url(&url)?),
            None => None,
        };
        let max_upload_bytes =
            override_value(&env, "COLDFORGE_MAX_UPLOAD_BYTES", file.max_upload_bytes)?;
        if max_upload_bytes == 0 {
            return Err(invalid("COLDFORGE_MAX_UPLOAD_BYTES must be positive"));
        }
        let max_upload_bytes = usize::try_from(max_upload_bytes)
            .map_err(|_| invalid("COLDFORGE_MAX_UPLOAD_BYTES is too large for this machine"))?;
        let rate_limits = crate::rate_limit::RateLimits {
            actions: limit(
                &env,
                "COLDFORGE_ACTION",
                rate_limit.action_burst,
                rate_limit.action_per_second,
            )?,
            handlers: limit(
                &env,
                "COLDFORGE_HANDLER",
                rate_limit.handler_burst,
                rate_limit.handler_per_second,
            )?,
        };
        let streaming = override_value(&env, "COLDFORGE_STREAMING", file.streaming)?;
        let links = crate::links::Links::new(
            override_value(&env, "COLDFORGE_PREFETCH", links.prefetch)?,
            &links.exclude,
            override_value(&env, "COLDFORGE_PAGE_TRANSITIONS", links.transitions)?,
        )?;
        Ok(Self {
            url,
            mail_from: env("COLDFORGE_MAIL_FROM")?.or(mail.from),
            links,
            address: SocketAddr::new(ip, port),
            rate_limits,
            streaming,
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

/// A limit from `{prefix}_BURST` and `{prefix}_PER_SECOND`: none for a burst of 0.
fn limit(
    env: &impl Fn(&str) -> io::Result<Option<String>>,
    prefix: &str,
    burst: u32,
    per_second: f64,
) -> io::Result<Option<crate::rate_limit::Limit>> {
    let burst = override_value(env, &format!("{prefix}_BURST"), burst)?;
    let per_second = override_value(env, &format!("{prefix}_PER_SECOND"), per_second)?;
    if burst == 0 {
        return Ok(None);
    }
    if !(per_second.is_finite() && per_second > 0.0) {
        return Err(invalid(format!("{prefix}_PER_SECOND must be positive")));
    }
    Ok(Some(crate::rate_limit::Limit {
        burst: f64::from(burst),
        per_second,
    }))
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

/// The app's own address: a scheme and a host, since pages are at its root.
fn own_url(url: &str) -> io::Result<String> {
    let url = url.trim().trim_end_matches('/');
    let parsed = url.parse::<axum::http::Uri>().ok();
    let good = parsed.is_some_and(|parsed| {
        matches!(parsed.scheme_str(), Some("https" | "http"))
            && parsed
                .authority()
                .is_some_and(|host| !host.as_str().contains('@'))
            && matches!(parsed.path(), "" | "/")
            && parsed.query().is_none()
    });
    if good && !url.contains('#') {
        Ok(url.to_owned())
    } else {
        Err(invalid(
            "COLDFORGE_URL (server.url) must be the app's own address, like https://example.com",
        ))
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
        let config = ServerConfig::resolve(file, |name| {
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
        let config = ServerConfig::resolve(file, |_| Ok(None)).unwrap();
        assert_eq!(config.max_upload_bytes, 1_048_576);
        let file = toml::from_str::<ConfigFile>(
            "[server]
max_upload_bytes = 1048576",
        )
        .unwrap();
        let config = ServerConfig::resolve(file, |name| {
            Ok((name == "COLDFORGE_MAX_UPLOAD_BYTES").then(|| "52428800".to_owned()))
        })
        .unwrap();
        assert_eq!(config.max_upload_bytes, 50 * 1024 * 1024);
        for value in ["0", "-1", "ten"] {
            assert!(
                ServerConfig::resolve(ConfigFile::default(), |name| {
                    Ok((name == "COLDFORGE_MAX_UPLOAD_BYTES").then(|| value.to_owned()))
                })
                .is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn the_app_s_own_url_and_sender_come_from_the_file_or_the_environment() {
        let file = || {
            toml::from_str::<ConfigFile>(
                "[server]\nurl = 'https://a.example/'\n[mail]\nfrom = 'a@a.example'",
            )
            .unwrap()
        };
        let config = ServerConfig::resolve(file(), |_| Ok(None)).unwrap();
        assert_eq!(config.url.as_deref(), Some("https://a.example"));
        assert_eq!(config.mail_from.as_deref(), Some("a@a.example"));
        for (url, good) in [
            ("http://127.0.0.1:3000", true),
            ("https://b.example", true),
            ("b.example", false),
            ("ftp://b.example", false),
            ("https://b.example/app", false),
            ("https://b.example?x", false),
            ("https://b.example#x", false),
            ("https://user:pw@b.example", false),
            ("", false),
        ] {
            let env = |name: &str| Ok((name == "COLDFORGE_URL").then(|| url.to_owned()));
            let config = ServerConfig::resolve(file(), env);
            assert_eq!(config.is_ok(), good, "{url}");
        }
        // The SMTP URL holds a password, so the file does not take it.
        assert!(toml::from_str::<ConfigFile>("[mail]\nurl = 'smtps://x'").is_err());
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
    fn the_npm_settings_under_js_do_not_stop_the_server() {
        let file = toml::from_str::<ConfigFile>(
            "[js]
framework = \"react\"
esbuild = \"bin/esbuild\"
budget_kb = 150",
        )
        .unwrap();
        assert_eq!(file.server.port, 3000);
        assert!(toml::from_str::<ConfigFile>("[js]\nframwork = \"react\"").is_err());
    }

    #[test]
    fn rate_limits_come_from_the_file_or_the_environment() {
        let defaults = ServerConfig::resolve(ConfigFile::default(), |_| Ok(None)).unwrap();
        let actions = defaults.rate_limits.actions.unwrap();
        assert_eq!(actions.burst, crate::rate_limit::BURST);
        assert!(
            defaults.rate_limits.handlers.is_none(),
            "handlers are off by default"
        );

        let file = toml::from_str::<ConfigFile>(
            "[rate_limit]
action_burst = 0
handler_burst = 50
handler_per_second = 5.0",
        )
        .unwrap();
        let config = ServerConfig::resolve(file, |_| Ok(None)).unwrap();
        assert!(config.rate_limits.actions.is_none(), "a burst of 0 is off");
        let handlers = config.rate_limits.handlers.unwrap();
        assert_eq!((handlers.burst, handlers.per_second), (50.0, 5.0));

        let config = ServerConfig::resolve(ConfigFile::default(), |name| {
            Ok(match name {
                "COLDFORGE_HANDLER_BURST" => Some("10".to_owned()),
                "COLDFORGE_ACTION_PER_SECOND" => Some("0.5".to_owned()),
                _ => None,
            })
        })
        .unwrap();
        assert_eq!(config.rate_limits.handlers.unwrap().burst, 10.0);
        assert_eq!(config.rate_limits.actions.unwrap().per_second, 0.5);
        for value in ["0", "-1", "inf", "NaN"] {
            assert!(
                ServerConfig::resolve(ConfigFile::default(), |name| {
                    Ok((name == "COLDFORGE_ACTION_PER_SECOND").then(|| value.to_owned()))
                })
                .is_err(),
                "{value}"
            );
        }
        assert!(toml::from_str::<ConfigFile>("[rate_limit]\nburst = 3").is_err());
    }

    #[test]
    fn streaming_order_comes_from_the_file_or_the_environment() {
        let defaults = ServerConfig::resolve(ConfigFile::default(), |_| Ok(None)).unwrap();
        assert_eq!(defaults.streaming, StreamOrder::OutOfOrder);
        let file = toml::from_str::<ConfigFile>("[server]\nstreaming = \"in-order\"").unwrap();
        let config = ServerConfig::resolve(file, |_| Ok(None)).unwrap();
        assert_eq!(config.streaming, StreamOrder::InOrder);
        let config = ServerConfig::resolve(ConfigFile::default(), |name| {
            Ok((name == "COLDFORGE_STREAMING").then(|| "in-order".to_owned()))
        })
        .unwrap();
        assert_eq!(config.streaming, StreamOrder::InOrder);
        assert!(toml::from_str::<ConfigFile>("[server]\nstreaming = \"sideways\"").is_err());
    }

    #[test]
    fn invalid_settings_fail_instead_of_falling_back() {
        assert!(toml::from_str::<ConfigFile>("[server]\nprot = 42").is_err());
        assert!(toml::from_str::<ConfigFile>("[server]\nmode = 'staging'").is_err());
        assert!(
            ServerConfig::resolve(ConfigFile::default(), |name| {
                Ok((name == "COLDFORGE_SHUTDOWN_TIMEOUT").then(|| "0".to_owned()))
            })
            .is_err()
        );
    }
}
