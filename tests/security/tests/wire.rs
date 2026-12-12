//! Raw bytes against the real binary over TCP, in production mode: request smuggling, malformed
//! framing, path tricks (on Windows too), protocol switches, and whether the server survives.
//! Next.js advisories: CVE-2024-34350 and CVE-2026-29057 (smuggling), CVE-2017-16877,
//! CVE-2018-6184 and CVE-2020-5284 (traversal), CVE-2026-75604 (RCE on Windows hosts),
//! CVE-2026-44578 (WebSocket SSRF), CVE-2021-43803 and CVE-2022-36046 (crashes).

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

struct Server {
    child: Child,
    address: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start() -> Server {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dir = std::env::temp_dir().join(format!("coldforge-wire-{port}"));
    std::fs::create_dir_all(&dir).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_coldforge-security-tests"))
        .current_dir(&dir)
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("COLDFORGE_ENV", "production")
        .env(
            "COLDFORGE_SECRET",
            "wire-test-secret-0123456789abcdefghijklmnop",
        )
        .env_remove("COLDFORGE_TRUSTED_PROXIES")
        .env_remove("COLDFORGE_DEV_RELOAD")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let address: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let started = Instant::now();
    while TcpStream::connect(address).await.is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the server did not start"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Server { child, address }
}

/// Send `raw`, then read until the server closes or goes quiet for a second.
async fn exchange(address: SocketAddr, raw: &[u8]) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let _ = stream.write_all(raw).await;
    let mut response = Vec::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        match tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buffer)).await {
            Ok(Ok(0) | Err(_)) | Err(_) => break,
            Ok(Ok(read)) => response.extend_from_slice(&buffer[..read]),
        }
    }
    String::from_utf8_lossy(&response).into_owned()
}

fn statuses(response: &str) -> Vec<u16> {
    response
        .match_indices("HTTP/1.1 ")
        .filter_map(|(at, _)| response[at + 9..].get(..3)?.parse().ok())
        .collect()
}

