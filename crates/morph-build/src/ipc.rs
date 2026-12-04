//! Dev IPC client: loopback-TCP messages to `morph_devrt`.
//!
//! Mirrors `morph/dev/server.py` (`IPCClient`): every payload is a JSON
//! document terminated by a NUL byte. The dev runtime announces the port it
//! bound (preferred `DEV_PORT_DEFAULT`, OS-assigned ephemeral on collision)
//! on stdout as `[morph] dev socket on 127.0.0.1:PORT`.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{Context, Result};

/// Preferred loopback port. The dev runtime falls back to an ephemeral
/// port when this one is taken and announces the bound port on stdout.
pub const DEV_PORT_DEFAULT: u16 = 39573;

/// Prefix of the dev runtime's port announcement line.
pub const SOCKET_ANNOUNCE_PREFIX: &str = "[morph] dev socket on 127.0.0.1:";

/// Extract the announced port from a dev runtime output line.
pub fn parse_socket_announce(line: &str) -> Option<u16> {
    line.trim().strip_prefix(SOCKET_ANNOUNCE_PREFIX).and_then(|rest| rest.trim().parse().ok())
}

/// Null-terminated JSON IPC connection to the dev runtime.
pub struct IpcClient {
    stream: TcpStream,
    recv_buf: Vec<u8>,
}

impl IpcClient {
    /// Connect to the dev runtime, retrying until `timeout` elapses.
    pub fn connect(port: u16, timeout: Duration) -> Result<Self> {
        Self::connect_host("127.0.0.1", port, timeout)
    }

