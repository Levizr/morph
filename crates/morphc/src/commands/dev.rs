use anyhow::{Context, Result};
use colored::Colorize;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use morph_parser::{resolve_graph, ModuleGraph};

/// Watched extensions: strict Morph/TS sources plus markup/style assets.
/// JS-family files are intentionally excluded.
const WATCH_EXTS: &[&str] = &["mx", "ts", "tsx", "html", "css", "svg"];
/// Trailing-edge debounce: fire once the editor goes quiet this long.
const DEBOUNCE: Duration = Duration::from_millis(300);
/// Settle wait: file content hash stable across polls (mirrors `_wait_settle`).
const SETTLE_TIMEOUT: Duration = Duration::from_secs(2);
const SETTLE_POLL: Duration = Duration::from_millis(50);
/// How long to wait for the runtime's socket announcement / connection.
const IPC_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn run(entry: Option<String>) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let config_path = cwd.join("morph.config.json");

    if !config_path.exists() {
        anyhow::bail!("morph.config.json not found. Run `morph new` first.");
    }

    let config = morph_config::MorphConfig::from_file(&config_path)?;
    crate::lint_config::validate(&config.lint)?;
    let entry_file = entry.unwrap_or_else(|| config.entry.clone());

    crate::logger::log_banner(&format!("Morph Dev — {}", config.name));

    crate::logger::log_step("Verifying runtime");
    let runtime_dir = crate::commands::install::ensure_runtime(&cwd)?;
    crate::logger::log_success(&format!(
        "Runtime {} v{}",
        config.runtime.runtime_type.cyan(),
        config.runtime.version.dimmed()
    ));

    // Morph only supports strict .ts/.tsx/.mx entries — hard error otherwise.
    morph_config::validate_entry_ext(&cwd.join(&entry_file)).map_err(|msg| anyhow::anyhow!(msg))?;

    crate::logger::log_step("Configuration");
    crate::logger::log_key("Entry", &entry_file);
    crate::logger::log_key(
        "Runtime",
        &format!("{} v{}", config.runtime.runtime_type, config.runtime.version),
    );
    crate::logger::log_key("IPC", &format!("TCP {}", morph_build::platform::dev_ipc_addr()));

    let type_mode: morpher::TypeMode =
        config.type_mode.parse().map_err(|e: String| anyhow::anyhow!(e))?;

    let layout = crate::layout::ProjectLayout::new(cwd.clone());
    layout.ensure_skeleton().map_err(|e| {
        anyhow::anyhow!("creating project layout in {}: {e}", layout.morph_dir().display())
    })?;
    let dev_dir = runtime_dir.join("dev");
    let dev_build_dir = layout.build_dir("debug").join("devrt");
    let binary = morph_build::devrt::binary_path(&layout.bin_dir("debug"));

    crate::logger::log_step("Building dev runtime");
    let cmake_bin = morph_build::devrt::resolve_cmake(&config.build.cmake);
    let started = Instant::now();
    match morph_build::devrt::ensure_built(
        &cmake_bin,
        &dev_dir,
        &runtime_dir,
        &dev_build_dir,
        &binary,
    ) {
        Ok(path) => crate::logger::log_success(&format!(
            "morph_devrt ready in {:.1}s ({})",
            started.elapsed().as_secs_f32(),
            path.display()
        )),
        Err(e) => {
            crate::logger::log_error(&format!("Dev runtime build failed: {e:#}"));
            crate::logger::log_info("Ensure cmake and a C++20 compiler are installed");
            return Err(e);
        }
    }

    crate::logger::log_step("Parsing component graph");
    let mut graph = match resolve_graph(&cwd.join(&entry_file), &cwd)
        .with_context(|| format!("resolving component graph from {entry_file}"))
    {
        Ok(graph) => graph,
        Err(error) => {
            // Startup syntax errors must point at the exact line too; the
            // graph resolver only returns a file-level message.
            report_parse_errors(&cwd, Some(&cwd.join(&entry_file)));
            return Err(error);
        }
    };
    merge_layout_graphs(&mut graph, &cwd, &cwd.join(&entry_file));
    // The dev runtime only changes at startup (`ensure_built` above), so hash
    // its headers once instead of re-walking them on every hot reload.
    let runtime_hash =
        morph_build::devrt::compute_source_hash(&runtime_dir.join("dev"), &runtime_dir)?;

    let mut cmd = Session {
        cwd: cwd.clone(),
        entry: entry_file.clone(),
        type_mode,
        app_window: (config.window.title.clone(), config.window.width, config.window.height),
        env: config.env.clone(),
        app_id: morph_config::clean_app_name(&config.name),
        runtime_dir,
        cache_dir: layout.cache_dir(),
        gen_dir: layout.gen_dir(),
        compiler: dev_compiler(&config),
        native: morph_build::NativeFlags {
            include_dirs: config.native.include_dirs.clone(),
            library_dirs: config.native.library_dirs.clone(),
            libraries: config.native.libraries.clone(),
            cflags: config.native.cflags.clone(),
            ldflags: config.native.ldflags.clone(),
        },
        logic: morph_build::logic::LogicSession::default(),
        lint: config.lint.clone(),
        auto_build_logic: devtools_auto_build(&layout),
        logic_stale: false,
        runtime_hash,
        file_hashes: HashMap::new(),
        graph,
    };

    crate::logger::log_key(
        "Logic builds",
        if cmd.auto_build_logic { "auto (saved)" } else { "manual" },
    );

    // Same gate as `morph build`: dev must not compile source that build
    // would reject. Reporting here beats a cryptic g++ error from a broken
    // generated TU.
    let lint_errors = crate::lint_gate::project_errors(&cmd.graph, &cmd.cwd, &cmd.lint)?;
    if !lint_errors.is_empty() {
        crate::lint_gate::report(&lint_errors);
        anyhow::bail!(
            "dev blocked by {} lint error(s) — run `morph check` for details",
            lint_errors.len()
        );
    }

    crate::logger::log_step("Launching dev runtime");
    let (mut child, mut client) = launch_and_connect(&binary, &cwd, config.build.wayland)?;

    // First launch must always produce a logic library; after this, reloads
    // reuse it until the user builds (or enables auto-build in DevTools).
    reload(&mut cmd, &mut client, Path::new(""), true);

    if cmd.auto_build_logic {
        crate::logger::log_dim("Ready — watching for changes (auto-building logic)");
    } else {
        crate::logger::log_dim(
            "Ready — watching for changes (logic builds are manual; hammer button or F12 → Build)",
        );
    }

    // Watch every directory containing a transitive module so edits to
    // nested components trigger reloads even outside the entry folder.
    let mut watch_dirs: Vec<PathBuf> =
        cmd.graph.all_paths().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
    watch_dirs.push(cwd.join(&entry_file).parent().map_or_else(|| cwd.clone(), Path::to_path_buf));
    watch_dirs.sort();
    watch_dirs.dedup();
    // Drop nested dirs already covered by a watched ancestor.
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in watch_dirs {
        if !roots.iter().any(|r| dir.starts_with(r)) {
            roots.push(dir);
        }
    }
    for root in &roots {
        crate::logger::log_key("Watching", &root.display().to_string());
    }
    let (watch_tx, watch_rx) = channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, _>| {
        if let Ok(event) = res {
            if !is_relevant(&event) {
                return;
            }
            for path in event.paths {
                let _ = watch_tx.send(path);
            }
        }
    })?;
    for root in &roots {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }

    watch_loop(&mut child, &mut cmd, &mut client, &watch_rx)?;
    kill_child(&mut child);
    Ok(())
}

