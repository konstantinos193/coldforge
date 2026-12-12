//! `coldforge dev`: run the app, rebuild when a file changes, and reload the browser.
//!
//! The app runs as a child process with `COLDFORGE_DEV_RELOAD` set to the port of a small event
//! server here. Its pages then carry a script that listens to that server (as server-sent events)
//! and reloads after each successful rebuild, or shows the compiler's errors after a failed one.
//! The event server lives in this process, so the browser stays connected while the app restarts.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, mpsc};

use crate::cargo::{self, BuildError, Profile};

/// Must match `coldforge_server::dev::ENV`.
const RELOAD_ENV: &str = "COLDFORGE_DEV_RELOAD";

/// What the browser's dev indicator is told.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    /// A build started, for the files named, or at startup when `None`.
    Building(Option<String>),
    /// A new build is running: reload the page.
    Reload(Build),
    /// The app runs this build. Tabs that connect after the reload get this instead.
    Ready(Build),
    /// The build failed with these compiler messages, or the app did not start.
    Failed(String),
}

/// The build the app runs, as the dev indicator shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Build {
    /// How long the build and restart took.
    millis: u64,
    /// When it was ready, in milliseconds since the Unix epoch.
    at: u64,
    /// The files that changed, or `None` for the first build.
    changed: Option<String>,
}

impl Build {
    fn finished(started: Instant, changed: Option<String>) -> Self {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| millis(since.as_millis()));
        Self {
            millis: millis(started.elapsed().as_millis()),
            at,
            changed,
        }
    }

    fn json(&self) -> serde_json::Value {
        serde_json::json!({ "millis": self.millis, "at": self.at, "changed": self.changed })
    }
}

