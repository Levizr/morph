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
    release: bool,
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
    // Build profile is the agent-bridge gate: debug (default) compiles the
    // agent TU in; `--release` never does. `--static` composes with either
    // (`morph build --release --static` = the static shipping binary).
    let profile = if release {
        crate::layout::PROFILE_RELEASE
    } else {
        crate::layout::PROFILE_DEBUG
    };
    let bin_dir =
        crate::layout::resolve_bin_dir(&cwd, output.as_deref(), &config.output, profile);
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
    crate::logger::log_key("Profile", profile);
    crate::logger::log_key(
        "Agent bridge",
        if release {
            "not included (release)"
        } else {
            "included (debug — dev only, never shipped in release)"
        },
    );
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
    // Namespaces anchor at the project source root (`src/`), so an
    // entry inside a route group keeps its group-inclusive namespace
    // and can import shared siblings outside the group folder.
    let src_root = morph_parser::routes::resolve_src_root(&cwd, &entry_path);
    let canonical_src_root = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
    let mut graph = morph_parser::resolve_graph(&entry_path, &cwd).inspect_err(|_e| {
        pb.finish_and_clear();
    })?;
    graph.set_ns_base(canonical_src_root.clone());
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
    // `morph dev` runs the same gate via `crate::lint_gate`.
    {
        let lint_errors = crate::lint_gate::project_errors(&graph, &cwd, &config.lint)?;
        crate::lint_gate::report(&lint_errors);
        if !lint_errors.is_empty() {
            anyhow::bail!(
                "build blocked by {} lint error(s) — run `morph check` for details",
                lint_errors.len()
            );
        }
    }

    // Route manifest: index every route.mx under the source root
    // (folder path → RID). Independent of the import graph — routes are
    // resolved by id, never imported. The config entry is always the
    // canonical `/` route so `navigate("/")` resolves regardless of the
    // entry filename. Scanned before IR so entry/route builds share
    // the layout chains and scoped-CSS layering below.
    let mut routes = morph_parser::routes::scan_routes(&src_root);
    let entry_root_route =
        morph_parser::routes::ensure_entry_root_with_src(&mut routes, &entry_path, &src_root);
    if entry_root_route {
        crate::logger::log_dim("  Registered config entry as route /");
    }
    morph_parser::routes::validate_routes(&routes).map_err(|e| anyhow::anyhow!("{e}"))?;
    if !routes.is_empty() {
        crate::logger::log_key("Routes", &routes.len().to_string());
    }
    let entry_layouts = morph_parser::routes::layout_chain(&src_root, &entry_path);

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
    // Graphics fallback chain (config.graphics.fallback): resolve once at
    // build time. Unset means Morph's own OpenGL only (no sokol anywhere).
    // Unknown entries warn + drop; a chain that resolves to no backend on
    // this OS is a hard error. The one sokol backend compiled in (if any)
    // is the first supported sokol entry — see morph_config::GraphicsConfig.
    let gfx_chain = config.graphics.chain();
    let gfx_sokol = config.graphics.sokol_backend();
    for unknown in config.graphics.unknown_entries() {
        crate::logger::log_warn(&format!(
            "unknown graphics backend \"{unknown}\" in graphics.fallback — dropped \
             (expected opengl/metal/directx11/webgpu/vulkan/auto)"
        ));
    }
    let gfx_recognized = config.graphics.fallback.iter().any(|e| {
        e.trim().eq_ignore_ascii_case("auto") || morph_config::GfxBackend::parse(e).is_some()
    });
    if !config.graphics.fallback.is_empty() && !gfx_recognized {
        anyhow::bail!(
            "graphics.fallback resolves to no known backend — fix the chain or remove it \
             (unset means Morph OpenGL)"
        );
    }
    for backend in &gfx_chain {
        if *backend != morph_config::GfxBackend::OpenGL && !backend.supported_on_host() {
            crate::logger::log_warn(&format!(
                "graphics backend \"{}\" is not available on this platform — skipped",
                backend.as_str()
            ));
        }
    }
    if !gfx_chain.iter().any(|b| b.supported_on_host()) {
        anyhow::bail!(
            "graphics.fallback resolves to no backend supported on this platform — \
             add \"opengl\" to the chain"
        );
    }
    crate::logger::log_key(
        "Graphics",
        &gfx_chain
            .iter()
            .map(|b| b.as_str())
            .collect::<Vec<_>>()
            .join(" → "),
    );
    if let Some(backend) = gfx_sokol {
        let gfx_first = gfx_chain.iter().find(|b| b.supported_on_host()) == gfx_sokol.as_ref();
        crate::logger::log_dim(&format!(
            "  sokol backend compiled in: {}{} (Morph OpenGL remains the fallback)",
            backend.as_str(),
            if gfx_first { " — chain head, sokol presents" } else { "" }
        ));
    }
    // Accessibility engine (accessibility.engine): config-selected like the
    // graphics chain, but an end-user feature — applies in any profile.
    // Unset/"none" compiles nothing; unknown names warn + drop; the
    // reserved "morph" own-engine name warns until it lands.
    if let Some(unknown) = config.accessibility.unknown_engine() {
        crate::logger::log_warn(&format!(
            "unknown accessibility engine \"{unknown}\" — ignored \
             (expected accesskit/morph/none)"
        ));
    }
    match config.accessibility.engine_enum() {
        morph_config::AccessibilityEngine::AccessKit => {
            crate::logger::log_key("Accessibility", "accesskit");
        }
        morph_config::AccessibilityEngine::Morph => {
            crate::logger::log_warn(
                "accessibility engine \"morph\" is reserved for Morph's own \
                 accessibility engine and is not available yet — building with \
                 no accessibility engine (use \"accesskit\" today)",
            );
        }
        morph_config::AccessibilityEngine::None => {}
    }
    // Entry window: the entry component wrapped in its layout chain,
    // with CSS layered outermost layout → … → entry subtree. Layout
    // graphs resolve from their own files, then merge into the entry
    // graph so the builder sees one module world per window.
    let css_cache_dir = layout.css_cache_dir();
    let mut entry_layout_graphs = Vec::new();
    for layout_file in &entry_layouts {
        let mut layout_graph =
            morph_parser::resolve_graph(layout_file, &cwd).inspect_err(|_e| {
                pb.finish_and_clear();
            })?;
        layout_graph.set_ns_base(canonical_src_root.clone());
        entry_layout_graphs.push(layout_graph);
    }
    let mut css_layers: Vec<CollectedCss> =
        entry_layout_graphs.iter().map(|g| collect_graph_css(g, &cwd, &css_cache_dir)).collect();
    css_layers.push(collect_graph_css(&graph, &cwd, &css_cache_dir));
    let (css_rules, css_keyframes, mut remote_css) = merge_css_layers(css_layers);
    let mut merged_entry_graph = graph;
    for layout_graph in entry_layout_graphs {
        merged_entry_graph.merge(layout_graph);
    }
    let windows = builder
        .build_with_graph_and_layouts(
            &merged_entry_graph,
            &entry_layouts,
            &css_rules,
            &css_keyframes,
        )
        .inspect_err(|_e| {
            pb.finish_and_clear();
        })?;
    // Feature defines scan every stylesheet that reaches any mount;
    // route layers accumulate into this alongside the entry rules.
    let mut feature_css_rules = css_rules.clone();
    pb.finish_and_clear();
    crate::logger::log_success(&format!("IR built — {} window(s)", windows.len()));

    // ── Generate C++ ──
    let gen_dir = layout.gen_dir();
    let gen_src_dir = layout.gen_src_dir();
    let pb = crate::logger::spinner("Generating C++...");
    // Route and layout files aren't in the entry import graph — lint
    // them explicitly below.
    {
        let mut lint_errors = 0;
        // The synthesized `/` route is the config entry, already linted
        // graph-aware above; a bare per-file pass here would lose imported
        // class/namespace context and report false positives. Layouts
        // join the same pass (entry layouts were linted with the entry
        // graph when the entry file itself is inside their subtree —
        // linting a layout file per-file is always safe, it has no
        // route props context to lose).
        let mut lint_targets: Vec<PathBuf> = Vec::new();
        for route in &routes {
            if entry_root_route && route.id == "/" {
                continue;
            }
            lint_targets.push(route.file.clone());
        }
        let mut seen_layouts: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for layout_file in entry_layouts.iter().chain(routes.iter().flat_map(|r| r.layouts.iter()))
        {
            if seen_layouts.insert(layout_file.clone()) {
                lint_targets.push(layout_file.clone());
            }
        }
        for file in &lint_targets {
            let content = match std::fs::read_to_string(file) {
                Ok(content) => content,
                Err(e) => anyhow::bail!("reading {}: {e}", file.display()),
            };
            let mut errors = morph_parser::linter::check(&content, &file.display().to_string());
            crate::lint_config::apply(&mut errors, &config.lint);
            for err in errors {
                if err.severity == "error" {
                    lint_errors += 1;
                    crate::logger::log_error(&format!(
                        "{}: {}: {} ({}:{})",
                        err.code,
                        err.message,
                        file.display(),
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
    // them — same rule as the entry build, no cross-route sharing),
    // with the route's layout chain merged in and CSS scoped to the
    // subtree: outermost layout → innermost layout → page/components.
    // A page stylesheet therefore never reaches sibling routes.
    // Namespaces rebase to the source root so `src/add/route.mx` can
    // import shared `src/components/…` via `../components/…`.
    let mut routes_ir: Vec<morph_codegen::cpp::RouteMountIR> = Vec::new();
    let mut fingerprint_graphs: Vec<morph_parser::ModuleGraph> = Vec::new();
    for route in &routes {
        let mut route_graph = morph_parser::resolve_graph(&route.file, &cwd).inspect_err(|_e| {
            pb.finish_and_clear();
        })?;
        route_graph.set_ns_base(canonical_src_root.clone());
        let mut layout_graphs = Vec::new();
        for layout_file in &route.layouts {
            let mut layout_graph =
                morph_parser::resolve_graph(layout_file, &cwd).inspect_err(|_e| {
                    pb.finish_and_clear();
                })?;
            layout_graph.set_ns_base(canonical_src_root.clone());
            layout_graphs.push(layout_graph);
        }
        let mut route_css_layers: Vec<CollectedCss> =
            layout_graphs.iter().map(|g| collect_graph_css(g, &cwd, &css_cache_dir)).collect();
        route_css_layers.push(collect_graph_css(&route_graph, &cwd, &css_cache_dir));
        // Per-layer rules for the segmented build (each layout segment
        // sees only the prefix up to its own layer); the merged lists
        // feed feature scanning and the legacy layout-free build.
        let layer_rules = layered_css_rules(&route_css_layers);
        let (route_css_rules, route_css_keyframes, route_remote) =
            merge_css_layers(route_css_layers);
        feature_css_rules.extend(route_css_rules.iter().cloned());
        for remote in route_remote {
            if !remote_css.iter().any(|(url, _)| url == &remote.0) {
                remote_css.push(remote);
            }
        }
        let mut merged_route_graph = route_graph;
        for layout_graph in layout_graphs {
            merged_route_graph.merge(layout_graph);
        }
        // Routes with layouts build as persistent segments (shared
        // layout instances survive navigation); layout-free routes keep
        // the legacy single-mount build.
        let built_mount = if route.layouts.is_empty() {
            builder
                .build_route_with_layouts(
                    &merged_route_graph,
                    route,
                    &route.layouts,
                    &route_css_rules,
                    &route_css_keyframes,
                )
                .map(|page| morph_codegen::cpp::RouteMountIR {
                    route: route.clone(),
                    page,
                    layouts: Vec::new(),
                })
        } else {
            builder
                .build_route_with_layout_segments(
                    &merged_route_graph,
                    route,
                    &route.layouts,
                    &layer_rules,
                    &route_css_keyframes,
                )
                .map(|built| morph_codegen::cpp::RouteMountIR {
                    route: route.clone(),
                    layouts: built
                        .layouts
                        .into_iter()
                        .map(|seg| morph_codegen::cpp::SegmentMountIR {
                            id: seg.id,
                            window: seg.window,
                        })
                        .collect(),
                    page: built.page,
                })
        };
        let route_mount = match built_mount {
            Ok(mount) => mount,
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
        routes_ir.push(route_mount);
        fingerprint_graphs.push(merged_route_graph);
    }
    // Companion TypeScript sources (raw contents feed the codegen
    // fingerprint below; translation + writing happens after emit).
    let fragment_inputs = collect_typescript_sources(&cwd, &merged_entry_graph)?;
    // `.svg` files baked into `<img>` scenes shape generated C++ just
    // like sources do, so their contents feed the fingerprint too.
    let svg_inputs = collect_svg_image_inputs(&windows, &routes_ir);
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
        &merged_entry_graph,
        &fingerprint_graphs,
        &routes,
        &remote_css,
        &fragment_inputs,
        &svg_inputs,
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
    let binary_path =
        bin_dir.join(format!("{}{}", clean_name, morph_build::target_exe_suffix()));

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
        // Cross builds (MORPH_BUILD_TARGET / MORPH_GPP) produce a different
        // binary from the same sources; keep their freshness independent.
        ("build_target".to_string(), morph_build::build_target().to_string()),
        // Debug vs release profiles differ by the agent bridge (and output
        // dir); the accessibility engine changes the define set. Both must
        // invalidate freshness independently.
        ("build_profile".to_string(), profile.to_string()),
        (
            "accessibility_engine".to_string(),
            config.accessibility.engine_enum().as_str().to_string(),
        ),
        (
            "morph_gpp".to_string(),
            std::env::var("MORPH_GPP").unwrap_or_default(),
        ),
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
    fs.scan(routes_ir.iter().flat_map(|r| r.all_windows()));
    // Stylesheet declarations enable features even when their classes apply
    // dynamically at runtime (docs/dev/bugs#2): the IR static style never
    // sees a runtime class swap, so the rules are scanned directly.
    for (_, rule) in &feature_css_rules {
        fs.scan_css_pairs(&rule.properties);
    }
    for mount in &routes_ir {
        let route = &mount.route;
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
    // Graphics: defines the sokol TUs + link libs iff a sokol backend was
    // selected. OpenGL-only chains contribute nothing here — the compile
    // and link lines are byte-identical to a pre-graphics build.
    let gfx_first = gfx_sokol.is_some()
        && gfx_chain.iter().find(|b| b.supported_on_host()) == gfx_sokol.as_ref();
    fs.note_graphics(gfx_sokol.map(|b| b.as_str()), gfx_first);
    // Agent bridge: debug profile only (`morph build`), never `--release`.
    // devrt gets MORPH_FEATURE_AGENT from morph_build::dev (always on).
    fs.note_agent(!release);
    // Accessibility engine: config-selected, any profile. Only engines
    // implemented today note a define; the reserved "morph" own engine
    // already warned above and compiles nothing yet.
    if config.accessibility.accesskit_enabled() {
        fs.note_accessibility(Some("accesskit"));
    }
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

/// Stylesheets collected from one module graph, in graph order.
pub(crate) struct CollectedCss {
    pub rules: Vec<(String, morph_parser::CssRule)>,
    pub keyframes: std::collections::HashMap<String, Vec<morph_parser::CssKeyframe>>,
    pub remote: Vec<(String, String)>,
}

/// Collect local + remote CSS imported by every module in `graph`
/// (mirrors the entry build: remote sheets fetch once into the cache,
/// a failed fetch warns and continues like a browser offline).
pub(crate) fn collect_graph_css(
    graph: &morph_parser::ModuleGraph,
    cwd: &Path,
    css_cache_dir: &Path,
) -> CollectedCss {
    let mut rules = Vec::new();
    let mut keyframes: std::collections::HashMap<String, Vec<morph_parser::CssKeyframe>> =
        std::collections::HashMap::new();
    let mut remote = Vec::new();
    let css_fetcher = morph_build::css_fetch::CssFetcher::new(css_cache_dir.to_path_buf()).silent();
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else { continue };
        for imp in &resolved.source.imports {
            if let morph_parser::MxImportKind::CssUrl { url } = &imp.kind {
                match css_fetcher.fetch_with_fonts(url) {
                    Some(text) if !text.is_empty() => {
                        if let Ok(data) = morph_parser::parse_css(&text) {
                            rules.extend(data.rules);
                            for (k, v) in data.keyframes {
                                keyframes.entry(k).or_default().extend(v);
                            }
                            remote.push((url.clone(), text));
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
                                rules.extend(data.rules);
                                for (k, v) in data.keyframes {
                                    keyframes.entry(k).or_default().extend(v);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
    CollectedCss { rules, keyframes, remote }
}

fn css_rule_key(selector: &str, rule: &morph_parser::CssRule) -> String {
    let decls =
        rule.properties.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(";");
    format!("{selector}\n{decls}\n{:?}", rule.media)
}

/// Per-layer rules for the segmented build: each segment at depth *i*
/// builds from the concatenation of layers `..=i`. Exact duplicates
/// within one layer keep their last position; duplicates across layers
/// must stay in both layers — an outer segment still needs the outer
/// copy, while the inner segment needs the duplicate at its later
/// cascade position so equal-specificity rules after it do not win.
pub(crate) fn layered_css_rules(
    layers: &[CollectedCss],
) -> Vec<Vec<(String, morph_parser::CssRule)>> {
    layers
        .iter()
        .map(|layer| {
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut kept: Vec<(String, morph_parser::CssRule)> = Vec::new();
            for (selector, rule) in layer.rules.iter().rev() {
                if seen.insert(css_rule_key(selector, rule)) {
                    kept.push((selector.clone(), rule.clone()));
                }
            }
            kept.reverse();
            kept
        })
        .collect()
}

/// Merge CSS layers outermost-first into one ordered rule list.
///
/// Order is the cascade's tie-breaker: normal specificity still wins
/// first, then the later layer (inner layout over outer, page over
/// layout, components over the page). Exact duplicates keep their
/// *last* occurrence: identical declarations at a later position must
/// retain that later cascade position (an inner copy dropped in favor
/// of the outer position would lose ties to rules emitted between them).
pub(crate) fn merge_css_layers(
    layers: Vec<CollectedCss>,
) -> (
    Vec<(String, morph_parser::CssRule)>,
    std::collections::HashMap<String, Vec<morph_parser::CssKeyframe>>,
    Vec<(String, String)>,
) {
    let mut all_rules: Vec<(String, morph_parser::CssRule)> = Vec::new();
    let mut keyframes: std::collections::HashMap<String, Vec<morph_parser::CssKeyframe>> =
        std::collections::HashMap::new();
    let mut remote: Vec<(String, String)> = Vec::new();
    for layer in layers {
        all_rules.extend(layer.rules);
        for (name, kfs) in layer.keyframes {
            let entry = keyframes.entry(name).or_default();
            for kf in kfs {
                let duplicate =
                    entry.iter().any(|e| e.offset == kf.offset && e.properties == kf.properties);
                if !duplicate {
                    entry.push(kf);
                }
            }
        }
        for item in layer.remote {
            if !remote.iter().any(|(url, _)| url == &item.0) {
                remote.push(item);
            }
        }
    }
    let mut seen_rules: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rules: Vec<(String, morph_parser::CssRule)> = Vec::with_capacity(all_rules.len());
    for (selector, rule) in all_rules.into_iter().rev() {
        if seen_rules.insert(css_rule_key(&selector, &rule)) {
            rules.push((selector, rule));
        }
    }
    rules.reverse();
    (rules, keyframes, remote)
}

/// Contents of every `.svg` file baked into an `<img>` scene, keyed by
/// the resolved path the IR builder recorded (`__svg_src`). Editing one
/// must regenerate C++ even though no Morph source changed.
fn collect_svg_image_inputs(
    windows: &[morph_ir::IRWindow],
    routes_ir: &[morph_codegen::cpp::RouteMountIR],
) -> Vec<(String, String)> {
    fn walk(
        node: &morph_ir::IRNode,
        acc: &mut Vec<(String, String)>,
        seen: &mut std::collections::HashSet<String>,
    ) {
        if node.node_type == "svg" {
            if let Some(path) = node.attrs.get("__svg_src") {
                if seen.insert(path.clone()) {
                    let text = std::fs::read_to_string(path).unwrap_or_default();
                    acc.push((path.clone(), text));
                }
            }
        }
        for child in
            node.children.iter().chain(node.then_nodes.iter()).chain(node.else_nodes.iter())
        {
            walk(child, acc, seen);
        }
        if let Some(template) = &node.item_template {
            walk(template, acc, seen);
        }
    }
    let mut acc = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for window in windows.iter().map(|w| w).chain(routes_ir.iter().flat_map(|r| r.all_windows())) {
        for node in &window.nodes {
            walk(node, &mut acc, &mut seen);
        }
    }
    acc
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
    extra_graphs: &[morph_parser::ModuleGraph],
    routes: &[morph_parser::routes::RouteEntry],
    remote_css: &[(String, String)],
    fragment_inputs: &[(PathBuf, String)],
    svg_inputs: &[(String, String)],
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
        ("generated_layout".to_string(), "src/app.cpp-v4".to_string()),
    ];
    // All transitive modules in the entry graph plus every route graph
    // (layouts and page-only imports ride along in the latter).
    let mut seen_modules: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for module_path in graph.all_paths().chain(extra_graphs.iter().flat_map(|g| g.all_paths())) {
        if !seen_modules.insert(module_path.clone()) {
            continue;
        }
        let text = std::fs::read_to_string(module_path).unwrap_or_default();
        owned.push((module_path.display().to_string(), text));
    }
    // Route files aren't in the import graph but shape generated mounts,
    // and adding/removing a layout changes the wrap without touching
    // any single file's text — fingerprint the chain itself too.
    for route in routes {
        let text = std::fs::read_to_string(&route.file).unwrap_or_default();
        owned.push((format!("route:{}", route.file.display()), text));
        let chain =
            route.layouts.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("|");
        owned.push((format!("layouts:{}", route.id), chain));
    }
    // Local CSS / C++ imports referenced from any graph module (a style
    // change must regenerate just like a code change).
    let mut css_modules: Vec<&morph_parser::ResolvedModule> = Vec::new();
    let mut seen_css_modules: std::collections::HashSet<&Path> = std::collections::HashSet::new();
    for g in std::iter::once(graph).chain(extra_graphs.iter()) {
        for mod_path in g.all_paths() {
            if seen_css_modules.insert(mod_path.as_path()) {
                if let Some(resolved) = g.get(mod_path) {
                    css_modules.push(resolved);
                }
            }
        }
    }
    for resolved in css_modules {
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
    for (path, text) in svg_inputs {
        owned.push((format!("svg:{path}"), text.clone()));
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
    fn css_layers_keep_last_duplicate_for_cascade_ties() {
        fn layer(rules: &[(&str, &str, &str)]) -> CollectedCss {
            CollectedCss {
                rules: rules
                    .iter()
                    .map(|(selector, prop, val)| {
                        (
                            (*selector).to_string(),
                            morph_parser::CssRule {
                                selector: (*selector).to_string(),
                                properties: vec![((*prop).to_string(), (*val).to_string())],
                                media: None,
                            },
                        )
                    })
                    .collect(),
                keyframes: std::collections::HashMap::new(),
                remote: Vec::new(),
            }
        }
        fn winning_color(rules: &[(String, morph_parser::CssRule)]) -> Option<String> {
            let mut winner = None;
            for (selector, rule) in rules {
                if selector == ".a" || selector == ".b" {
                    for (prop, val) in &rule.properties {
                        if prop == "color" {
                            winner = Some(val.clone());
                        }
                    }
                }
            }
            winner
        }
        // Outer `.a{red}` then `.b{green}`; inner `.b{blue}` then the
        // same `.a{red}`. On `.a.b` the inner duplicate is emitted after
        // `.b{blue}` and must win; dropping it at the outer position
        // would leave blue as the last equal-specificity declaration.
        let outer = layer(&[(".a", "color", "red"), (".b", "color", "green")]);
        let inner = layer(&[(".b", "color", "blue"), (".a", "color", "red")]);

        let (merged, _, _) = merge_css_layers(vec![
            CollectedCss {
                rules: outer.rules.clone(),
                keyframes: std::collections::HashMap::new(),
                remote: Vec::new(),
            },
            CollectedCss {
                rules: inner.rules.clone(),
                keyframes: std::collections::HashMap::new(),
                remote: Vec::new(),
            },
        ]);
        assert_eq!(winning_color(&merged).as_deref(), Some("red"), "{merged:?}");
        assert_eq!(merged.len(), 3, "{merged:?}");

        let layers = layered_css_rules(&[outer, inner]);
        let prefix: Vec<(String, morph_parser::CssRule)> =
            layers.iter().flat_map(|l| l.iter().cloned()).collect();
        assert_eq!(prefix.len(), 4, "{prefix:?}");
        assert_eq!(winning_color(&prefix).as_deref(), Some("red"), "{prefix:?}");

        // Within one layer, an earlier duplicate is dropped in favor of
        // its last occurrence so intervening rules keep their order.
        let within = layered_css_rules(&[layer(&[
            (".a", "color", "red"),
            (".b", "color", "blue"),
            (".a", "color", "red"),
        ])]);
        assert_eq!(within[0].len(), 2, "{within:?}");
        assert_eq!(within[0].last().unwrap().0, ".a", "{within:?}");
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