/// Spawn the dev runtime, wait for its socket announcement and connect.
/// `wayland` is the project's `build.wayland`: dev must match the
/// production build's platform choice, so `false` forces X11 in the
/// child exactly like a built app (see `devrt::launch`).
fn launch_and_connect(
    binary: &Path,
    cwd: &Path,
    wayland: bool,
) -> Result<(std::process::Child, morph_build::ipc::IpcClient)> {
    let mut child = morph_build::devrt::launch(binary, cwd, !wayland)?;
    let (port_tx, port_rx) = channel::<u16>();
    pump_stream(child.stdout.take(), false, port_tx.clone(), "devrt");
    pump_stream(child.stderr.take(), true, port_tx, "devrt");

    crate::logger::log_step("Connecting to IPC");
    let port = wait_for_port(&port_rx, &mut child)?;
    crate::logger::log_key("IPC", &format!("TCP 127.0.0.1:{port}"));
    match morph_build::ipc::IpcClient::connect(port, IPC_TIMEOUT) {
        Ok(client) => {
            crate::logger::log_success("IPC connected");
            Ok((child, client))
        }
        Err(e) => {
            crate::logger::log_error(&format!("IPC connect failed: {e:#}"));
            kill_child(&mut child);
            Err(e)
        }
    }
}