fn millis(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

impl Event {
    /// The event in server-sent events format. Data is one JSON value, so it is one line.
    fn sse(&self) -> String {
        let (name, data) = match self {
            Self::Building(changed) => ("building", serde_json::json!({ "changed": changed })),
            Self::Reload(build) => ("reload", build.json()),
            Self::Ready(build) => ("ready", build.json()),
            Self::Failed(message) => ("failed", serde_json::Value::String(message.clone())),
        };
        format!("event: {name}\ndata: {data}\n\n")
    }
}

/// Fans events out to every open browser tab, and remembers the latest state for tabs that
/// connect after it, such as one that just reloaded.
struct Hub {
    events: broadcast::Sender<Event>,
    latest: Mutex<Option<Event>>,
}

impl Hub {
    fn send(&self, event: Event) {
        let replay = match &event {
            // A tab that connects later already runs the new build, so it must not reload again.
            Event::Reload(build) => Event::Ready(build.clone()),
            other => other.clone(),
        };
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(replay);
        // No tab listening is fine.
        let _ = self.events.send(event);
    }

    fn latest(&self) -> Option<Event> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Where the app listens, using the same configuration as `coldforge::serve`.
#[derive(Clone, Copy)]
struct Address(SocketAddr);

impl Address {
    fn for_project(project: &Path) -> Result<Self, String> {
        let config =
            coldforge_server::ServerConfig::load(project).map_err(|err| err.to_string())?;
        if config.is_production() {
            return Err("coldforge dev requires development mode".to_owned());
        }
        let address = config.address();
        if address.port() == 0 {
            return Err("coldforge dev requires a fixed PORT to connect the browser".to_owned());
        }
        Ok(Self(address))
    }

    /// Where to connect to check that the app is up. A wildcard host is reached via loopback.
    fn connect(&self) -> SocketAddr {
        let host = match self.0.ip() {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            host => host,
        };
        SocketAddr::new(host, self.0.port())
    }

    /// The URL to print.
    fn url(&self) -> String {
        format!("http://{}", self.connect())
    }
}

/// Run `coldforge dev` for the project in `project` until Ctrl+C.
///
/// # Errors
///
/// When the project is not a Coldforge app, the app's port is taken, or watching fails.
pub async fn run(project: &Path) -> Result<(), String> {
    let project = crate::absolute(project)?;
    if !project.join("Cargo.toml").is_file() || !project.join("app").is_dir() {
        return Err(format!(
            "{} is not a Coldforge app: it needs Cargo.toml and app/",
            project.display()
        ));
    }
    let address = Address::for_project(&project)?;
    if TcpStream::connect(address.connect()).await.is_ok() {
        return Err(format!(
            "something is already listening on {}; stop it or set PORT",
            address.connect()
        ));
    }

    let listener = TcpListener::bind(SocketAddr::new(address.0.ip(), 0))
        .await
        .map_err(|error| format!("cannot open the reload server: {error}"))?;
    let events_port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let hub = Arc::new(Hub {
        events: broadcast::channel(16).0,
        latest: Mutex::new(None),
    });
    tokio::spawn(serve_events(listener, Arc::clone(&hub), Arc::new(address)));

    let (changes_tx, mut changes) = mpsc::unbounded_channel();
    let _watcher = watch(&project, changes_tx)?;
    println!(
        "coldforge dev: watching app/, src/ and public/ in {}",
        project.display()
    );

    let mut running: Option<Running> = None;
    let mut generation = 0_u32;
    // What the next build is for, as the log names it. `None` for the first one.
    let mut changed: Option<String> = None;
    loop {
        generation = generation.wrapping_add(1);
        let started = Instant::now();
        println!("coldforge dev: building...");
        hub.send(Event::Building(changed.clone()));
        let built = {
            let project = project.clone();
            tokio::task::spawn_blocking(move || cargo::build(&project, Profile::Dev))
                .await
                .map_err(|error| format!("the build task failed: {error}"))?
        };
        match built {
            Ok(executable) => {
                if let Some(old) = running.take() {
                    old.stop().await;
                    wait_until_free(&address).await;
                }
                match Running::start(&executable, &project, generation, events_port).await {
                    Ok(mut new) => match new.wait_until_listening(&address).await {
                        Ok(()) => {
                            println!(
                                "coldforge dev: ready on {} in {:.1}s",
                                address.url(),
                                started.elapsed().as_secs_f32()
                            );
                            hub.send(Event::Reload(Build::finished(started, changed.take())));
                            running = Some(new);
                        }
                        Err(message) => {
                            eprintln!("coldforge dev: {message}");
                            hub.send(Event::Failed(message));
                            new.stop().await;
                        }
                    },
                    Err(message) => {
                        eprintln!("coldforge dev: {message}");
                        hub.send(Event::Failed(message));
                    }
                }
            }
            Err(BuildError::Compile(log)) => {
                eprintln!("coldforge dev: the build failed. Fix the errors and save.");
                hub.send(Event::Failed(log));
            }
            Err(error) => {
                eprintln!("coldforge dev: {error}");
                hub.send(Event::Failed(error.to_string()));
            }
        }

        // Wait for a change, Ctrl+C, or the app stopping by itself.
        loop {
            let exited = async {
                match running.as_mut() {
                    Some(app) => app.child.wait().await.ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                change = changes.recv() => {
                    let Some(path) = change else {
                        return Err("the file watcher stopped".to_owned());
                    };
                    let mut paths = settle(&mut changes).await;
                    paths.insert(0, path);
                    let names = describe(&paths, &project);
                    println!("coldforge dev: {names} changed");
                    changed = Some(names);
                    break;
                }
                _ = tokio::signal::ctrl_c() => {
                    if let Some(app) = running.take() {
                        app.stop().await;
                    }
                    println!("coldforge dev: stopped");
                    return Ok(());
                }
                status = exited => {
                    let status = status.map_or_else(|| "unknown status".to_owned(), |s| s.to_string());
                    let message = format!("the app exited ({status}). Save a file to start it again.");
                    eprintln!("coldforge dev: {message}");
                    hub.send(Event::Failed(message));
                    if let Some(app) = running.take() {
                        app.stop().await;
                    }
                }
            }
        }
    }
}

/// Wait until saves stop arriving, so one save that touches several files builds once. Returns
/// the paths that arrived meanwhile.
async fn settle(changes: &mut mpsc::UnboundedReceiver<PathBuf>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    while let Ok(Some(path)) =
        tokio::time::timeout(Duration::from_millis(150), changes.recv()).await
    {
        paths.push(path);
    }
    paths
}

/// Name the changed files for the log. Editors often save through a temporary file that is
/// renamed over the real one, so files that no longer exist are left out when others remain.
fn describe(paths: &[PathBuf], project: &Path) -> String {
    let mut names: Vec<String> = Vec::new();
    let existing: Vec<&PathBuf> = paths.iter().filter(|path| path.exists()).collect();
    let shown = if existing.is_empty() {
        paths.iter().collect()
    } else {
        existing
    };
    for path in shown {
        let name = path
            .strip_prefix(project)
            .unwrap_or(path)
            .display()
            .to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match names.as_slice() {
        [] => "a file".to_owned(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

/// Give the old process's port a moment to close before the new one binds it.
async fn wait_until_free(address: &Address) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while TcpStream::connect(address.connect()).await.is_ok() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The app's process, and the copy of its binary it runs from.
struct Running {
    child: Child,
    copy: PathBuf,
}

impl Running {
    /// Start a copy of `executable`, so the next build can replace the original while this one
    /// runs. Windows does not allow overwriting a running program.
    async fn start(
        executable: &Path,
        project: &Path,
        generation: u32,
        events_port: u16,
    ) -> Result<Self, String> {
        let folder = executable
            .parent()
            .map_or_else(|| project.join("target"), Path::to_path_buf)
            .join("coldforge-dev");
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
        let stem = executable
            .file_stem()
            .map_or_else(|| "app".into(), |stem| stem.to_string_lossy());
        let mut name = format!("{stem}-{generation}");
        if let Some(extension) = executable.extension() {
            name.push('.');
            name.push_str(&extension.to_string_lossy());
        }
        let copy = folder.join(name);
        tokio::fs::copy(executable, &copy)
            .await
            .map_err(|error| format!("cannot copy the binary to {}: {error}", copy.display()))?;
        let child = Command::new(&copy)
            .current_dir(project)
            .env(RELOAD_ENV, events_port.to_string())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("cannot start the app: {error}"))?;
        Ok(Self { child, copy })
    }

    /// Wait until the app accepts connections, or report why it never will.
    async fn wait_until_listening(&mut self, address: &Address) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if TcpStream::connect(address.connect()).await.is_ok() {
                return Ok(());
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!(
                    "the app exited ({status}) before listening on {}",
                    address.connect()
                ));
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "the app did not listen on {} within 30 seconds",
                    address.connect()
                ));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = tokio::fs::remove_file(&self.copy).await;
    }
}

/// Watch the folders a rebuild depends on. Editor scratch files are ignored.
fn watch(
    project: &Path,
    changes: mpsc::UnboundedSender<PathBuf>,
) -> Result<notify::RecommendedWatcher, String> {
    use notify::{EventKind, RecursiveMode, Watcher};

    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else {
            return;
        };
        if matches!(event.kind, EventKind::Access(_) | EventKind::Other) {
            return;
        }
        for path in event.paths {
            if !is_scratch(&path) {
                let _ = changes.send(path);
            }
        }
    })
    .map_err(|error| format!("cannot watch files: {error}"))?;
    let targets = [
        ("app", RecursiveMode::Recursive),
        ("src", RecursiveMode::Recursive),
        ("public", RecursiveMode::Recursive),
        ("styles", RecursiveMode::Recursive),
        // The app's islands crate: the build script compiles it to wasm.
        ("islands", RecursiveMode::Recursive),
        ("Cargo.toml", RecursiveMode::NonRecursive),
        ("build.rs", RecursiveMode::NonRecursive),
        // `[styles] tailwind` names the Tailwind CLI.
        ("coldforge.toml", RecursiveMode::NonRecursive),
    ];
    for (name, mode) in targets {
        let path = project.join(name);
        if path.exists() {
            watcher
                .watch(&path, mode)
                .map_err(|error| format!("cannot watch {}: {error}", path.display()))?;
        }
    }
    Ok(watcher)
}

/// Swap, backup and lock files that editors write next to the real one.
fn is_scratch(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    name.starts_with('.')
        || name.starts_with('#')
        || name.ends_with('~')
        || name.ends_with(".swp")
        || name.ends_with(".tmp")
        || name == "4913"
}

/// Accept browser connections and stream events to them.
async fn serve_events(listener: TcpListener, hub: Arc<Hub>, address: Arc<Address>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let hub = Arc::clone(&hub);
        let address = Arc::clone(&address);
        tokio::spawn(async move {
            // A closed tab ends the stream with a write error, which is expected.
            let _ = stream_events(stream, &hub, &address).await;
        });
    }
}

