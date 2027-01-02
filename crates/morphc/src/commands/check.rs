use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use morph_parser::LintError;

/// Capability order for `morph check` SVG attribution output — matches
/// scene feature discovery order and runtime define order.
const SVG_FEATURE_ORDER: &[&str] = &[
    "path", "arc", "stroke", "use", "gradient", "clip", "mask", "pattern", "text", "image",
    "nested",
];

/// Aggregate inline-`<svg>` capability usage across checked files. Returns one
/// line per capability, e.g.
/// `svg-gradient: linearGradient used by 3 files → +gradient math`.
fn svg_feature_attribution(files: &[(String, String)]) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut labels: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (filename, content) in files {
        let Ok(src) = morph_parser::parse_mx_str(content, filename) else { continue };
        let usage = morph_ir::scan_inline_svg_usage(&src);
        for (cap, used_labels) in usage.capabilities {
            if used_labels.is_empty() {
                continue;
            }
            *counts.entry(cap.clone()).or_default() += 1;
            labels.entry(cap).or_default().extend(used_labels);
        }
    }
    let mut ordered: Vec<String> = SVG_FEATURE_ORDER
        .iter()
        .filter(|cap| counts.contains_key(**cap))
        .map(|cap| (*cap).to_string())
        .collect();
    for cap in counts.keys() {
        if !ordered.contains(cap) {
            ordered.push(cap.clone());
        }
    }
    ordered
        .into_iter()
        .map(|cap| {
            let n = counts.get(&cap).copied().unwrap_or(0);
            let files_word = if n == 1 { "file" } else { "files" };
            let used_labels = labels
                .get(&cap)
                .map(|set| set.iter().cloned().collect::<Vec<_>>().join("/"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| cap.clone());
            format!("svg-{cap}: {used_labels} used by {n} {files_word} → +{cap} math")
        })
        .collect()
}

/// True for files Morph will lint (strict TS/TSX + .mx). JS-family files are
/// intentionally excluded so they don't silently pass. Ambient declaration
/// files (`*.d.ts`, e.g. JSX namespace shims) are type-only — builds exclude
/// them from translation, so linting them against the translatable surface
/// would only produce bogus errors.
fn is_source_file(path: &Path) -> bool {
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".d.ts")) {
        return false;
    }
    path.extension().and_then(|e| e.to_str()).is_some_and(morph_config::is_supported_source_ext)
}

/// Files `morph check` covers: modules plus plain stylesheets (unknown
/// dropped properties warn per file). Entries and graphs stay
/// module-only; stylesheets ride along for diagnostics.
fn is_checkable_file(path: &Path) -> bool {
    if is_source_file(path) {
        return true;
    }
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "css")
}

/// Accept one explicitly selected file for checking. Unsupported extensions
/// are hard errors rather than silently skipped or linted.
fn push_source_file(files: &mut Vec<PathBuf>, path: PathBuf) -> Result<()> {
    if is_checkable_file(&path) {
        files.push(path);
        Ok(())
    } else {
        Err(anyhow::anyhow!(morph_config::validate_entry_ext(&path).unwrap_err()))
    }
}

fn cache_path(cwd: &Path) -> PathBuf {
    let proj_cache =
        crate::layout::ProjectLayout::new(cwd.to_path_buf()).cache_dir().join("lint_cache.json");
    if cwd.join(".morph").exists() {
        proj_cache
    } else {
        // fallback to global cache
        morph_cache::global_cache_root().map_or_else(
            |_| std::env::temp_dir().join("morph_lint_cache.json"),
            |p| p.join("cache").join("lint_cache.json"),
        )
    }
}

/// Cache entries are valid only for the linter that produced them. Include
/// the executable's modification time so rebuilding `morph` with changed
/// rules cannot reuse stale diagnostics. The explicit version still covers
/// filesystems with coarse or missing timestamps.
fn lint_cache_namespace() -> String {
    let stamp = std::env::current_exe()
        .ok()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    format!("v15:{stamp}")
}

fn load_cache(path: &Path) -> HashMap<String, (String, Vec<LintError>)> {
    if let Ok(data) = std::fs::read_to_string(path) {
        if let Ok(map) = serde_json::from_str(&data) {
            return map;
        }
    }
    HashMap::new()
}

fn save_cache(path: &Path, cache: &HashMap<String, (String, Vec<LintError>)>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(data) = serde_json::to_string_pretty(cache) {
        let _ = std::fs::write(path, data);
    }
}