/// Watch loop: debounce change events into reloads until the window closes.
fn watch_loop(
    child: &mut std::process::Child,
    cmd: &mut Session,
    client: &mut morph_build::ipc::IpcClient,
    watch_rx: &Receiver<PathBuf>,
) -> Result<()> {
    loop {
        if report_child_exit(child)? {
            break;
        }
        // DevTools requests (hammer button / auto-build toggle) arrive over
        // the same IPC socket; poll them alongside file events.
        if !poll_dev_messages(cmd, client)? {
            break;
        }
        let changed = match watch_rx.recv_timeout(Duration::from_millis(300)) {
            Ok(path) => drain_debounced(watch_rx, child, path)?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let Some(changed) = changed else { continue };
        if report_child_exit(child)? {
            break;
        }
        reload(cmd, client, &changed, cmd.auto_build_logic);
    }
    Ok(())
}

/// Drain queued runtime → driver requests. Returns `false` when the IPC
/// connection is gone (the window is usually closing at that point).
fn poll_dev_messages(cmd: &mut Session, client: &mut morph_build::ipc::IpcClient) -> Result<bool> {
    loop {
        match client.try_recv() {
            Ok(Some(raw)) => {
                if let Some(request) = parse_dev_request(&raw) {
                    handle_dev_request(cmd, client, request);
                }
            }
            Ok(None) => return Ok(true),
            Err(e) => {
                crate::logger::log_dim(&format!("IPC read stopped: {e:#}"));
                return Ok(false);
            }
        }
    }
}

/// Runtime → driver control requests.
#[derive(Debug, PartialEq, Eq)]
enum DevRequest {
    BuildLogic,
    SetAutoBuild(bool),
}

fn parse_dev_request(raw: &str) -> Option<DevRequest> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    if value.get("__build_logic__").and_then(serde_json::Value::as_bool) == Some(true) {
        return Some(DevRequest::BuildLogic);
    }
    value
        .get("__auto_build_logic__")
        .and_then(serde_json::Value::as_bool)
        .map(DevRequest::SetAutoBuild)
}

fn handle_dev_request(
    cmd: &mut Session,
    client: &mut morph_build::ipc::IpcClient,
    request: DevRequest,
) {
    match request {
        DevRequest::BuildLogic => build_logic_now(cmd, client),
        DevRequest::SetAutoBuild(enabled) => {
            cmd.auto_build_logic = enabled;
            let state = if enabled { "enabled" } else { "disabled" };
            crate::logger::log_key("Auto-build logic", state);
            let _ = client.send_log("info", &format!("Auto-build logic {state}"));
            // Turning it on is expected to catch up immediately when edits
            // were made while it was off.
            if enabled && cmd.logic_stale {
                build_logic_now(cmd, client);
            }
        }
    }
}

/// Rebuild from the current sources, forcing a logic compile. Used by the
/// DevTools hammer button and when auto-build is toggled on with stale logic.
fn build_logic_now(cmd: &mut Session, client: &mut morph_build::ipc::IpcClient) {
    // A save may not have produced a watch event yet when the button is
    // clicked, so reload re-resolves the graph itself (empty changed path).
    crate::logger::log_step("Building logic (manual request)");
    let _ = client.send_log("info", "Building logic…");
    reload(cmd, client, Path::new(""), true);
}

/// Per-session reload state.
struct Session {
    cwd: PathBuf,
    entry: String,
    type_mode: morpher::TypeMode,
    app_window: (String, u32, u32),
    env: HashMap<String, String>,
    app_id: String,
    runtime_dir: PathBuf,
    cache_dir: PathBuf,
    gen_dir: PathBuf,
    compiler: morph_build::Compiler,
    native: morph_build::NativeFlags,
    logic: morph_build::logic::LogicSession,
    /// Project lint policy, applied by the shared build/dev gate.
    lint: morph_config::LintConfig,
    /// Experimental: when false, reloads reuse the last logic library.
    auto_build_logic: bool,
    /// Logic inputs changed since the loaded library was compiled.
    logic_stale: bool,
    runtime_hash: String,
    file_hashes: HashMap<PathBuf, String>,
    graph: ModuleGraph,
}