async fn stream_events(mut stream: TcpStream, hub: &Hub, address: &Address) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await?;
        if read == 0 || head.len() > 16 * 1024 {
            return Ok(());
        }
        head.extend_from_slice(buffer.get(..read).unwrap_or_default());
    }
    let head = String::from_utf8_lossy(&head);
    let Some(origin) = allowed_origin(&head, address) else {
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    let mut events = hub.events.subscribe();
    stream
        .write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
                 Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n\r\nretry: 500\n\n"
            )
            .as_bytes(),
        )
        .await?;
    if let Some(event) = hub.latest() {
        stream.write_all(event.sse().as_bytes()).await?;
    }
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(event) => stream.write_all(event.sse().as_bytes()).await?,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            _ = ping.tick() => stream.write_all(b": ping\n\n").await?,
        }
    }
}

/// The request's `Origin` when it is the app itself. Compile errors can quote source code, so
/// other sites open in the browser must not read them.
///
/// Allowed: `http://` with the app's port, and a host that is loopback, the configured `HOST`,
/// or, when `HOST` listens on every interface, an IP address on a private network (a phone on
/// the same network: see [`is_local_network`]). Public addresses and other host names never are.
fn allowed_origin(head: &str, address: &Address) -> Option<String> {
    let origin = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("origin")
            .then(|| value.trim().to_owned())
    })?;
    let rest = origin.strip_prefix("http://")?;
    let (host, port) = rest.rsplit_once(':')?;
    if port.parse::<u16>().ok() != Some(address.0.port()) {
        return None;
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let ip = bare.parse::<std::net::IpAddr>().ok();
    let bind_ip = address.0.ip();
    let ok = host.eq_ignore_ascii_case("localhost")
        || ip.is_some_and(|ip| {
            ip.is_loopback() || ip == bind_ip || (bind_ip.is_unspecified() && is_local_network(ip))
        });
    ok.then_some(origin)
}