type LocalCss =
    (Vec<(String, morph_parser::CssRule)>, HashMap<String, Vec<morph_parser::CssKeyframe>>);

/// Collect CSS rules imported by graph modules. Remote URLs are skipped:
/// check is offline and a failed fetch is non-fatal during build too.
fn collect_local_css(graph: &morph_parser::ModuleGraph, cwd: &Path) -> LocalCss {
    let mut rules = Vec::new();
    let mut keyframes: HashMap<String, Vec<morph_parser::CssKeyframe>> = HashMap::new();
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else { continue };
        for imp in &resolved.source.imports {
            let morph_parser::MxImportKind::CssLocal { path } = &imp.kind else {
                continue;
            };
            for cand in [resolved.dir.join(path), cwd.join(path)] {
                if cand.exists() {
                    if let Ok(text) = std::fs::read_to_string(&cand) {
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
    (rules, keyframes)
}

/// Local CSS layers for a layout-wrapped build: outermost layout →
/// innermost layout → page/entry subtree, in graph order.
fn local_css_layers(
    graphs: &[&morph_parser::ModuleGraph],
    cwd: &Path,
) -> Vec<crate::commands::build::CollectedCss> {
    graphs
        .iter()
        .map(|g| {
            let (rules, keyframes) = collect_local_css(g, cwd);
            crate::commands::build::CollectedCss { rules, keyframes, remote: Vec::new() }
        })
        .collect()
}

/// Local CSS for a layout-wrapped build: layers arrive outermost
/// layout → innermost layout → page/entry subtree, merged with the
/// same dedup + ordering `morph build` applies.
fn layered_local_css(graphs: &[&morph_parser::ModuleGraph], cwd: &Path) -> LocalCss {
    let layers = local_css_layers(graphs, cwd);
    let (rules, keyframes, _) = crate::commands::build::merge_css_layers(layers);
    (rules, keyframes)
}

/// Resolve a layout file's graph rebased at the source root.
fn layout_graph(
    layout_file: &Path,
    cwd: &Path,
    canonical_src_root: &Path,
) -> Result<morph_parser::ModuleGraph> {
    let mut graph = morph_parser::resolve_graph(layout_file, cwd)?;
    graph.set_ns_base(canonical_src_root.to_path_buf());
    Ok(graph)
}

/// Build the same IR `morph build` would build, without generating or
/// compiling C++. Everything check can catch here would otherwise fail
/// after the user has already seen `All files passed`.
fn preflight(cwd: &Path, entry_path: &Path, graph: &morph_parser::ModuleGraph) -> Result<()> {
    let config_path = cwd.join("morph.config.json");
    let config = morph_config::MorphConfig::from_file(&config_path)?;
    let type_mode: morpher::TypeMode =
        config.type_mode.parse().map_err(|e: String| anyhow::anyhow!(e))?;
    let builder = morph_ir::IRBuilder::new()
        .with_type_mode(type_mode)
        .with_project_root(cwd.to_path_buf())
        .with_env(config.env.clone())
        .with_app_id(morph_config::clean_app_name(&config.name))
        .with_app_renderer(config.renderer.clone())
        .with_app_window(config.window.title.clone(), config.window.width, config.window.height);
    let src_root = morph_parser::routes::resolve_src_root(cwd, entry_path);
    let canonical = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
    // Entry window with its layout chain wrapped, exactly like build.
    let entry_layouts = morph_parser::routes::layout_chain(&src_root, entry_path);
    let mut entry_layout_graphs = Vec::new();
    for layout_file in &entry_layouts {
        entry_layout_graphs.push(layout_graph(layout_file, cwd, &canonical)?);
    }
    let mut entry_layers: Vec<&morph_parser::ModuleGraph> = entry_layout_graphs.iter().collect();
    entry_layers.push(graph);
    let (css_rules, css_keyframes) = layered_local_css(&entry_layers, cwd);
    let mut merged_entry = graph.clone();
    for layout_graph in entry_layout_graphs {
        merged_entry.merge(layout_graph);
    }
    merged_entry.set_ns_base(canonical.clone());
    builder.build_with_graph_and_layouts(
        &merged_entry,
        &entry_layouts,
        &css_rules,
        &css_keyframes,
    )?;
    // Route files are separate graphs; they compile into the same binary and
    // fail the build after lint, so validate them here too — wrapped in
    // their own layout chains with subtree-scoped CSS.
    let routes = morph_parser::routes::scan_routes(&src_root);
    morph_parser::routes::validate_routes(&routes).map_err(|e| anyhow::anyhow!("{e}"))?;
    for route in &routes {
        let mut route_graph = morph_parser::resolve_graph(&route.file, cwd)?;
        route_graph.set_ns_base(canonical.clone());
        let mut layout_graphs = Vec::new();
        for layout_file in &route.layouts {
            layout_graphs.push(layout_graph(layout_file, cwd, &canonical)?);
        }
        let mut layers: Vec<&morph_parser::ModuleGraph> = layout_graphs.iter().collect();
        layers.push(&route_graph);
        let collected_layers = local_css_layers(&layers, cwd);
        let layer_rules = crate::commands::build::layered_css_rules(&collected_layers);
        let (route_rules, route_keyframes, _) =
            crate::commands::build::merge_css_layers(collected_layers);
        let mut merged_route = route_graph;
        for layout_graph in layout_graphs {
            merged_route.merge(layout_graph);
        }
        // Segmented (persistent-layout) validation mirrors build:
        // slot renders exactly once, outside lists, per segment.
        if route.layouts.is_empty() {
            builder
                .build_route_with_layouts(
                    &merged_route,
                    route,
                    &route.layouts,
                    &route_rules,
                    &route_keyframes,
                )
                .map_err(|e| anyhow::anyhow!("route `{}`: {e}", route.id))?;
        } else {
            builder
                .build_route_with_layout_segments(
                    &merged_route,
                    route,
                    &route.layouts,
                    &layer_rules,
                    &route_keyframes,
                )
                .map_err(|e| anyhow::anyhow!("route `{}`: {e}", route.id))?;
        }
    }
    Ok(())
}

// Long lint pipeline: collect → cache → graph → report.
// Function kept whole to preserve check ordering.
#[allow(clippy::too_many_lines)]
pub(crate) fn run(path: Option<&PathBuf>, entry: Option<String>, _migrate: bool) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let mut mx_files: Vec<PathBuf> = Vec::new();
    let mut project_root: Option<PathBuf> = None;

    // Load project lint policy early so both the cache path and the graph
    // pass report through the same suppression/severity rules.
    let config_path = cwd.join("morph.config.json");
    let mut lint_config = morph_config::LintConfig::default();
    if config_path.exists() {
        let config = morph_config::MorphConfig::from_file(&config_path)?;
        crate::lint_config::validate(&config.lint)?;
        lint_config = config.lint;
    }

    if let Some(p) = path {
        let resolved = if p.is_absolute() { p.clone() } else { cwd.join(p) };
        if !resolved.exists() {
            anyhow::bail!("Path not found: {}", p.display());
        }
        if resolved.is_file() {
            push_source_file(&mut mx_files, resolved)?;
        } else if resolved.is_dir() {
            project_root = Some(resolved.clone());
            let src_dir = resolved.join("src");
            let search_root = if src_dir.exists() { src_dir } else { resolved };
            for e in
                walkdir::WalkDir::new(&search_root).into_iter().filter_map(std::result::Result::ok)
            {
                if is_checkable_file(e.path()) {
                    mx_files.push(e.path().to_path_buf());
                }
            }
        }
    } else {
        let config_path = cwd.join("morph.config.json");
        if config_path.exists() {
            let config = morph_config::MorphConfig::from_file(&config_path)?;
            let entry_val = entry.clone().unwrap_or_else(|| config.entry.clone());
            let src_dir = cwd.join("src");
            if src_dir.exists() {
                for e in
                    walkdir::WalkDir::new(&src_dir).into_iter().filter_map(std::result::Result::ok)
                {
                    if is_checkable_file(e.path()) {
                        mx_files.push(e.path().to_path_buf());
                    }
                }
            }
            let entry_path = cwd.join(&entry_val);
            // An explicit or configured entry is a build requirement: check
            // must not report success when the entry cannot build.
            if !entry_path.is_file() {
                anyhow::bail!("Entry file not found: {}", entry_path.display());
            }
            if let Err(msg) = morph_config::validate_entry_ext(&entry_path) {
                anyhow::bail!(msg);
            }
            if is_checkable_file(&entry_path) && !mx_files.contains(&entry_path) {
                mx_files.push(entry_path);
            }
            project_root = Some(cwd.clone());
        } else {
            let src_dir = cwd.join("src");
            if src_dir.exists() {
                for e in
                    walkdir::WalkDir::new(&src_dir).into_iter().filter_map(std::result::Result::ok)
                {
                    if is_checkable_file(e.path()) {
                        mx_files.push(e.path().to_path_buf());
                    }
                }
            } else {
                for e in walkdir::WalkDir::new(&cwd)
                    .max_depth(2)
                    .into_iter()
                    .filter_map(std::result::Result::ok)
                {
                    if is_checkable_file(e.path()) {
                        mx_files.push(e.path().to_path_buf());
                    }
                }
            }
        }
    }

    let display_root = project_root
        .as_ref()
        .map_or_else(|| cwd.display().to_string(), |p| p.display().to_string());
    crate::logger::log_banner("Morph Check — Lint Source Files");
    if mx_files.len() == 1 {
        crate::logger::log_step(&format!("Checking {}", mx_files[0].display()));
    } else {
        crate::logger::log_step(&format!(
            "Checking {} file(s) in {}",
            mx_files.len(),
            display_root
        ));
    }

    if mx_files.is_empty() {
        crate::logger::log_warn("No supported source files found (.ts/.tsx/.mx).");
        if let Some(root) = project_root {
            crate::logger::log_dim(&format!("Searched: {}", root.display()));
        } else {
            crate::logger::log_dim(&format!("Searched: {}/src", cwd.display()));
        }
        println!();
        return Ok(());
    }

    // ── Stylesheets imported by checked modules ride along, so one pass
    // covers the whole project surface (remote URLs excluded — they are
    // fetched at build time and may not exist statically).
    // Declared up here: the follow-up below reports missing files into it.
    let mut all_errors: Vec<LintError> = Vec::new();
    // Resolve the module graph before per-file linting: imported rest
    // signatures decide whether spread calls into another module lower.
    let check_entry = resolve_check_entry(&cwd, path, entry.as_deref());
    let mut resolved_graph: Option<morph_parser::ModuleGraph> = None;
    let mut graph_error: Option<anyhow::Error> = None;
    if let Some(entry_path) = &check_entry {
        match morph_parser::resolve_graph(entry_path, &cwd) {
            Ok(mut graph) => {
                let src_root = morph_parser::routes::resolve_src_root(&cwd, entry_path);
                let canonical = src_root.canonicalize().unwrap_or(src_root);
                graph.set_ns_base(canonical);
                resolved_graph = Some(graph);
            }
            Err(e) => graph_error = Some(e),
        }
    }
    {
        let snapshot = mx_files.clone();
        for f in &snapshot {
            let is_mx = f.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "mx");
            if !is_mx {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(f) else { continue };
            let filename =
                f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let Ok(src) = morph_parser::parse_mx_str(&content, &filename) else { continue };
            let dir = f.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| cwd.clone());
            for imp in &src.imports {
                if let morph_parser::MxImportKind::CssLocal { path } = &imp.kind {
                    for cand in [dir.join(path), cwd.join(path.clone())] {
                        if cand.is_file() && !mx_files.contains(&cand) {
                            mx_files.push(cand.clone());
                        }
                        if cand.is_file() {
                            break;
                        }
                    }
                }
            }
            let mut css_errors = morph_parser::css_lint::check_css_imports(f, &content, &cwd);
            crate::lint_config::apply(&mut css_errors, &lint_config);
            all_errors.extend(css_errors);
        }
    }

    // ── Lint cache (JSX errors) ──
    let cpath = cache_path(&cwd);
    let mut cache = load_cache(&cpath);
    let mut cache_dirty = false;
    let mut contents: HashMap<String, String> = HashMap::new();
    let mut ok_files = Vec::new();
    let cache_namespace = lint_cache_namespace();

    for f in &mx_files {
        let content = std::fs::read_to_string(f)?;
        // Imported rest shapes change which spread calls are valid, so
        // they are part of the cache key alongside the file content.
        let imported_rest = resolved_graph
            .as_ref()
            .map(|graph| morph_parser::linter::imported_rest_signatures(graph, f))
            .unwrap_or_default();
        let imported_enums = resolved_graph
            .as_ref()
            .map(|graph| morph_parser::linter::imported_enum_exports(graph, f))
            .unwrap_or_default();
        let imported_classes = resolved_graph
            .as_ref()
            .map(|graph| morph_parser::linter::imported_class_exports(graph, f))
            .unwrap_or_default();
        let hash = morph_cache::sha256_bytes(
            format!(
                "{cache_namespace}:{content}:{}:{}:{}",
                imported_rest.fingerprint(),
                morph_parser::linter::enum_exports_fingerprint(&imported_enums),
                imported_classes.fingerprint()
            )
            .as_bytes(),
        );
        let key = f.display().to_string();
        contents.insert(key.clone(), content.clone());

        // Stylesheets get the CSS lint (unknown dropped properties);
        // everything else goes through the module checker.
        let is_css = f.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "css");
        let mut errors = if let Some((cached_hash, cached_errors)) = cache.get(&key) {
            if cached_hash == &hash {
                // cache hit — reuse
                cached_errors.clone()
            } else {
                let errs = if is_css {
                    morph_parser::css_lint::check_css_file(&content, &key)
                } else {
                    morph_parser::linter::check_with_imports_and_enums(
                        &content,
                        &key,
                        &imported_rest,
                        &imported_enums,
                        &imported_classes,
                    )
                };
                cache.insert(key.clone(), (hash.clone(), errs.clone()));
                cache_dirty = true;
                errs
            }
        } else {
            let errs = if is_css {
                morph_parser::css_lint::check_css_file(&content, &key)
            } else {
                morph_parser::linter::check_with_imports_and_enums(
                    &content,
                    &key,
                    &imported_rest,
                    &imported_enums,
                    &imported_classes,
                )
            };
            cache.insert(key.clone(), (hash.clone(), errs.clone()));
            cache_dirty = true;
            errs
        };
        crate::lint_config::apply(&mut errors, &lint_config);

        if errors.is_empty() {
            ok_files.push(f.clone());
        } else {
            all_errors.extend(errors);
        }
    }

    if cache_dirty {
        save_cache(&cpath, &cache);
    }

    // ── Cross-file component validation over the resolved module graph ──
    // Single-file lints accept imported names without prop checks; the graph
    // pass resolves them to declarations so prop mismatches surface here.
    if let Some(graph) = resolved_graph.as_ref() {
        let mut graph_errors = morph_parser::linter::lint_graph(graph);
        crate::lint_config::apply(&mut graph_errors, &lint_config);
        for err in graph_errors {
            let duplicate = all_errors.iter().any(|e| {
                e.code == err.code
                    && e.file_path == err.file_path
                    && e.line == err.line
                    && e.col == err.col
                    && e.message == err.message
            });
            if !duplicate {
                all_errors.push(err);
            }
        }
    }

    // ── Per-file success for clean files ──
    for f in &ok_files {
        // Get component/import counts for nice message
        let content = contents.get(&f.display().to_string()).unwrap();
        let filename = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if let Ok(src) = morph_parser::parse_mx_str(content, &filename) {
            crate::logger::log_success(&format!(
                "{} — OK ({} component(s), {} import(s))",
                f.display(),
                src.components.len(),
                src.imports.len()
            ));
        } else {
            crate::logger::log_success(&format!("{} — OK", f.display()));
        }
    }

    // ── Display aggregated lint errors with Python-style code frames ──
    if !all_errors.is_empty() {
        crate::logger::log_lint_errors(&all_errors, &contents);
        let n_err = all_errors.iter().filter(|e| e.severity == "error").count();
        let n_warn = all_errors.len() - n_err;
        println!();
        if n_err > 0 {
            crate::logger::log_error(&format!(
                "{n_err} error(s), {n_warn} warning(s) — fix and save to hot reload"
            ));
            println!();
            anyhow::bail!("check failed with {n_err} error(s)");
        }
        crate::logger::log_warn(&format!("{n_warn} warning(s)."));
        println!();
    }

    if let Some(err) = graph_error {
        println!();
        crate::logger::log_error(&format!("cannot resolve module graph: {err}"));
        for cause in err.chain().skip(1) {
            crate::logger::log_dim(&format!("  caused by: {cause}"));
        }
        println!();
        return Err(err);
    }

    // ── Build preflight: parser/linter/graph all passed, so build the same
    // IR `morph build` builds. IR-level failures (unknown imports, prop
    // mismatches, mid rules, …) must surface here, never after a green check.
    // Only a project entry has a meaningful build IR; checking one component
    // file from a larger project must stay a lint-only operation.
    let project_entry = project_entry(&cwd, entry.as_deref());
    let preflight_entry = match (path, &project_entry) {
        (Some(_), Some(project)) => {
            let same = check_entry
                .as_ref()
                .and_then(|p| std::fs::canonicalize(p).ok())
                .zip(std::fs::canonicalize(project).ok())
                .is_some_and(|(a, b)| a == b);
            same.then(|| project.clone())
        }
        (None, Some(project)) => Some(project.clone()),
        _ => None,
    };
    if let (Some(graph), Some(entry_path)) = (resolved_graph.as_ref(), preflight_entry.as_ref()) {
        let pb = crate::logger::spinner("Building IR (preflight)...");
        match preflight(&cwd, entry_path, graph) {
            Ok(()) => {
                pb.finish_and_clear();
                crate::logger::log_success("Build preflight passed — IR built");
            }
            Err(e) => {
                pb.finish_and_clear();
                crate::logger::log_error(&format!("build preflight failed: {e}"));
                for cause in e.chain().skip(1) {
                    crate::logger::log_dim(&format!("  caused by: {cause}"));
                }
                println!();
                return Err(e);
            }
        }
    }

    // ── SVG feature usage / size attribution ──
    // Aggregate inline-`<svg>` capabilities across checked sources so size
    // growth from an icon (path math) to a chart (gradient/clip/text math)
    // is visible at check time, matching build's per-capability defines.
    let svg_inputs: Vec<(String, String)> = mx_files
        .iter()
        .filter(|f| !f.extension().and_then(|e| e.to_str()).is_some_and(|e| e == "css"))
        .filter_map(|f| {
            contents.get(&f.display().to_string()).map(|c| (f.display().to_string(), c.clone()))
        })
        .collect();
    let svg_lines = svg_feature_attribution(&svg_inputs);
    if !svg_lines.is_empty() {
        crate::logger::log_info("SVG feature usage:");
        for line in &svg_lines {
            crate::logger::log_bullet(line);
        }
    }

    println!();
    crate::logger::log_success(&format!("All {} file(s) passed.", mx_files.len()));
    println!();
    Ok(())
}

/// The configured project entry, when `cwd` contains a project config.
/// Used to distinguish `morph check` (preflight the app) from
/// `morph check src/components/Card.mx` (lint one file). An explicit
/// `--entry` wins over the config value.
fn project_entry(cwd: &Path, entry: Option<&str>) -> Option<PathBuf> {
    let config = morph_config::MorphConfig::from_file(&cwd.join("morph.config.json")).ok()?;
    let entry = entry.unwrap_or(&config.entry);
    let entry = cwd.join(entry);
    (is_source_file(&entry) && entry.is_file()).then_some(entry)
}

/// Entry file for graph-aware checks: an explicitly selected supported source
/// wins, otherwise the project config entry (or the `--entry` override).
fn resolve_check_entry(cwd: &Path, path: Option<&PathBuf>, entry: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = path {
        let resolved = if p.is_absolute() { p.clone() } else { cwd.join(p) };
        if is_source_file(&resolved) && resolved.is_file() {
            return Some(resolved);
        }
    }
    let config_path = cwd.join("morph.config.json");
    let config = morph_config::MorphConfig::from_file(&config_path).ok()?;
    let entry_path = cwd.join(entry.unwrap_or(&config.entry));
    if is_source_file(&entry_path) && entry_path.is_file() {
        Some(entry_path)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_check_project(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("morph_check_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        root
    }

    #[test]
    fn ambient_declaration_files_are_not_linted() {
        // env.d.ts-style JSX shims are type-only; builds exclude them
        // from translation, so check must not lint them either.
        assert!(!is_source_file(Path::new("src/env.d.ts")));
        assert!(!is_checkable_file(Path::new("src/env.d.ts")));
        assert!(is_source_file(Path::new("src/App.tsx")));
        assert!(is_source_file(Path::new("src/util.ts")));
        assert!(is_source_file(Path::new("src/App.mx")));
    }

    #[test]
    fn explicit_js_source_is_a_hard_error() {
        let root = scratch_check_project("js");
        let path = root.join("src/app.js");
        std::fs::write(&path, "let x = 1;\n").unwrap();
        let mut files = Vec::new();
        let err = push_source_file(&mut files, path).unwrap_err();
        assert!(err.to_string().contains("app.js"), "{err}");
        assert!(files.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn check_entry_accepts_typescript_but_not_javascript() {
        let root = scratch_check_project("entry");
        let ts_entry = root.join("src/App.tsx");
        let js_entry = root.join("src/app.js");
        std::fs::write(&ts_entry, "export default function App() { return <div/> }\n").unwrap();
        std::fs::write(&js_entry, "let x = 1;\n").unwrap();
        std::fs::write(root.join("morph.config.json"), r#"{"entry": "src/app.js"}"#).unwrap();
        assert_eq!(
            resolve_check_entry(&root, Some(&PathBuf::from("src/App.tsx")), None),
            Some(ts_entry)
        );
        assert_eq!(resolve_check_entry(&root, Some(&PathBuf::from("src/app.js")), None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn entry_override_applies_to_graph_and_preflight() {
        let root = scratch_check_project("override");
        let configured = root.join("src/App.tsx");
        let overridden = root.join("src/Other.tsx");
        std::fs::write(&configured, "export default function App() { return <div/> }\n").unwrap();
        std::fs::write(&overridden, "export default function App() { return <div/> }\n").unwrap();
        std::fs::write(root.join("morph.config.json"), r#"{"entry": "src/App.tsx"}"#).unwrap();

        assert_eq!(project_entry(&root, None), Some(configured));
        assert_eq!(project_entry(&root, Some("src/Other.tsx")), Some(overridden.clone()));
        assert_eq!(resolve_check_entry(&root, None, Some("src/Other.tsx")), Some(overridden));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_feature_attribution_counts_files_and_names_used_elements() {
        let src_a = r#"
export default function A() {
  return (
    <body>
      <svg viewBox="0 0 10 10">
        <defs>
          <linearGradient id="g"><stop offset="0" stop-color="red" /><stop offset="1" stop-color="blue" /></linearGradient>
        </defs>
        <rect width="10" height="10" fill="url(#g)" />
      </svg>
    </body>
  )
}
"#;
        let src_b = r#"
export default function B() {
  return (
    <body>
      <svg viewBox="0 0 10 10">
        <defs>
          <linearGradient id="g"><stop offset="0" stop-color="red" /><stop offset="1" stop-color="blue" /></linearGradient>
        </defs>
        <rect width="10" height="10" fill="url(#g)" stroke="black" />
      </svg>
    </body>
  )
}
"#;
        let src_c = r#"
export default function C() {
  return (
    <body>
      <svg viewBox="0 0 10 10">
        <path d="M0 0 L10 10" stroke="black" />
      </svg>
    </body>
  )
}
"#;
        let files = vec![
            ("A.mx".to_string(), src_a.to_string()),
            ("B.mx".to_string(), src_b.to_string()),
            ("C.mx".to_string(), src_c.to_string()),
        ];
        let lines = svg_feature_attribution(&files);
        assert!(
            lines
                .iter()
                .any(|l| l == "svg-gradient: linearGradient used by 2 files → +gradient math"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "svg-stroke: stroke used by 2 files → +stroke math"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "svg-path: path used by 1 file → +path math"
                || l == "svg-path: path/rect used by 2 files → +path math"
                || l.starts_with("svg-path: ")),
            "{lines:?}"
        );
        // Fixed capability ordering: path before stroke before gradient.
        let pos = |prefix: &str| lines.iter().position(|l| l.starts_with(prefix)).unwrap();
        assert!(pos("svg-path:") < pos("svg-stroke:"));
        assert!(pos("svg-stroke:") < pos("svg-gradient:"));
    }

    #[test]
    fn svg_feature_attribution_is_silent_without_svg() {
        let files = vec![(
            "App.mx".to_string(),
            "export default function App() { return <div>hi</div> }\n".to_string(),
        )];
        assert!(svg_feature_attribution(&files).is_empty());
    }

    #[test]
    fn svg_feature_attribution_lists_text_image_and_nested_usage() {
        let src = r#"
export default function App() {
  return (
    <body>
      <svg viewBox="0 0 10 10">
        <text x="1" y="5" font-size="4">Hi</text>
        <image href="data:image/png;base64,AAAA" width="4" height="4" />
        <svg x="1" y="1" width="4" height="4"><rect width="2" height="2" /></svg>
      </svg>
    </body>
  )
}
"#;
        let lines = svg_feature_attribution(&[("App.mx".to_string(), src.to_string())]);
        assert!(
            lines.iter().any(|l| l == "svg-text: text used by 1 file → +text math"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "svg-image: image used by 1 file → +image math"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "svg-nested: svg used by 1 file → +nested math"),
            "{lines:?}"
        );
    }
}