/// Read the persisted DevTools preference written by the runtime.
/// Missing or malformed configs fall back to manual builds.
fn devtools_auto_build(layout: &crate::layout::ProjectLayout) -> bool {
    let path = layout.devtools_json();
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| value.get("auto_build_logic").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// Hot-reload logic compiler: `build.dev_cxx` → `MORPH_DEV_CXX` → default.
fn dev_compiler(config: &morph_config::MorphConfig) -> morph_build::Compiler {
    let configured = if config.build.dev_cxx.is_empty() {
        std::env::var("MORPH_DEV_CXX").ok().filter(|v| !v.is_empty())
    } else {
        Some(config.build.dev_cxx.clone())
    };
    let name = configured.clone().unwrap_or_else(morph_build::detect_compiler);
    crate::logger::log_key("Logic compiler", &name);
    morph_build::Compiler::new(configured)
}

/// Drain follow-up events and wait out the trailing-edge debounce window.
/// Returns the last changed path, or `None` when the child exited meanwhile.
fn drain_debounced(
    rx: &Receiver<PathBuf>,
    child: &mut std::process::Child,
    first: PathBuf,
) -> Result<Option<PathBuf>> {
    let mut last = first;
    loop {
        if child_exited(child)? {
            return Ok(None);
        }
        match rx.recv_timeout(DEBOUNCE) {
            Ok(path) => last = path,
            Err(_) => return Ok(Some(last)),
        }
    }
}

fn is_relevant(event: &Event) -> bool {
    if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
        return false;
    }
    event.paths.iter().any(|path| is_watched_path(path))
}

fn is_watched_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| WATCH_EXTS.contains(&e))
}

/// Changed module sources require the import graph to be re-resolved before
/// rebuilding; asset-only changes reuse the existing graph.
fn should_reresolve_graph(changed: &Path) -> bool {
    changed
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(morph_config::is_supported_source_ext)
}

/// Fold the entry's layout chain into its graph (and rebase namespaces
/// at the source root), so lint, watching, and the reload build all
/// see the same module world `morph build` ships. Layout resolution
/// failures keep the entry-only graph — the reload build reports the
/// precise layout error against the kept tree instead of dying here.
fn merge_layout_graphs(graph: &mut ModuleGraph, cwd: &Path, entry_path: &Path) {
    let src_root = morph_parser::routes::resolve_src_root(cwd, entry_path);
    let canonical = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
    graph.set_ns_base(canonical.clone());
    for layout_file in morph_parser::routes::layout_chain(&src_root, entry_path) {
        match resolve_graph(&layout_file, cwd) {
            Ok(mut layout_graph) => {
                layout_graph.set_ns_base(canonical.clone());
                graph.merge(layout_graph);
            }
            Err(error) => {
                crate::logger::log_error(&format!(
                    "cannot resolve layout {}: {error:#}",
                    layout_file.display()
                ));
            }
        }
    }
}

/// Refresh the module graph before a reload. `changed = None` means the
/// caller cannot name a source edit (initial load, manual rebuild), so always
/// re-resolve. Returns false after reporting a resolution failure; the caller
/// must leave the last good tree running.
fn refresh_graph(
    cmd: &mut Session,
    client: &mut morph_build::ipc::IpcClient,
    changed: Option<&Path>,
) -> bool {
    if let Some(changed) = changed {
        if !should_reresolve_graph(changed) {
            return true;
        }
    }
    match resolve_graph(&cmd.cwd.join(&cmd.entry), &cmd.cwd) {
        Ok(mut graph) => {
            merge_layout_graphs(&mut graph, &cmd.cwd, &cmd.cwd.join(&cmd.entry));
            cmd.graph = graph;
            true
        }
        Err(error) => {
            let message = format!("{error:#}");
            // The graph can fail before per-file linting runs. Prefer the
            // exact code frame when the source is the cause.
            let syntax_errors = report_parse_errors(&cmd.cwd, changed);
            if syntax_errors == 0 {
                crate::logger::log_error(&format!("cannot resolve module graph: {message}"));
                let _ = client.send_error(&format!("module graph error: {message}"));
            } else {
                let _ = client.send_error(&format!(
                    "{syntax_errors} syntax error(s) — fix the source shown in the terminal"
                ));
            }
            false
        }
    }
}