    /// Connect to an explicit host (loopback in production; TEST-NET in tests).
    pub fn connect_host(host: &str, port: u16, timeout: Duration) -> Result<Self> {
        let addr = format!("{host}:{port}");
        let start = std::time::Instant::now();
        loop {
            let addrs = addr
                .to_socket_addrs()
                .with_context(|| format!("resolving dev IPC address {addr}"))?;
            for sock_addr in addrs {
                if let Ok(stream) =
                    TcpStream::connect_timeout(&sock_addr, Duration::from_millis(200))
                {
                    stream.set_nodelay(true).ok();
                    // Requests from the runtime (build button/toggle) are
                    // polled from the watch loop; a short read timeout makes
                    // `try_recv` non-blocking without affecting writes.
                    stream.set_read_timeout(Some(Duration::from_millis(2))).ok();
                    return Ok(Self { stream, recv_buf: Vec::new() });
                }
            }
            if start.elapsed() >= timeout {
                anyhow::bail!("timed out connecting to dev runtime at {addr}");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn send_payload(&mut self, payload: &str) -> Result<()> {
        self.stream.write_all(payload.as_bytes()).context("writing dev IPC payload")?;
        self.stream.write_all(&[0]).context("writing dev IPC NUL")?;
        self.stream.flush().context("flushing dev IPC stream")?;
        Ok(())
    }

    /// Read one queued message without blocking. Returns `None` when no
    /// complete NUL-terminated payload is available yet.
    pub fn try_recv(&mut self) -> Result<Option<String>> {
        let mut chunk = [0u8; 8192];
        loop {
            // A previous read may already contain more than one message.
            if let Some(end) = self.recv_buf.iter().position(|byte| *byte == 0) {
                let payload = self.recv_buf.drain(..=end).collect::<Vec<_>>();
                let text = String::from_utf8_lossy(&payload[..end]).into_owned();
                return Ok(Some(text));
            }
            match self.stream.read(&mut chunk) {
                Ok(0) => anyhow::bail!("dev runtime closed the IPC connection"),
                Ok(n) => self.recv_buf.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e).context("reading dev IPC payload"),
            }
        }
    }

    /// Push a full IR document (re)builds the runtime tree.
    pub fn send_ir(&mut self, ir_json: &str) -> Result<()> {
        self.send_payload(ir_json)
    }

    /// Tell DevTools whether the loaded logic library is behind the sources.
    /// `building: false` also clears the spinner after a compile.
    pub fn send_logic_status(&mut self, stale: bool) -> Result<()> {
        self.send_json(&serde_json::json!({
            "__logic_status__": { "stale": stale, "building": false }
        }))
    }

    /// Announce that a logic compile started. The driver sends this before
    /// invoking the compiler so auto-builds show the same spinner as manual
    /// ones, even though the runtime did not initiate them.
    pub fn send_logic_building(&mut self, stale: bool) -> Result<()> {
        self.send_json(&serde_json::json!({
            "__logic_status__": { "stale": stale, "building": true }
        }))
    }

    fn send_json(&mut self, value: &serde_json::Value) -> Result<()> {
        let text = serde_json::to_string(value).context("serializing dev IPC payload")?;
        self.send_payload(&text)
    }

    /// Surface a compile error in the in-app DevTools log panel.
    pub fn send_error(&mut self, message: &str) -> Result<()> {
        self.send_json(&serde_json::json!({ "__error__": message }))
    }

    /// Surface a log line in the in-app DevTools log panel.
    pub fn send_log(&mut self, level: &str, message: &str) -> Result<()> {
        self.send_json(&serde_json::json!({ "__log__": { "level": level, "msg": message } }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announce_parses_port() {
        assert_eq!(parse_socket_announce("[morph] dev socket on 127.0.0.1:39573"), Some(39573));
        assert_eq!(parse_socket_announce("[morph] dev socket on 127.0.0.1:41234\n"), Some(41234));
    }

    #[test]
    fn announce_rejects_other_lines() {
        assert_eq!(parse_socket_announce("[morph] renderer: flash"), None);
        assert_eq!(parse_socket_announce(""), None);
        assert_eq!(parse_socket_announce("[morph] dev socket on 127.0.0.1:abc"), None);
    }

    #[test]
    fn connect_times_out_without_server() {
        // TEST-NET-3 is unroutable: SYNs time out (or fail fast) and no
        // local listener can ever complete the handshake, so this never
        // races sibling tests for ephemeral loopback ports.
        let result = IpcClient::connect_host("203.0.113.1", 39573, Duration::from_millis(300));
        assert!(result.is_err());
    }

    #[test]
    fn send_ir_frames_nul_terminated_json() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                sock.read_exact(&mut byte).unwrap();
                if byte[0] == 0 {
                    break;
                }
                buf.push(byte[0]);
            }
            String::from_utf8(buf).unwrap()
        });
        let mut client = IpcClient::connect(port, Duration::from_secs(5)).unwrap();
        client.send_ir(r#"{"type":"app"}"#).unwrap();
        drop(client);
        assert_eq!(accepted.join().unwrap(), r#"{"type":"app"}"#);
    }

    #[test]
    fn send_error_envelope_shape() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                sock.read_exact(&mut byte).unwrap();
                if byte[0] == 0 {
                    break;
                }
                buf.push(byte[0]);
            }
            String::from_utf8(buf).unwrap()
        });
        let mut client = IpcClient::connect(port, Duration::from_secs(5)).unwrap();
        client.send_error("boom").unwrap();
        drop(client);
        let text = accepted.join().unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["__error__"], serde_json::Value::String("boom".to_string()));
    }

    #[test]
    fn try_recv_reads_nul_framed_runtime_requests() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.write_all(br#"{"__build_logic__":true}"#).unwrap();
            sock.write_all(&[0]).unwrap();
            sock.write_all(br#"{"__auto_build_logic__":true}"#).unwrap();
            sock.write_all(&[0]).unwrap();
            // Keep the connection open while the client polls.
            std::thread::sleep(Duration::from_millis(300));
        });
        let mut client = IpcClient::connect(port, Duration::from_secs(5)).unwrap();
        let first = wait_for_message(&mut client);
        let second = wait_for_message(&mut client);
        assert_eq!(first.as_deref(), Some(r#"{"__build_logic__":true}"#));
        assert_eq!(second.as_deref(), Some(r#"{"__auto_build_logic__":true}"#));
        assert_eq!(wait_for_message(&mut client), None);
        server.join().unwrap();
    }

    fn wait_for_message(client: &mut IpcClient) -> Option<String> {
        for _ in 0..100 {
            match client.try_recv() {
                Ok(Some(message)) => return Some(message),
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => return None,
            }
        }
        None
    }

    #[test]
    fn logic_status_envelope() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                sock.read_exact(&mut byte).unwrap();
                if byte[0] == 0 {
                    break;
                }
                buf.push(byte[0]);
            }
            String::from_utf8(buf).unwrap()
        });
        let mut client = IpcClient::connect(port, Duration::from_secs(5)).unwrap();
        client.send_logic_status(true).unwrap();
        drop(client);
        let value: serde_json::Value = serde_json::from_str(&accepted.join().unwrap()).unwrap();
        assert_eq!(value["__logic_status__"]["stale"], serde_json::Value::Bool(true));
        assert_eq!(value["__logic_status__"]["building"], serde_json::Value::Bool(false));
    }

    #[test]
    fn logic_building_envelope() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                sock.read_exact(&mut byte).unwrap();
                if byte[0] == 0 {
                    break;
                }
                buf.push(byte[0]);
            }
            String::from_utf8(buf).unwrap()
        });
        let mut client = IpcClient::connect(port, Duration::from_secs(5)).unwrap();
        client.send_logic_building(true).unwrap();
        drop(client);
        let value: serde_json::Value = serde_json::from_str(&accepted.join().unwrap()).unwrap();
        assert_eq!(value["__logic_status__"]["stale"], serde_json::Value::Bool(true));
        assert_eq!(value["__logic_status__"]["building"], serde_json::Value::Bool(true));
    }
}