async fn alive(server: &mut Server) {
    assert!(
        server.child.try_wait().unwrap().is_none(),
        "the server process died"
    );
    let reply = exchange(
        server.address,
        b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(statuses(&reply), [200], "{reply}");
}

/// A request a proxy that trusts `Content-Length` sees as one, with a second one hidden in its
/// body for a server that reads it as chunked (or the other way round).
fn smuggle(framing: &str, body: &str) -> Vec<u8> {
    format!("POST / HTTP/1.1\r\nHost: x\r\n{framing}\r\n{body}").into_bytes()
}

const HIDDEN: &str = "GET /echo?q=SMUGGLED HTTP/1.1\r\nHost: x\r\n\r\n";

#[tokio::test]
async fn ambiguous_framing_never_lets_a_hidden_request_through() {
    let mut server = start().await;
    let chunked_then_hidden = format!("0\r\n\r\n{HIDDEN}");
    let cl = chunked_then_hidden.len();
    let cases: Vec<(String, Vec<u8>)> = vec![
        ("CL.TE".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding: chunked\r\n"), &chunked_then_hidden)),
        ("TE.CL".into(), smuggle(&format!("Transfer-Encoding: chunked\r\nContent-Length: {cl}\r\n"), &chunked_then_hidden)),
        ("TE upper case".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding: CHUNKED\r\n"), &chunked_then_hidden)),
        ("TE list".into(), smuggle("Transfer-Encoding: chunked, identity\r\n", &chunked_then_hidden)),
        ("TE xchunked".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding: xchunked\r\n"), &chunked_then_hidden)),
        ("TE leading space".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding:  chunked\r\n"), &chunked_then_hidden)),
        ("TE tab".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding:\tchunked\r\n"), &chunked_then_hidden)),
        ("TE space before colon".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding : chunked\r\n"), &chunked_then_hidden)),
        ("TE obs-fold".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding:\r\n chunked\r\n"), &chunked_then_hidden)),
        ("TE vertical tab".into(), smuggle(&format!("Content-Length: {cl}\r\nTransfer-Encoding:\x0bchunked\r\n"), &chunked_then_hidden)),
        ("two CLs".into(), smuggle(&format!("Content-Length: 0\r\nContent-Length: {}\r\n", HIDDEN.len()), HIDDEN)),
        ("CL list".into(), smuggle(&format!("Content-Length: 0, {}\r\n", HIDDEN.len()), HIDDEN)),
        ("CL plus".into(), smuggle(&format!("Content-Length: +{}\r\n", HIDDEN.len()), HIDDEN)),
        ("CL hex".into(), smuggle("Content-Length: 0x2c\r\n", HIDDEN)),
        ("CL space inside".into(), smuggle("Content-Length: 4 4\r\n", HIDDEN)),
        ("chunk size overflow".into(), smuggle("Transfer-Encoding: chunked\r\n", &format!("fffffffffffffffff1\r\nx\r\n0\r\n\r\n{HIDDEN}"))),
        ("chunk ext with bare LF".into(), smuggle("Transfer-Encoding: chunked\r\n", &format!("2;\n{HIDDEN}\r\n0\r\n\r\n"))),
        ("chunk with bare LF".into(), smuggle("Transfer-Encoding: chunked\r\n", &format!("2\nxx\n0\n\n{HIDDEN}"))),
        ("HTTP/1.0 chunked".into(), format!("POST / HTTP/1.0\r\nHost: x\r\nTransfer-Encoding: chunked\r\nContent-Length: {cl}\r\n\r\n{chunked_then_hidden}").into_bytes()),
        ("NUL in header".into(), smuggle("X-A: a\0b\r\nContent-Length: 0\r\n", HIDDEN)),
        ("bare CR".into(), smuggle("X-A: a\rContent-Length: 0\r\n", HIDDEN)),
    ];
    let mut report = Vec::new();
    for (name, raw) in &cases {
        let reply = exchange(server.address, raw).await;
        let served = reply.contains("SMUGGLED");
        report.push(format!(
            "{name:<24} {:?}{}",
            statuses(&reply),
            if served {
                "  <-- hidden request served"
            } else {
                ""
            }
        ));
    }
    println!("{}", report.join("\n"));
    let served: Vec<_> = report.iter().filter(|line| line.contains("<--")).collect();
    assert!(
        served.is_empty(),
        "hidden requests were served:\n{}",
        report.join("\n")
    );
    alive(&mut server).await;
}

#[tokio::test]
async fn lenient_but_unambiguous_chunked_messages() {
    // No `Content-Length` to disagree with, so no proxy sees a different length; hyper is only
    // more lenient than RFC 9112 here. The request after the body is ordinary pipelining.
    let server = start().await;
    let chunked_then_hidden = format!("0\r\n\r\n{HIDDEN}");
    for (name, raw) in [
        (
            "TE identity then chunked",
            smuggle(
                "Transfer-Encoding: identity\r\nTransfer-Encoding: chunked\r\n",
                &chunked_then_hidden,
            ),
        ),
        (
            "chunk size `0 `",
            smuggle(
                "Transfer-Encoding: chunked\r\n",
                &format!("0 \r\n\r\n{HIDDEN}"),
            ),
        ),
    ] {
        let reply = exchange(server.address, &raw).await;
        println!("{name:<26} {:?}", statuses(&reply));
    }
}

#[tokio::test]
async fn bare_lf_requests_are_parsed_like_a_strict_proxy_would() {
    // A proxy that splits only on CRLF and a server that also accepts bare LF disagree on where
    // headers end. Report what the server does; refuse only what leads to a desync.
    let server = start().await;
    let reply = exchange(
        server.address,
        b"GET / HTTP/1.1\nHost: x\nConnection: close\n\n",
    )
    .await;
    println!("bare LF request: {:?}", statuses(&reply));
    let reply = exchange(
        server.address,
        format!(
            "GET / HTTP/1.1\r\nHost: x\r\nX-A: a\nContent-Length: {}\r\n\r\n{HIDDEN}",
            HIDDEN.len()
        )
        .as_bytes(),
    )
    .await;
    println!("bare LF inside headers: {:?}", statuses(&reply));
    assert!(!reply.contains("SMUGGLED"), "{reply}");
}

#[tokio::test]
async fn no_path_reaches_a_file_outside_the_embedded_assets() {
    let mut server = start().await;
    let paths = [
        "/../Cargo.toml",
        "/../../Cargo.toml",
        "/..%2fCargo.toml",
        "/..%2FCargo.toml",
        "/%2e%2e/Cargo.toml",
        "/%2e%2e%2fCargo.toml",
        "/..%5cCargo.toml",
        "/%2e%2e%5c%2e%2e%5cCargo.toml",
        "/..%c0%afCargo.toml",
        "/..%252fCargo.toml",
        "/....//Cargo.toml",
        "/.%2e/Cargo.toml",
        "/hello.txt/../../Cargo.toml",
        "/hello.txt%2f..%2f..%2fCargo.toml",
        // Windows: alternate data streams, trailing dots and spaces, case, short names, devices,
        // drive letters and UNC paths.
        "/hello.txt::$DATA",
        "/hello.txt:$DATA",
        "/HELLO.TXT",
        "/Hello.Txt",
        "/hello.txt.",
        "/hello.txt%20",
        "/hello.txt%2e",
        "/hello~1.txt",
        "/.hidden",
        "/.HIDDEN",
        "/.hidden.",
        "/.hidden::$DATA",
        "/CON",
        "/con.txt",
        "/AUX",
        "/NUL",
        "/COM1",
        "/LPT1.txt",
        "/C:/Windows/win.ini",
        "/c:%5cwindows%5cwin.ini",
        "/%5c%5clocalhost%5cc$%5cwindows%5cwin.ini",
        "//localhost/c$/windows/win.ini",
        "/%2f%2flocalhost%2fc$%2fwindows%2fwin.ini",
        "/..%5c..%5c..%5c..%5c..%5c..%5cwindows%5cwin.ini",
    ];
    let mut report = Vec::new();
    for path in paths {
        let reply = exchange(
            server.address,
            format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await;
        let status = statuses(&reply);
        report.push(format!("{path:<48} {status:?}"));
        for leak in [
            "[package]",
            "[fonts]",
            "HIDDEN_DOTFILE_CONTENT",
            "fn main",
            "Coldforge public asset",
        ] {
            assert!(
                !reply.contains(leak),
                "{path} answered with {leak}:\n{reply}"
            );
        }
        assert!(status.iter().all(|s| *s >= 400), "{path}: {status:?}");
    }
    println!("{}", report.join("\n"));
    // Raw backslashes and other bytes a URI may not hold.
    for raw in [
        &b"GET /..\\..\\Cargo.toml HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"[..],
        b"GET \\..\\Cargo.toml HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        b"GET /hello.txt\0.png HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        b"GET C:\\Windows\\win.ini HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        b"GET * HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        b"GET file:///c:/windows/win.ini HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    ] {
        let reply = exchange(server.address, raw).await;
        assert!(
            !reply.contains("[package]") && !reply.contains("[fonts]"),
            "{reply}"
        );
        assert!(
            statuses(&reply).iter().all(|s| *s >= 400),
            "{}: {reply}",
            String::from_utf8_lossy(raw)
        );
    }
    // The one real file is still served.
    let reply = exchange(
        server.address,
        b"GET /hello.txt HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(reply.contains("Coldforge public asset"), "{reply}");
    alive(&mut server).await;
}

#[tokio::test]
async fn absolute_form_targets_go_through_middleware_too() {
    let server = start().await;
    for target in [
        "http://evil.example/admin",
        "http://x/admin",
        "https://x/admin",
        "http://x:80/admin?y",
    ] {
        let reply = exchange(
            server.address,
            format!("GET {target} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await;
        assert!(!reply.contains("ADMIN-ONLY"), "{target}: {reply}");
    }
}

#[tokio::test]
async fn protocol_switches_are_refused() {
    let server = start().await;
    for upgrade in [
        "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n",
        "Upgrade: h2c\r\nConnection: Upgrade, HTTP2-Settings\r\nHTTP2-Settings: AAMAAABkAARAAAAAAAIAAAAA\r\n",
    ] {
        let reply = exchange(
            server.address,
            format!("GET / HTTP/1.1\r\nHost: x\r\n{upgrade}\r\n").as_bytes(),
        )
        .await;
        assert!(!statuses(&reply).contains(&101), "{upgrade}: {reply}");
    }
    // HTTP/2 with prior knowledge on the plain port: either refused, or served with the limits.
    let reply = exchange(server.address, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await;
    println!(
        "h2c prior knowledge: {} bytes back, starts {:?}",
        reply.len(),
        &reply.as_bytes()[..reply.len().min(9)]
    );
}

#[tokio::test]
async fn production_answers_carry_their_protections() {
    let server = start().await;
    let reply = exchange(
        server.address,
        b"GET /form HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    let head = reply.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
    assert!(head.contains("set-cookie: __host-cf_csrf="), "{head}");
    assert!(
        head.contains("; secure"),
        "production cookies must be Secure: {head}"
    );
    assert!(head.contains("httponly"), "{head}");
    assert!(head.contains("cache-control: private, no-store"), "{head}");
    assert!(head.contains("content-security-policy:"), "{head}");
    assert!(head.contains("x-frame-options: deny"), "{head}");
    assert!(
        !head.contains("\r\nserver:") && !head.contains("x-powered-by"),
        "{head}"
    );
}

#[tokio::test]
async fn header_floods_are_cut_off_and_the_server_survives() {
    let mut server = start().await;
    let many = (0..5000)
        .map(|i| format!("X-{i}: a\r\n"))
        .collect::<String>();
    let cookie_bomb = format!("Cookie: {}\r\n", "a=b; ".repeat(20_000));
    let long_line = format!("GET /{} HTTP/1.1\r\nHost: x\r\n\r\n", "a".repeat(100_000));
    for raw in [
        format!("GET / HTTP/1.1\r\nHost: x\r\n{many}\r\n").into_bytes(),
        format!("GET / HTTP/1.1\r\nHost: x\r\n{cookie_bomb}\r\n").into_bytes(),
        long_line.into_bytes(),
        b"GET / HTTP/1.1\r\nHost: x\r\nContent-Length: 99999999999999999999999\r\n\r\n".to_vec(),
        b"\xff\xfe\xfd\r\n\r\n".to_vec(),
        b"G\0T / HTTP/1.1\r\n\r\n".to_vec(),
        vec![b'\n'; 70_000],
    ] {
        let reply = exchange(server.address, &raw).await;
        let codes = statuses(&reply);
        assert!(codes.iter().all(|s| (400..500).contains(s)), "{codes:?}");
    }
    // Many connections at once, each sending garbage, then a normal request still works.
    let mut tasks = Vec::new();
    for i in 0..200 {
        let address = server.address;
        tasks.push(tokio::spawn(async move {
            let raw = format!(
                "POST /_cf/action/{i:x} HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\n{{\"a\""
            );
            exchange(address, raw.as_bytes()).await
        }));
    }
    for task in tasks {
        let _ = task.await;
    }
    alive(&mut server).await;
}

/// One HTTP/2 frame.
fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).unwrap().to_be_bytes();
    let mut frame = vec![length[1], length[2], length[3], kind, flags];
    frame.extend_from_slice(&stream.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

#[tokio::test]
async fn an_idle_http2_connection_does_not_keep_its_slot_forever() {
    // Over HTTP/1.1 a kept-alive connection must send its next request within 10 seconds. A
    // cleartext HTTP/2 (h2c) client sends one request, then nothing: it must be let go as well,
    // or 10,000 of them hold every connection slot.
    let server = start().await;
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let mut hello = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
    hello.extend(frame(4, 0, 0, &[])); // SETTINGS
    // GET / over http, authority "x": HPACK static entries plus one literal.
    hello.extend(frame(1, 0x5, 1, &[0x82, 0x84, 0x86, 0x41, 0x01, b'x']));
    stream.write_all(&hello).await.unwrap();
    let started = Instant::now();
    let mut buffer = [0_u8; 16 * 1024];
    let mut got = Vec::new();
    let mut acked = false;
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(25), stream.read(&mut buffer)).await {
            Ok(Ok(0) | Err(_)) => break true,
            Ok(Ok(read)) => {
                got.extend_from_slice(&buffer[..read]);
                // Answer the server's SETTINGS and pings, as a live but idle client would.
                if !acked {
                    acked = true;
                    let _ = stream.write_all(&frame(4, 1, 0, &[])).await;
                }
            }
            Err(_) => break false,
        }
    };
    let mut frames = Vec::new();
    let mut at = 0;
    while at + 9 <= got.len() {
        let length =
            usize::from(got[at]) << 16 | usize::from(got[at + 1]) << 8 | usize::from(got[at + 2]);
        frames.push((
            got[at + 3],
            got[at + 4],
            got.get(at + 9..at + 9 + length).map(<[u8]>::to_vec),
        ));
        at += 9 + length;
    }
    println!("frames (type, flags, payload): {frames:?}");
    let answered = frames.iter().any(|(kind, _, _)| *kind == 1);
    println!(
        "h2c: {} bytes back, answered: {answered}, closed after {:?}: {closed}",
        got.len(),
        started.elapsed()
    );
    assert!(
        closed,
        "an idle h2c connection was still open after {:?}",
        started.elapsed()
    );
}