/// The graph can fail before per-file linting runs (a new import with a
/// syntax error, a truncated file). Lint every project source so hot reload
/// still points at the exact line — including a broken module the edit just
/// imported — instead of only a graph-level message. Returns the number of
/// parse errors printed.
fn report_parse_errors(cwd: &Path, extra: Option<&Path>) -> usize {
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(extra) = extra {
        files.push(extra.to_path_buf());
    }
    let src = cwd.join("src");
    let root = if src.is_dir() { src } else { cwd.to_path_buf() };
    for entry in walkdir::WalkDir::new(&root).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        if path.is_file() && should_reresolve_graph(path) && !files.iter().any(|f| f == path) {
            files.push(path.to_path_buf());
        }
    }
    let mut errors: Vec<morph_parser::LintError> = Vec::new();
    let mut contents = HashMap::new();
    for path in files {
        let Ok(content) = std::fs::read_to_string(&path) else { continue };
        let file_path = path.display().to_string();
        let parse_errors: Vec<morph_parser::LintError> =
            morph_parser::linter::check(&content, &file_path)
                .into_iter()
                .filter(|error| error.code == "parse-error" || error.code == "parse-panic")
                .collect();
        if !parse_errors.is_empty() {
            contents.insert(file_path, content);
            errors.extend(parse_errors);
        }
    }
    if errors.is_empty() {
        return 0;
    }
    crate::logger::log_lint_errors(&errors, &contents);
    errors.len()
}

/// Stream a child pipe to the console, forwarding the socket announcement.
fn pump_stream(
    pipe: Option<impl std::io::Read + Send + 'static>,
    is_stderr: bool,
    port_tx: Sender<u16>,
    _tag: &'static str,
) {
    let Some(pipe) = pipe else { return };
    std::thread::spawn(move || {
        let reader = BufReader::new(pipe);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(port) = morph_build::ipc::parse_socket_announce(&line) {
                let _ = port_tx.send(port);
            }
            if is_stderr {
                eprintln!("{line}");
            } else {
                println!("{line}");
            }
        }
    });
}

/// Wait for the runtime's socket announcement, bailing if it exits first.
fn wait_for_port(port_rx: &Receiver<u16>, child: &mut std::process::Child) -> Result<u16> {
    let deadline = Instant::now() + IPC_TIMEOUT;
    loop {
        if child_exited(child)? {
            anyhow::bail!("dev runtime exited before announcing its socket");
        }
        let remaining = deadline.checked_duration_since(Instant::now()).unwrap_or(Duration::ZERO);
        if remaining.is_zero() {
            anyhow::bail!("timed out waiting for the dev runtime socket announcement");
        }
        match port_rx.recv_timeout(remaining.min(Duration::from_millis(300))) {
            Ok(port) => return Ok(port),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                anyhow::bail!("lost dev runtime output before socket announcement")
            }
        }
    }
}

fn child_exited(child: &mut std::process::Child) -> Result<bool> {
    Ok(child.try_wait()?.is_some())
}

/// One-line summary of a dev-runtime exit, distinguishing a crash
/// (signal / nonzero code) from a clean window close.
fn describe_exit(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("killed by signal {signal}");
        }
    }
    match status.code() {
        Some(code) => format!("exited with code {code}"),
        None => "exited without a code".to_string(),
    }
}

/// If the runtime has exited, report how it went — a crash must not
/// masquerade as a window close. Returns true when the child is gone.
fn report_child_exit(child: &mut std::process::Child) -> Result<bool> {
    match child.try_wait()? {
        None => Ok(false),
        Some(status) => {
            if status.success() {
                crate::logger::log_success("Window closed — dev mode stopping");
            } else {
                crate::logger::log_error(&format!(
                    "Dev runtime {} — dev mode stopping (see runtime output above)",
                    describe_exit(&status)
                ));
            }
            Ok(true)
        }
    }
}

