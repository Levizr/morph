//! `morph agent` CLI + `morph inspect`: drive a running debug app
//! through the agent inspection bridge (see
//! docs/future/tooling/agent-inspection.md).
//!
//! The CLI is a thin client over the in-app NDJSON protocol: it reads
//! `.morph/agent.json` (port/pid) + `.morph/agent.token`, sends one
//! request per invocation, and formats the result. `start` debug-builds
//! (fingerprint-fresh, like `morph build`) and launches the app detached
//! when no bridge answers yet. The token file is read at runtime and
//! never printed.

use anyhow::{anyhow, bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Subcommand)]
pub(crate) enum AgentCmd {
    /// Build (debug profile, if stale) and launch the app; wait until
    /// its agent bridge answers
    Start {
        #[arg(long)]
        entry: Option<String>,
        /// Seconds to wait for the bridge to come up
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Stop the app started for agent inspection (via discovery pid)
    Stop,
    /// Bridge + app readiness (idle, pending queues, windows, uptime)
    Status,
    /// Print the semantic UI tree
    Tree {
        /// Maximum depth to print (bridge refines this server-side)
        #[arg(long = "max-depth")]
        max_depth: Option<i64>,
        /// Only show subtrees containing this role (client-side filter)
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        window: Option<i64>,
        /// Only show interactive elements (and their ancestors)
        #[arg(long = "interactive-only")]
        interactive_only: bool,
        /// Compact lines: role, name, handle (no rect/states/values)
        #[arg(long)]
        compact: bool,
    },
    /// Find elements by role/name/text/state
    Find {
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Describe one element by handle (INDEX:GENERATION)
    Describe {
        #[arg(value_name = "HANDLE")]
        handle: String,
        #[arg(long = "max-depth")]
        max_depth: Option<i64>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Click an element by handle through real dispatch
    Click {
        #[arg(value_name = "HANDLE")]
        handle: String,
        /// left | right | middle
        #[arg(long)]
        button: Option<String>,
        /// Fire a second press/release (dblclick event)
        #[arg(long)]
        dblclick: bool,
        /// Modifier keys, comma-separated: shift,ctrl,alt,meta
        #[arg(long)]
        mods: Option<String>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Hover an element by handle
    Hover {
        #[arg(value_name = "HANDLE")]
        handle: String,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Type text into a text input by handle
    Type {
        #[arg(value_name = "HANDLE")]
        handle: String,
        #[arg(value_name = "TEXT")]
        text: String,
        /// Select-all + delete before typing
        #[arg(long)]
        clear: bool,
        /// Press Enter after typing (submit forms)
        #[arg(long)]
        submit: bool,
        #[arg(long)]
        mods: Option<String>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Scroll an element by handle (wheel deltas)
    Scroll {
        #[arg(value_name = "HANDLE")]
        handle: String,
        #[arg(long)]
        dx: Option<f64>,
        #[arg(long)]
        dy: Option<f64>,
        #[arg(long)]
        mods: Option<String>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Drag from one element handle to another, or by pixel offset
    /// (drag HANDLE --dx 120 --dy 0) for sliders/splitters/canvases
    Drag {
        #[arg(value_name = "FROM")]
        from: String,
        #[arg(value_name = "TO")]
        to: Option<String>,
        #[arg(long, default_value_t = 8)]
        steps: i64,
        #[arg(long)]
        dx: Option<f64>,
        #[arg(long)]
        dy: Option<f64>,
        #[arg(long)]
        mods: Option<String>,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Send a keystroke (Enter, Escape, Tab, Ctrl+S, F5, a, ...)
    Key {
        #[arg(value_name = "KEY")]
        key: String,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Resize a window (logical pixels)
    Resize {
        #[arg(long)]
        w: i64,
        #[arg(long)]
        h: i64,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Wait until an element matching the filters exists (or is gone)
    WaitFor {
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        window: Option<i64>,
        /// Wait until nothing matches instead
        #[arg(long)]
        gone: bool,
        #[arg(long = "timeout-ms")]
        timeout_ms: Option<i64>,
    },
    /// Capture an element as PNG (base64 over the wire, decoded here).
    /// Without a handle, captures the full window.
    Screenshot {
        #[arg(value_name = "HANDLE")]
        handle: Option<String>,
        #[arg(short, long = "output")]
        output: Option<PathBuf>,
        #[arg(long)]
        padding: Option<i64>,
        /// Draw a highlight border around the element in the capture
        #[arg(long)]
        highlight: bool,
        #[arg(long)]
        window: Option<i64>,
    },
    /// Capture an explicit window region as PNG
    ScreenshotRegion {
        #[arg(long)]
        x: i64,
        #[arg(long)]
        y: i64,
        #[arg(long)]
        w: i64,
        #[arg(long)]
        h: i64,
        #[arg(short, long = "output")]
        output: Option<PathBuf>,
        #[arg(long)]
        window: Option<i64>,
        #[arg(long)]
        padding: Option<i64>,
        #[arg(long)]
        highlight: bool,
    },
    /// Print an element's bounds (or capture it highlighted with -o)
    Highlight {
        #[arg(value_name = "HANDLE")]
        handle: String,
        #[arg(short, long = "output")]
        output: Option<PathBuf>,
    },
    /// Report tree issues (missing labels, overlaps, duplicate ids, ...)
    Diagnose {
        #[arg(long)]
        window: Option<i64>,
    },
    /// Diagnose plus summary counts, label coverage, and readiness
    Audit {
        #[arg(long)]
        window: Option<i64>,
    },
    /// Settle synchronously-runnable UI work and report idle state
    WaitIdle {
        /// Max milliseconds to spend settling (default 5000)
        #[arg(long = "timeout-ms")]
        timeout_ms: Option<i64>,
    },
    /// Run a JSON file of ops ([{"op":..,"params":..}]) through the
    /// bridge batch op; stops at the first failure. FILE "-" reads stdin.
    Batch {
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Serve MCP over stdio (default) or loopback HTTP (--http addr).
    /// Stateless per MCP 2026-07-28: server/discover, no handshake
    /// required; legacy initialize answered for older clients.
    Mcp {
        /// Bind an HTTP MCP endpoint instead of stdio, e.g.
        /// 127.0.0.1:8765 (loopback only; requires the discovery
        /// token as a Bearer credential and rejects non-localhost
        /// Origin headers)
        #[arg(long)]
        http: Option<String>,
    },
}

// ------------------------------------------------------------- discovery

#[derive(Debug, Clone)]
struct Discovery {
    port: u16,
    pid: i64,
    protocol: i64,
}

fn validate_session(session: Option<String>) -> Result<Option<String>> {
    match session {
        None => Ok(None),
        Some(name) => {
            let valid = !name.is_empty()
                && name.len() <= 32
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                bail!("invalid session name '{name}' (1-32 chars: letters, digits, '-' or '_')");
            }
            Ok(Some(name))
        }
    }
}

fn discovery_json(root: &Path, session: Option<&str>) -> PathBuf {
    match session {
        Some(s) => root.join(format!(".morph/agent-{s}.json")),
        None => root.join(".morph/agent.json"),
    }
}
fn discovery_token(root: &Path, session: Option<&str>) -> PathBuf {
    match session {
        Some(s) => root.join(format!(".morph/agent-{s}.token")),
        None => root.join(".morph/agent.token"),
    }
}

fn parse_discovery(text: &str) -> Result<Discovery> {
    let v: Value = serde_json::from_str(text).context("parsing .morph/agent.json")?;
    let port = v.get("port").and_then(Value::as_u64).context("agent.json missing port")?;
    Ok(Discovery {
        port: port as u16,
        pid: v.get("pid").and_then(Value::as_i64).unwrap_or(0),
        protocol: v.get("protocol").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn read_discovery(root: &Path, session: Option<&str>) -> Result<(Discovery, String)> {
    let path = discovery_json(root, session);
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "no agent discovery at {} — is a debug app running? (`morph agent start`)",
            path.display()
        )
    })?;
    let disc = parse_discovery(&text)?;
    let token = std::fs::read_to_string(discovery_token(root, session))
        .context("reading agent token file")?;
    Ok((disc, token.trim().to_string()))
}

fn clear_discovery(root: &Path, session: Option<&str>) {
    let _ = std::fs::remove_file(discovery_json(root, session));
    let _ = std::fs::remove_file(discovery_token(root, session));
}

// ----------------------------------------------------------------- client

struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    token: String,
    next_id: u64,
}

fn addr_of(disc: &Discovery) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], disc.port))
}

fn connect(root: &Path, session: Option<&str>) -> Result<Client> {
    let (disc, token) = read_discovery(root, session)?;
    let addr = addr_of(&disc);
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).with_context(|| {
        format!(
            "connecting to agent bridge at {addr} failed — stale discovery? (`morph agent start`)"
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let writer = stream.try_clone()?;
    Ok(Client {
        reader: BufReader::new(stream),
        writer,
        token,
        next_id: 1,
    })
}

impl Client {
    /// One NDJSON request; returns the `result` value or bails with the
    /// bridge's structured error (`CODE: message`).
    fn request(&mut self, op: &str, params: Option<Value>) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = json!({"token": self.token, "op": op, "id": id});
        if let Some(p) = params {
            req["params"] = p;
        }
        writeln!(self.writer, "{req}")?;
        let mut line = String::new();
        let n = self.reader.read_line(&mut line)?;
        if n == 0 {
            bail!("agent bridge closed the connection");
        }
        let resp: Value = serde_json::from_str(&line).context("parsing agent response")?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(resp.get("result").cloned().unwrap_or(Value::Null))
        } else {
            let err = resp.get("error");
            let code = err
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("Error");
            let msg = err
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            bail!("{code}: {msg}")
        }
    }
}

fn ping_ok(root: &Path, session: Option<&str>) -> bool {
    match connect(root, session) {
        Ok(mut c) => c.request("ping", None).is_ok(),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------- handles

fn parse_handle(s: &str) -> Result<Value> {
    let (idx, gen) = s
        .split_once(':')
        .ok_or_else(|| anyhow!("invalid handle '{s}' (expected INDEX:GENERATION, e.g. 12:2)"))?;
    let idx: i64 = idx
        .trim()
        .parse()
        .map_err(|_| anyhow!("invalid handle '{s}' (expected INDEX:GENERATION, e.g. 12:2)"))?;
    let gen: i64 = gen
        .trim()
        .parse()
        .map_err(|_| anyhow!("invalid handle '{s}' (expected INDEX:GENERATION, e.g. 12:2)"))?;
    Ok(json!({"index": idx, "generation": gen}))
}

fn fmt_handle_obj(h: &Value) -> String {
    format!(
        "{}:{}",
        h.get("index").and_then(Value::as_i64).unwrap_or(-1),
        h.get("generation").and_then(Value::as_i64).unwrap_or(-1)
    )
}

fn handle_str(node: &Value) -> String {
    match node.get("handle") {
        Some(h) => fmt_handle_obj(h),
        None => "?".to_string(),
    }
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn rect_str(node: &Value) -> String {
    match node.get("rect") {
        Some(r) => format!(
            "@({},{},{}x{})",
            r.get("x").and_then(Value::as_i64).unwrap_or(0),
            r.get("y").and_then(Value::as_i64).unwrap_or(0),
            r.get("w").and_then(Value::as_i64).unwrap_or(0),
            r.get("h").and_then(Value::as_i64).unwrap_or(0)
        ),
        None => String::new(),
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn delta_suffix(r: &Value) -> String {
    if r.get("focus").is_none() && r.get("issues").is_none() {
        return String::new();
    }
    let focus = match r.get("focus") {
        Some(v) if !v.is_null() => format!("#{}", fmt_handle_obj(v)),
        _ => "none".to_string(),
    };
    format!(
        " | focus {}, {} window(s), {} issue(s) ({} errors)",
        focus,
        r.get("windows").and_then(Value::as_i64).unwrap_or(0),
        r.get("issues").and_then(Value::as_i64).unwrap_or(0),
        r.get("errors").and_then(Value::as_i64).unwrap_or(0)
    )
}

fn node_line(node: &Value) -> String {
    node_line_mode(node, false)
}

fn node_line_mode(node: &Value, compact: bool) -> String {
    let role = str_field(node, "role");
    let mut s = if role.is_empty() { "node".to_string() } else { role };
    let name = str_field(node, "name");
    if !name.is_empty() {
        if compact {
            s += &format!(" {:?}", truncate(&name, 32));
        } else {
            s += &format!(" {name:?}");
        }
    }
    if compact {
        s += &format!(" #{}", handle_str(node));
        return s;
    }
    let text = str_field(node, "text");
    if !text.is_empty() && text != name {
        s += &format!(" text={:?}", truncate(&text, 40));
    }
    if let Some(value) = node.get("value").and_then(Value::as_str) {
        s += &format!(" value={:?}", truncate(value, 40));
    }
    if let Some(states) = node.get("states").and_then(Value::as_array) {
        if !states.is_empty() {
            let joined: Vec<String> = states
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            if !joined.is_empty() {
                s += &format!(" [{}]", joined.join(","));
            }
        }
    }
    let rect = rect_str(node);
    if !rect.is_empty() {
        s += &format!(" {rect}");
    }
    s += &format!(" #{}", handle_str(node));
    s
}

#[derive(Debug, Clone)]
enum TreeFilter {
    All,
    Role(String),
    Interactive,
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "button" | "link" | "textbox" | "combobox" | "slider" | "checkbox" | "radio"
    )
}

fn filter_matches(filter: &TreeFilter, node: &Value) -> bool {
    match filter {
        TreeFilter::All => true,
        TreeFilter::Role(r) => &str_field(node, "role") == r,
        TreeFilter::Interactive => is_interactive_role(&str_field(node, "role")),
    }
}

fn subtree_matches(node: &Value, filter: &TreeFilter) -> bool {
    if filter_matches(filter, node) {
        return true;
    }
    match node.get("children").and_then(Value::as_array) {
        Some(kids) => kids.iter().any(|c| subtree_matches(c, filter)),
        None => false,
    }
}

fn print_node_tree(node: &Value, depth: usize, filter: &TreeFilter, compact: bool) {
    if !matches!(filter, TreeFilter::All) && !subtree_matches(node, filter) {
        return;
    }
    println!("{}{}", "  ".repeat(depth), node_line_mode(node, compact));
    if let Some(kids) = node.get("children").and_then(Value::as_array) {
        for kid in kids {
            print_node_tree(kid, depth + 1, filter, compact);
        }
    }
}

fn print_windows_tree(result: &Value, filter: &TreeFilter, compact: bool, json_out: bool) {
    if json_out {
        if let Ok(s) = serde_json::to_string_pretty(result) {
            println!("{s}");
        }
        return;
    }
    if let Some(wins) = result.get("windows").and_then(Value::as_array) {
        for win in wins {
            println!(
                "window {} {:?} {}x{}",
                win.get("id").and_then(Value::as_i64).unwrap_or(-1),
                str_field(win, "title"),
                win.get("width").and_then(Value::as_i64).unwrap_or(0),
                win.get("height").and_then(Value::as_i64).unwrap_or(0)
            );
            match win.get("root") {
                Some(root) if !root.is_null() => print_node_tree(root, 1, filter, compact),
                _ => println!("  (no root)"),
            }
        }
        if result.get("truncated").and_then(Value::as_bool) == Some(true) {
            println!("(truncated)");
        }
    }
}

fn print_result(result: &Value, json_out: bool, human: &dyn Fn(&Value) -> String) {
    if json_out {
        if let Ok(s) = serde_json::to_string_pretty(result) {
            println!("{s}");
        }
    } else {
        println!("{}", human(result));
    }
}

// -------------------------------------------------------------- base64 in

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    fn val(c: u8) -> Result<u8> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => bail!("invalid base64 character"),
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for quad in bytes.chunks(4) {
        if quad.len() < 2 {
            bail!("invalid base64 length");
        }
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &c) in quad.iter().enumerate() {
            if c == b'=' {
                pad += 1;
            } else {
                vals[i] = val(c)?;
            }
        }
        let v = ((vals[0] as u32) << 18) | ((vals[1] as u32) << 12) | ((vals[2] as u32) << 6) | vals[3] as u32;
        out.push((v >> 16) as u8);
        if pad < 2 {
            out.push((v >> 8) as u8);
        }
        if pad < 1 {
            out.push(v as u8);
        }
    }
    Ok(out)
}

fn save_screenshot(result: &Value, out_path: &Path) -> Result<String> {
    let b64 = result
        .get("png_base64")
        .and_then(Value::as_str)
        .context("screenshot result missing png_base64")?;
    let bytes = base64_decode(b64)?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out_path, &bytes)
        .with_context(|| format!("writing {}", out_path.display()))?;
    Ok(format!(
        "wrote {} ({}x{}, {} bytes)",
        out_path.display(),
        result.get("width").and_then(Value::as_i64).unwrap_or(0),
        result.get("height").and_then(Value::as_i64).unwrap_or(0),
        bytes.len()
    ))
}

// ------------------------------------------------------------- start/stop

/// Ensure a bridge is answering: reuse a running one if pingable,
/// otherwise debug-build (fingerprint-fresh) and launch detached.
/// Returns (discovery, already_running).
fn ensure_running(
    root: &Path,
    entry: Option<String>,
    timeout_secs: u64,
    session: Option<&str>,
) -> Result<(Discovery, bool)> {
    if ping_ok(root, session) {
        let (disc, _) = read_discovery(root, session)?;
        return Ok((disc, true));
    }
    clear_discovery(root, session);
    let bin = crate::commands::build::run(
        entry,
        None,
        false,
        None,
        true, // no_upx
        true, // suppress_banner
        None,
        None,
        false,
        false, // debug profile (agent bridge included)
    )?;
    let log_path = root.join(".morph/agent-app.log");
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let log_err = log.try_clone()?;
    let mut cmd = Command::new(&bin);
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);
    if let Some(s) = session {
        cmd.env("MORPH_AGENT_SESSION", s);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0200); // CREATE_NEW_PROCESS_GROUP
    }
    let mut child = cmd.spawn().with_context(|| format!("launching {}", bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
    loop {
        if let Some(status) = child.try_wait()? {
            bail!(
                "app exited during startup ({status}); see {}",
                log_path.display()
            );
        }
        if ping_ok(root, session) {
            let (disc, _) = read_discovery(root, session)?;
            return Ok((disc, false));
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for the agent bridge; see {}",
                log_path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn pid_alive_connect(disc: &Discovery) -> bool {
    TcpStream::connect_timeout(&addr_of(disc), Duration::from_millis(300)).is_ok()
}

fn kill_pid(pid: i64, force: bool) {
    #[cfg(unix)]
    {
        let sig = if force { "-9" } else { "-TERM" };
        let _ = Command::new("kill").args([sig, &pid.to_string()]).status();
    }
    #[cfg(windows)]
    {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string()]);
        if force {
            c.arg("/F");
        }
        let _ = c.status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, force);
    }
}

fn stop_running(root: &Path, session: Option<&str>) -> Result<Option<i64>> {
    let disc = match read_discovery(root, session) {
        Ok((d, _)) => d,
        Err(_) => return Ok(None),
    };
    let pid = disc.pid;
    if !pid_alive_connect(&disc) {
        clear_discovery(root, session);
        return Ok(None);
    }
    kill_pid(pid, false);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if !pid_alive_connect(&disc) {
            clear_discovery(root, session);
            return Ok(Some(pid));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    kill_pid(pid, true);
    std::thread::sleep(Duration::from_millis(300));
    clear_discovery(root, session);
    Ok(Some(pid))
}

// ------------------------------------------------------------------- run

/// Distinct exit codes so scripts/agents never regex-match stderr:
/// 2 BadRequest, 11 StaleElement, 12 NotFound, 13 Timeout,
/// 14 Unauthorized, 15 NotImplemented/UnknownOp, 16 UnsupportedBackend,
/// 17 NotEditable, 18 NotVisible, 21 diagnose error-severity issues,
/// 1 anything else.
fn exit_code_for(msg: &str) -> i32 {
    match msg.split(':').next().unwrap_or("") {
        "BadRequest" => 2,
        "StaleElement" => 11,
        "NotFound" => 12,
        "Timeout" => 13,
        "Unauthorized" => 14,
        "NotImplemented" | "UnknownOp" => 15,
        "UnsupportedBackend" => 16,
        "NotEditable" => 17,
        "NotVisible" => 18,
        _ => 1,
    }
}

pub(crate) fn run(json_out: bool, session: Option<String>, cmd: AgentCmd) -> Result<()> {
    let session = validate_session(session)?;
    match run_inner(json_out, session.as_deref(), cmd) {
        Ok(()) => Ok(()),
        Err(e) => {
            let msg = format!("{e}");
            eprintln!("\n    {} {}\n", "error:".red().bold(), msg);
            std::process::exit(exit_code_for(&msg));
        }
    }
}

fn run_inner(json_out: bool, session: Option<&str>, cmd: AgentCmd) -> Result<()> {
    let root = std::env::current_dir()?;
    match cmd {
        AgentCmd::Start { entry, timeout } => {
            let (disc, already) = ensure_running(&root, entry, timeout, session)?;
            let result = json!({
                "started": !already,
                "already_running": already,
                "port": disc.port,
                "pid": disc.pid,
                "protocol": disc.protocol,
            });
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else if already {
                println!(
                    "agent bridge already running at 127.0.0.1:{} (pid {})",
                    disc.port, disc.pid
                );
            } else {
                println!(
                    "agent bridge listening at 127.0.0.1:{} (pid {})",
                    disc.port, disc.pid
                );
            }
            Ok(())
        }
        AgentCmd::Stop => {
            match stop_running(&root, session)? {
                Some(pid) => {
                    if json_out {
                        println!("{}", json!({"stopped": true, "pid": pid}));
                    } else {
                        println!("stopped agent app (pid {pid})");
                    }
                }
                None => {
                    if json_out {
                        println!("{}", json!({"stopped": false}));
                    } else {
                        println!("no agent app is running");
                    }
                }
            }
            Ok(())
        }
        AgentCmd::Status => {
            let mut client = connect(&root, session)?;
            let result = client.request("status", None)?;
            print_result(&result, json_out, &|r| {
                let b = |k: &str| {
                    if r.get(k).and_then(Value::as_bool) == Some(true) {
                        "yes"
                    } else {
                        "no"
                    }
                };
                let pend = r.get("pending");
                let pf = |k: &str| {
                    pend.and_then(|p| p.get(k))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                };
                format!(
                    "bridge 127.0.0.1:{} pid={} protocol={}\nidle: {} (effects={}, tasks={}, microtasks={}, animationFrames={}, render={})\nwindows: {}\nuptime: {}ms",
                    r.get("port").and_then(Value::as_i64).unwrap_or(0),
                    r.get("pid").and_then(Value::as_i64).unwrap_or(0),
                    r.get("protocol").and_then(Value::as_i64).unwrap_or(0),
                    b("idle"),
                    pf("effects"),
                    pf("tasks"),
                    pf("microtasks"),
                    pf("animationFrames"),
                    pf("render"),
                    r.get("windows")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_i64)
                                .map(|n| n.to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default(),
                    r.get("uptime_ms").and_then(Value::as_i64).unwrap_or(0)
                )
            });
            Ok(())
        }
        AgentCmd::Tree {
            max_depth,
            role,
            window,
            interactive_only,
            compact,
        } => {
            let mut params = json!({});
            if let Some(d) = max_depth {
                params["max_depth"] = json!(d);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let filter = if interactive_only {
                TreeFilter::Interactive
            } else if let Some(r) = role {
                TreeFilter::Role(r)
            } else {
                TreeFilter::All
            };
            let mut client = connect(&root, session)?;
            let result = client.request("get_tree", Some(params))?;
            print_windows_tree(&result, &filter, compact, json_out);
            Ok(())
        }
        AgentCmd::Find {
            role,
            name,
            text,
            state,
            window,
        } => {
            let mut params = json!({});
            if let Some(v) = role {
                params["role"] = json!(v);
            }
            if let Some(v) = name {
                params["name"] = json!(v);
            }
            if let Some(v) = text {
                params["text"] = json!(v);
            }
            if let Some(v) = state {
                params["state"] = json!(v);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("find", Some(params))?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else if let Some(matches) = result.get("matches").and_then(Value::as_array) {
                for m in matches {
                    println!("{}", node_line(m));
                }
                println!("{} match(es)", result.get("count").and_then(Value::as_i64).unwrap_or(0));
            }
            Ok(())
        }
        AgentCmd::Describe {
            handle,
            max_depth,
            window,
        } => {
            let mut params = json!({"handle": parse_handle(&handle)?});
            if let Some(d) = max_depth {
                params["max_depth"] = json!(d);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("describe", Some(params))?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                print_node_tree(&result, 0, &TreeFilter::All, false);
            }
            Ok(())
        }
        AgentCmd::Click {
            handle,
            button,
            dblclick,
            mods,
            window,
        } => {
            let mut params = json!({"handle": parse_handle(&handle)?});
            if let Some(b) = button {
                params["button"] = json!(b);
            }
            if dblclick {
                params["dblclick"] = json!(true);
            }
            if let Some(m) = mods {
                params["mods"] = json!(m);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("click", Some(params))?;
            print_result(&result, json_out, &|r| {
                format!(
                    "clicked #{} ({}) status={}{}",
                    fmt_handle_obj(r.get("clicked").unwrap_or(&Value::Null)),
                    str_field(r, "button"),
                    str_field(r, "status"),
                    delta_suffix(r)
                )
            });
            Ok(())
        }
        AgentCmd::Hover { handle, window } => {
            let mut params = json!({"handle": parse_handle(&handle)?});
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("hover", Some(params))?;
            print_result(&result, json_out, &|r| {
                format!(
                    "hovering #{}",
                    fmt_handle_obj(r.get("hovered").unwrap_or(&Value::Null))
                )
            });
            Ok(())
        }
        AgentCmd::Type {
            handle,
            text,
            clear,
            submit,
            mods,
            window,
        } => {
            let mut params = json!({"handle": parse_handle(&handle)?, "text": text});
            if clear {
                params["clear"] = json!(true);
            }
            if submit {
                params["submit"] = json!(true);
            }
            if let Some(m) = mods {
                params["mods"] = json!(m);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("type", Some(params))?;
            print_result(&result, json_out, &|r| {
                format!(
                    "typed {} char(s) status={}{}",
                    r.get("typed").and_then(Value::as_i64).unwrap_or(0),
                    str_field(r, "status"),
                    delta_suffix(r)
                )
            });
            Ok(())
        }
        AgentCmd::Scroll {
            handle,
            dx,
            dy,
            mods,
            window,
        } => {
            let mut params = json!({"handle": parse_handle(&handle)?});
            if let Some(v) = dx {
                params["dx"] = json!(v);
            }
            if let Some(v) = dy {
                params["dy"] = json!(v);
            }
            if let Some(m) = mods {
                params["mods"] = json!(m);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("scroll", Some(params))?;
            print_result(&result, json_out, &|r| {
                let s = r.get("scrolled");
                format!(
                    "scrolled dx={} dy={} status={}{}",
                    s.and_then(|x| x.get("dx")).and_then(Value::as_f64).unwrap_or(0.0),
                    s.and_then(|x| x.get("dy")).and_then(Value::as_f64).unwrap_or(0.0),
                    str_field(r, "status"),
                    delta_suffix(r)
                )
            });
            Ok(())
        }
        AgentCmd::Drag {
            from,
            to,
            steps,
            dx,
            dy,
            mods,
            window,
        } => {
            let mut params = json!({"from": parse_handle(&from)?, "steps": steps});
            if to.is_some() && dx.is_none() && dy.is_none() {
                params["to"] = parse_handle(to.as_deref().unwrap())?;
            } else if to.is_none() && (dx.is_some() || dy.is_some()) {
                params["handle"] = params["from"].clone();
                params.as_object_mut().unwrap().remove("from");
                if let Some(v) = dx {
                    params["dx"] = json!(v);
                }
                if let Some(v) = dy {
                    params["dy"] = json!(v);
                }
            } else if to.is_some() {
                bail!("drag takes either a target handle or --dx/--dy offsets, not both")
            } else {
                bail!("drag requires a target handle or --dx/--dy offsets")
            }
            if let Some(m) = mods {
                params["mods"] = json!(m);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("drag", Some(params))?;
            print_result(&result, json_out, &|r| {
                let target = r
                    .get("to")
                    .map(|t| format!("#{}", fmt_handle_obj(t)))
                    .unwrap_or_else(|| {
                        format!(
                            "by ({},{})",
                            r.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
                            r.get("dy").and_then(Value::as_f64).unwrap_or(0.0)
                        )
                    });
                format!(
                    "dragged #{} -> {} in {} step(s) status={}{}",
                    fmt_handle_obj(r.get("from").unwrap_or(&Value::Null)),
                    target,
                    r.get("steps").and_then(Value::as_i64).unwrap_or(0),
                    str_field(r, "status"),
                    delta_suffix(r)
                )
            });
            Ok(())
        }
        AgentCmd::Key { key, window } => {
            let mut params = json!({"key": key});
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("key", Some(params))?;
            print_result(&result, json_out, &|r| {
                format!(
                    "key {} status={}{}",
                    str_field(r, "key"),
                    str_field(r, "status"),
                    delta_suffix(r)
                )
            });
            Ok(())
        }
        AgentCmd::Resize { w, h, window } => {
            let mut params = json!({"w": w, "h": h});
            if let Some(win) = window {
                params["window"] = json!(win);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("resize", Some(params))?;
            print_result(&result, json_out, &|r| {
                format!(
                    "window {} now {}x{} (requested {}x{})",
                    r.get("window").and_then(Value::as_i64).unwrap_or(-1),
                    r.get("width").and_then(Value::as_i64).unwrap_or(0),
                    r.get("height").and_then(Value::as_i64).unwrap_or(0),
                    r.get("requested")
                        .and_then(|q| q.get("w"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    r.get("requested")
                        .and_then(|q| q.get("h"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                )
            });
            Ok(())
        }
        AgentCmd::WaitFor {
            role,
            name,
            text,
            state,
            window,
            gone,
            timeout_ms,
        } => {
            let mut params = json!({});
            if let Some(v) = role {
                params["role"] = json!(v);
            }
            if let Some(v) = name {
                params["name"] = json!(v);
            }
            if let Some(v) = text {
                params["text"] = json!(v);
            }
            if let Some(v) = state {
                params["state"] = json!(v);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            if gone {
                params["gone"] = json!(true);
            }
            if let Some(t) = timeout_ms {
                params["timeout_ms"] = json!(t);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("wait_for", Some(params))?;
            print_result(&result, json_out, &|r| {
                let matched = match r.get("matched") {
                    Some(v) if !v.is_null() => format!("#{}", fmt_handle_obj(v)),
                    _ => "none".to_string(),
                };
                format!(
                    "matched {} ({} match(es), waited {}ms)",
                    matched,
                    r.get("count").and_then(Value::as_i64).unwrap_or(0),
                    r.get("waited_ms").and_then(Value::as_i64).unwrap_or(0)
                )
            });
            Ok(())
        }
        AgentCmd::Screenshot {
            handle,
            output,
            padding,
            highlight,
            window,
        } => {
            let (op_name, mut params) = match &handle {
                Some(h) => ("screenshot_element", json!({"handle": parse_handle(h)?})),
                None => ("screenshot_region", json!({})),
            };
            if let Some(p) = padding {
                params["padding"] = json!(p);
            }
            if highlight {
                params["highlight"] = json!(true);
            }
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request(op_name, Some(params))?;
            let out_path = output.unwrap_or_else(|| root.join(".morph/agent-screenshot.png"));
            let msg = save_screenshot(&result, &out_path)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        AgentCmd::ScreenshotRegion {
            x,
            y,
            w,
            h,
            output,
            window,
            padding,
            highlight,
        } => {
            let mut params = json!({"x": x, "y": y, "w": w, "h": h});
            if let Some(win) = window {
                params["window"] = json!(win);
            }
            if let Some(p) = padding {
                params["padding"] = json!(p);
            }
            if highlight {
                params["highlight"] = json!(true);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("screenshot_region", Some(params))?;
            let out_path = output.unwrap_or_else(|| root.join(".morph/agent-screenshot.png"));
            let msg = save_screenshot(&result, &out_path)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        AgentCmd::Highlight { handle, output } => {
            let hv = parse_handle(&handle)?;
            let mut client = connect(&root, session)?;
            if let Some(out_path) = output {
                let result = client.request(
                    "screenshot_element",
                    Some(json!({"handle": hv, "highlight": true})),
                )?;
                let msg = save_screenshot(&result, &out_path)?;
                if json_out {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    println!("{msg}");
                }
            } else {
                let result = client.request("highlight_bounds", Some(json!({"handle": hv})))?;
                print_result(&result, json_out, &|r| {
                    format!("{} window={}", rect_str(r), r.get("window").and_then(Value::as_i64).unwrap_or(-1))
                });
            }
            Ok(())
        }
        AgentCmd::Diagnose { window } => {
            let mut params = json!({});
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("diagnose", Some(params))?;
            print_diagnose(&result, json_out);
            exit_if_error_issues(&result);
            Ok(())
        }
        AgentCmd::Audit { window } => {
            let mut params = json!({});
            if let Some(w) = window {
                params["window"] = json!(w);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("audit", Some(params))?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                print_issues(&result);
                let cov = result.get("coverage");
                println!(
                    "coverage: {} node(s), {} interactive, {} labeled, {} window(s); ready: {}",
                    cov.and_then(|c| c.get("nodes")).and_then(Value::as_i64).unwrap_or(0),
                    cov.and_then(|c| c.get("interactive")).and_then(Value::as_i64).unwrap_or(0),
                    cov.and_then(|c| c.get("labeledInteractive")).and_then(Value::as_i64).unwrap_or(0),
                    cov.and_then(|c| c.get("windows")).and_then(Value::as_i64).unwrap_or(0),
                    if result.get("ready").and_then(Value::as_bool) == Some(true) {
                        "yes"
                    } else {
                        "no"
                    }
                );
            }
            exit_if_error_issues(&result);
            Ok(())
        }
        AgentCmd::WaitIdle { timeout_ms } => {
            let mut params = json!({});
            if let Some(t) = timeout_ms {
                params["timeout_ms"] = json!(t);
            }
            let mut client = connect(&root, session)?;
            let result = client.request("wait_idle", Some(params))?;
            print_result(&result, json_out, &|r| {
                let idle = r.get("idle").and_then(Value::as_bool) == Some(true);
                format!("idle: {}", if idle { "yes" } else { "no" })
            });
            Ok(())
        }
        AgentCmd::Batch { file } => {
            let text = if file.as_os_str() == "-" {
                let mut buf = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
                    .context("reading batch ops from stdin")?;
                buf
            } else {
                std::fs::read_to_string(&file)
                    .with_context(|| format!("reading {}", file.display()))?
            };
            let parsed: Value = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", file.display()))?;
            let params = if parsed.is_array() {
                json!({"ops": parsed})
            } else {
                parsed
            };
            let mut client = connect(&root, session)?;
            let result = client.request("batch", Some(params))?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else if let Some(results) = result.get("results").and_then(Value::as_array) {
                for (i, r) in results.iter().enumerate() {
                    if r.get("ok").and_then(Value::as_bool) == Some(true) {
                        println!("[{i}] ok");
                    } else if let Some(err) = r.get("error") {
                        println!(
                            "[{i}] error {}: {}",
                            err.get("code").and_then(Value::as_str).unwrap_or("Error"),
                            err.get("message").and_then(Value::as_str).unwrap_or("")
                        );
                    }
                }
                println!(
                    "batch: {}/{} completed",
                    result.get("completed").and_then(Value::as_i64).unwrap_or(0),
                    result.get("total").and_then(Value::as_i64).unwrap_or(0)
                );
            }
            if let Some(err) = result.get("error") {
                if !err.is_null() {
                    bail!(
                        "batch stopped at op {}: {}: {}",
                        err.get("index").and_then(Value::as_i64).unwrap_or(-1),
                        err.get("code").and_then(Value::as_str).unwrap_or("Error"),
                        err.get("message").and_then(Value::as_str).unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        AgentCmd::Mcp { http } => run_mcp(&root, session, http),
    }
}

fn print_issues(result: &Value) {
    if let Some(issues) = result.get("issues").and_then(Value::as_array) {
        for issue in issues {
            let related = issue
                .get("related")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let suffix = if related > 0 {
                format!(" (+{related} related)")
            } else {
                String::new()
            };
            println!(
                "[{}] {}: {}{}",
                str_field(issue, "severity"),
                str_field(issue, "code"),
                str_field(issue, "message"),
                suffix
            );
        }
        println!(
            "{} issue(s){}",
            result.get("count").and_then(Value::as_i64).unwrap_or(0),
            if result.get("truncated").and_then(Value::as_bool) == Some(true) {
                " (truncated)"
            } else {
                ""
            }
        );
    }
}

/// Diagnose/audit exit-code contract: error-severity issues fail the
/// command with exit 21 (after printing); warnings alone pass.
fn exit_if_error_issues(result: &Value) {
    let has_error = result
        .get("issues")
        .and_then(Value::as_array)
        .map(|issues| {
            issues
                .iter()
                .any(|i| str_field(i, "severity") == "error")
        })
        .unwrap_or(false);
    if has_error {
        std::process::exit(21);
    }
}

fn print_diagnose(result: &Value, json_out: bool) {
    if json_out {
        if let Ok(s) = serde_json::to_string_pretty(result) {
            println!("{s}");
        }
    } else {
        print_issues(result);
    }
}

// ---------------------------------------------------------------- inspect

pub(crate) fn inspect(
    entry: Option<String>,
    screenshot: Option<PathBuf>,
    max_depth: Option<i64>,
    session: Option<&str>,
) -> Result<()> {
    let root = std::env::current_dir()?;
    let (disc, _) = ensure_running(&root, entry, 30, session)?;
    let mut client = connect(&root, session)?;
    let result = client.request(
        "get_tree",
        Some(json!({"max_depth": max_depth.unwrap_or(4)})),
    )?;
    println!("inspecting 127.0.0.1:{} (pid {})", disc.port, disc.pid);
    if let Some(wins) = result.get("windows").and_then(Value::as_array) {
        for win in wins.iter().take(1) {
            println!(
                "window {} {:?} {}x{}",
                win.get("id").and_then(Value::as_i64).unwrap_or(-1),
                str_field(win, "title"),
                win.get("width").and_then(Value::as_i64).unwrap_or(0),
                win.get("height").and_then(Value::as_i64).unwrap_or(0)
            );
            if let Some(r) = win.get("root") {
                if !r.is_null() {
                    print_node_tree(r, 1, &TreeFilter::All, false);
                }
            }
        }
        if let Some(path) = screenshot {
            if let Some(win) = wins.first() {
                let (w, h) = (
                    win.get("width").and_then(Value::as_i64).unwrap_or(0),
                    win.get("height").and_then(Value::as_i64).unwrap_or(0),
                );
                let shot = client.request(
                    "screenshot_region",
                    Some(json!({"x": 0, "y": 0, "w": w, "h": h})),
                )?;
                println!("{}", save_screenshot(&shot, &path)?);
            }
        }
    }
    Ok(())
}

// --------------------------------------------------------------------- MCP
// Stateless MCP per spec 2026-07-28: no initialize handshake or session
// id; every request carries protocol version + client identity in
// _meta. server/discover is implemented (MUST per spec), legacy
// `initialize` is answered for older clients, results carry
// resultType, discover/list results carry ttlMs/cacheScope. Stdio is
// newline-delimited JSON-RPC; HTTP is single-POST request/response on
// loopback only, rejecting non-localhost Origin (403) and requiring
// the discovery token as a Bearer credential — the bridge itself
// stays dormant in release builds regardless of this adapter.

const MCP_SUPPORTED: [&str; 1] = ["2026-07-28"];

fn mcp_server_info() -> Value {
    json!({"name": "morph-agent", "version": env!("CARGO_PKG_VERSION")})
}

fn mcp_result_meta() -> Value {
    json!({"io.modelcontextprotocol/serverInfo": mcp_server_info()})
}

fn rpc_error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut err = json!({"code": code, "message": message});
    if let Some(d) = data {
        err["data"] = d;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": err})
}

fn mcp_tools() -> Vec<Value> {
    let handle = json!({"type": ["object", "string"], "description": "Element handle {index, generation} or \"INDEX:GENERATION\""});
    let obj = |props: Value, required: &[&str]| {
        json!({"type": "object", "properties": props, "required": required, "additionalProperties": true})
    };
    let tool = |name: &str, desc: &str, schema: Value| json!({"name": name, "description": desc, "inputSchema": schema});
    vec![
        tool("morph_status", "Bridge + app readiness (idle, pending queues, windows, uptime)", obj(json!({}), &[])),
        tool("morph_tree", "Semantic UI tree with generational handles", obj(json!({
            "max_depth": {"type": "integer"}, "window": {"type": "integer"}, "prune": {"type": "boolean"} }), &[])),
        tool("morph_find", "Find elements by role/name/text/state", obj(json!({
            "role": {"type": "string"}, "name": {"type": "string"}, "text": {"type": "string"},
            "state": {"type": "string"}, "window": {"type": "integer"} }), &[])),
        tool("morph_describe", "Describe one element by handle", obj(json!({
            "handle": handle.clone(), "window": {"type": "integer"} }), &["handle"])),
        tool("morph_click", "Click an element through real dispatch", obj(json!({
            "handle": handle.clone(), "button": {"type": "string", "enum": ["left", "right", "middle"]},
            "dblclick": {"type": "boolean"}, "mods": {"type": ["string", "array"]},
            "window": {"type": "integer"} }), &["handle"])),
        tool("morph_hover", "Hover an element", obj(json!({
            "handle": handle.clone(), "window": {"type": "integer"} }), &["handle"])),
        tool("morph_type", "Type text into a text input element", obj(json!({
            "handle": handle.clone(), "text": {"type": "string"}, "clear": {"type": "boolean"},
            "submit": {"type": "boolean"}, "mods": {"type": ["string", "array"]},
            "window": {"type": "integer"} }), &["handle", "text"])),
        tool("morph_scroll", "Wheel-scroll an element (deltas in wheel units)", obj(json!({
            "handle": handle.clone(), "dx": {"type": "number"}, "dy": {"type": "number"},
            "mods": {"type": ["string", "array"]}, "window": {"type": "integer"} }), &["handle"])),
        tool("morph_drag", "Drag between handles, or by pixel offset (handle+dx/dy) for sliders/splitters", obj(json!({
            "from": handle.clone(), "to": handle.clone(), "handle": handle.clone(),
            "dx": {"type": "number"}, "dy": {"type": "number"}, "steps": {"type": "integer"},
            "mods": {"type": ["string", "array"]}, "window": {"type": "integer"} }), &[])),
        tool("morph_key", "Send a keystroke such as Enter, Escape, Tab, Ctrl+S", obj(json!({
            "key": {"type": "string"}, "window": {"type": "integer"} }), &["key"])),
        tool("morph_resize", "Resize a window (logical pixels)", obj(json!({
            "w": {"type": "integer"}, "h": {"type": "integer"}, "window": {"type": "integer"} }), &["w", "h"])),
        tool("morph_wait_idle", "Settle synchronously-runnable UI work and report idle state", obj(json!({
            "timeout_ms": {"type": "integer"} }), &[])),
        tool("morph_wait_for", "Wait until an element matching role/name/text/state exists (or is gone)", obj(json!({
            "role": {"type": "string"}, "name": {"type": "string"}, "text": {"type": "string"},
            "state": {"type": "string"}, "window": {"type": "integer"}, "gone": {"type": "boolean"},
            "timeout_ms": {"type": "integer"} }), &[])),
        tool("morph_screenshot_element", "Capture an element as a PNG image", obj(json!({
            "handle": handle.clone(), "padding": {"type": "integer"}, "highlight": {"type": "boolean"},
            "window": {"type": "integer"} }), &["handle"])),
        tool("morph_screenshot_region", "Capture a window region as a PNG image (defaults: full window)", obj(json!({
            "x": {"type": "integer"}, "y": {"type": "integer"}, "w": {"type": "integer"}, "h": {"type": "integer"},
            "window": {"type": "integer"}, "padding": {"type": "integer"}, "highlight": {"type": "boolean"} }), &[])),
        tool("morph_highlight_bounds", "Element bounds in window coords (capture:true returns a highlighted PNG)", obj(json!({
            "handle": handle.clone(), "capture": {"type": "boolean"}, "window": {"type": "integer"} }), &["handle"])),
        tool("morph_diagnose", "Report tree issues: missing labels, overlaps, duplicate ids, zero-size containers, clipped text", obj(json!({
            "window": {"type": "integer"} }), &[])),
        tool("morph_audit", "Diagnose plus summary counts, label coverage, and readiness", obj(json!({
            "window": {"type": "integer"} }), &[])),
        tool("morph_batch", "Run ops sequentially through the bridge batch op ({\"ops\":[{\"op\":..,\"params\":..}]}); stops at first failure", obj(json!({
            "ops": {"type": "array"} }), &["ops"])),
    ]
}

fn mcp_tool_call(root: &Path, session: Option<&str>, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let (op, is_image) = match name {
        "morph_status" => ("status", false),
        "morph_tree" => ("get_tree", false),
        "morph_find" => ("find", false),
        "morph_describe" => ("describe", false),
        "morph_click" => ("click", false),
        "morph_hover" => ("hover", false),
        "morph_type" => ("type", false),
        "morph_scroll" => ("scroll", false),
        "morph_drag" => ("drag", false),
        "morph_key" => ("key", false),
        "morph_resize" => ("resize", false),
        "morph_wait_idle" => ("wait_idle", false),
        "morph_wait_for" => ("wait_for", false),
        "morph_screenshot_element" => ("screenshot_element", true),
        "morph_screenshot_region" => ("screenshot_region", true),
        "morph_highlight_bounds" => ("highlight_bounds", true),
        "morph_diagnose" => ("diagnose", false),
        "morph_audit" => ("audit", false),
        "morph_batch" => ("batch", false),
        _ => {
            return json!({
                "resultType": "complete", "isError": true,
                "content": [{"type": "text", "text": format!("unknown tool '{name}'")}],
                "_meta": mcp_result_meta(),
            })
        }
    };
    let outcome = connect(root, session).and_then(|mut c| c.request(op, Some(args)));
    match outcome {
        Ok(result) => {
            let png = result.get("png_base64").and_then(Value::as_str).map(str::to_string);
            if is_image {
                if let Some(png_b64) = png {
                    let mut structured = result.clone();
                    if let Some(o) = structured.as_object_mut() {
                        o.remove("png_base64");
                    }
                    return json!({
                        "resultType": "complete", "isError": false,
                        "content": [
                            {"type": "image", "data": png_b64, "mimeType": "image/png"},
                            {"type": "text", "text": serde_json::to_string(&structured).unwrap_or_default()},
                        ],
                        "structuredContent": structured,
                        "_meta": mcp_result_meta(),
                    });
                }
            }
            json!({
                "resultType": "complete", "isError": false,
                "content": [{"type": "text", "text": serde_json::to_string(&result).unwrap_or_default()}],
                "structuredContent": result,
                "_meta": mcp_result_meta(),
            })
        }
        Err(e) => json!({
            "resultType": "complete", "isError": true,
            "content": [{"type": "text", "text": format!("{e}")}],
            "_meta": mcp_result_meta(),
        }),
    }
}

fn mcp_handle(root: &Path, session: Option<&str>, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let meta = params.get("_meta").cloned().unwrap_or(Value::Null);
    let version = meta
        .get("io.modelcontextprotocol/protocolVersion")
        .and_then(Value::as_str)
        .map(str::to_string);

    // Version gate (2026-07-28 stateless rules; legacy allowed only for
    // initialize/discover probe paths).
    if let Some(v) = &version {
        if v != MCP_SUPPORTED[0] {
            return id.map(|id| {
                rpc_error(
                    id,
                    -32022,
                    "unsupported protocol version",
                    Some(json!({"supported": MCP_SUPPORTED, "requested": v})),
                )
            });
        }
        if method != "server/discover"
            && (meta.get("io.modelcontextprotocol/clientInfo").is_none()
                || meta.get("io.modelcontextprotocol/clientCapabilities").is_none())
        {
            return id.map(|id| {
                rpc_error(
                    id,
                    -32602,
                    "missing required _meta fields (protocolVersion, clientInfo, clientCapabilities)",
                    None,
                )
            });
        }
    } else if !matches!(method.as_str(), "initialize" | "server/discover")
        && !method.starts_with("notifications/")
    {
        return id.map(|id| {
            rpc_error(
                id,
                -32602,
                "missing io.modelcontextprotocol/protocolVersion in _meta",
                None,
            )
        });
    }

    if id.is_none() {
        return None; // notification: no response
    }
    let id = id.unwrap();
    let ok = |mut result: Value| {
        if result.get("resultType").is_none() && version.as_deref() == Some("2026-07-28") {
            result["resultType"] = json!("complete");
        }
        result["_meta"] = mcp_result_meta();
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    };
    match method.as_str() {
        "server/discover" => Some(ok(json!({
            "supportedVersions": MCP_SUPPORTED,
            "capabilities": {"tools": {"listChanged": false}},
            "instructions": "Drive the running Morph app semantically: find elements, act by generational handle, screenshot crops, diagnose issues. Handles go stale across re-renders — re-find instead of retrying.",
            "ttlMs": 0,
            "cacheScope": "private",
        }))),
        "initialize" => {
            // Legacy handshake (pre-2026 clients): answer per 2025-06-18
            // shape, echoing a supported requested version when offered.
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let chosen = if ["2025-06-18", "2025-11-25"].contains(&requested) {
                requested.to_string()
            } else {
                "2025-06-18".to_string()
            };
            Some(json!({
                "jsonrpc": "2.0", "id": id,
                "result": {
                    "protocolVersion": chosen,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": mcp_server_info(),
                    "instructions": "Drive the running Morph app semantically by generational handle.",
                }
            }))
        }
        "tools/list" => Some(ok(json!({
            "tools": mcp_tools(),
            "ttlMs": 0,
            "cacheScope": "private",
        }))),
        "tools/call" => Some(ok(mcp_tool_call(root, session, &params))),
        "ping" if version.is_none() => Some(ok(json!({}))),
        _ => Some(rpc_error(id, -32601, "method not found", None)),
    }
}

fn run_mcp(root: &Path, session: Option<&str>, http: Option<String>) -> Result<()> {
    match http {
        Some(addr) => run_mcp_http(root, session, &addr),
        None => {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            let mut out = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let req: Value = match serde_json::from_str(&line) {
                    Ok(v) => v,
                    Err(_) => {
                        writeln!(out, "{}", rpc_error(Value::Null, -32700, "parse error", None))?;
                        out.flush()?;
                        continue;
                    }
                };
                if let Some(resp) = mcp_handle(root, session, &req) {
                    writeln!(out, "{resp}")?;
                    out.flush()?;
                }
            }
            Ok(())
        }
    }
}

fn run_mcp_http(root: &Path, session: Option<&str>, bind: &str) -> Result<()> {
    use std::io::{BufReader, Read};
    let addr: SocketAddr = bind
        .parse()
        .with_context(|| format!("invalid --http address '{bind}' (expected HOST:PORT)"))?;
    if !addr.ip().is_loopback() {
        bail!("--http must bind a loopback address (127.0.0.1 or ::1), got {addr}");
    }
    let listener = std::net::TcpListener::bind(addr)?;
    eprintln!("[morph-agent-mcp] http://{addr}/mcp (loopback only, Bearer token required)");
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let root = root.to_path_buf();
        let session = session.map(str::to_string);
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut reader = BufReader::new(stream);
            let mut writer = match reader.get_ref().try_clone() {
                Ok(w) => w,
                Err(_) => return,
            };
            let respond = |status: u16, status_text: &str, body: &str, writer: &mut TcpStream| {
                let resp = format!(
                    "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = writer.write_all(resp.as_bytes());
            };
            // Request line + headers (bounded).
            let mut head = String::new();
            {
                let mut buf = [0u8; 1];
                while head.len() < 65536 {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {
                            head.push(buf[0] as char);
                            if head.ends_with("\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
            }
            let mut lines = head.lines();
            let request_line = lines.next().unwrap_or("");
            let mut parts = request_line.split_whitespace();
            let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let mut headers: Vec<(String, String)> = Vec::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                }
            }
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            let path_only = path.split('?').next().unwrap_or(path);
            if path_only != "/mcp" {
                respond(404, "Not Found", "{\"error\":\"not found\"}", &mut writer);
                return;
            }
            if method != "POST" {
                respond(405, "Method Not Allowed", "{\"error\":\"method not allowed\"}", &mut writer);
                return;
            }
            // Origin gate: browsers must come from a local origin.
            if let Some(origin) = header("origin") {
                let host = origin
                    .split("://")
                    .nth(1)
                    .unwrap_or("")
                    .split('/')
                    .next()
                    .unwrap_or("");
                let host = host.strip_prefix('[').and_then(|h| h.split(']').next()).unwrap_or(host);
                let host = host.split(':').next().unwrap_or(host);
                if !matches!(host, "localhost" | "127.0.0.1" | "::1") {
                    respond(403, "Forbidden", "{\"error\":\"forbidden origin\"}", &mut writer);
                    return;
                }
            }
            // Bearer token gate (discovery token on disk).
            let expected = read_discovery(&root, session.as_deref())
                .map(|(_, t)| t)
                .unwrap_or_default();
            let authorized = header("authorization")
                .map(|a| a == format!("Bearer {expected}") && !expected.is_empty())
                .unwrap_or(false);
            if !authorized {
                respond(401, "Unauthorized", "{\"error\":\"unauthorized\"}", &mut writer);
                return;
            }
            let len: usize = header("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if len > 4 * 1024 * 1024 {
                respond(413, "Payload Too Large", "{\"error\":\"request too large\"}", &mut writer);
                return;
            }
            let mut body = vec![0u8; len];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let req: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    let r = rpc_error(Value::Null, -32700, "parse error", None);
                    respond(200, "OK", &r.to_string(), &mut writer);
                    return;
                }
            };
            match mcp_handle(&root, session.as_deref(), &req) {
                None => {
                    let _ = writer.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
                Some(resp) => {
                    let is_version_err = resp
                        .get("error")
                        .and_then(|e| e.get("code"))
                        .and_then(Value::as_i64)
                        == Some(-32022);
                    let text = if is_version_err { "Bad Request" } else { "OK" };
                    let status = if is_version_err { 400 } else { 200 };
                    respond(status, text, &resp.to_string(), &mut writer);
                }
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_handle_forms() {
        assert_eq!(
            parse_handle("12:2").unwrap(),
            json!({"index": 12, "generation": 2})
        );
        assert_eq!(
            parse_handle("0:1").unwrap(),
            json!({"index": 0, "generation": 1})
        );
        assert!(parse_handle("12").is_err());
        assert!(parse_handle("a:b").is_err());
        assert!(parse_handle(":2").is_err());
        assert!(parse_handle("1:2:3").is_err());
    }

    #[test]
    fn base64_roundtrip_vectors() {
        assert_eq!(base64_decode("").unwrap(), Vec::<u8>::new());
        assert_eq!(base64_decode("Zg==").unwrap(), b"f");
        assert_eq!(base64_decode("Zm8=").unwrap(), b"fo");
        assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
        assert_eq!(base64_decode("Zm9vYg==").unwrap(), b"foob");
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
        assert!(base64_decode("Zm9v!mFy").is_err());
    }

    #[test]
    fn discovery_parses_fields() {
        let d = parse_discovery(r#"{"port": 51234, "pid": 4242, "protocol": 1}"#).unwrap();
        assert_eq!(d.port, 51234);
        assert_eq!(d.pid, 4242);
        assert_eq!(d.protocol, 1);
        assert!(parse_discovery("{}").is_err());
    }

    #[test]
    fn node_line_includes_handle_and_rect() {
        let node = json!({
            "handle": {"index": 3, "generation": 2},
            "role": "button",
            "name": "Save",
            "rect": {"x": 10, "y": 20, "w": 80, "h": 30},
            "states": ["focused"]
        });
        let line = node_line(&node);
        assert!(line.contains("button"), "{line}");
        assert!(line.contains("\"Save\""), "{line}");
        assert!(line.contains("@(10,20,80x30)"), "{line}");
        assert!(line.contains("#3:2"), "{line}");
        assert!(line.contains("[focused]"), "{line}");
    }
}
