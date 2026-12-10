use anyhow::Result;
use colored::Colorize;
use std::path::{Path, PathBuf};

// Long build pipeline: parse → IR → codegen → compile.
// Function kept whole to preserve step ordering.
#[allow(clippy::too_many_lines)]
pub(crate) fn run(
    entry: Option<String>,
    output: Option<String>,
    static_: bool,
    upx: Option<bool>,
    no_upx: bool,
    suppress_banner: bool,
    type_mode: Option<String>,
    upx_version: Option<String>,
    self_test: bool,
) -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let config_path = cwd.join("morph.config.json");

    if !config_path.exists() {
        anyhow::bail!("morph.config.json not found. Run `morph new` first.");
    }

    let config = morph_config::MorphConfig::from_file(&config_path)?;
    crate::lint_config::validate(&config.lint)?;
    let entry = entry.unwrap_or_else(|| config.entry.clone());
    let layout = crate::layout::ProjectLayout::new(cwd.clone());
    layout.ensure_skeleton().map_err(|e| {
        anyhow::anyhow!("creating project layout in {}: {e}", layout.morph_dir().display())
    })?;
    let bin_dir = crate::layout::resolve_bin_dir(&cwd, output.as_deref(), &config.output);
    let type_mode = type_mode.unwrap_or_else(|| config.type_mode.clone());
    let type_mode: morpher::TypeMode = type_mode.parse().map_err(|e: String| anyhow::anyhow!(e))?;
    // Clean app name for binary (spaces/special → _)
    let clean_name = morph_config::clean_app_name(&config.name);

    if !suppress_banner {
        crate::logger::log_banner(&format!("Morph Build — {}", config.name));
    }

    crate::logger::log_step("Verifying runtime");
    let runtime_dir = crate::commands::install::ensure_runtime(&cwd)?;
    crate::logger::log_success(&format!(
        "Runtime {} v{}",
        config.runtime.runtime_type.cyan(),
        config.runtime.version.dimmed()
    ));

    crate::logger::log_step("Configuration");
    crate::logger::log_key("Entry", &entry);
    crate::logger::log_key("Output", &bin_dir.display().to_string());
    crate::logger::log_key("Types", &type_mode.to_string());
    crate::logger::log_key("Binary", &clean_name);
    crate::logger::log_key(
        "Runtime",
        &format!("{} v{}", config.runtime.runtime_type, config.runtime.version),
    );
    if static_ {
        crate::logger::log_key("Static", "enabled");
        crate::logger::log_key(
            "GLFW backend",
            if config.build.wayland { "Wayland + X11" } else { "X11 only (Wayland off)" },
        );
        if config.build.system_freetype {
            crate::logger::log_key("FreeType", "system archive (config.build.system_freetype)");
        }
    }
    if let Some(u) = upx {
        crate::logger::log_key("UPX", &u.to_string());
    }
    if no_upx {
        crate::logger::log_key("UPX", "disabled");
    }

    // ── Parse source ──
    crate::logger::log_step("Parsing");

    let pb = crate::logger::spinner("Parsing source...");
    let entry_path = cwd.join(&entry);
    if !entry_path.exists() {
        pb.finish_and_clear();
        anyhow::bail!("Entry file not found: {}", entry_path.display());
    }
    // Morph only supports strict .ts/.tsx/.mx entries — hard error otherwise.
    if let Err(msg) = morph_config::validate_entry_ext(&entry_path) {
        pb.finish_and_clear();
        anyhow::bail!(msg);
    }

    let source = std::fs::read_to_string(&entry_path)?;
    let _parsed = morph_parser::parse_mx_str(&source, &entry)?;
    // Transitive .mx component graph: missing imports are hard errors.
    let graph = morph_parser::resolve_graph(&entry_path, &cwd).inspect_err(|_e| {
        pb.finish_and_clear();
    })?;
    let entry_mod = graph.entry_module().ok_or_else(|| {
        pb.finish_and_clear();
        anyhow::anyhow!("component graph has no entry module")
    })?;
    // Use the graph's entry source so transitive parsing stays consistent.
    let parsed = &entry_mod.source;
    pb.finish_and_clear();
    crate::logger::log_success(&format!("Parsed {} ({} module(s))", entry, graph.len()));

    // ── Lint gate: unresolved identifiers are hard errors ──
    // `morph check` reports them; `morph build` refuses to compile them.
    // Every module in the graph is checked (imports count as declared).
    {
        let mut lint_errors = 0;
        let report = |err: &morph_parser::LintError, mod_path: &Path| {
            crate::logger::log_error(&format!(
                "{}: {}: {} ({}:{})",
                err.code,
                err.message,
                mod_path.display(),
                err.line,
                err.col
            ));
            if let Some(hint) = &err.suggestion {
                crate::logger::log_dim(&format!("  hint: {hint}"));
            }
            if err.code.starts_with("mx-") && !err.message.contains("Learn more:") {
                println!("  {}  {}", "Learn more:".dimmed(), morph_parser::docs_url(&err.code));
            }
        };
        for mod_path in graph.all_paths() {
            let content = match std::fs::read_to_string(mod_path) {
                Ok(content) => content,
                Err(e) => anyhow::bail!("reading {}: {e}", mod_path.display()),
            };
            let mut errors = morph_parser::linter::check_with_imports_and_enums(
                &content,
                &mod_path.display().to_string(),
                &morph_parser::linter::imported_rest_signatures(&graph, mod_path),
                &morph_parser::linter::imported_enum_exports(&graph, mod_path),
                &morph_parser::linter::imported_class_exports(&graph, mod_path),
            );
            crate::lint_config::apply(&mut errors, &config.lint);
            for err in errors {
                if err.severity == "error" {
                    lint_errors += 1;
                    report(&err, mod_path);
                }
            }
            // Imported stylesheets must resolve too — a missing file ships
            // the app unstyled, so it blocks here exactly like in check.
            let mut css_errors =
                morph_parser::css_lint::check_css_imports(mod_path, &content, &cwd);
            crate::lint_config::apply(&mut css_errors, &config.lint);
            for err in css_errors {
                if err.severity == "error" {
                    lint_errors += 1;
                    report(&err, mod_path);
                }
            }
        }
        if lint_errors > 0 {
            anyhow::bail!(
                "build blocked by {lint_errors} lint error(s) — run `morph check` for details"
            );
        }
    }

    // Report what we found
    if let Some(ref wc) = parsed.window_config {
        crate::logger::log_key("Window", &format!("\"{}\" {}x{}", wc.title, wc.width, wc.height));
    }
    let total_state: usize = parsed.components.iter().map(|c| c.state_vars.len()).sum();
    crate::logger::log_key("Components", &parsed.components.len().to_string());
    crate::logger::log_key("State vars", &total_state.to_string());
    crate::logger::log_key("Imports", &parsed.imports.len().to_string());

    // ── Build IR (Phase 3: morph-ir builder) ──
    let pb = crate::logger::spinner("Building IR...");
    // Collect CSS rules from every module in the component graph.
    let mut css_rules: Vec<(String, morph_parser::CssRule)> = Vec::new();
    let mut css_keyframes: std::collections::HashMap<String, Vec<morph_parser::CssKeyframe>> =
        std::collections::HashMap::new();
    let mut remote_css: Vec<(String, String)> = Vec::new();
    let css_fetcher = morph_build::css_fetch::CssFetcher::new(layout.css_cache_dir()).silent();
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else {
            continue;
        };
        for imp in &resolved.source.imports {
            if let morph_parser::MxImportKind::CssUrl { url } = &imp.kind {
                // Remote stylesheets are fetched once into .morph/cache/css
                // (fonts alongside them, URLs rewritten local); a failed fetch
                // warns and continues without it, like a browser offline.
                match css_fetcher.fetch_with_fonts(url) {
                    Some(text) if !text.is_empty() => {
                        if let Ok(data) = morph_parser::parse_css(&text) {
                            css_rules.extend(data.rules);
                            for (k, v) in data.keyframes {
                                css_keyframes.entry(k).or_default().extend(v);
                            }
                            remote_css.push((url.clone(), text));
                        }
                    }
                    _ => {
                        crate::logger::log_dim(&format!("Remote CSS unavailable, skipping: {url}"))
                    }
                }
            }
            if let morph_parser::MxImportKind::CssLocal { path } = &imp.kind {
                let candidates = [resolved.dir.join(path), cwd.join(path)];
                for cand in &candidates {
                    if cand.exists() {
                        if let Ok(text) = std::fs::read_to_string(cand) {
                            if let Ok(data) = morph_parser::parse_css(&text) {
                                css_rules.extend(data.rules);
                                for (k, v) in data.keyframes {
                                    css_keyframes.entry(k).or_default().extend(v);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
    let builder = morph_ir::IRBuilder::new()
        .with_type_mode(type_mode)
        .with_project_root(cwd.clone())
        .with_env(config.env.clone())
        .with_app_id(clean_name.clone())
        .with_app_renderer(config.renderer.clone())
        .with_app_window(config.window.title.clone(), config.window.width, config.window.height);
    if config.renderer != "flash" && config.renderer != "forge" {
        crate::logger::log_warn(&format!(
            "unknown renderer \"{}\" — falling back to \"flash\"",
            config.renderer
        ));
    }
    let windows =
        builder.build_with_graph(&graph, &css_rules, &css_keyframes).inspect_err(|_e| {
            pb.finish_and_clear();
        })?;
    pb.finish_and_clear();
    crate::logger::log_success(&format!("IR built — {} window(s)", windows.len()));

    // ── Generate C++ ──
    let gen_dir = layout.gen_dir();
    let gen_src_dir = layout.gen_src_dir();
    let pb = crate::logger::spinner("Generating C++...");
    // Route manifest: index every route.mx under the entry's source root
    // (folder path → RID). Independent of the import graph — routes are
    // resolved by id, never imported. The config entry is always the
    // canonical `/` route so `navigate("/")` resolves regardless of the
    // entry filename.
    let src_root = entry_path.parent().map(Path::to_path_buf).unwrap_or_else(|| cwd.clone());
    let mut routes = morph_parser::routes::scan_routes(&src_root);
    let entry_root_route = morph_parser::routes::ensure_entry_root(&mut routes, &entry_path);
    if entry_root_route {
        crate::logger::log_dim("  Registered config entry as route /");
    }
    if !routes.is_empty() {
        crate::logger::log_key("Routes", &routes.len().to_string());
    }
    // Route files aren't in the import graph — lint them explicitly.
    {
        let mut lint_errors = 0;
        for route in &routes {
            // The synthesized `/` route is the config entry, already linted
            // graph-aware above; a bare per-file pass here would lose imported
            // class/namespace context and report false positives.
            if entry_root_route && route.id == "/" {
                continue;
            }
            let content = match std::fs::read_to_string(&route.file) {
                Ok(content) => content,
                Err(e) => anyhow::bail!("reading {}: {e}", route.file.display()),
            };
            let mut errors =
                morph_parser::linter::check(&content, &route.file.display().to_string());
            crate::lint_config::apply(&mut errors, &config.lint);
            for err in errors {
                if err.severity == "error" {
                    lint_errors += 1;
                    crate::logger::log_error(&format!(
                        "{}: {}: {} ({}:{})",
                        err.code,
                        err.message,
                        route.file.display(),
                        err.line,
                        err.col
                    ));
                    if let Some(hint) = &err.suggestion {
                        crate::logger::log_dim(&format!("  hint: {hint}"));
                    }
                    if err.code.starts_with("mx-") && !err.message.contains("Learn more:") {
                        println!(
                            "  {}  {}",
                            "Learn more:".dimmed(),
                            morph_parser::docs_url(&err.code)
                        );
                    }
                }
            }
        }
        if lint_errors > 0 {
            anyhow::bail!(
                "build blocked by {lint_errors} lint error(s) — run `morph check` for details"
            );
        }
    }
    // Per-route IR for mount emission: one module graph rooted at each
    // route.mx (shared components compile into every mount that uses
    // them — same rule as the entry build, no cross-route sharing).
    // Namespaces rebase to the source root so `src/add/route.mx` can
    // import shared `src/components/…` via `../components/…`.
    let canonical_src_root = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
    let mut routes_ir: Vec<(morph_parser::routes::RouteEntry, morph_ir::IRWindow)> = Vec::new();
    for route in &routes {
        let mut route_graph = morph_parser::resolve_graph(&route.file, &cwd).inspect_err(|_e| {
            pb.finish_and_clear();
        })?;
        route_graph.set_ns_base(canonical_src_root.clone());
        let route_win = match builder.build_route(&route_graph, route, &css_rules, &css_keyframes) {
            Ok(win) => win,
            Err(e) => {
                pb.finish_and_clear();
                // Pinpoint which route failed; the message itself names the
                // offending `src/…` path, the fix, and the docs URL.
                crate::logger::log_error(&format!("route `{}`: {e}", route.id));
                let msg = e.to_string();
                if !msg.contains("Learn more:") {
                    if let Some(code) = msg.split_whitespace().find_map(|w| {
                        let t = w.trim_matches(|c: char| {
                            !(c.is_ascii_alphanumeric() || c == '-' || c == '_')
                        });
                        (t.starts_with("mx-") && t.len() > 4).then_some(t)
                    }) {
                        crate::logger::log_dim(&format!(
                            "  Learn more: {}",
                            morph_parser::docs_url(code)
                        ));
                    }
                }
                return Err(e);
            }
        };
        routes_ir.push((route.clone(), route_win));
    }
    // Companion TypeScript sources (raw contents feed the codegen
    // fingerprint below; translation + writing happens after emit).
    let fragment_inputs = collect_typescript_sources(&cwd, &graph)?;
    // ── Regenerate C++ only when inputs changed ──
    // Hand-edited files under the generated dir (entry.cpp, src/app.cpp, headers, *.ts.cpp)
    // survive rebuilds while every Morph source is unchanged; the compile
    // step below still rebuilds the binary from them (its fingerprint
    // covers generated contents).
    let codegen_fp = codegen_fingerprint(
        &cwd,
        &runtime_dir,
        &config_path,
        &source,
        &graph,
        &routes,
        &remote_css,
        &fragment_inputs,
        static_,
        &type_mode,
        self_test,
    );
    let stored_codegen = morph_cache::read_stored_codegen(&cwd);
    let codegen_fresh = match &stored_codegen {
        Some((fp, files)) if fp == &codegen_fp => files.iter().all(|f| gen_dir.join(f).exists()),
        _ => false,
    };
    let ts_out_names = ts_output_names(&fragment_inputs);
    // extra_sources: identical file set in both paths so the compile step
    // below sees the same inputs whether we regenerated or reused.
    let mut extra_sources: Vec<PathBuf> = Vec::new();
    // Generated files recorded alongside the codegen fingerprint (drives
    // the compile freshness check below).
    let mut emitted_files: Vec<String> = Vec::new();
    if codegen_fresh {
        pb.finish_and_clear();
        crate::logger::log_success(&format!(
            "C++ unchanged — reusing generated sources in {}",
            gen_dir.display()
        ));
        extra_sources = ts_out_names.iter().map(|n| gen_src_dir.join(n)).collect();
        if let Some((_, files)) = &stored_codegen {
            emitted_files = files.clone();
        }
    } else {
        let emitter = morph_codegen::CppEmitter::new(&windows)
            .with_routes(&routes)
            .with_routes_ir(&routes_ir)
            .with_entry_root_route(entry_root_route)
            .with_app_window(config.window.title.clone(), config.window.width, config.window.height)
            .with_page_cache(
                config
                    .navigation
                    .cache
                    .capacity()
                    .map_err(|e| anyhow::anyhow!("morph.config.json: {e}"))?,
            )
            .with_window_ownership(
                config.window.parent.clone(),
                config.window.modal,
                morph_config::WindowRole::parse(&config.window.role)
                    .map_err(|e| anyhow::anyhow!("morph.config.json [window]: {e}"))?
                    .as_int() as i64,
            )
            .with_env(config.env.clone())
            .with_app_id(clean_name.clone())
            .with_self_test(self_test);
        emitter.emit(&gen_dir)?;
        write_routes_dts(&cwd, &routes);
        pb.finish_and_clear();
        crate::logger::log_success(&format!("C++ generated → {}", gen_dir.display()));

        // ── Translate companion TypeScript files into linkable fragments ──
        // Graph-referenced .ts plus src/**/*.ts, each translated in the
        // configured type mode and compiled+linked below. Failures here are
        // hard errors: silently dropping app logic would miscompile the app.
        if !fragment_inputs.is_empty() {
            let pb = crate::logger::spinner("Translating TypeScript...");
            for ((ts_path, ts_source), out_name) in fragment_inputs.iter().zip(&ts_out_names) {
                let filename = ts_path.file_name().and_then(|n| n.to_str()).unwrap_or("file.ts");
                let options = morpher::TranslateOptions {
                    type_mode,
                    env: config.env.clone(),
                    app_id: clean_name.clone(),
                    ..Default::default()
                };
                let code = morpher::translate_fragment(ts_source, filename, options)
                    .map_err(|e| anyhow::anyhow!("translating {}: {}", ts_path.display(), e))?;
                let out_path = gen_src_dir.join(&out_name);
                std::fs::write(&out_path, morph_codegen::cpp::normalize_runtime_includes(&code))?;
                extra_sources.push(out_path);
            }
            pb.finish_and_clear();
            crate::logger::log_success(&format!(
                "Translated {} TypeScript file(s)",
                fragment_inputs.len()
            ));
        }
        // Record what emit + translation wrote (drives freshness checks).
        // Paths are relative to `.morph/gen`.
        use morph_codegen::cpp::paths;
        emitted_files = vec![
            paths::ENTRY_CPP.to_string(),
            paths::APP_CPP.to_string(),
            paths::API_HEADER.to_string(),
            paths::ROUTES_HEADER.to_string(),
            paths::COMPAT_API_HEADER.to_string(),
            paths::COMPAT_ROUTES_HEADER.to_string(),
        ];
        if gen_dir.join(paths::STATE_HEADER).exists() {
            emitted_files.push(paths::STATE_HEADER.to_string());
            emitted_files.push(paths::COMPAT_STATE_HEADER.to_string());
        }
        emitted_files.extend(ts_out_names.iter().map(|name| format!("src/{name}")));
        morph_cache::write_stored_codegen(&cwd, &codegen_fp, &emitted_files)?;
    }
    // Generated application logic is a second translation unit next to the
    // stable entry skeleton. Both paths (fresh / regenerated) compile the
    // same file set.
    extra_sources.insert(0, gen_dir.join(morph_codegen::cpp::paths::APP_CPP));

    // ── Compile (skip when nothing changed, like cargo run) ──
    // Compiler override: config build.cxx, then MORPH_CXX, then platform default.
    let cxx_override = if config.build.cxx.is_empty() {
        std::env::var("MORPH_CXX").ok().filter(|v| !v.is_empty())
    } else {
        Some(config.build.cxx.clone())
    };
    let compiler = morph_build::Compiler::new(cxx_override.clone()).silent();
    let compiler_name = cxx_override.unwrap_or_else(morph_build::detect_compiler);
    std::fs::create_dir_all(&bin_dir)
        .map_err(|e| anyhow::anyhow!("creating {}: {e}", bin_dir.display()))?;
    let binary_path = bin_dir.join(format!("{}{}", clean_name, morph_build::exe_suffix()));

    // A build is "fresh" (cargo-style) only when every input fingerprint is
    // unchanged AND the binary already exists. On any change we rebuild.
    // ── Fingerprinting: codegen hash (all Morph sources) + generated
    // file contents + compiler ──
    // Because generated contents are hashed, hand edits to entry.cpp / src/app.cpp (or the
    // emitted headers/fragments) recompile without regenerating; source
    // edits regenerate first (above) and then recompile.
    let mut owned_inputs: Vec<(String, String)> = vec![
        ("codegen".to_string(), codegen_fp.clone()),
        ("cxx".to_string(), compiler_name.clone()),
    ];
    for f in &emitted_files {
        let p = gen_dir.join(f);
        owned_inputs.push((f.clone(), std::fs::read_to_string(&p).unwrap_or_default()));
    }
    let fingerprint_inputs: Vec<(&str, &str)> =
        owned_inputs.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
    let fingerprint = morph_cache::fingerprint_inputs(&fingerprint_inputs);
    let stored = morph_cache::read_stored_fingerprint(&cwd);
    if stored.as_deref() == Some(fingerprint.as_str()) && binary_path.exists() {
        crate::logger::log_success(&format!(
            "Up to date — nothing to compile ({})",
            binary_path.display()
        ));
        println!();
        return Ok(binary_path);
    }

    let pb = crate::logger::spinner(&format!("Compiling with {compiler_name}..."));
    // Feature defines for flex, etc.
    let mut fs = morph_codegen::feature_set::FeatureSet::new();
    fs.scan(&windows);
    // Route trees enable features the entry never touches (input,
    // scroll, ownership, …) — defines must match the headers emit()
    // computes, so routes scan here too.
    fs.scan(routes_ir.iter().map(|(_, w)| w));
    // Stylesheet declarations enable features even when their classes apply
    // dynamically at runtime (docs/dev/bugs#2): the IR static style never
    // sees a runtime class swap, so the rules are scanned directly.
    for (_, rule) in &css_rules {
        fs.scan_css_pairs(&rule.properties);
    }
    for (route, _) in &routes_ir {
        fs.note_route_ownership(&route.parent, route.modal, &route.role);
    }
    fs.note_app_ownership(
        &config.window.parent,
        config.window.modal,
        morph_config::WindowRole::parse(&config.window.role)
            .map_err(|e| anyhow::anyhow!("morph.config.json [window]: {e}"))?
            .as_int() as i64,
    );
    fs.note_page_cache(
        config
            .navigation
            .cache
            .capacity()
            .map_err(|e| anyhow::anyhow!("morph.config.json: {e}"))?
            != 0,
    );
    let defines = fs.required_defines();
    // Exceptions are opt-in per app: fetch rejects, regex guards, and
    // lowered user try/catch need landing pads (~16KB static). Plain
    // apps keep -fno-exceptions. Over-approx only costs bytes.
    let needs_exceptions = defines.iter().any(|d| d == "MORPH_FEATURE_NET")
        || generated_needs_exceptions(
            &gen_dir.join(morph_codegen::cpp::paths::ENTRY_CPP),
            &extra_sources,
        );
    let build_opts = morph_build::BuildOptions {
        static_mode: static_,
        wayland: config.build.wayland,
        system_freetype: config.build.system_freetype,
        exceptions: needs_exceptions,
        include_dirs: vec![layout.gen_include_dir()],
        native: morph_build::NativeFlags {
            include_dirs: config.native.include_dirs.clone(),
            library_dirs: config.native.library_dirs.clone(),
            libraries: config.native.libraries.clone(),
            cflags: config.native.cflags.clone(),
            ldflags: config.native.ldflags.clone(),
        },
    };
    if let Err(e) = compiler.compile_with_options(
        &gen_dir.join(morph_codegen::cpp::paths::ENTRY_CPP),
        &binary_path,
        &runtime_dir,
        &defines,
        &extra_sources,
        &build_opts,
    ) {
        pb.finish_and_clear();
        // On failure we STOP and do not run any stale binary.
        crate::logger::log_error(&format!("Compile failed: {e}"));
        crate::logger::log_error("Fix the error above, then re-run `morph run`/`morph build`.");
        anyhow::bail!("build failed");
    }
    pb.finish_and_clear();
    // Only record the fingerprint after a successful compile.
    let _ = morph_cache::write_stored_fingerprint(&cwd, &fingerprint);
    crate::logger::log_success(&format!("Compiled → {}", binary_path.display()));
    // UPX compression: config default is on; --upx / --no-upx override.
    let upx_enabled = if no_upx { false } else { upx.unwrap_or(config.build.upx) };
    let upx_version = upx_version.filter(|v| !v.is_empty()).or_else(|| {
        if config.build.upx_version.is_empty() {
            None
        } else {
            Some(config.build.upx_version.clone())
        }
    });
    if upx_enabled {
        if let Some(upx_bin) = morph_build::upx::ensure_upx(upx_version.as_deref(), true) {
            crate::logger::log_step("Compressing binary with UPX ...");
            if morph_build::upx::compress(&binary_path, &upx_bin, &config.build.upx_flags) {
                crate::logger::log_success(&format!("UPX compressed → {}", binary_path.display()));
            }
        } else {
            crate::logger::log_dim("UPX not available, skipping compression");
        }
    }
    println!();

    Ok(binary_path)
}

/// Hash of every input that determines generated C++: config, entry +
/// transitive modules, route files, CSS (local imports + remote), raw TS
/// sources, the runtime tree, and flags that alter output (static, type
/// mode, self-test). Compared against the stored codegen fingerprint to
/// decide whether regenerating would change anything — when it matches,
/// hand-edited files under the generated dir are left untouched.
#[allow(clippy::too_many_arguments)]
fn codegen_fingerprint(
    cwd: &Path,
    runtime_dir: &Path,
    config_path: &Path,
    entry_source: &str,
    graph: &morph_parser::ModuleGraph,
    routes: &[morph_parser::routes::RouteEntry],
    remote_css: &[(String, String)],
    fragment_inputs: &[(PathBuf, String)],
    static_: bool,
    type_mode: &morpher::TypeMode,
    self_test: bool,
) -> String {
    let config_text = std::fs::read_to_string(config_path).unwrap_or_default();
    let runtime_hash = morph_cache::hash_tree(runtime_dir);
    let mut owned: Vec<(String, String)> = vec![
        ("morph.config.json".to_string(), config_text),
        ("entry".to_string(), entry_source.to_string()),
        ("runtime".to_string(), runtime_hash),
        ("static".to_string(), static_.to_string()),
        ("type_mode".to_string(), type_mode.to_string()),
        ("self_test".to_string(), self_test.to_string()),
        // Bumped when the generated source layout changes so stale
        // `.morph/cache/codegen.fingerprint` files cannot keep an old
        // entry-only tree alive after the compiler updates.
        ("generated_layout".to_string(), "src/app.cpp-v2".to_string()),
    ];
    // All transitive modules in the component graph.
    for module_path in graph.all_paths() {
        let text = std::fs::read_to_string(module_path).unwrap_or_default();
        owned.push((module_path.display().to_string(), text));
    }
    // Route files aren't in the import graph but shape generated mounts.
    for route in routes {
        let text = std::fs::read_to_string(&route.file).unwrap_or_default();
        owned.push((format!("route:{}", route.file.display()), text));
    }
    // Local CSS / C++ imports referenced from any graph module (a style
    // change must regenerate just like a code change).
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else {
            continue;
        };
        for imp in &resolved.source.imports {
            // Module sources are already fingerprinted above; skip to avoid dupes.
            if imp.kind.is_module_source() {
                continue;
            }
            let path = match &imp.kind {
                morph_parser::MxImportKind::CssLocal { path }
                | morph_parser::MxImportKind::Component { path, .. }
                | morph_parser::MxImportKind::CppLocal { path, .. } => path,
                morph_parser::MxImportKind::CssUrl { .. } => continue,
            };
            let candidates = [resolved.dir.join(path), cwd.join(path)];
            let text = candidates
                .iter()
                .find(|c| c.exists())
                .map_or_else(String::new, |cand| std::fs::read_to_string(cand).unwrap_or_default());
            owned.push((path.clone(), text));
        }
    }
    for (ts_path, ts_source) in fragment_inputs {
        owned.push((format!("ts:{}", ts_path.display()), ts_source.clone()));
    }
    for (url, text) in remote_css {
        owned.push((format!("css:{url}"), text.clone()));
    }
    let refs: Vec<(&str, &str)> = owned.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
    morph_cache::fingerprint_inputs(&refs)
}

/// Deterministic output names for translated TypeScript fragments
/// (`{stem}.ts.cpp`, `{stem}_2.ts.cpp`, …). Shared by the translate step
/// and the reuse path so both agree on file locations without writing.
fn ts_output_names(fragment_inputs: &[(PathBuf, String)]) -> Vec<String> {
    let mut used_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    fragment_inputs
        .iter()
        .map(|(ts_path, _)| {
            let stem = ts_path.file_stem().and_then(|s| s.to_str()).unwrap_or("fragment");
            let mut out_name = format!("{stem}.ts.cpp");
            let mut counter = 2;
            while !used_names.insert(out_name.clone()) {
                out_name = format!("{stem}_{counter}.ts.cpp");
                counter += 1;
            }
            out_name
        })
        .collect()
}

/// True when generated C++ needs exception handling: lowered user
/// try/catch/throw, or the regex helpers header (std::regex guards).
fn generated_needs_exceptions(entry_cpp: &Path, extra: &[PathBuf]) -> bool {
    let mut texts = Vec::new();
    if let Ok(s) = std::fs::read_to_string(entry_cpp) {
        texts.push(s);
    }
    for p in extra {
        if let Ok(s) = std::fs::read_to_string(p) {
            texts.push(s);
        }
    }
    texts.iter().any(|s| {
        s.contains("try {")
            || s.contains("catch (")
            || s.contains("throw ")
            || s.contains("js_regex_helpers.h")
            || s.contains("js_regexp.h")
            || s.contains("js_url.h")
            || s.contains("js_globals.h")
            || s.contains("js_array_extras.h")
            || s.contains("json_parse(")
            || s.contains("toFixed(")
            || s.contains("toPrecision(")
            || s.contains("toExponential(")
            || s.contains("toISOString(")
    })
}

/// Typed routes for editors: union of every manifest route id, written to
/// the project root (picked up by any `*.d.ts`-aware tooling). Explicit
/// window ids join `MorphWindowId` once `useWindow` ids exist; until then
/// it stays `string`. Regenerated every build — never hand-edit.
fn write_routes_dts(cwd: &Path, routes: &[morph_parser::routes::RouteEntry]) {
    let mut out = String::from("// Generated by Morph — route manifest. Do not edit.\n");
    if routes.is_empty() {
        out.push_str("export type MorphRoute = never;\n");
    } else {
        out.push_str("export type MorphRoute =\n");
        for (i, route) in routes.iter().enumerate() {
            let sep = if i + 1 == routes.len() { ";" } else { " |" };
            out.push_str(&format!("    | \"{}\"{sep}\n", route.id));
        }
    }
    out.push_str("export type MorphWindowId = string;\n");
    if let Err(e) = std::fs::write(cwd.join("morph-routes.d.ts"), out) {
        crate::logger::log_dim(&format!("Could not write morph-routes.d.ts: {e}"));
    }
}

/// Collect companion TypeScript sources: `.ts` Component imports from every
/// module in the graph plus every `*.ts`/`*.tsx` under the entry directory
/// (excluding the entry itself, ambient `*.d.ts` declarations, generated
/// output, and tooling dirs). Returns canonical paths with contents in
/// stable order. Anything unreadable or unlisted-but-required is a hard
/// error: silently dropping app logic would miscompile the app.
fn collect_typescript_sources(
    cwd: &Path,
    graph: &morph_parser::ModuleGraph,
) -> Result<Vec<(PathBuf, String)>> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut push_candidate = |path: PathBuf| {
        let canonical = path.canonicalize().unwrap_or(path);
        if seen.insert(canonical.clone()) {
            found.push(canonical);
        }
    };
    let entry_parent = graph.entry.parent().map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else {
            continue;
        };
        for imp in &resolved.source.imports {
            if !(imp.kind.is_ts() || imp.kind.is_tsx()) {
                continue;
            }
            let Some(path) = imp.kind.path() else {
                continue;
            };
            let mut located = false;
            for base in [&resolved.dir, cwd] {
                let candidate = base.join(path);
                if candidate.is_file() {
                    push_candidate(candidate);
                    located = true;
                    break;
                }
            }
            if !located {
                anyhow::bail!("TypeScript import not found: {path}");
            }
        }
    }
    let src_dir = cwd.join("src");
    for search_root in [entry_parent.as_path(), src_dir.as_path()] {
        if !search_root.is_dir() {
            continue;
        }
        for entry in
            walkdir::WalkDir::new(search_root).into_iter().filter_map(std::result::Result::ok)
        {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let ext_is = |want: &str| {
                Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case(want))
            };
            let is_typescript = (ext_is("ts") && !ext_is("tsx")) || ext_is("tsx");
            if !is_typescript || name.to_ascii_lowercase().ends_with(".d.ts") {
                continue;
            }
            if name.to_ascii_lowercase().ends_with(".ts.cpp") {
                continue;
            }
            let under_tooling = path.components().any(|component| {
                matches!(
                    component.as_os_str().to_str(),
                    Some(".morph" | "dist" | "target" | "node_modules")
                )
            });
            if under_tooling {
                continue;
            }
            push_candidate(path.to_path_buf());
        }
    }
    // Graph members are owned by the builder (namespaced definitions in
    // src/app.cpp + header declarations, imports resolved): compiling them
    // again as standalone fragments would duplicate broken code (fragments
    // never resolved imports). Only unimported files keep fragments.
    let graph_members: std::collections::HashSet<&PathBuf> = graph.all_paths().collect();
    let mut sources = Vec::new();
    for path in found {
        if path == graph.entry || graph_members.contains(&path) {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| {
            anyhow::anyhow!("cannot read TypeScript source {}: {}", path.display(), e)
        })?;
        sources.push((path, text));
    }
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_project(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("morph_build_test_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        root
    }

    fn test_graph(root: &Path, entry: &Path) -> morph_parser::ModuleGraph {
        morph_parser::resolve_graph(entry, root).unwrap()
    }

    #[test]
    fn collects_companion_typescript_sources() {
        let root = scratch_project("collect");
        std::fs::write(root.join("src/App.mx"), "<body/>").unwrap();
        std::fs::write(root.join("src/util.ts"), "export const x = 1;\n").unwrap();
        std::fs::write(root.join("src/widget.tsx"), "export const y = 2;\n").unwrap();
        std::fs::write(root.join("src/env.d.ts"), "declare const y: number;\n").unwrap();
        let entry = root.join("src/App.mx");
        let graph = test_graph(&root, &entry);
        let found = collect_typescript_sources(&root, &graph).unwrap();
        let names: Vec<String> = found
            .iter()
            .map(|(path, _)| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["util.ts".to_string(), "widget.tsx".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_typescript_import_is_hard_error() {
        let root = scratch_project("missing");
        let entry = root.join("src/App.mx");
        std::fs::write(
            &entry,
            "import Missing from './missing.ts'\nexport default function App() { return <div/> }",
        )
        .unwrap();
        let err = morph_parser::resolve_graph(&entry, &root).unwrap_err();
        assert!(err.to_string().contains("missing.ts"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