fn kill_child(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Wait until a file's content stops changing (editors write in stages).
fn wait_settle(path: &Path) {
    let hash_of = || morph_cache::sha256_file(path).ok();
    let prev = hash_of();
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    while Instant::now() < deadline {
        std::thread::sleep(SETTLE_POLL);
        let cur = hash_of();
        if cur.is_some() && cur == prev {
            return;
        }
    }
}

/// Full reload: parse → CSS → IR → serialize → push. Errors are reported
/// to the terminal and the in-app DevTools panel; watching continues.
///
/// `allow_logic_compile` is false for the experimental "manual logic" mode:
/// the IR/CSS tree still reloads, but the previous logic library is reused
/// until the DevTools hammer button requests a build.
fn reload(
    cmd: &mut Session,
    client: &mut morph_build::ipc::IpcClient,
    changed: &Path,
    allow_logic_compile: bool,
) {
    if !changed.as_os_str().is_empty() {
        let rel = changed.strip_prefix(&cmd.cwd).unwrap_or(changed).display().to_string();
        wait_settle(changed);
        if let Ok(cur) = morph_cache::sha256_file(changed) {
            if cmd.file_hashes.get(changed).map(String::as_str) == Some(cur.as_str()) {
                return;
            }
            cmd.file_hashes.insert(changed.to_path_buf(), cur);
        }
        let _ = client.send_log("info", &format!("File changed: {rel}"));
        crate::logger::log_step(&format!("Change detected — recompiling {rel}"));
    }
    // Re-resolve before every reload. Silently keeping the old graph here
    // used to let a source with a syntax error build from stale modules;
    // report the exact problem and keep the last good tree alive instead.
    let refresh = if changed.as_os_str().is_empty() { None } else { Some(changed) };
    if !refresh_graph(cmd, client, refresh) {
        return;
    }
    // Re-run the build lint gate on every reload. Invalid source keeps the
    // last good tree alive instead of reaching the C++ compiler.
    let lint_errors = match crate::lint_gate::project_errors(&cmd.graph, &cmd.cwd, &cmd.lint) {
        Ok(errors) => errors,
        Err(error) => {
            let message = format!("{error:#}");
            crate::logger::log_error(&message);
            let _ = client.send_error(&message);
            return;
        }
    };
    if !lint_errors.is_empty() {
        crate::lint_gate::report(&lint_errors);
        let _ = client.send_error(&format!(
            "{} lint error(s) — fix the source shown in the terminal",
            lint_errors.len()
        ));
        return;
    }
    match build_windows(cmd) {
        Ok(windows) => match push_windows(cmd, client, &windows, allow_logic_compile) {
            Ok(timing) => {
                if changed.as_os_str().is_empty() {
                    crate::logger::log_success(&format!("Rebuilt & reloaded in {timing}"));
                } else {
                    crate::logger::log_success(&format!("Hot reloaded in {timing}"));
                }
                let _ = client.send_log("ok", &format!("Hot reloaded in {timing}"));
            }
            Err(e) => {
                let message = format!("{e:#}");
                crate::logger::log_error(&message);
                let _ = client.send_error(&message);
            }
        },
        Err(e) => {
            let message = format!("{e:#}");
            crate::logger::log_error(&message);
            let _ = client.send_error(&message);
        }
    }
}

/// Emit + compile the logic library and push the IR document.
fn push_windows(
    cmd: &mut Session,
    client: &mut morph_build::ipc::IpcClient,
    windows: &[morph_ir::IRWindow],
    allow_logic_compile: bool,
) -> Result<String> {
    let started = Instant::now();
    let logic = morph_codegen::logic_emitter::emit_logic_with_app(windows, &cmd.env, &cmd.app_id);
    morph_codegen::cpp::reject_generated_markers("app_logic.cpp", &logic.source)?;
    // Headers are only needed when the logic TU is about to be compiled.
    // A session with no library yet must compile regardless of the mode.
    let will_compile = allow_logic_compile || cmd.logic.last_so_path().is_none();
    if will_compile {
        if let Some(header) = logic.state_header.as_deref() {
            morph_codegen::cpp::reject_generated_markers("morph/state.h", header)?;
            std::fs::create_dir_all(cmd.cache_dir.join("morph"))
                .with_context(|| format!("creating logic cache {}", cmd.cache_dir.display()))?;
            std::fs::write(
                cmd.cache_dir.join(morph_codegen::logic_emitter::STATE_HEADER_NAME),
                header,
            )
            .with_context(|| "writing native state header")?;
            std::fs::write(
                cmd.cache_dir.join("_morph_state.h"),
                "// Generated by Morph — compatibility shim. Do not edit.\n\
                 // Canonical header: morph/state.h\n\
                 #pragma once\n\
                 #include \"morph/state.h\"\n",
            )
            .with_context(|| "writing dev state compatibility header to cache")?;
            let gen_include = cmd.gen_dir.join("include");
            std::fs::create_dir_all(gen_include.join("morph")).with_context(|| {
                format!("creating generated includes {}", gen_include.display())
            })?;
            std::fs::write(
                gen_include.join(morph_codegen::logic_emitter::STATE_HEADER_NAME),
                header,
            )
            .with_context(|| "writing dev state header to gen/include/morph/state.h")?;
        }
        // Dev-flow API header: same declaration surface as the build
        // header, bound to dev-TU definitions. Written to the cache (the
        // logic TU includes it via `-I`) and to `.morph/gen/include` (the
        // stable IDE path, refreshed by both flows on every rebuild).
        let premain: Vec<String> =
            windows.iter().flat_map(|w| w.premain_functions.clone()).collect();
        let api = morph_codegen::cpp::generate_morph_api_header_dev(windows, &premain);
        morph_codegen::cpp::reject_generated_markers("morph/api.h", &api)?;
        std::fs::create_dir_all(cmd.cache_dir.join("morph"))
            .with_context(|| format!("creating logic cache {}", cmd.cache_dir.display()))?;
        std::fs::write(cmd.cache_dir.join("morph/api.h"), &api)
            .with_context(|| "writing dev api header to cache")?;
        std::fs::write(
            cmd.cache_dir.join("morph_api.h"),
            "// Generated by Morph — compatibility shim. Do not edit.\n\
             // Canonical header: morph/api.h\n\
             #pragma once\n\
             #include \"morph/api.h\"\n",
        )
        .with_context(|| "writing dev api compatibility header to cache")?;
        let gen_include = cmd.gen_dir.join("include");
        std::fs::create_dir_all(gen_include.join("morph"))
            .with_context(|| format!("creating generated includes {}", gen_include.display()))?;
        std::fs::write(gen_include.join("morph/api.h"), &api)
            .with_context(|| "writing dev api header to gen/include/morph/api.h")?;
        std::fs::write(
            gen_include.join("morph_api.h"),
            "// Generated by Morph — compatibility shim. Do not edit.\n\
             // Canonical header: morph/api.h\n\
             #pragma once\n\
             #include \"morph/api.h\"\n",
        )
        .with_context(|| "writing dev api compatibility header")?;
        if logic.state_header.is_some() {
            std::fs::write(
                gen_include.join("_morph_state.h"),
                "// Generated by Morph — compatibility shim. Do not edit.\n\
                 // Canonical header: morph/state.h\n\
                 #pragma once\n\
                 #include \"morph/state.h\"\n",
            )
            .with_context(|| "writing dev state compatibility header")?;
        }
    }
    let mut user_sources = Vec::new();
    for w in windows {
        for import in &w.cpp_imports {
            if let Some(path) = import.get("path") {
                let candidate = PathBuf::from(path);
                let resolved =
                    if candidate.is_absolute() { candidate } else { cmd.cwd.join(&candidate) };
                if resolved.exists() {
                    user_sources.push(resolved);
                }
            }
        }
    }
    // User `.cpp` imports are entry-relative (`./native.cpp`); resolve them
    // for the logic TU via the entry dir (quoted includes search `-I` dirs).
    let mut native = cmd.native.clone();
    if let Some(dir) = cmd.cwd.join(&cmd.entry).parent() {
        native.include_dirs.push(dir.display().to_string());
    }
    // Generated headers live under `.morph/cache/morph/` (`api.h`,
    // `state.h`). The logic TU sits at the cache root, but nested headers
    // such as `morph/state.h` include `morph/api.h` relative to the cache
    // root — make that root an explicit include dir.
    native.include_dirs.push(cmd.cache_dir.display().to_string());
    if will_compile {
        // Covers auto-builds as well: the runtime shows the spinner while
        // the driver is inside the compiler, not just for its own clicks.
        let _ = client.send_logic_building(cmd.logic.is_stale());
    }
    let so_path = morph_build::logic::compile_logic(
        &mut cmd.logic,
        &cmd.compiler,
        &cmd.runtime_dir,
        &cmd.cache_dir,
        &logic.source,
        &user_sources,
        &cmd.runtime_hash,
        &native,
        allow_logic_compile,
    )?;
    let stale = cmd.logic.is_stale();
    let json = morph_ir::IRSerializer::to_json(windows, Some(&so_path.display().to_string()))
        .context("serializing dev IR")?;
    client.send_ir(&json)?;
    client.send_logic_status(stale)?;
    if stale && !cmd.logic_stale {
        // Quiet by design: the floating hammer turns amber. A toast here
        // would cover app content on every logic edit.
        let _ = client.send_log(
            "info",
            "Logic changed — click the hammer button (or F12 → Build) to apply it",
        );
        crate::logger::log_dim("Logic changed — press the hammer button to compile it");
    }
    cmd.logic_stale = stale;
    Ok(format!("{:.1}s", started.elapsed().as_secs_f32()))
}

/// Parse the entry, resolve CSS and build the IR windows.
///
/// The entry builds exactly like `morph build`: layout chain wrapped
/// around it, CSS layered outermost layout → … → entry subtree
/// (collected from the whole merged graph, not just the entry file).
fn build_windows(cmd: &Session) -> Result<Vec<morph_ir::IRWindow>> {
    let entry_path = cmd.cwd.join(&cmd.entry);
    let src_root = morph_parser::routes::resolve_src_root(&cmd.cwd, &entry_path);
    let layouts = morph_parser::routes::layout_chain(&src_root, &entry_path);
    let canonical = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
    let css_cache_dir = cmd.cwd.join(".morph").join("cache").join("css");
    let mut layers = Vec::new();
    for layout_file in &layouts {
        let mut layout_graph = resolve_graph(layout_file, &cmd.cwd)
            .with_context(|| format!("resolving layout {}", layout_file.display()))?;
        layout_graph.set_ns_base(canonical.clone());
        layers.push(crate::commands::build::collect_graph_css(
            &layout_graph,
            &cmd.cwd,
            &css_cache_dir,
        ));
    }
    layers.push(crate::commands::build::collect_graph_css(&cmd.graph, &cmd.cwd, &css_cache_dir));
    let (css_rules, css_keyframes, _) = crate::commands::build::merge_css_layers(layers);
    let builder = morph_ir::IRBuilder::new()
        .with_type_mode(cmd.type_mode)
        .with_project_root(cmd.cwd.clone())
        .with_env(cmd.env.clone())
        .with_app_id(cmd.app_id.clone())
        .with_app_window(cmd.app_window.0.clone(), cmd.app_window.1, cmd.app_window.2);
    let windows =
        builder.build_with_graph_and_layouts(&cmd.graph, &layouts, &css_rules, &css_keyframes)?;
    if windows.is_empty() {
        anyhow::bail!("Build failed — no windows in {}", cmd.entry);
    }
    Ok(windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_paths_include_typescript_and_exclude_javascript() {
        for path in ["App.mx", "store.ts", "Badge.tsx", "app.css"] {
            assert!(is_watched_path(Path::new(path)), "{path}");
        }
        assert!(!is_watched_path(Path::new("app.js")));
    }

    #[test]
    fn only_module_sources_reresolve_the_graph() {
        for path in ["App.mx", "store.ts", "Badge.tsx"] {
            assert!(should_reresolve_graph(Path::new(path)), "{path}");
        }
        for path in ["app.css", "app.js"] {
            assert!(!should_reresolve_graph(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn dev_requests_parse_hammer_and_auto_build() {
        assert_eq!(parse_dev_request(r#"{"__build_logic__":true}"#), Some(DevRequest::BuildLogic));
        assert_eq!(
            parse_dev_request(r#"{"__auto_build_logic__":true}"#),
            Some(DevRequest::SetAutoBuild(true))
        );
        assert_eq!(
            parse_dev_request(r#"{"__auto_build_logic__":false}"#),
            Some(DevRequest::SetAutoBuild(false))
        );
        assert_eq!(parse_dev_request(r#"{"__log__":{"msg":"x"}}"#), None);
        assert_eq!(parse_dev_request("not json"), None);
    }

    #[cfg(unix)]
    #[test]
    fn exit_description_names_signals_and_codes() {
        let crashed = std::process::Command::new("sh")
            .args(["-c", "kill -ABRT $$"])
            .status()
            .expect("sh");
        assert!(!crashed.success());
        assert_eq!(describe_exit(&crashed), "killed by signal 6");

        let failed = std::process::Command::new("false").status().expect("false");
        assert_eq!(describe_exit(&failed), "exited with code 1");
    }
}