/// Whether `ip` is on a private network: RFC 1918 or link-local IPv4, or unique-local or
/// link-local IPv6. Loopback is checked separately.
fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_single_line_server_sent_events() {
        let build = Build {
            millis: 1234,
            at: 99,
            changed: Some("app\\page.rs".to_owned()),
        };
        assert_eq!(
            Event::Reload(build.clone()).sse(),
            "event: reload\ndata: {\"at\":99,\"changed\":\"app\\\\page.rs\",\"millis\":1234}\n\n"
        );
        assert!(
            Event::Ready(build)
                .sse()
                .starts_with("event: ready\ndata: {")
        );
        assert_eq!(
            Event::Building(None).sse(),
            "event: building\ndata: {\"changed\":null}\n\n"
        );
        let failed = Event::Failed("error: x\n  --> \"src\"".to_owned()).sse();
        assert_eq!(
            failed,
            "event: failed\ndata: \"error: x\\n  --> \\\"src\\\"\"\n\n"
        );
    }

    #[test]
    fn only_the_apps_own_origin_may_listen() {
        let head = |origin: &str| format!("GET /_cf/dev HTTP/1.1\r\nOrigin: {origin}\r\n\r\n");
        let local = Address(SocketAddr::from((Ipv4Addr::LOCALHOST, 3000)));
        assert_eq!(
            allowed_origin(&head("http://127.0.0.1:3000"), &local).as_deref(),
            Some("http://127.0.0.1:3000")
        );
        assert!(allowed_origin(&head("http://localhost:3000"), &local).is_some());
        assert!(allowed_origin(&head("http://[::1]:3000"), &local).is_some());
        assert!(allowed_origin(&head("http://192.168.1.3:3000"), &local).is_none());
        assert!(allowed_origin(&head("http://evil.example:3000"), &local).is_none());
        assert!(allowed_origin(&head("https://127.0.0.1:3000"), &local).is_none());
        assert!(allowed_origin(&head("http://127.0.0.1:8080"), &local).is_none());
        assert!(allowed_origin("GET / HTTP/1.1\r\n\r\n", &local).is_none());

        let everywhere = Address(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 3000)));
        assert!(allowed_origin(&head("http://192.168.1.3:3000"), &everywhere).is_some());
        assert!(allowed_origin(&head("http://evil.example:3000"), &everywhere).is_none());
    }

    #[test]
    fn null_and_look_alike_origins_may_not_listen() {
        // Next.js CVE-2026-27977 (null origin) and CVE-2025-48068 (dev server read by other
        // sites): compile errors quote source code.
        let head = |origin: &str| format!("GET /_cf/dev HTTP/1.1\r\nOrigin: {origin}\r\n\r\n");
        let local = Address(SocketAddr::from((Ipv4Addr::LOCALHOST, 3000)));
        for origin in [
            "null",
            "",
            "http://localhost.evil.example:3000",
            "http://evil.example:3000#localhost:3000",
            "http://127.0.0.1.nip.io:3000",
            "http://127.1:3000",
            "http://0.0.0.0:3000",
            "http://localhost:3000.evil.example",
            "file://",
        ] {
            assert!(allowed_origin(&head(origin), &local).is_none(), "{origin}");
        }
    }

    #[test]
    fn listening_everywhere_still_refuses_public_sites() {
        // With HOST=0.0.0.0 a phone on the LAN may listen, but a page served from a public
        // address on port 3000 must not read compile errors from the developer's machine.
        let head = |origin: &str| format!("GET /_cf/dev HTTP/1.1\r\nOrigin: {origin}\r\n\r\n");
        let everywhere = Address(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 3000)));
        for origin in [
            "http://192.168.1.3:3000",
            "http://10.0.0.8:3000",
            "http://172.16.5.5:3000",
            "http://169.254.1.1:3000",
            "http://[fd00::1]:3000",
            "http://[fe80::1]:3000",
        ] {
            assert!(
                allowed_origin(&head(origin), &everywhere).is_some(),
                "{origin}"
            );
        }
        for origin in [
            "http://203.0.113.9:3000",
            "http://8.8.8.8:3000",
            "http://[2001:db8::1]:3000",
            "http://172.32.0.1:3000",
            "http://100.64.0.1:3000",
        ] {
            assert!(
                allowed_origin(&head(origin), &everywhere).is_none(),
                "{origin}"
            );
        }
    }

    #[test]
    fn late_tabs_get_the_latest_state_but_never_a_reload() {
        let hub = Hub {
            events: broadcast::channel(4).0,
            latest: Mutex::new(None),
        };
        assert_eq!(hub.latest(), None);
        hub.send(Event::Building(None));
        assert_eq!(hub.latest(), Some(Event::Building(None)));
        hub.send(Event::Failed("boom".to_owned()));
        assert_eq!(hub.latest(), Some(Event::Failed("boom".to_owned())));
        let build = Build {
            millis: 5,
            at: 6,
            changed: None,
        };
        hub.send(Event::Reload(build.clone()));
        assert_eq!(hub.latest(), Some(Event::Ready(build)));
    }

    #[test]
    fn editor_scratch_files_are_ignored() {
        assert!(is_scratch(Path::new("app/.page.rs.swp")));
        assert!(is_scratch(Path::new("app/page.rs~")));
        assert!(is_scratch(Path::new("app/4913")));
        assert!(!is_scratch(Path::new("app/page.rs")));
        assert!(!is_scratch(Path::new("public/styles.css")));
    }
}
