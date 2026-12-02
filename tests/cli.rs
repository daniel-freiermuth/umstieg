//! The binary as it's run: what `main` does with the command line.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Child, Command};

/// A server answering every request with 500; returns its base URL.
#[expect(clippy::unwrap_used, reason = "test setup: failing is the point")]
fn failing_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                line.clear();
            }
            socket
                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .ok();
        }
    });
    base
}

/// A child killed when dropped: a failing check panics before its test's end,
/// and the child would otherwise outlive the test, holding its stdout open.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

// Origin: mutant — kills surviving mutants in the binary's serve startup (runs the real binary), afbfda2 (no PR); data invented
#[test]
fn serve_listens_until_stopped() {
    // Port 0: the server picks a free port and logs it; a port picked here and
    // freed for it could be taken by a parallel test in between.
    let mut server = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_umstieg"))
            .args(["serve", "--addr", "127.0.0.1:0", "--api", &failing_server()])
            .env_clear()
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut started = String::new();
    BufReader::new(server.0.stderr.take().unwrap()).read_line(&mut started).unwrap();
    // The startup line is logged at info, which the server shows without RUST_LOG.
    assert!(started.contains(" INFO "), "{started}");
    let addr: std::net::SocketAddr = started
        .split_once("route planner on http://")
        .and_then(|(_, url)| url.strip_suffix("/\n"))
        .and_then(|addr| addr.parse().ok())
        .unwrap_or_else(|| panic!("{started}"));
    assert_ne!(addr.port(), 0, "the port it listens on: {started}");

    let mut socket = std::net::TcpStream::connect(addr).unwrap();
    socket.write_all(b"GET / HTTP/1.1\r\nHost: umstieg\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    std::io::Read::read_to_string(&mut socket, &mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(server.0.try_wait().unwrap().is_none(), "still serving");
}
