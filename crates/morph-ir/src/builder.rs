use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_span::GetSpan;

use crate::node::{IREvent, IRNode, IRWindow};
use crate::style::{IRStyle, Length};
use crate::tailwind::TailwindResolver;
use crate::transforms;
use morph_parser::css_registry;

pub struct IRBuilder {
    tailwind: TailwindResolver,
    counter: std::cell::Cell<usize>,
    type_mode: morpher::TypeMode,
    app_window: Option<(String, u32, u32)>,
    app_renderer: Option<String>,
    project_root: Option<PathBuf>,
    /// Build-time `import.meta.env` constants from `morph.config.json`.
    env: HashMap<String, String>,
    /// Cleaned app name for file-backed platform APIs (`morphStorage`).
    app_id: String,
}

/// Defense in depth: every embedded snippet is translated during IR
/// construction. If one still carries an internal unsupported marker, fail
/// `morph check` preflight instead of letting the marker reach codegen.
fn reject_unsupported_ir(window: &IRWindow, context: &str) -> anyhow::Result<()> {
    let serialized = serde_json::to_string(window)?;
    if let Some(kind) = morpher::first_unsupported_marker(&serialized) {
        anyhow::bail!(
            "mx-js-syntax: unsupported `{kind}` construct in {context}; this shape has no C++ lowering"
        );
    }
    Ok(())
}

/// Slot diagnostics from one segment build: where the slot sat in
/// the ancestor chain, and how often it rendered.
struct RouteBuildInfo {
    slot_ancestors: Vec<AncestorHint>,
    slot_count: usize,
    slot_in_list: bool,
}

/// One persistent layout segment: its identity is the layout module's
/// C++ namespace path (`_public::layout`), shared by every route
/// whose chain contains that layout file.
#[derive(Debug, Clone)]
pub struct LayoutSegmentIR {
    pub id: String,
    pub window: IRWindow,
}

/// A route built as persistent segments (see
/// [`IRBuilder::build_route_with_layout_segments`]).
#[derive(Debug, Clone)]
pub struct BuiltRouteSegments {
    pub page: IRWindow,
    pub layouts: Vec<LayoutSegmentIR>,
}

impl IRBuilder {
    pub fn new() -> Self {
        Self {
            tailwind: TailwindResolver::new(),
            counter: std::cell::Cell::new(0),
            type_mode: morpher::TypeMode::default(),
            app_window: None,
            app_renderer: None,
            project_root: None,
            env: HashMap::new(),
            app_id: "app".to_string(),
        }
    }

    /// Build-time `import.meta.env` constants threaded into embedded
    /// handlers, effects, and module initializers.
    #[must_use]
    pub fn with_env(mut self, env: HashMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// Per-app identity for file-backed platform APIs (`morphStorage`).
    /// Cleaned from `name` in `morph.config.json`; defaults to `"app"`.
    #[must_use]
    pub fn with_app_id(mut self, app_id: String) -> Self {
        self.app_id = app_id;
        self
    }

    /// App-wide window defaults from `[window]` config: title/width/height
    /// used when the entry has no `windowConfig` export (documented chain:
    /// call-site → file export → `[window]` config → built-in defaults).
    #[must_use]
    pub fn with_app_window(mut self, title: String, width: u32, height: u32) -> Self {
        self.app_window = Some((title, width, height));
        self
    }

    /// App-wide renderer from the top-level `renderer` config (`"flash"` or
    /// `"forge"`): every window built without an explicit per-window
    /// override inherits it. Falls back to `"flash"` when unset.
    #[must_use]
    pub fn with_app_renderer(mut self, renderer: String) -> Self {
        self.app_renderer = Some(renderer);
        self
    }

    /// Type mode for translating embedded logic (handlers, effects, globals).
    /// Defaults to inference; `morph build --types` overrides it.
    #[must_use]
    pub const fn with_type_mode(mut self, mode: morpher::TypeMode) -> Self {
        self.type_mode = mode;
        self
    }

    /// Project root for resolving user `.cpp` imports: the importing
    /// module's directory wins, the project root is the fallback (the same
    /// two-anchor rule component, CSS, and TS imports already use). Without
    /// it only the module directory is tried.
    #[must_use]
    pub fn with_project_root(mut self, root: PathBuf) -> Self {
        self.project_root = Some(root);
        self
    }

    /// Resolve a user `.cpp` import against the importing module's directory
    /// first, then the project root (docs/dev/bugs#3). An unresolvable path
    /// keeps the module-anchored form so the later compiler error points at
    /// the import as written.
    fn resolve_cpp_import(&self, base: &Path, raw: &str) -> PathBuf {
        let first = base.join(raw);
        if first.is_file() {
            return first.canonicalize().unwrap_or(first);
        }
        if let Some(root) = self.project_root.as_ref() {
            let second = root.join(raw);
            if second.is_file() {
                return second.canonicalize().unwrap_or(second);
            }
        }
        first.canonicalize().unwrap_or(first)
    }

    /// Assign the next flat `node_NNNN` id (Python-style global counter).
    fn next_id(&self) -> String {
        let n = self.counter.get();
        self.counter.set(n + 1);
        format!("node_{n:04}")
    }

    // Splitting this builder function risks behavior change.
    #[allow(clippy::too_many_lines)]
    pub fn build(
        &self,
        source: &morph_parser::MxSource,
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> Vec<IRWindow> {
        // Resolve CSS custom properties once, before any declaration is
        // applied: `var(--x)` values would otherwise fail every value
        // parser below and silently drop (e.g. panel backgrounds).
        let (resolved_css_rules, resolved_keyframes) =
            resolve_css_vars(css_rules, css_keyframes);
        let css_rules: &[(String, morph_parser::CssRule)] = &resolved_css_rules;
        let css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>> =
            &resolved_keyframes;
        let mut windows = Vec::new();
        // Ambient state map shared by every embedded-logic translation:
        // getters read signals, setters write them, reactive const lambdas
        // re-evaluate. Extended with component consts below, mirroring the
        // order Python builds its per-component translator state.
        let mut ambient_vars: HashMap<String, String> = HashMap::new();
        let mut ambient_types: HashMap<String, String> = HashMap::new();
        let mut fn_types: HashMap<String, String> = HashMap::new();
        let events: HashMap<String, String> = HashMap::new();
        let mut classes = Self::collect_module_classes(
            source,
            &InstanceFrame::root(PathBuf::from(&source.filename)),
        )
        .unwrap_or_default();
        for fd in &source.function_declarations {
            if let Some(sig) = callable_signature(&fd.source) {
                classes.functions.insert(fd.name.clone(), sig);
            }
        }
        let mut all_state: Vec<HashMap<String, String>> = Vec::new();
        for sv in source
            .state_vars
            .iter()
            .chain(source.components.iter().flat_map(|c| c.state_vars.iter()))
        {
            let mut m = HashMap::new();
            m.insert("getter".into(), sv.getter.clone());
            m.insert("setter".into(), sv.setter.clone());
            m.insert("init".into(), sv.init.clone());
            all_state.push(m);
            if !sv.getter.is_empty() {
                ambient_vars.insert(sv.getter.clone(), format!("__st_{}.get()", sv.getter));
                if let Some(ty) = infer_state_type(&sv.init) {
                    ambient_types.insert(sv.getter.clone(), ty);
                }
            }
            if !sv.setter.is_empty() {
                ambient_vars.insert(sv.setter.clone(), format!("__st_{}.set", sv.getter));
            }
        }
        let wc = source.window_config.as_ref();
        let mut extra_headers: Vec<String> = source.extra_headers.clone();
        // ── Module-level logic first (Python: function_declarations, global_vars) ──
        let mut premain: Vec<String> = Vec::new();
        for fd in &source.function_declarations {
            self.push_snippet(
                &mut premain,
                &mut extra_headers,
                &fd.source,
                &ambient_vars,
                &mut ambient_types,
                &events,
                &mut fn_types,
                None,
                false,
                &classes,
                &HashMap::new(),
            );
        }
        for gv in &source.global_vars {
            self.push_snippet(
                &mut premain,
                &mut extra_headers,
                gv,
                &ambient_vars,
                &mut ambient_types,
                &events,
                &mut fn_types,
                None,
                false,
                &classes,
                &HashMap::new(),
            );
        }
        // ── Component consts become reactive lambdas; later translations ──
        // see them as `name()` calls (Python: `auto x = []() { return …; };`).
        let mut reactive_consts: Vec<String> = Vec::new();
        let mut const_types: HashMap<String, String> = HashMap::new();
        for c in &source.components {
            for cst in &c.consts {
                if cst.name.is_empty() || cst.rhs.is_empty() {
                    continue;
                }
                let vars = if cst.local_bindings.is_empty() {
                    ambient_vars.clone()
                } else {
                    let mut vars = ambient_vars.clone();
                    for name in &cst.local_bindings {
                        vars.remove(name);
                    }
                    vars
                };
                let translated = self
                    .translate_expr(
                        &cst.rhs,
                        &vars,
                        &ambient_types,
                        &events,
                        &classes,
                        &HashMap::new(),
                    )
                    .map(|out| (out.body, out.includes, out.prelude, out.ty))
                    .or_else(|| {
                        self.translate_logic(
                            &cst.rhs,
                            &vars,
                            &ambient_types,
                            &events,
                            &classes,
                            &HashMap::new(),
                        )
                        .map(|out| (out.body, out.includes, String::new(), None))
                    });
                if let Some((body, includes, prelude, ty)) = translated {
                    let expr = body.trim().trim_end_matches(';').trim();
                    if expr.is_empty() {
                        continue;
                    }
                    extra_headers.extend(include_lines(&includes));
                    if !prelude.is_empty() && !premain.contains(&prelude) {
                        premain.push(prelude);
                    }
                    let collection_ty = collection_const_type(&cst.rhs, &classes);
                    let ty = reactive_const_type(&cst.rhs, ty.as_deref(), &ambient_types)
                        .or_else(|| collection_ty.clone())
                        .or_else(|| class_instance_type(&cst.rhs));
                    if let Some(ty) = ty {
                        const_types.insert(cst.name.clone(), ty.clone());
                        ambient_types.insert(cst.name.clone(), ty);
                    }
                    if let Some(collection_ty) = collection_ty {
                        // `m()` must return the same collection every time;
                        // a fresh value per call would drop every mutation.
                        premain.push(format!(
                            "auto {} = []() -> {}& {{ static {} value = ({}); return value; }};",
                            cst.name, collection_ty, collection_ty, expr
                        ));
                    } else {
                        premain.push(format!("auto {} = []() {{ return ({}); }};", cst.name, expr));
                    }
                    ambient_vars.insert(cst.name.clone(), format!("{}()", cst.name));
                    reactive_consts.push(cst.name.clone());
                }
            }
        }
        // ── Inner functions (module + component) with the extended map ──
        for f in source
            .inner_functions
            .iter()
            .chain(source.components.iter().flat_map(|c| c.inner_functions.iter()))
        {
            self.push_snippet(
                &mut premain,
                &mut extra_headers,
                &f.source,
                &ambient_vars,
                &mut ambient_types,
                &events,
                &mut fn_types,
                None,
                false,
                &classes,
                &HashMap::new(),
            );
        }
        // ── Effects: transpile callbacks now, emit `create_effect` later ──
        let mut all_effects: Vec<HashMap<String, String>> = Vec::new();
        for e in
            source.effects.iter().chain(source.components.iter().flat_map(|c| c.effects.iter()))
        {
            if let Some(out) = self.translate_logic(
                &e.callback,
                &ambient_vars,
                &ambient_types,
                &events,
                &classes,
                &HashMap::new(),
            ) {
                let lambda = out.body.trim().trim_end_matches(';').trim().to_string();
                if lambda.is_empty() {
                    continue;
                }
                extra_headers.extend(include_lines(&out.includes));
                let mut m = HashMap::new();
                m.insert("lambda".into(), lambda);
                m.insert("deps".into(), e.deps.clone());
                all_effects.push(m);
            }
        }
        extra_headers.sort();
        extra_headers.dedup();
        // Startup logs: module logs, then each component's body logs
        // (Python: per-component `body_logs` → window `startup_logs`).
        let mut startup_logs = source.console_logs.clone();
        for c in &source.components {
            for log in &c.console_logs {
                if !startup_logs.contains(log) {
                    startup_logs.push(log.clone());
                }
            }
        }
        let mut nodes = Vec::new();
        for comp in &source.components {
            nodes.push(self.build_node(
                &comp.jsx,
                css_rules,
                0,
                &[],
                &ambient_vars,
                &ambient_types,
                &classes,
                &mut extra_headers,
                css_keyframes,
            ));
        }
        extra_headers.sort();
        extra_headers.dedup();
        // Window identity: `windowConfig` export wins, `[window]` config
        // (`with_app_window`) is the fallback, built-ins last.
        let (app_title, app_w, app_h) = self
            .app_window
            .as_ref()
            .map_or_else(|| ("Morph App".to_string(), 800, 600), |(t, w, h)| (t.clone(), *w, *h));
        let mut window = IRWindow {
            window_id: self.next_id(),
            title: wc.map_or_else(|| app_title.clone(), |w| w.title.clone()),
            width: wc.map_or(app_w, |w| w.width),
            height: wc.map_or(app_h, |w| w.height),
            visible: true,
            min_width: wc.and_then(|w| w.min_width),
            max_width: wc.and_then(|w| w.max_width),
            min_height: wc.and_then(|w| w.min_height),
            max_height: wc.and_then(|w| w.max_height),
            modal: wc.is_some_and(|w| w.modal),
            renderer: self.app_renderer.clone().unwrap_or_else(|| "flash".into()),
            nodes: vec![],
            startup_logs,
            premain_functions: premain,
            module_init_calls: Vec::new(),
            extra_headers,
            state_vars: all_state,
            ref_vars: Vec::new(),
            reactive_consts,
            reactive_const_types: const_types,
            fn_return_types: fn_types,
            route_props: Vec::new(),
            effect_decls: all_effects,
            mutable_locals: Vec::new(),
            body_effects: Vec::new(),
            // Legacy single-file path: no shared store or channels (use
            // `build_with_graph`).
            shared_vars: Vec::new(),
            event_decls: Vec::new(),
            channel_subs: Vec::new(),
            mid_assignments: Vec::new(),
            module_bindings: Vec::new(),
            cpp_imports: source
                .cpp_imports
                .iter()
                .map(|ci| {
                    let base =
                        Path::new(&source.filename).parent().unwrap_or_else(|| Path::new("."));
                    let abs_path = self.resolve_cpp_import(base, &ci.path);
                    let mut m = HashMap::new();
                    m.insert("path".into(), abs_path.display().to_string());
                    m.insert("specifiers".into(), ci.specifiers.join(", "));
                    m
                })
                .collect(),
            keyframes: self.convert_keyframes(css_keyframes),
        };
        window.nodes = nodes;
        // Legacy infallible path: bake `.svg` images best-effort (the
        // graph/route builds below surface the same failures as errors).
        let module_dirs: Vec<PathBuf> = Path::new(&source.filename)
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .map(|d| vec![d.to_path_buf()])
            .unwrap_or_default();
        let _ = bake_svg_images(&mut window, &module_dirs, self.project_root.as_deref());
        windows.push(window);
        windows
    }

    /// Translate embedded JS/TS against ambient app state. `None` when the
    /// snippet does not parse or has no translatable content (the caller
    /// skips it, mirroring Python's per-block try/except).
    fn translate_logic(
        &self,
        source: &str,
        ambient_vars: &HashMap<String, String>,
        ambient_types: &HashMap<String, String>,
        events: &HashMap<String, String>,
        classes: &morpher::ClassMetadata,
        namespace_aliases: &HashMap<String, String>,
    ) -> Option<morpher::SnippetOutput> {
        self.translate_logic_opts(
            source,
            ambient_vars,
            ambient_types,
            events,
            false,
            classes,
            true,
            namespace_aliases,
        )
    }

    /// [`Self::translate_logic`] with control over parameter defaults.
    /// Project module functions are declared (defaults included) in
    /// `morph/api.h`, so their premain prototype must not repeat them.
    fn translate_logic_opts(
        &self,
        source: &str,
        ambient_vars: &HashMap<String, String>,
        ambient_types: &HashMap<String, String>,
        events: &HashMap<String, String>,
        omit_param_defaults: bool,
        classes: &morpher::ClassMetadata,
        hoist_program_vars: bool,
        namespace_aliases: &HashMap<String, String>,
    ) -> Option<morpher::SnippetOutput> {
        self.translate_logic_at(
            source,
            ambient_vars,
            ambient_types,
            events,
            omit_param_defaults,
            0,
            classes,
            hoist_program_vars,
            namespace_aliases,
        )
    }

    /// Translate a logic snippet at a C++ scope depth.
    ///
    /// Non-zero `indent` marks the snippet as living inside a function or
    /// lambda, so local declarations must not be emitted as module-scope
    /// `static` variables.
    fn translate_logic_at(
        &self,
        source: &str,
        ambient_vars: &HashMap<String, String>,
        ambient_types: &HashMap<String, String>,
        events: &HashMap<String, String>,
        omit_param_defaults: bool,
        indent: usize,
        classes: &morpher::ClassMetadata,
        hoist_program_vars: bool,
        namespace_aliases: &HashMap<String, String>,
    ) -> Option<morpher::SnippetOutput> {
        let options = morpher::TranslateOptions {
            type_mode: self.type_mode,
            state_vars: ambient_vars.clone(),
            state_types: ambient_types.clone(),
            namespace_aliases: namespace_aliases.clone(),
            classes: classes.clone(),
            omit_param_defaults,
            indent,
            hoist_program_vars,
            env: self.env.clone(),
            app_id: self.app_id.clone(),
            ..Default::default()
        };
        let rebased = rewrite_event_emits(source, events);
        morpher::translate_snippet(&rewrite_emit_for_js(&rebased), "snippet.ts", options)
            .ok()
            .filter(|out| !out.body.trim().is_empty())
            .map(|mut out| {
                out.body = rewrite_emit_for_cpp(&out.body);
                out
            })
    }

    /// Translate one standalone expression against ambient app state.
    /// Object and array literals stay expressions (consts previously
    /// disappeared when their RHS was parsed as a block statement).
    fn translate_expr(
        &self,
        source: &str,
        ambient_vars: &HashMap<String, String>,
        ambient_types: &HashMap<String, String>,
        events: &HashMap<String, String>,
        classes: &morpher::ClassMetadata,
        namespace_aliases: &HashMap<String, String>,
    ) -> Option<morpher::ExpressionOutput> {
        let options = morpher::TranslateOptions {
            type_mode: self.type_mode,
            state_vars: ambient_vars.clone(),
            state_types: ambient_types.clone(),
            namespace_aliases: namespace_aliases.clone(),
            classes: classes.clone(),
            env: self.env.clone(),
            app_id: self.app_id.clone(),
            ..Default::default()
        };
        let rebased = rewrite_event_emits(source, events);
        morpher::translate_expression(&rewrite_emit_for_js(&rebased), "snippet.ts", options)
            .ok()
            .filter(|out| !out.body.trim().is_empty())
            .map(|mut out| {
                out.body = rewrite_emit_for_cpp(&out.body);
                out
            })
    }

    /// Translate a statement-level snippet and splice its body into `premain`
    /// with external linkage (mirrors Python's `strip_static_function`).
    /// With `wrap_ns`, the body is wrapped in its defining file's
    /// namespace first (identical wrapped bodies dedupe); without it the
    /// legacy flat emission is kept (single-file builds have no imports).
    #[allow(clippy::too_many_arguments)]
    fn push_snippet(
        &self,
        premain: &mut Vec<String>,
        extra_headers: &mut Vec<String>,
        source: &str,
        ambient_vars: &HashMap<String, String>,
        ambient_types: &mut HashMap<String, String>,
        events: &HashMap<String, String>,
        fn_types: &mut HashMap<String, String>,
        wrap_ns: Option<&str>,
        omit_param_defaults: bool,
        classes: &morpher::ClassMetadata,
        namespace_aliases: &HashMap<String, String>,
    ) {
        if let Some(out) = self.translate_logic_opts(
            source,
            ambient_vars,
            ambient_types,
            events,
            omit_param_defaults,
            classes,
            false,
            namespace_aliases,
        ) {
            fn_types.extend(out.fn_return_types.iter().map(|(k, v)| (k.clone(), v.clone())));
            // Function return types are ambient to later snippets in the
            // same translation unit: a factory that returns a class value
            // must let its callers choose `->`/accessor lowering.
            for (name, ty) in &out.fn_return_types {
                ambient_types.entry(name.clone()).or_insert_with(|| ty.clone());
            }
            extra_headers.extend(include_lines(&out.includes));
            let body = strip_static_linkage(&out.body);
            if body.is_empty() {
                return;
            }
            let body = match wrap_ns {
                Some(ns) => {
                    format!("namespace {MODULE_NS_ROOT} {{\nnamespace {ns} {{\n{body}\n}}\n}}")
                }
                None => body,
            };
            if !premain.contains(&body) {
                premain.push(body);
            }
        }
    }

    // Reusable components expand at IR-build time: each `<Tag />` gets a
    // scope frame with per-instance signals, mangled helpers, and prop
    // bindings, reusing the ambient-map machinery downstream untouched.

    /// Build windows from a resolved multi-file module graph.
    ///
    /// Only the entry module's default-export component renders as a root;
    /// every other component renders solely where instantiated.
    ///
    /// # Errors
    /// Rejects unknown components, cyclic instantiation, bad props, and
    /// entry components declaring props.
    // Splitting this builder function risks behavior change.
    #[allow(clippy::too_many_lines)]
    pub fn build_with_graph(
        &self,
        graph: &morph_parser::ModuleGraph,
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<Vec<IRWindow>> {
        self.build_with_graph_impl(graph, css_rules, css_keyframes, &[])
    }

    /// [`Self::build_with_graph`] with the entry component wrapped in
    /// the given layout chain (outermost first). The graph must
    /// already contain the layout modules and their imports merged in.
    pub fn build_with_graph_and_layouts(
        &self,
        graph: &morph_parser::ModuleGraph,
        layout_files: &[PathBuf],
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<Vec<IRWindow>> {
        self.build_with_graph_impl(graph, css_rules, css_keyframes, layout_files)
    }

    fn build_with_graph_impl(
        &self,
        graph: &morph_parser::ModuleGraph,
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
        layout_files: &[PathBuf],
    ) -> anyhow::Result<Vec<IRWindow>> {
        // Resolve CSS custom properties once, before any declaration is
        // applied (see `build`).
        let (resolved_css_rules, resolved_keyframes) =
            resolve_css_vars(css_rules, css_keyframes);
        let css_rules: &[(String, morph_parser::CssRule)] = &resolved_css_rules;
        let css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>> =
            &resolved_keyframes;
        let entry_mod = graph
            .entry_module()
            .ok_or_else(|| anyhow::anyhow!("component graph has no entry module"))?;
        let root_comp = entry_mod
            .source
            .components
            .iter()
            .find(|c| c.is_default)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "entry {} has no default-export component (expected `export default function App()`)",
                    entry_mod.path.display()
                )
            })?;
        if !root_comp.props.is_empty() || !root_comp.props_param.is_empty() {
            anyhow::bail!(
                "entry component `{}` must not declare props ({}); props flow downhill into child components",
                root_comp.name,
                entry_mod.path.display()
            );
        }
        reject_root_children_slot(root_comp, "entry component", &entry_mod.path)?;

        // Human-computable namespaces are 1:1 by construction; fail fast
        // on any normalized collision (mirrors the mx-naming lint).
        validate_namespaces(graph)?;

        for mod_path in &graph.order {
            let Some(module) = graph.modules.get(mod_path) else {
                continue;
            };
            for comp in &module.source.components {
                Self::validate_member_names(comp, &module.path)?;
            }
        }

        let mut ctx = BuilderCtx::new(graph);
        register_layouts(graph, layout_files, &mut ctx)?;
        let mut extra_headers: Vec<String> = Vec::new();
        let mut frame = InstanceFrame::root(entry_mod.path.clone());
        frame.children_accessors = root_comp.children_accessors();

        Self::seed_module_bindings(
            &entry_mod.source,
            &entry_mod.path,
            graph,
            &mut frame,
            &mut ctx,
        )?;

        self.translate_module_globals(&entry_mod.source, &mut frame, &mut ctx, &mut extra_headers)?;
        ctx.modules_emitted.insert(entry_mod.path.clone());

        for sv in &root_comp.state_vars {
            let entry_ns = ns_of(graph, &entry_mod.path).unwrap_or_default();
            ctx.states.push(state_slot(&sv.getter, &sv.setter, &sv.init, false, &entry_ns));
            if !sv.getter.is_empty() {
                Self::seed_state_var(
                    &mut frame,
                    &sv.getter,
                    &sv.setter,
                    &sv.init,
                    &sv.getter,
                    &sv.setter,
                    ctx.signal_prefix,
                );
            }
        }
        Self::seed_ref_vars(&root_comp.refs, &mut frame, &mut ctx, None, false);
        Self::preseed_sibling_names(root_comp, &mut frame, None, false);
        Self::seed_mutable_locals(
            root_comp,
            &mut frame,
            &mut ctx,
            None,
            &ns_of(graph, &entry_mod.path).unwrap_or_default(),
        );
        self.expand_component_sources(root_comp, &mut frame, &mut ctx, &mut extra_headers)?;
        for log in root_comp.console_logs.iter().chain(entry_mod.source.console_logs.iter()) {
            if !ctx.logs.contains(log) {
                ctx.logs.push(log.clone());
            }
        }

        let wrapped_root = wrap_layouts(&root_comp.jsx, layout_files.len());
        let root_node = self.build_node_in(
            &wrapped_root,
            css_rules,
            0,
            &[],
            &frame,
            &mut ctx,
            &mut extra_headers,
            css_keyframes,
        )?;

        // Pure-helper modules (no components, never instantiated) still
        // need their globals translated + imports registered: seed a
        // neutral frame and emit once, in graph order for determinism.
        // (Component-bearing modules were already handled via expansion.)
        for mod_path in &graph.order {
            if ctx.modules_emitted.contains(mod_path) {
                continue;
            }
            ctx.modules_emitted.insert(mod_path.clone());
            if let Some(module) = graph.modules.get(mod_path) {
                let mut neutral = InstanceFrame::root(module.path.clone());
                Self::seed_module_bindings(
                    &module.source,
                    &module.path,
                    graph,
                    &mut neutral,
                    &mut ctx,
                )?;
                let snapshot = std::mem::take(&mut ctx.premain);
                self.translate_module_globals(
                    &module.source,
                    &mut neutral,
                    &mut ctx,
                    &mut extra_headers,
                )?;
                let mut added = std::mem::replace(&mut ctx.premain, snapshot);
                added.retain(|p| !ctx.premain.contains(p));
                ctx.premain.extend(added);
                for log in &module.source.console_logs {
                    if !ctx.logs.contains(log) {
                        ctx.logs.push(log.clone());
                    }
                }
            }
        }

        extra_headers.sort();
        extra_headers.dedup();
        let wc = entry_mod.source.window_config.as_ref();
        // Same fallback chain as `build` (keep the two in sync).
        let (app_title, app_w, app_h) = self
            .app_window
            .as_ref()
            .map_or_else(|| ("Morph App".to_string(), 800, 600), |(t, w, h)| (t.clone(), *w, *h));
        let mut cpp_imports = Vec::new();
        let mut seen_cpp = HashSet::new();
        for module_path in &graph.order {
            let Some(module) = graph.modules.get(module_path) else { continue };
            if module_path != &entry_mod.path && !ctx.modules_emitted.contains(module_path) {
                continue;
            }
            let base = module.dir.clone();
            for ci in &module.source.cpp_imports {
                let abs_path = self.resolve_cpp_import(&base, &ci.path);
                let key = abs_path.display().to_string();
                if !seen_cpp.insert(key.clone()) {
                    continue;
                }
                let mut m = HashMap::new();
                m.insert("path".into(), key);
                m.insert("specifiers".into(), ci.specifiers.join(", "));
                cpp_imports.push(m);
            }
        }
        let window = IRWindow {
            window_id: self.next_id(),
            title: wc.map_or_else(|| app_title.clone(), |w| w.title.clone()),
            width: wc.map_or(app_w, |w| w.width),
            height: wc.map_or(app_h, |w| w.height),
            visible: true,
            min_width: wc.and_then(|w| w.min_width),
            max_width: wc.and_then(|w| w.max_width),
            min_height: wc.and_then(|w| w.min_height),
            max_height: wc.and_then(|w| w.max_height),
            modal: wc.is_some_and(|w| w.modal),
            renderer: self.app_renderer.clone().unwrap_or_else(|| "flash".into()),
            nodes: vec![root_node],
            startup_logs: ctx.logs.clone(),
            premain_functions: {
                let mut entries = ctx.module_init_protos.clone();
                entries.extend(ctx.premain.clone());
                entries
            },
            module_init_calls: ctx.module_init_calls.clone(),
            extra_headers,
            state_vars: ctx.states.clone(),
            ref_vars: ctx.ref_vars.clone(),
            reactive_consts: ctx.const_names.clone(),
            reactive_const_types: ctx.const_types.clone(),
            fn_return_types: ctx.fn_types.clone(),
            route_props: Vec::new(),
            effect_decls: ctx.effects.clone(),
            mutable_locals: ctx.mutable_locals.clone(),
            body_effects: ctx.body_effects.clone(),
            shared_vars: ctx.shared_entries.clone(),
            event_decls: ctx.event_entries.clone(),
            channel_subs: ctx.channels.clone(),
            mid_assignments: Self::mid_assignments(graph, &ctx, ctx.signal_prefix)?,
            module_bindings: ctx.module_bindings.clone(),
            cpp_imports,
            keyframes: self.convert_keyframes(css_keyframes),
        };
        let mut window = window;
        bake_svg_images(&mut window, &graph_module_dirs(graph), self.project_root.as_deref())?;
        reject_unsupported_ir(&window, &entry_mod.path.display().to_string())?;
        Ok(vec![window])
    }

    /// Build one route file into a mountable window IR.
    ///
    /// Mirrors `build_with_graph` (keep the two in sync) with route deltas:
    /// the root component **may** declare props — they bind to mount-time
    /// `__props` locals (`__morph_prop_<name>`, converted in the mount
    /// prologue) instead of JSX literals. State, effects, channels and
    /// `mid` assignments record identically; codegen interprets them as
    /// per-mount context members. Window chrome comes from the manifest
    /// (`0`/empty = unspecified → app defaults at `new Window` time).
    /// A missing default export is a hard error (`mx-route-no-export`).
    pub fn build_route(
        &self,
        graph: &morph_parser::ModuleGraph,
        route: &morph_parser::routes::RouteEntry,
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<IRWindow> {
        Ok(self.build_route_impl(graph, route, css_rules, css_keyframes, &[], None, &[])?.0)
    }

    /// [`Self::build_route`] with the page wrapped in the given layout
    /// chain (outermost first). The graph must already contain the
    /// layout modules and their imports merged in, with the route
    /// file as its entry; CSS rules arrive pre-ordered outermost
    /// layout → innermost layout → page/component layers.
    pub fn build_route_with_layouts(
        &self,
        graph: &morph_parser::ModuleGraph,
        route: &morph_parser::routes::RouteEntry,
        layout_files: &[PathBuf],
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<IRWindow> {
        Ok(self
            .build_route_impl(graph, route, css_rules, css_keyframes, layout_files, None, &[])?
            .0)
    }

    /// Build a route as persistent segments: one IR window per layout
    /// (outermost first, each mounting standalone with a slot mount
    /// point where the next segment attaches) plus the page window.
    /// `css_layers` carries one rule list per layer (layouts outer →
    /// inner, then the page layer); each segment builds with the
    /// prefix up to its own layer, so page CSS never styles layouts
    /// and descendant selectors crossing a slot still match via the
    /// captured ancestor chain.
    ///
    /// # Errors
    /// Rejects layer-count mismatches and layouts whose slot renders
    /// zero or multiple times, or inside a `.map()` template.
    pub fn build_route_with_layout_segments(
        &self,
        graph: &morph_parser::ModuleGraph,
        route: &morph_parser::routes::RouteEntry,
        layout_files: &[PathBuf],
        css_layers: &[Vec<(String, morph_parser::CssRule)>],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<BuiltRouteSegments> {
        if css_layers.len() != layout_files.len() + 1 {
            anyhow::bail!(
                "layout segment build needs {} CSS layer(s) (layouts + page), got {}",
                layout_files.len() + 1,
                css_layers.len()
            );
        }
        let mut ancestors: Vec<AncestorHint> = Vec::new();
        let mut layouts = Vec::new();
        for (idx, file) in layout_files.iter().enumerate() {
            let (module_path, _comp) = layout_component(graph, file)?;
            let id = ns_of(graph, &module_path)?;
            let mut seg_graph = graph.clone();
            seg_graph.entry = module_path.clone();
            let mut fake_route = route.clone();
            fake_route.id = format!("/__layout_{idx}");
            fake_route.file = module_path.clone();
            fake_route.title = None;
            fake_route.layouts = Vec::new();
            let css_prefix: Vec<(String, morph_parser::CssRule)> =
                css_layers[..=idx].iter().flat_map(|layer| layer.iter().cloned()).collect();
            let payload = vec![morph_parser::JsxNode::LayoutSlot];
            let (window, info) = self.build_route_impl(
                &seg_graph,
                &fake_route,
                &css_prefix,
                css_keyframes,
                &[],
                Some(&payload),
                &ancestors,
            )?;
            if info.slot_in_list {
                anyhow::bail!(
                    "layout `{}` renders its `children` slot inside a `.map()` template — a persistent layout slot must render once, outside lists",
                    short_ns_path(graph.ns_base(), &module_path)
                );
            }
            if info.slot_count != 1 {
                anyhow::bail!(
                    "layout `{}` renders its `children` slot {} time(s) — a persistent layout must render it exactly once",
                    short_ns_path(graph.ns_base(), &module_path),
                    info.slot_count
                );
            }
            ancestors = info.slot_ancestors;
            layouts.push(LayoutSegmentIR { id, window });
        }
        let page_css: Vec<(String, morph_parser::CssRule)> =
            css_layers.iter().flat_map(|layer| layer.iter().cloned()).collect();
        let (page, _) =
            self.build_route_impl(graph, route, &page_css, css_keyframes, &[], None, &ancestors)?;
        Ok(BuiltRouteSegments { page, layouts })
    }

    fn build_route_impl(
        &self,
        graph: &morph_parser::ModuleGraph,
        route: &morph_parser::routes::RouteEntry,
        css_rules: &[(String, morph_parser::CssRule)],
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
        layout_files: &[PathBuf],
        segment_payload: Option<&[morph_parser::JsxNode]>,
        initial_ancestors: &[AncestorHint],
    ) -> anyhow::Result<(IRWindow, RouteBuildInfo)> {
        // Resolve CSS custom properties for this segment's layer prefix
        // (see `build`); per-segment so page-layer vars never leak into
        // layout segments.
        let (resolved_css_rules, resolved_keyframes) =
            resolve_css_vars(css_rules, css_keyframes);
        let css_rules: &[(String, morph_parser::CssRule)] = &resolved_css_rules;
        let css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>> =
            &resolved_keyframes;
        let route_mod = graph
            .entry_module()
            .ok_or_else(|| anyhow::anyhow!("route graph has no entry module"))?;
        let root_comp =
            route_mod.source.components.iter().find(|c| c.is_default).ok_or_else(|| {
                anyhow::anyhow!(
                    "mx-route-no-export: route {} has no default-export component\nLearn more: https://morph.levizr.com/docs/errors/mx-route-no-export",
                    route_mod.path.display()
                )
            })?;

        // Standalone layout segments legitimately render the slot —
        // their payload is the mount point the next segment fills.
        if segment_payload.is_none() {
            reject_root_children_slot(root_comp, "route page", &route_mod.path)?;
        }

        validate_namespaces(graph)?;

        let mut ctx = BuilderCtx::new(graph);
        ctx.signal_prefix = "ctx->";
        register_layouts(graph, layout_files, &mut ctx)?;
        let mut extra_headers: Vec<String> = Vec::new();
        let mut frame = InstanceFrame::root(route_mod.path.clone());
        frame.children_accessors = root_comp.children_accessors();
        if let Some(payload) = segment_payload {
            frame.children_payload = Some(Box::new(ChildrenPayload {
                nodes: payload.to_vec(),
                frame: Box::new(InstanceFrame::root(route_mod.path.clone())),
            }));
        }

        Self::seed_module_bindings(
            &route_mod.source,
            &route_mod.path,
            graph,
            &mut frame,
            &mut ctx,
        )?;

        self.translate_module_globals(&route_mod.source, &mut frame, &mut ctx, &mut extra_headers)?;
        ctx.modules_emitted.insert(route_mod.path.clone());

        // Route root props bind to mount-time locals converted from the
        // runtime `__props` object (see the mount prologue). Plain C++
        // types flow downstream — no JsValue past this point.
        let mut route_props: Vec<HashMap<String, String>> = Vec::new();
        if !root_comp.props_param.is_empty() {
            frame.props_param.clone_from(&root_comp.props_param);
        }
        // Layout segments take no mount props (validated to `children`
        // only); page segments bind theirs exactly as routes always have.
        if segment_payload.is_none() {
            for prop in &root_comp.props {
                let class = ts_type_class(&prop.prop_type);
                // Props live in the mount context like state (uniform `ctx->`
                // access for nodes and handlers; the context also carries them
                // across cache detach/restore). The mount prologue assigns
                // each member from `__props` before building nodes.
                let member = format!("ctx->{}", prop.name);
                let local = prop.local_name().to_string();
                frame.vars.insert(local.clone(), member.clone());
                if !class.is_empty() {
                    frame.types.insert(local.clone(), class.clone());
                }
                frame.prop_binds.insert(local, format!("({member})"));
                let mut m = HashMap::new();
                m.insert("name".into(), prop.name.clone());
                m.insert("class".into(), class);
                m.insert("optional".into(), prop.optional.to_string());
                route_props.push(m);
            }
            if !root_comp.props_param.is_empty() {
                frame.vars.insert(root_comp.props_param.clone(), "__props".to_string());
            }
            // Whole-object access needs no prologue local (`__props` is the
            // mount parameter) — record it only when no inline type declares
            // individual props.
            if root_comp.props.is_empty() && !root_comp.props_param.is_empty() {
                let mut m = HashMap::new();
                m.insert("name".into(), root_comp.props_param.clone());
                m.insert("class".into(), "JsObject".to_string());
                m.insert("optional".into(), "true".to_string());
                route_props.push(m);
            }
        }

        for sv in &root_comp.state_vars {
            let route_ns = ns_of(graph, &route_mod.path).unwrap_or_default();
            ctx.states.push(state_slot(&sv.getter, &sv.setter, &sv.init, false, &route_ns));
            if !sv.getter.is_empty() {
                Self::seed_state_var(
                    &mut frame,
                    &sv.getter,
                    &sv.setter,
                    &sv.init,
                    &sv.getter,
                    &sv.setter,
                    ctx.signal_prefix,
                );
            }
        }
        Self::seed_ref_vars(&root_comp.refs, &mut frame, &mut ctx, None, true);
        Self::preseed_sibling_names(root_comp, &mut frame, None, false);
        Self::seed_mutable_locals(
            root_comp,
            &mut frame,
            &mut ctx,
            None,
            &ns_of(graph, &route_mod.path).unwrap_or_default(),
        );
        self.expand_component_sources(root_comp, &mut frame, &mut ctx, &mut extra_headers)?;
        for log in root_comp.console_logs.iter().chain(route_mod.source.console_logs.iter()) {
            if !ctx.logs.contains(log) {
                ctx.logs.push(log.clone());
            }
        }

        let wrapped_root = wrap_layouts(&root_comp.jsx, layout_files.len());
        let root_node = self.build_node_in(
            &wrapped_root,
            css_rules,
            0,
            initial_ancestors,
            &frame,
            &mut ctx,
            &mut extra_headers,
            css_keyframes,
        )?;

        for mod_path in &graph.order {
            if ctx.modules_emitted.contains(mod_path) {
                continue;
            }
            ctx.modules_emitted.insert(mod_path.clone());
            if let Some(module) = graph.modules.get(mod_path) {
                let mut neutral = InstanceFrame::root(module.path.clone());
                Self::seed_module_bindings(
                    &module.source,
                    &module.path,
                    graph,
                    &mut neutral,
                    &mut ctx,
                )?;
                let snapshot = std::mem::take(&mut ctx.premain);
                self.translate_module_globals(
                    &module.source,
                    &mut neutral,
                    &mut ctx,
                    &mut extra_headers,
                )?;
                let mut added = std::mem::replace(&mut ctx.premain, snapshot);
                added.retain(|p| !ctx.premain.contains(p));
                ctx.premain.extend(added);
                for log in &module.source.console_logs {
                    if !ctx.logs.contains(log) {
                        ctx.logs.push(log.clone());
                    }
                }
            }
        }

        extra_headers.sort();
        extra_headers.dedup();
        let mut cpp_imports = Vec::new();
        let mut seen_cpp = HashSet::new();
        for module_path in &graph.order {
            let Some(module) = graph.modules.get(module_path) else { continue };
            if module_path != &route_mod.path && !ctx.modules_emitted.contains(module_path) {
                continue;
            }
            let base = module.dir.clone();
            for ci in &module.source.cpp_imports {
                let abs_path = self.resolve_cpp_import(&base, &ci.path);
                let key = abs_path.display().to_string();
                if !seen_cpp.insert(key.clone()) {
                    continue;
                }
                let mut m = HashMap::new();
                m.insert("path".into(), key);
                m.insert("specifiers".into(), ci.specifiers.join(", "));
                cpp_imports.push(m);
            }
        }
        let window = IRWindow {
            window_id: format!("route:{}", route.id),
            title: route.title.clone().unwrap_or_default(),
            width: route.width.unwrap_or(0),
            height: route.height.unwrap_or(0),
            visible: true,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            modal: false,
            renderer: self.app_renderer.clone().unwrap_or_else(|| "flash".into()),
            nodes: vec![root_node],
            startup_logs: ctx.logs.clone(),
            premain_functions: {
                let mut entries = ctx.module_init_protos.clone();
                entries.extend(ctx.premain.clone());
                entries
            },
            module_init_calls: ctx.module_init_calls.clone(),
            extra_headers,
            state_vars: ctx.states.clone(),
            ref_vars: ctx.ref_vars.clone(),
            reactive_consts: ctx.const_names.clone(),
            reactive_const_types: ctx.const_types.clone(),
            fn_return_types: ctx.fn_types.clone(),
            route_props,
            effect_decls: ctx.effects.clone(),
            mutable_locals: ctx.mutable_locals.clone(),
            body_effects: ctx.body_effects.clone(),
            shared_vars: ctx.shared_entries.clone(),
            event_decls: ctx.event_entries.clone(),
            channel_subs: ctx.channels.clone(),
            mid_assignments: Self::mid_assignments(graph, &ctx, ctx.signal_prefix)?,
            module_bindings: ctx.module_bindings.clone(),
            cpp_imports,
            keyframes: self.convert_keyframes(css_keyframes),
        };
        let mut window = window;
        bake_svg_images(&mut window, &graph_module_dirs(graph), self.project_root.as_deref())?;
        reject_unsupported_ir(&window, &format!("route `{}`", route.id))?;
        Ok((
            window,
            RouteBuildInfo {
                slot_ancestors: ctx.slot_ancestors.clone(),
                slot_count: ctx.slot_count,
                slot_in_list: ctx.slot_in_list,
            },
        ))
    }

    /// Translate a module's top-level helpers + globals into premain,
    /// each wrapped in its defining file's namespace (the universal
    /// module-binding rule: definitions live once at the definition
    /// site, calls rewrite to qualified names via the frame maps).
    fn translate_module_globals(
        &self,
        source: &morph_parser::MxSource,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
        extra_headers: &mut Vec<String>,
    ) -> anyhow::Result<()> {
        let ns = ns_of(ctx.graph, &frame.module).unwrap_or_default();
        let wrap = (!ns.is_empty()).then_some(ns.as_str());
        // Function declarations hoist in JavaScript, so a module function
        // may call one declared later. C++ has no such hoisting for a
        // deduced (`auto`) return type: the callee must be defined before
        // the call. Emit dependencies first, preserving source order among
        // independent functions.
        let fn_order = function_definition_order(&source.function_declarations);
        // The module initializer is translated before the function bodies
        // are emitted, but it may call them (`console.log(make().x)`).
        // Learn their return types first so member/accessor lowering sees
        // the same ambient types it will use later.
        let mut pre_types = frame.types.clone();
        for &index in &fn_order {
            let fd = &source.function_declarations[index];
            let Some(out) = self.translate_logic_opts(
                &fd.source,
                &frame.vars,
                &pre_types,
                &frame.events,
                false,
                &frame.classes,
                false,
                &frame.namespace_aliases,
            ) else {
                continue;
            };
            for (name, ty) in &out.fn_return_types {
                pre_types.insert(name.clone(), ty.clone());
                frame.types.entry(name.clone()).or_insert_with(|| ty.clone());
            }
        }
        // A namespace-scope binding cannot be declared with `auto` before
        // a deduced return type is available, and a function-local class
        // cannot be named at namespace scope. Reject the combination
        // instead of emitting C++ that cannot compile.
        reject_module_globals_from_local_classes(source, &frame.classes, &pre_types)?;
        // Top-level statements execute from one guarded initializer. Its
        // hoisted declarations (late `var`s) come first: global
        // initializers may read them before the init body runs.
        let init = self.translate_module_init_parts(source, frame, extra_headers)?;
        if !init.prelude.trim().is_empty() {
            ctx.premain.push(wrap_in_ns(&ns, &strip_static_vars(&init.prelude)));
        }
        let init_name = module_init_name(&ns);
        if !ctx.module_init_calls.contains(&init_name) {
            ctx.module_init_calls.push(init_name);
            ctx.module_init_protos.push(wrap_in_ns(&ns, "void __morph_module_init();"));
        }
        // Classes and globals come first: a function snippet may use a
        // class expression (`const C = class {…}`) as a real C++ type, so
        // the class definition must precede the function. Module function
        // prototypes live in `morph/api.h`, which is included at the top of
        // the application translation unit, so global initializers can still
        // call them.
        for cd in &source.class_declarations {
            self.push_snippet(
                &mut ctx.premain,
                extra_headers,
                &cd.source,
                &frame.vars,
                &mut frame.types,
                &frame.events,
                &mut ctx.fn_types,
                wrap,
                false,
                &frame.classes,
                &frame.namespace_aliases,
            );
        }
        for gv in source.global_vars.iter().chain(source.exported_vars.iter().map(|v| &v.source)) {
            self.push_snippet(
                &mut ctx.premain,
                extra_headers,
                gv,
                &frame.vars,
                &mut frame.types,
                &frame.events,
                &mut ctx.fn_types,
                wrap,
                false,
                &frame.classes,
                &frame.namespace_aliases,
            );
        }
        for &index in &fn_order {
            let fd = &source.function_declarations[index];
            self.push_snippet(
                &mut ctx.premain,
                extra_headers,
                &fd.source,
                &frame.vars,
                &mut frame.types,
                &frame.events,
                &mut ctx.fn_types,
                wrap,
                false,
                &frame.classes,
                &frame.namespace_aliases,
            );
        }
        // Cache this module's function return types for component instance
        // frames created later in other modules. Reusable components do not
        // re-run module translation, but their consts still call module
        // factories (`const c = make()`), and member access needs the
        // pointer shape at those use sites.
        let mut module_fn_types = HashMap::new();
        for fd in &source.function_declarations {
            if let Some(ty) = frame.types.get(&fd.name) {
                module_fn_types.insert(fd.name.clone(), ty.clone());
            }
        }
        ctx.module_fn_types.insert(frame.module.clone(), module_fn_types);
        // Definition last: it sees this module's globals and functions.
        // Dependencies initialize first; the done flag breaks cycles.
        let mut body = String::new();
        for call in module_dep_init_calls(ctx.graph, &frame.module) {
            body.push_str(&format!("    {call}();\n"));
        }
        if !init.body.trim().is_empty() {
            body.push_str(&indent_block(&init.body, 4));
            body.push('\n');
        }
        let func = format!(
            "static bool __morph_module_init_done = false;\nvoid __morph_module_init()\n{{\n    if (__morph_module_init_done) return;\n    __morph_module_init_done = true;\n{body}}}\n"
        );
        ctx.premain.push(wrap_in_ns(&ns, &func));
        Ok(())
    }

    /// Translate a module's bare top-level statements with `var` hoisting
    /// enabled. The prelude stays at namespace scope; the body becomes the
    /// module initializer.
    fn translate_module_init_parts(
        &self,
        source: &morph_parser::MxSource,
        frame: &InstanceFrame,
        extra_headers: &mut Vec<String>,
    ) -> anyhow::Result<morpher::ProgramParts> {
        let init_src = source.module_statements.join("\n");
        let options = morpher::TranslateOptions {
            type_mode: self.type_mode,
            state_vars: frame.vars.clone(),
            state_types: frame.types.clone(),
            namespace_aliases: frame.namespace_aliases.clone(),
            classes: frame.classes.clone(),
            indent: 0,
            env: self.env.clone(),
            app_id: self.app_id.clone(),
            ..Default::default()
        };
        let rebased = rewrite_event_emits(&init_src, &frame.events);
        let mut parts =
            morpher::translate_snippet_parts(&rewrite_emit_for_js(&rebased), "snippet.ts", options)
                .map_err(|e| {
                    anyhow::anyhow!(
                        "mx-js-syntax: cannot translate top-level statements in {}: {e}",
                        frame.module.display()
                    )
                })?;
        parts.body = rewrite_emit_for_cpp(&parts.body);
        extra_headers.extend(include_lines(&parts.includes));
        Ok(parts)
    }

    /// Seed mangled const/helper names into `frame` under both original and
    /// mangled keys.
    fn preseed_sibling_names(
        comp: &morph_parser::MxComponent,
        frame: &mut InstanceFrame,
        mangle_prefix: Option<&str>,
        in_item_template: bool,
    ) {
        let mangle =
            |name: &str| mangle_prefix.map_or_else(|| name.to_string(), |p| format!("{p}_{name}"));
        for cst in &comp.consts {
            if cst.name.is_empty() {
                continue;
            }
            let mangled = mangle(&cst.name);
            let expr = format!("{mangled}()");
            frame.vars.insert(cst.name.clone(), expr.clone());
            frame.vars.insert(mangled.clone(), expr);
            frame.renames.insert(cst.name.clone(), mangled);
        }
        for f in &comp.inner_functions {
            if f.name.is_empty() {
                continue;
            }
            let mangled = mangle(&f.name);
            let target =
                if in_item_template { format!("__state->{mangled}") } else { mangled.clone() };
            frame.vars.insert(f.name.clone(), target.clone());
            frame.vars.insert(mangled.clone(), target);
            frame.renames.insert(f.name.clone(), mangled);
        }
    }

    /// Seed one state variable into `frame` under both original and emitted
    /// names.
    fn seed_state_var(
        frame: &mut InstanceFrame,
        getter: &str,
        setter: &str,
        init: &str,
        emitted_getter: &str,
        emitted_setter: &str,
        // Signal owner expression: `"__st_"` for entry globals,
        // `"ctx->"` for route mount contexts (documented codegen contract:
        // the mount function names its context `ctx`).
        signal_prefix: &str,
    ) {
        let get_expr = format!("{signal_prefix}{emitted_getter}.get()");
        let set_expr = format!("{signal_prefix}{emitted_getter}.set");
        frame.vars.insert(getter.to_string(), get_expr.clone());
        frame.vars.insert(emitted_getter.to_string(), get_expr);
        if let Some(ty) = infer_state_type(init) {
            frame.types.insert(getter.to_string(), ty.clone());
            frame.types.insert(emitted_getter.to_string(), ty);
        }
        if !setter.is_empty() {
            frame.vars.insert(setter.to_string(), set_expr.clone());
            frame.vars.insert(emitted_setter.to_string(), set_expr);
        }
        if getter != emitted_getter {
            frame.renames.insert(getter.to_string(), emitted_getter.to_string());
        }
        if !setter.is_empty() && setter != emitted_setter {
            frame.renames.insert(setter.to_string(), emitted_setter.to_string());
        }
    }

    /// Seed `const name = morphRef()` declarations. Each declaration gets a
    /// unique C++ handle identifier: app-global statics for entry windows,
    /// `ctx->…` members for route mounts, instance-mangled names otherwise.
    fn seed_ref_vars(
        refs: &[String],
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
        mangle_prefix: Option<&str>,
        route: bool,
    ) {
        for r in refs {
            let id = ctx.next_ref;
            ctx.next_ref += 1;
            let name = mangle_prefix.map_or_else(
                || format!("__ref_{id}_{r}"),
                |prefix| format!("{prefix}_ref_{id}_{r}"),
            );
            let expr = if route { format!("ctx->{name}") } else { name.clone() };
            let mut m = HashMap::new();
            m.insert("source".into(), r.clone());
            m.insert("name".into(), name);
            m.insert("scope".into(), if route { "ctx" } else { "window" }.to_string());
            m.insert("expr".into(), expr.clone());
            ctx.ref_vars.push(m);
            frame.vars.insert(r.clone(), expr);
            frame.types.insert(r.clone(), "NodeHandle".into());
        }
    }

    /// Seed a component's mutable body locals: each lowers to a signal, so
    /// reads map through `.get()` (written by body flow via the setter
    /// lowering) and the codegen gets one `mutable_locals` slot per local.
    fn seed_mutable_locals(
        comp: &morph_parser::MxComponent,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
        mangle_prefix: Option<&str>,
        ns: &str,
    ) {
        for local in &comp.mutable_locals {
            if local.name.is_empty() {
                continue;
            }
            let emitted =
                mangle_prefix.map_or_else(|| local.name.clone(), |p| format!("{p}_{}", local.name));
            let read = format!("{}{emitted}.get()", ctx.signal_prefix);
            frame.vars.insert(local.name.clone(), read.clone());
            frame.vars.insert(emitted.clone(), read);
            let ty = if local.window {
                // Late-assigned Window handles are JS values: reading one
                // before its assignment must yield `undefined`, and later
                // member/method lowering narrows through `window_wid(...)`.
                Some("JsWindowHandle".to_string())
            } else if local.dynamic {
                // A destructuring assignment can store any JS value in this
                // binding, so the signal must not narrow to the initializer.
                Some("JsValue".to_string())
            } else if matches!(local.init.trim(), "undefined" | "null") {
                // Empty/nullish bindings are assigned later. Keep the JS
                // value (`undefined` before the assignment) instead of
                // inferring a native zero from the placeholder.
                Some("JsLateValue".to_string())
            } else {
                infer_state_type(&local.init)
            };
            if let Some(ty) = &ty {
                frame.types.insert(local.name.clone(), ty.clone());
                frame.types.insert(emitted.clone(), ty.clone());
            }
            if local.name != emitted {
                frame.renames.insert(local.name.clone(), emitted.clone());
            }
            let mut slot = HashMap::new();
            slot.insert("name".into(), emitted);
            slot.insert("init".into(), local.init.clone());
            slot.insert("type".into(), ty.unwrap_or_else(|| "JsValue".to_string()));
            if !ns.is_empty() {
                slot.insert("ns".into(), ns.to_string());
            }
            ctx.mutable_locals.push(slot);
        }
    }

    /// Translate one component's consts / inner functions / effects against
    /// `frame` (names must be pre-seeded). Sources are pre-renamed before
    /// morpher so no post-pass can corrupt parent-scope text.
    fn expand_component_sources(
        &self,
        comp: &morph_parser::MxComponent,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
        extra_headers: &mut Vec<String>,
    ) -> anyhow::Result<()> {
        // Component-body code reads the slot as a value the same way
        // JSX expressions do; both are compile-time-only.
        for cst in &comp.consts {
            reject_children_value(&cst.rhs, frame)?;
        }
        for stmt in &comp.body_stmts {
            reject_children_value(stmt, frame)?;
        }
        for cst in &comp.consts {
            if cst.name.is_empty() || cst.rhs.is_empty() {
                continue;
            }
            // A destructuring source declares its bindings inside the
            // initializer. Those names must shadow the ambient const
            // wrappers, or `const {a} = x` would rewrite the local `a` to
            // the ambient `a()` inside the same expression.
            let filtered;
            let local_frame = if cst.local_bindings.is_empty() {
                &*frame
            } else {
                let mut copy = frame.clone();
                for name in &cst.local_bindings {
                    copy.vars.remove(name);
                    copy.renames.remove(name);
                }
                filtered = copy;
                &filtered
            };
            let rhs = prepare_source(&cst.rhs, local_frame);
            let Some(out) = self.translate_expr(
                &rhs,
                &local_frame.vars,
                &local_frame.types,
                &local_frame.events,
                &local_frame.classes,
                &local_frame.namespace_aliases,
            ) else {
                continue;
            };
            let expr = out.body.trim().trim_end_matches(';').trim();
            if expr.is_empty() {
                continue;
            }
            extra_headers.extend(include_lines(&out.includes));
            if !out.prelude.is_empty() && !ctx.premain.contains(&out.prelude) {
                ctx.premain.push(out.prelude.clone());
            }
            let mangled = frame.renames.get(&cst.name).cloned().unwrap_or_else(|| cst.name.clone());
            // Seed the wrapper's C++ type so member access at use sites
            // picks brackets for JsObject/JsValue (`user["name"]`), dot
            // for native vectors/strings, and `?.` keeps the same shape.
            let collection_ty = collection_const_type(&cst.rhs, &local_frame.classes);
            let ty = reactive_const_type(&cst.rhs, out.ty.as_deref(), &local_frame.types)
                .or_else(|| collection_ty.clone())
                .or_else(|| class_instance_type(&cst.rhs));
            if let Some(ty) = ty {
                frame.types.insert(cst.name.clone(), ty.clone());
                frame.types.insert(mangled.clone(), ty.clone());
                ctx.const_types.insert(cst.name.clone(), ty.clone());
                ctx.const_types.insert(mangled.clone(), ty);
            }
            // `useWindow()` consts stay lazy: an eager namespace-scope
            // const would evaluate "current window" once at startup.
            // Bound to the placeholder instead, each use site resolves
            // to its own window (entry WID, route `__wid`).
            if expr.contains("__morph_current_window()") || expr.contains("__morph_use_window(") {
                frame.vars.insert(cst.name.clone(), expr.to_string());
                frame.renames.insert(cst.name.clone(), expr.to_string());
                frame.vars.insert(mangled, expr.to_string());
                continue;
            }
            if let Some(collection_ty) = collection_ty {
                // Collections keep one identity across every read; the
                // usual fresh-value lambda would drop mutations.
                ctx.premain.push(format!(
                    "auto {mangled} = []() -> {collection_ty}& {{ static {collection_ty} value = ({expr}); return value; }};"
                ));
            } else {
                ctx.premain.push(format!("auto {mangled} = []() {{ return ({expr}); }};"));
            }
            if !ctx.const_names.contains(&mangled) {
                ctx.const_names.push(mangled);
            }
        }
        for f in &comp.inner_functions {
            if f.name.is_empty() {
                continue;
            }
            let src = prepare_source(&f.source, frame);
            let Some(out) = self.translate_logic(
                &src,
                &frame.vars,
                &frame.types,
                &frame.events,
                &frame.classes,
                &frame.namespace_aliases,
            ) else {
                continue;
            };
            for (name, ty) in &out.fn_return_types {
                ctx.fn_types.insert(name.clone(), ty.clone());
                frame.types.insert(name.clone(), ty.clone());
                if name != &f.name {
                    ctx.fn_types.insert(f.name.clone(), ty.clone());
                    frame.types.insert(f.name.clone(), ty.clone());
                }
            }
            let body = strip_static_linkage(&out.body);
            if body.is_empty() {
                continue;
            }
            extra_headers.extend(include_lines(&out.includes));
            ctx.push_helper_fn(body);
        }
        for e in &comp.effects {
            if let Some(event) = find_event_subscription(&e.callback, &frame.events) {
                anyhow::bail!(
                    "mx-event-scope: `{event}.on(...)` inside `morphEffect` in component `{}` has no cleanup scope; move the subscription to the component body so it is removed on unmount\n  hint: subscribe at the top level of `{0}` (or inside the route that owns the window) and keep the callback inline\n  Learn more: https://morph.levizr.com/docs/errors/mx-event-scope",
                    comp.name
                );
            }
            let callback = prepare_source(&e.callback, frame);
            let Some(out) = self.translate_logic(
                &callback,
                &frame.vars,
                &frame.types,
                &frame.events,
                &frame.classes,
                &frame.namespace_aliases,
            ) else {
                continue;
            };
            let lambda = out.body.trim().trim_end_matches(';').trim().to_string();
            if lambda.is_empty() {
                continue;
            }
            extra_headers.extend(include_lines(&out.includes));
            let deps = rename_symbols(&e.deps, &frame.renames, frame);
            let mut m = HashMap::new();
            m.insert("lambda".into(), lambda);
            m.insert("deps".into(), deps);
            ctx.effects.push(m);
        }
        for sub in &comp.event_subs {
            let body = self.translate_event_sub(sub, &comp.name, frame, ctx, extra_headers)?;
            let mut m = HashMap::new();
            m.insert("channel".into(), frame.events.get(&sub.event).cloned().unwrap_or_default());
            m.insert("body".into(), body);
            ctx.channels.push(m);
        }
        // Body-level flow (`if` / `for` / `while` / calls between the
        // declarations) lowers into one setup effect per component. It runs
        // before node construction and auto-subscribes to whatever state it
        // reads, so branches react like `morphEffect` does.
        if !comp.body_stmts.is_empty() {
            let mut src = String::new();
            for stmt in &comp.body_stmts {
                src.push_str(stmt);
                src.push('\n');
            }
            if let Some(event) = find_event_subscription(&src, &frame.events) {
                anyhow::bail!(
                    "mx-event-scope: `{event}.on(...)` inside a branch/loop in component `{}` has no cleanup scope; move the subscription to the component body so it is removed on unmount\n  Learn more: https://morph.levizr.com/docs/errors/mx-event-scope",
                    comp.name
                );
            }
            let src = prepare_source(&src, frame);
            // Mutable locals read through `peek()` inside the setup effect:
            // it seeds them itself, so subscribing to a signal it writes
            // would re-enqueue the effect on every run (self-feeding loop).
            let mut body_vars = frame.vars.clone();
            for local in &comp.mutable_locals {
                let emitted =
                    frame.renames.get(&local.name).cloned().unwrap_or_else(|| local.name.clone());
                let peek = format!("{}{emitted}.peek()", ctx.signal_prefix);
                body_vars.insert(local.name.clone(), peek.clone());
                body_vars.insert(emitted, peek);
            }
            // The body flow is spliced inside `[]() -> auto { ... }`, so
            // translate it as function scope: locals must not become
            // module statics, and nested closures may capture them.
            if let Some(out) = self.translate_logic_at(
                &src,
                &body_vars,
                &frame.types,
                &frame.events,
                false,
                1,
                &frame.classes,
                true,
                &frame.namespace_aliases,
            ) {
                let body = out.body.trim();
                if !body.is_empty() {
                    extra_headers.extend(include_lines(&out.includes));
                    ctx.body_effects.push(format!("[]() -> auto {{\n{body}\n}}"));
                }
            }
        }
        Ok(())
    }

    /// Reject ambiguous member names within one component. An inner
    /// function or const sharing a name with a prop, state variable, or
    /// shared binding would mangle to the same `instN_` symbol and emit
    /// corrupt C++ (e.g. a prop read resolving to a function pointer).
    fn validate_member_names(
        comp: &morph_parser::MxComponent,
        module: &Path,
    ) -> anyhow::Result<()> {
        let mut reserved: HashMap<&str, &str> = HashMap::new();
        for p in &comp.props {
            reserved.entry(p.name.as_str()).or_insert("prop");
        }
        if !comp.props_param.is_empty() {
            reserved.entry(comp.props_param.as_str()).or_insert("props parameter");
        }
        for sv in &comp.state_vars {
            if !sv.getter.is_empty() {
                reserved.entry(sv.getter.as_str()).or_insert("state variable");
            }
            if !sv.setter.is_empty() {
                reserved.entry(sv.setter.as_str()).or_insert("state setter");
            }
        }
        for r in &comp.refs {
            if !r.is_empty() {
                reserved.entry(r.as_str()).or_insert("ref handle");
            }
        }
        for f in &comp.inner_functions {
            if f.name.is_empty() {
                continue;
            }
            if let Some(kind) = reserved.get(f.name.as_str()) {
                anyhow::bail!(
                    "component `{}` has an inner function named `{}` that collides with its {} (in {}); rename one",
                    comp.name,
                    f.name,
                    kind,
                    module.display()
                );
            }
        }
        for c in &comp.consts {
            if c.name.is_empty() {
                continue;
            }
            if let Some(kind) = reserved.get(c.name.as_str()) {
                anyhow::bail!(
                    "component `{}` has a const named `{}` that collides with its {} (in {}); rename one",
                    comp.name,
                    c.name,
                    kind,
                    module.display()
                );
            }
        }
        Ok(())
    }

    /// Translate one `<event>.on(handler)` subscription into a
    /// `[](const JsValue& __ch_N) { ... }` listener for the event's
    /// module-scoped channel id. Codegen pairs the returned listener with the
    /// subscription's `channel`; this function must not emit `.on(...)`
    /// itself. The handler must be an inline arrow/function
    /// of at most one parameter; `p.field` reads are rewritten to
    /// `p["field"]` for JsValue.
    fn translate_event_sub(
        &self,
        sub: &morph_parser::EventSub,
        comp_name: &str,
        frame: &InstanceFrame,
        ctx: &mut BuilderCtx,
        extra_headers: &mut Vec<String>,
    ) -> anyhow::Result<String> {
        frame.events.get(&sub.event).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown event `{}` used in `{comp_name}` ({}): export it from a module with `morphEvent` and import it here",
                sub.event,
                frame.module.display()
            )
        })?;
        if sub.handler.is_empty() {
            anyhow::bail!("`{}.on(...)` needs a handler (in `{comp_name}`)", sub.event);
        }
        let (params_src, body, is_block) = parse_callable_parts(&sub.handler).map_err(|e| {
            anyhow::anyhow!("`{}.on(...)` in `{comp_name}`: {e} (pass an inline arrow)", sub.event)
        })?;
        let param_parts: Vec<String> = split_top_level_commas(params_src.trim())
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect();
        if param_parts.len() > 1 {
            anyhow::bail!(
                "`{}.on(...)` handler takes at most one parameter (in `{comp_name}`)",
                sub.event
            );
        }
        let ch_param = format!("__ch_{}", ctx.next_channel);
        ctx.next_channel += 1;
        let inner_src = if is_block {
            let b = body.trim();
            b[1..b.len().saturating_sub(1)].trim().to_string()
        } else {
            body
        };
        let destructured = param_parts.first().is_some_and(|part| {
            let part = part.trim();
            part.starts_with('{') || part.starts_with('[')
        });
        let pattern = destructured.then(|| destructured_param_pattern(param_parts[0].trim()));
        let shadowed = pattern.map(destructured_binding_names).unwrap_or_default();
        // Payload bindings shadow same-named state/props/import aliases for
        // the callback scope, just like a normal JS parameter.
        let local_frame = scope_frame(frame, &shadowed);
        let scoped = if let Some(pattern) = pattern {
            // Ambient references in defaults/computed keys need the same
            // prop/state/import rewrite as the body. Bound names are already
            // removed from `local_frame`, so the pattern's own bindings stay
            // untouched.
            let prepared_pattern = prepare_pattern_source(pattern, &local_frame);
            let prepared_inner = prepare_source(&inner_src, &local_frame);
            format!("const {prepared_pattern} = {ch_param};\n{prepared_inner}")
        } else {
            let params = param_names(&params_src).map_err(|e| {
                anyhow::anyhow!(
                    "`{}.on(...)` in `{comp_name}`: {e} (pass an inline arrow)",
                    sub.event
                )
            })?;
            match params.first() {
                Some(p) => {
                    let mut m = HashMap::new();
                    m.insert(p.clone(), ch_param.clone());
                    rename_symbols(&inner_src, &m, &local_frame)
                }
                None => inner_src,
            }
        };
        let prepared = if destructured { scoped } else { prepare_source(&scoped, &local_frame) };
        let mut types = local_frame.types.clone();
        if destructured {
            // Seed the synthetic parameter with a dynamic type so the
            // destructuring declaration lowers to `__ch_N["field"]` reads.
            types.insert(ch_param.clone(), "JsValue".to_string());
        }
        // The handler becomes a lambda body; translate it as function scope
        // so locals never become module-level `static` variables.
        let Some(out) = self.translate_logic_at(
            &prepared,
            &local_frame.vars,
            &types,
            &local_frame.events,
            false,
            1,
            &local_frame.classes,
            true,
            &local_frame.namespace_aliases,
        ) else {
            anyhow::bail!(
                "`{}.on(...)` handler could not be translated (in `{comp_name}`)",
                sub.event
            );
        };
        if morpher::contains_unsupported_marker(&out.body) {
            anyhow::bail!(
                "`{}.on(...)` handler uses a destructuring pattern that cannot be lowered (in `{comp_name}`); use a plain parameter or a supported object/array pattern",
                sub.event
            );
        }
        extra_headers.extend(include_lines(&out.includes));
        let cpp = out.body.trim().trim_end_matches(';').trim().to_string();
        let stmts = if cpp.is_empty() || cpp.ends_with('}') { cpp } else { format!("{cpp};") };
        let lambda = format!("[](const JsValue& {ch_param}) {{ {stmts} }}");
        Ok(rewrite_channel_access(&lambda, &ch_param))
    }

    /// Collect field/accessor metadata for the classes a module declares.
    /// Class declarations translate separately from the snippets that use
    /// them, so the frame carries this metadata into every snippet
    /// translation in the module.
    fn collect_module_classes(
        module: &morph_parser::MxSource,
        frame: &InstanceFrame,
    ) -> anyhow::Result<morpher::ClassMetadata> {
        let mut sources: Vec<&str> =
            module.class_declarations.iter().map(|c| c.source.as_str()).collect();
        // Function-local classes are emitted in place, but a class value can
        // escape its declaring function (`const c = make(); c.x`). Collect
        // their field/accessor metadata into the module-wide table so the
        // enclosing translation unit can lower later member access.
        sources.extend(module.function_declarations.iter().map(|f| f.source.as_str()));
        sources.extend(module.inner_functions.iter().map(|f| f.source.as_str()));
        sources.extend(
            module
                .components
                .iter()
                .flat_map(|c| c.inner_functions.iter().map(|f| f.source.as_str())),
        );
        sources.extend(module.global_vars.iter().map(String::as_str));
        sources.extend(module.exported_vars.iter().map(|v| v.source.as_str()));
        sources.sort_unstable();
        sources.dedup();
        if sources.is_empty() {
            return Ok(morpher::ClassMetadata::default());
        }
        let options =
            morpher::TranslateOptions { classes: frame.classes.clone(), ..Default::default() };
        morpher::collect_class_metadata(&sources, "classes.ts", &options)
            .map_err(|err| anyhow::anyhow!("failed to infer class metadata: {err}"))
    }

    /// Copy a top-level dynamic type onto an imported var binding, so
    /// member access through the local alias still picks bracket lookups.
    fn seed_imported_var_type(
        target: &morph_parser::MxSource,
        original: &str,
        local: &str,
        frame: &mut InstanceFrame,
    ) {
        if let Some(ty) = target.global_var_types.get(original) {
            frame.types.insert(local.to_string(), ty.clone());
        }
    }

    /// Register a class imported under `local` (which may differ from the
    /// declaration name) so snippets can lower `new local()` and member
    /// access through the class's field/accessor metadata.
    fn seed_imported_class(
        target: &morph_parser::MxSource,
        local: &str,
        original: &str,
        frame: &mut InstanceFrame,
    ) -> anyhow::Result<()> {
        if local == original && frame.classes.names.contains(local) {
            return Ok(());
        }
        let mut metadata = Self::collect_module_classes(target, frame)?;
        // Function-local classes never cross a module boundary; their C++
        // types are local to the declaring function.
        metadata.retain_exported_classes();
        frame.classes.merge_renamed(&metadata, original, local);
        Ok(())
    }

    /// Register a module's exported `morphShared`/`morphEvent` bindings plus
    /// its imported ones into `frame` (the module's ambient maps) and record
    /// their namespaced signal accessors / channel ids in `ctx`.
    ///
    /// Identity = canonical module path + binding name, so same-named
    /// bindings in different files never collide. Visible bindings are the
    /// module's own exports plus named imports from directly-imported
    /// modules; importing the same local name from two different modules is
    /// ambiguous and rejected.
    ///
    /// # Errors
    /// Rejects ambiguous imported binding names.
    // Splitting this builder function risks behavior change.
    #[allow(clippy::too_many_lines)]
    fn seed_module_bindings(
        module: &morph_parser::MxSource,
        module_path: &Path,
        graph: &morph_parser::ModuleGraph,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let ns = ns_of(graph, module_path)?;
        let mut seeded: HashSet<String> = HashSet::new();
        for sb in &module.shared_bindings {
            if sb.init.is_empty() {
                anyhow::bail!(
                    "export {{ {getter}, {setter} }} must give morphShared an initial value (in {path})",
                    getter = sb.getter,
                    setter = sb.setter,
                    path = module_path.display()
                );
            }
            let accessor = shared_signal_accessor(&sb.getter);
            let ty = shared_binding_type(&sb.type_arg, &sb.init);
            Self::register_binding(
                module_path,
                &ns,
                &accessor,
                &ty,
                &sb.init,
                &sb.getter,
                &sb.setter,
                ctx,
            );
            frame
                .vars
                .insert(sb.getter.clone(), format!("::{MODULE_NS_ROOT}::{ns}::{accessor}().get()"));
            frame
                .vars
                .insert(sb.setter.clone(), format!("::{MODULE_NS_ROOT}::{ns}::{accessor}().set"));
            if ty != "auto" {
                frame.types.insert(sb.getter.clone(), ty);
            }
            seeded.insert(sb.getter.clone());
            seeded.insert(sb.setter.clone());
        }
        for eb in &module.event_bindings {
            frame.events.insert(eb.name.clone(), event_channel_id(module_path, &eb.name));
            Self::register_event(module_path, &ns, &eb.name, ctx);
            seeded.insert(eb.name.clone());
        }
        // Own functions/vars/classes: every binding lives in its defining
        // file's namespace (same universal rule as shared/events), so even
        // unexported helpers rewrite to qualified calls at use sites.
        for fd in &module.function_declarations {
            Self::register_module_binding(module_path, &ns, "function", &fd.name, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{ns}::{}", binding_ident(&fd.name));
            Self::seed_frame_name(frame, module_path, &fd.name, &qualified)?;
            seeded.insert(fd.name.clone());
        }
        // Return types of this module's functions. The defining module's
        // translation records them; component instance frames (`<Panel />`)
        // are built later and still call those factories before their own
        // snippets are translated.
        if let Some(fn_types) = ctx.module_fn_types.get(module_path) {
            for (name, ty) in fn_types {
                frame.types.entry(name.clone()).or_insert_with(|| ty.clone());
            }
        }
        // Plain top-level consts (including arrow helpers) are emitted as
        // values inside the same namespace; without these mappings their use
        // sites stay unqualified and C++ cannot see them.
        for name in &module.global_var_names {
            Self::register_module_binding(module_path, &ns, "var", name, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{ns}::{}", binding_ident(name));
            Self::seed_frame_name(frame, module_path, name, &qualified)?;
            seeded.insert(name.clone());
        }
        // Dynamic top-level values (`const data = JSON.parse(...)`) need
        // their C++ type at every use site so member access picks the
        // bracket lookup; the declaration itself is translated separately.
        for (name, ty) in &module.global_var_types {
            frame.types.insert(name.clone(), ty.clone());
            // Component/node snippets also receive ambient types from
            // IRWindow's module bindings; record the type there so native
            // values (`morph::URL`) lower field reads to method calls even
            // outside the defining module function.
            Self::set_module_binding_type(module_path, name, ty, ctx);
        }
        // Identifier handler refs call zero-param functions as `f()`.
        for fd in module
            .function_declarations
            .iter()
            .chain(module.components.iter().flat_map(|c| c.inner_functions.iter()))
        {
            if let Some(arity) = callable_arity(&fd.source) {
                frame.fn_arity.insert(fd.name.clone(), arity);
            }
        }
        for ev in &module.exported_vars {
            Self::register_module_binding(module_path, &ns, "var", &ev.name, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{ns}::{}", binding_ident(&ev.name));
            Self::seed_frame_name(frame, module_path, &ev.name, &qualified)?;
            seeded.insert(ev.name.clone());
        }
        for cd in &module.class_declarations {
            Self::register_module_binding(module_path, &ns, "class", &cd.name, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{ns}::{}", binding_ident(&cd.name));
            Self::seed_frame_name(frame, module_path, &cd.name, &qualified)?;
            seeded.insert(cd.name.clone());
        }
        // Class metadata is needed by function snippets translated after
        // this pass; collect it before imports so imported classes can use
        // the module's own classes for type inference.
        frame.classes = Self::collect_module_classes(module, frame)?;
        // Enum member values inline at every use site; the defining
        // module's own snippets need them without a C++ declaration.
        for info in &module.enum_declarations {
            frame.classes.enums.insert(info.name.clone(), info.clone());
        }
        // Rest-parameter shapes travel with the same ambient metadata as
        // classes: every direct call in this module's snippets needs them,
        // including calls with no spread at all.
        for fd in module
            .function_declarations
            .iter()
            .chain(module.components.iter().flat_map(|c| c.inner_functions.iter()))
        {
            if let Some(sig) = callable_signature(&fd.source) {
                frame.classes.functions.insert(fd.name.clone(), sig);
            }
        }
        // Own re-export aliases (`export { x } from`, `export *`).
        Self::seed_re_exports(module, module_path, graph, &ns, ctx)?;
        // Named imports of directly-imported modules expose their bindings.
        let Some(resolved_mod) = graph.modules.get(module_path) else {
            return Ok(());
        };
        for (raw_path, target_path) in &resolved_mod.module_imports {
            let Some(target_mod) = graph.modules.get(target_path) else { continue };
            for imp in &module.imports {
                let morph_parser::MxImportKind::Component { path, specifiers, default, namespace } =
                    &imp.kind
                else {
                    continue;
                };
                if path != raw_path {
                    continue;
                }
                if let Some(local) = namespace {
                    if !seeded.insert(local.clone()) {
                        anyhow::bail!(
                            "ambiguous import of `{local}` in {}: it is both an export and an import, or imported from two different modules; import it from only one module",
                            module_path.display()
                        );
                    }
                    let target_ns = ns_of(graph, target_path)?;
                    frame
                        .namespace_aliases
                        .insert(local.clone(), format!("::{}::{target_ns}::", MODULE_NS_ROOT));
                    Self::seed_namespace_import(
                        &target_mod.source,
                        target_path,
                        graph,
                        local,
                        module_path,
                        frame,
                        ctx,
                    )?;
                }
                if let Some(local) = default {
                    Self::seed_default_import(
                        &target_mod.source,
                        target_path,
                        graph,
                        local,
                        module_path,
                        frame,
                        ctx,
                    )?;
                }
                for (local, imported) in specifiers {
                    if !seeded.insert(local.clone()) {
                        anyhow::bail!(
                            "ambiguous import of `{local}` in {}: it is both an export and an import, or imported from two different modules; import it from only one module",
                            module_path.display()
                        );
                    }
                    Self::seed_named_import(
                        &target_mod.source,
                        target_path,
                        graph,
                        local,
                        imported,
                        module_path,
                        frame,
                        ctx,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Resolve one named import specifier against the target's full
    /// inventory, following re-exports to the ultimate definition site.
    /// Components resolve at use sites (`resolve_binding`) and are skipped
    /// here; anything else unknown is a hard error.
    #[allow(clippy::too_many_arguments)]
    fn seed_named_import(
        target: &morph_parser::MxSource,
        target_path: &Path,
        graph: &morph_parser::ModuleGraph,
        local: &str,
        imported: &str,
        module_path: &Path,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let target_ns = ns_of(graph, target_path)?;
        // Components keep use-site resolution.
        if morph_parser::resolve_component_export(graph, target_path, imported).is_some() {
            return Ok(());
        }
        // Enums are compile-time values: import the member table under the
        // local name, not a C++ symbol. Follows re-export chains.
        if let Some(info) = morph_parser::resolve_enum_export(graph, target_path, imported) {
            frame.classes.enums.insert(local.to_string(), info);
            return Ok(());
        }
        // Named imports name the target's *export*; `export { local as
        // exported }` renames on the way out, so map back to the declared
        // binding before looking it up.
        let original = target
            .named_exports
            .iter()
            .find(|(_, exported)| exported == imported)
            .map_or(imported, |(local, _)| local.as_str());
        let listed = target.named_exports.iter().any(|(local, _)| local == original);
        if let Some(sb) = target.shared_bindings.iter().find(|b| b.getter == original) {
            let accessor = shared_signal_accessor(&sb.getter);
            let ty = shared_binding_type(&sb.type_arg, &sb.init);
            Self::register_binding(
                target_path,
                &target_ns,
                &accessor,
                &ty,
                &sb.init,
                &sb.getter,
                &sb.setter,
                ctx,
            );
            let expr = format!("::{MODULE_NS_ROOT}::{target_ns}::{accessor}().get()");
            Self::seed_frame_name(frame, module_path, local, &expr)?;
            Self::register_import(module_path, local, &target_ns, &sb.getter, &expr, ctx);
            if !sb.setter.is_empty() {
                let setter_expr = format!("::{MODULE_NS_ROOT}::{target_ns}::{accessor}().set");
                Self::seed_frame_name(frame, module_path, &sb.setter, &setter_expr)?;
                Self::register_import(
                    module_path,
                    &sb.setter,
                    &target_ns,
                    &sb.setter,
                    &setter_expr,
                    ctx,
                );
            }
            if ty != "auto" {
                frame.types.insert(local.to_string(), ty);
            }
            return Ok(());
        }
        if let Some(sb) = target.shared_bindings.iter().find(|b| b.setter == original) {
            let accessor = shared_signal_accessor(&sb.getter);
            let ty = shared_binding_type(&sb.type_arg, &sb.init);
            Self::register_binding(
                target_path,
                &target_ns,
                &accessor,
                &ty,
                &sb.init,
                &sb.getter,
                &sb.setter,
                ctx,
            );
            let expr = format!("::{MODULE_NS_ROOT}::{target_ns}::{accessor}().set");
            Self::seed_frame_name(frame, module_path, local, &expr)?;
            Self::register_import(module_path, local, &target_ns, &sb.setter, &expr, ctx);
            return Ok(());
        }
        if target.event_bindings.iter().any(|b| b.name == original) {
            let id = event_channel_id(target_path, original);
            if frame.events.insert(local.to_string(), id).is_some() {
                anyhow::bail!(
                    "ambiguous import of `{local}` in {}: bound by two different modules; import it from only one module",
                    module_path.display()
                );
            }
            Self::register_event(target_path, &target_ns, original, ctx);
            return Ok(());
        }
        if target.class_declarations.iter().any(|c| c.name == original && (c.exported || listed)) {
            Self::register_module_binding(target_path, &target_ns, "class", original, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{target_ns}::{}", binding_ident(original));
            Self::seed_frame_name(frame, module_path, local, &qualified)?;
            Self::register_import(module_path, local, &target_ns, original, &qualified, ctx);
            Self::seed_imported_class(target, local, original, frame)?;
            return Ok(());
        }
        if listed || target.function_declarations.iter().any(|f| f.name == original && f.exported) {
            // Plain top-level consts (including arrow helpers) are emitted
            // as values, not functions; `const x = …; export { x }` binds
            // the same C++ symbol under the var kind.
            let kind = if listed && target.global_var_names.iter().any(|n| n == original) {
                "var"
            } else {
                "function"
            };
            Self::register_module_binding(target_path, &target_ns, kind, original, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{target_ns}::{}", binding_ident(original));
            Self::seed_frame_name(frame, module_path, local, &qualified)?;
            if kind == "var" {
                Self::seed_imported_var_type(target, original, local, frame);
            }
            Self::register_import(module_path, local, &target_ns, original, &qualified, ctx);
            if kind == "function" {
                if let Some(fd) = target.function_declarations.iter().find(|f| f.name == original) {
                    if let Some(sig) = callable_signature(&fd.source) {
                        frame.classes.functions.insert(local.to_string(), sig);
                    }
                }
            }
            return Ok(());
        }
        if target.exported_vars.iter().any(|v| v.name == original) {
            Self::register_module_binding(target_path, &target_ns, "var", original, ctx);
            let qualified = format!("::{MODULE_NS_ROOT}::{target_ns}::{}", binding_ident(original));
            Self::seed_frame_name(frame, module_path, local, &qualified)?;
            Self::seed_imported_var_type(target, original, local, frame);
            Self::register_import(module_path, local, &target_ns, original, &qualified, ctx);
            return Ok(());
        }
        // Through re-exports: resolve to the ultimate definition site.
        if let Some((ultimate_path, ultimate_ns, ultimate_name)) =
            Self::resolve_through_reexports(target_path, graph, imported, module_path)?
        {
            let qualified =
                format!("::{MODULE_NS_ROOT}::{ultimate_ns}::{}", binding_ident(&ultimate_name));
            Self::seed_frame_name(frame, module_path, local, &qualified)?;
            Self::register_import(
                module_path,
                local,
                &ultimate_ns,
                &ultimate_name,
                &qualified,
                ctx,
            );
            // Re-exported classes keep their identity: the alias needs the
            // ultimate class's field/accessor/constructor metadata so
            // `new Alias()` lowers to the underlying C++ class. Without
            // this, `instanceof` metadata and construction disagree.
            if let Some(ultimate_mod) = graph.modules.get(&ultimate_path) {
                if morph_parser::exported_class(&ultimate_mod.source, &ultimate_name).is_some() {
                    Self::seed_imported_class(&ultimate_mod.source, local, &ultimate_name, frame)?;
                }
            }
            if let Some(sig) = Self::signature_for_export(graph, &ultimate_ns, &ultimate_name) {
                frame.classes.functions.insert(local.to_string(), sig);
            }
            return Ok(());
        }
        anyhow::bail!(
            "unknown import `{imported}` in {}: {} exports no such binding (function, var, class, component, shared, or event)",
            module_path.display(),
            target_path.display()
        )
    }

    /// Register every export of `target` under dotted keys (`ns.name`) for
    /// an `import * as ns` alias. Named metadata (functions, classes,
    /// enums, vars, shared bindings, events) is seeded exactly like a
    /// named import whose local name contains a dot; re-export chains
    /// resolve through the target's own re-exports.
    #[allow(clippy::too_many_arguments)]
    fn seed_namespace_import(
        target: &morph_parser::MxSource,
        target_path: &Path,
        graph: &morph_parser::ModuleGraph,
        local: &str,
        module_path: &Path,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let mut visited = HashSet::new();
        for name in Self::namespace_export_names(target_path, graph, &mut visited)? {
            let key = format!("{local}.{name}");
            if name == "default" {
                Self::seed_default_import(
                    target,
                    target_path,
                    graph,
                    &key,
                    module_path,
                    frame,
                    ctx,
                )?;
            } else {
                Self::seed_named_import(
                    target,
                    target_path,
                    graph,
                    &key,
                    &name,
                    module_path,
                    frame,
                    ctx,
                )?;
            }
        }
        Ok(())
    }

    /// Every exported name a namespace import exposes, including names
    /// that arrive through `export *` and explicit re-exports. `default`
    /// is included when the target declares a default export.
    fn namespace_export_names(
        target_path: &Path,
        graph: &morph_parser::ModuleGraph,
        visited: &mut HashSet<PathBuf>,
    ) -> anyhow::Result<Vec<String>> {
        let Some(resolved) = graph.modules.get(target_path) else {
            return Ok(Vec::new());
        };
        let source = &resolved.source;
        let mut names: HashSet<String> = HashSet::new();
        for c in &source.components {
            if c.exported {
                names.insert(c.name.clone());
            }
        }
        for sb in &source.shared_bindings {
            names.insert(sb.getter.clone());
            if !sb.setter.is_empty() {
                names.insert(sb.setter.clone());
            }
        }
        for eb in &source.event_bindings {
            names.insert(eb.name.clone());
        }
        for fd in &source.function_declarations {
            if fd.exported {
                names.insert(fd.name.clone());
            }
        }
        for ev in &source.exported_vars {
            names.insert(ev.name.clone());
        }
        for cd in &source.class_declarations {
            if cd.exported {
                names.insert(cd.name.clone());
            }
        }
        for e in &source.enum_declarations {
            if e.exported {
                names.insert(e.name.clone());
            }
        }
        for (_, exported) in &source.named_exports {
            names.insert(exported.clone());
        }
        if source.default_export.is_some() {
            names.insert("default".to_string());
        }
        for re in &source.re_exports {
            if re.star_as.is_some() {
                anyhow::bail!(
                    "`export * as ns` in {} is not supported in a namespace import yet; name re-exports explicitly",
                    target_path.display()
                );
            }
            let Some((_, next)) = resolved.module_imports.iter().find(|(raw, _)| raw == &re.path)
            else {
                continue;
            };
            if re.star {
                if !visited.insert(next.clone()) {
                    continue;
                }
                for name in Self::namespace_export_names(next, graph, visited)? {
                    if name != "default" {
                        names.insert(name);
                    }
                }
            } else {
                for (_, exported) in &re.names {
                    names.insert(exported.clone());
                }
            }
        }
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        Ok(names)
    }

    /// Resolve a default import against the target's default export (any
    /// non-component kind). Components keep use-site resolution and are
    /// skipped; unresolvable defaults stay silent here (use sites still
    /// error, preserving existing behavior for unused imports).
    #[allow(clippy::too_many_arguments)]
    fn seed_default_import(
        target: &morph_parser::MxSource,
        target_path: &Path,
        graph: &morph_parser::ModuleGraph,
        local: &str,
        module_path: &Path,
        frame: &mut InstanceFrame,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let Some(decl) = target.default_export.clone() else {
            return Ok(());
        };
        if target.components.iter().any(|c| c.name == decl) {
            return Ok(());
        }
        if let Some(info) = morph_parser::resolve_enum_export(graph, target_path, "default") {
            frame.classes.enums.insert(local.to_string(), info);
            return Ok(());
        }
        let target_ns = ns_of(graph, target_path)?;
        let kind = if target.function_declarations.iter().any(|f| f.name == decl) {
            "function"
        } else if target.class_declarations.iter().any(|c| c.name == decl) {
            "class"
        } else if target.exported_vars.iter().any(|v| v.name == decl) {
            "var"
        } else if target.global_var_names.iter().any(|n| n == &decl) {
            // `const token = …; export default token` — declared among the
            // module's plain top-level vars (not in `exported_vars`).
            "var"
        } else if let Some(sb) = target.shared_bindings.iter().find(|b| b.getter == decl) {
            // Shared default: map to the getter read.
            let accessor = shared_signal_accessor(&sb.getter);
            let ty = shared_binding_type(&sb.type_arg, &sb.init);
            Self::register_binding(
                target_path,
                &target_ns,
                &accessor,
                &ty,
                &sb.init,
                &sb.getter,
                &sb.setter,
                ctx,
            );
            let expr = format!("::{MODULE_NS_ROOT}::{target_ns}::{accessor}().get()");
            Self::seed_frame_name(frame, module_path, local, &expr)?;
            Self::register_import(module_path, local, &target_ns, &sb.getter, &expr, ctx);
            return Ok(());
        } else {
            return Ok(());
        };
        Self::register_module_binding(target_path, &target_ns, kind, &decl, ctx);
        let qualified = format!("::{MODULE_NS_ROOT}::{target_ns}::{}", binding_ident(&decl));
        Self::seed_frame_name(frame, module_path, local, &qualified)?;
        if kind == "var" {
            Self::seed_imported_var_type(target, &decl, local, frame);
        }
        Self::register_import(module_path, local, &target_ns, &decl, &qualified, ctx);
        if kind == "class" {
            Self::seed_imported_class(target, local, &decl, frame)?;
        }
        if kind == "function" {
            if let Some(fd) = target.function_declarations.iter().find(|f| f.name == decl) {
                if let Some(sig) = callable_signature(&fd.source) {
                    frame.classes.functions.insert(local.to_string(), sig);
                }
            }
        }
        Ok(())
    }

    /// Follow a target's re-exports to the ultimate `(path, ns, name)`
    /// definition site for `imported`. `None` when the target re-exports
    /// nothing by that name. Cycles are hard errors.
    fn resolve_through_reexports(
        target_path: &Path,
        graph: &morph_parser::ModuleGraph,
        imported: &str,
        module_path: &Path,
    ) -> anyhow::Result<Option<(PathBuf, String, String)>> {
        // NOTE: no early exit when the first module lacks re-exports — it
        // may directly define the name (the loop's first iteration checks).
        let mut visited: HashSet<PathBuf> = HashSet::new();
        let mut current_path = target_path.to_path_buf();
        let mut current_name = imported.to_string();
        loop {
            if !visited.insert(current_path.clone()) {
                anyhow::bail!(
                    "re-export cycle while resolving `{imported}` imported in {}",
                    module_path.display()
                );
            }
            let Some(current_mod) = graph.modules.get(&current_path) else {
                return Ok(None);
            };
            // Direct definition wins over further re-exports.
            if let Some(local_name) = Self::direct_export_name(&current_mod.source, &current_name) {
                let ns = ns_of(graph, &current_path)?;
                return Ok(Some((current_path, ns, local_name)));
            }
            let mut advanced = false;
            for re in &current_mod.source.re_exports {
                let Some(orig) = Self::reexport_provides(re, &current_name) else {
                    continue;
                };
                let Some(next) = Self::resolve_module_path(&current_mod, &re.path) else {
                    continue;
                };
                current_path = next;
                current_name = orig;
                advanced = true;
                break;
            }
            if !advanced {
                return Ok(None);
            }
        }
    }

    /// Signature of a function exported from the module owning `ns`.
    /// Re-export chains resolve to the ultimate binding before this call.
    fn signature_for_export(
        graph: &morph_parser::ModuleGraph,
        ns: &str,
        name: &str,
    ) -> Option<morpher::CallableSignature> {
        for path in graph.all_paths() {
            if ns_of(graph, path).ok().as_deref() != Some(ns) {
                continue;
            }
            let module = graph.modules.get(path)?;
            let fd = module.source.function_declarations.iter().find(|f| f.name == name)?;
            return callable_signature(&fd.source);
        }
        None
    }

    /// The local binding `exported` resolves to when the module defines it
    /// directly, if any. `export { local as exported }` renames on the way
    /// out and `export default X` exposes `X` as `default`. Components
    /// resolve separately at use sites.
    fn direct_export_name(source: &morph_parser::MxSource, exported: &str) -> Option<String> {
        let original = if exported == "default" {
            source.default_export.clone().unwrap_or_else(|| exported.to_string())
        } else {
            source
                .named_exports
                .iter()
                .find(|(_, e)| e == exported)
                .map_or_else(|| exported.to_string(), |(l, _)| l.clone())
        };
        if source.components.iter().any(|c| c.name == original) {
            return None;
        }
        let listed = source.named_exports.iter().any(|(l, _)| l == &original);
        let defined =
            source.shared_bindings.iter().any(|b| b.getter == original || b.setter == original)
                || source.event_bindings.iter().any(|b| b.name == original)
                || source
                    .function_declarations
                    .iter()
                    .any(|f| f.name == original && (f.exported || listed))
                || source.exported_vars.iter().any(|v| v.name == original)
                || source
                    .class_declarations
                    .iter()
                    .any(|c| c.name == original && (c.exported || listed))
                || listed
                || source.default_export.as_deref() == Some(original.as_str());
        defined.then_some(original)
    }

    /// Original name a re-export provides under `exported`, if any. Star
    /// re-exports provide every name (resolved against the target's
    /// inventory by the caller loop).
    fn reexport_provides(re: &morph_parser::ReExport, exported: &str) -> Option<String> {
        if re.star {
            return Some(exported.to_string());
        }
        re.names.iter().find(|(_, e)| e == exported).map(|(o, _)| o.clone())
    }

    /// Resolve a re-export/import path against the owning module's resolved
    /// imports.
    fn resolve_module_path(owner: &morph_parser::ResolvedModule, raw: &str) -> Option<PathBuf> {
        owner.module_imports.iter().find(|(p, _)| p == raw).map(|(_, t)| t.clone())
    }

    /// Register the module's own re-export aliases (`using` targets in the
    /// re-exporting namespace, so C++ can call re-exported things).
    /// Re-exported names are NOT local bindings (ES semantics), so the
    /// frame map stays untouched here.
    fn seed_re_exports(
        module: &morph_parser::MxSource,
        module_path: &Path,
        graph: &morph_parser::ModuleGraph,
        ns: &str,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let Some(resolved_mod) = graph.modules.get(module_path) else {
            return Ok(());
        };
        for re in &module.re_exports {
            let Some(target_path) = Self::resolve_module_path(resolved_mod, &re.path) else {
                continue;
            };
            let Some(target_mod) = graph.modules.get(&target_path) else {
                continue;
            };
            if re.star {
                if re.star_as.is_some() {
                    anyhow::bail!(
                        "`export * as ns` in {} is not supported yet; name re-exports explicitly",
                        module_path.display()
                    );
                }
                // Alias every function/var/class binding of the target
                // (components/shared/events resolve through to the
                // ultimate namespace on import and need no alias).
                let mut names = Self::exportable_names(&target_mod.source);
                names.sort();
                for (name, kind) in names {
                    if kind != "function" && kind != "var" && kind != "class" {
                        continue;
                    }
                    let resolved =
                        Self::resolve_through_reexports(&target_path, graph, &name, module_path)?;
                    let (ultimate_ns, ultimate_name) = match resolved {
                        Some((_, ns, name)) => (ns, name),
                        None => (ns_of(graph, &target_path)?, name.clone()),
                    };
                    Self::register_alias(
                        module_path,
                        ns,
                        &name,
                        &ultimate_ns,
                        &ultimate_name,
                        ctx,
                    )?;
                }
                continue;
            }
            for (orig, exported) in &re.names {
                if exported == "default" {
                    anyhow::bail!(
                        "cannot re-export `default` under its own name in {}: rename it (`export {{ default as x }}`)",
                        module_path.display()
                    );
                }
                // Components resolve at use sites through the same re-export
                // chain; no value alias is emitted for them.
                if morph_parser::resolve_component_export(graph, &target_path, orig).is_some() {
                    continue;
                }
                // Enums travel as metadata and inline at use sites; they
                // need no value alias in the barrel's namespace.
                if morph_parser::resolve_enum_export(graph, &target_path, orig).is_some() {
                    continue;
                }
                let (ultimate_ns, ultimate_name) =
                    Self::resolve_through_reexports(&target_path, graph, orig, module_path)?
                        .map(|(_, ns, name)| (ns, name))
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "unknown re-export `{orig}` in {}: {} exports no such binding",
                                module_path.display(),
                                target_path.display()
                            )
                        })?;
                Self::register_alias(module_path, ns, exported, &ultimate_ns, &ultimate_name, ctx)?;
            }
        }
        Ok(())
    }

    /// Every exportable value binding of a module (no default) with its
    /// kind: components, shared, events, functions, vars, classes, and
    /// `export {}`-listed locals.
    fn exportable_names(source: &morph_parser::MxSource) -> Vec<(String, &'static str)> {
        let mut names = HashSet::new();
        for c in &source.components {
            if c.exported {
                names.insert((c.name.clone(), "component"));
            }
        }
        for sb in &source.shared_bindings {
            names.insert((sb.getter.clone(), "shared"));
            if !sb.setter.is_empty() {
                names.insert((sb.setter.clone(), "shared"));
            }
        }
        for eb in &source.event_bindings {
            names.insert((eb.name.clone(), "event"));
        }
        for fd in &source.function_declarations {
            if fd.exported {
                names.insert((fd.name.clone(), "function"));
            }
        }
        for ev in &source.exported_vars {
            names.insert((ev.name.clone(), "var"));
        }
        for cd in &source.class_declarations {
            if cd.exported {
                names.insert((cd.name.clone(), "class"));
            }
        }
        for (l, e) in &source.named_exports {
            names.insert((l.clone(), "named"));
            names.insert((e.clone(), "named"));
        }
        names.into_iter().collect()
    }

    /// Register one shared binding's C++ emission metadata, deduped by its
    /// identity key (module path + getter name).
    fn register_binding(
        module_path: &Path,
        ns: &str,
        accessor: &str,
        ty: &str,
        init: &str,
        getter: &str,
        setter: &str,
        ctx: &mut BuilderCtx,
    ) {
        let mut m = HashMap::new();
        m.insert("key".into(), binding_identity(module_path, getter));
        m.insert("ns".into(), ns.to_string());
        m.insert("accessor".into(), accessor.to_string());
        m.insert("type".into(), ty.to_string());
        m.insert("init".into(), init.to_string());
        m.insert("getter".into(), getter.to_string());
        m.insert("setter".into(), setter.to_string());
        if !ctx.shared_entries.iter().any(|e| e.get("key") == m.get("key")) {
            ctx.shared_entries.push(m);
        }
    }

    /// Attach the C++ type of a module-level binding for codegen's
    /// ambient type map (node expressions use it for member lowering).
    fn set_module_binding_type(module_path: &Path, name: &str, ty: &str, ctx: &mut BuilderCtx) {
        let key = binding_identity(module_path, name);
        if let Some(entry) =
            ctx.module_bindings.iter_mut().find(|entry| entry.get("key").is_some_and(|k| k == &key))
        {
            entry.insert("type".into(), ty.to_string());
        }
    }

    /// Register one function/var/class binding's C++ emission metadata,
    /// deduped by its identity key (module path + name). Every binding
    /// lives in its defining file's namespace — the universal rule that
    /// makes cross-file same-name definitions coexist.
    fn register_module_binding(
        module_path: &Path,
        ns: &str,
        kind: &str,
        name: &str,
        ctx: &mut BuilderCtx,
    ) {
        let mut m = HashMap::new();
        m.insert("key".into(), binding_identity(module_path, name));
        m.insert("kind".into(), kind.to_string());
        m.insert("ns".into(), ns.to_string());
        m.insert("name".into(), name.to_string());
        m.insert("module".into(), module_path.display().to_string());
        if !ctx.module_bindings.iter().any(|e| e.get("key") == m.get("key")) {
            ctx.module_bindings.push(m);
        }
    }

    /// Register one import mapping for codegen (`local` → `expr` in the
    /// importing module): reactive text and list factories substitute
    /// through codegen maps, never builder frames, so imports need IR
    /// entries just like definitions do. Deduped by importer + local.
    fn register_import(
        importer_path: &Path,
        local: &str,
        ultimate_ns: &str,
        ultimate_name: &str,
        expr: &str,
        ctx: &mut BuilderCtx,
    ) {
        let mut m = HashMap::new();
        m.insert("key".into(), binding_identity(importer_path, local));
        m.insert("kind".into(), "import".to_string());
        m.insert("ns".into(), ultimate_ns.to_string());
        m.insert("name".into(), ultimate_name.to_string());
        m.insert("local".into(), local.to_string());
        m.insert("expr".into(), expr.to_string());
        m.insert("module".into(), importer_path.display().to_string());
        if !ctx.module_bindings.iter().any(|e| e.get("key") == m.get("key")) {
            ctx.module_bindings.push(m);
        }
    }

    /// Register a re-export alias (`using` target in the re-exporting
    /// namespace, so C++ can call re-exported things). Deduped by the
    /// alias identity (re-exporting module + exported name).
    fn register_alias(
        module_path: &Path,
        ns: &str,
        name: &str,
        target_ns: &str,
        target_name: &str,
        ctx: &mut BuilderCtx,
    ) -> anyhow::Result<()> {
        let mut m = HashMap::new();
        m.insert("key".into(), binding_identity(module_path, name));
        m.insert("kind".into(), "alias".to_string());
        m.insert("ns".into(), ns.to_string());
        m.insert("name".into(), name.to_string());
        m.insert("target_ns".into(), target_ns.to_string());
        m.insert("target_name".into(), target_name.to_string());
        m.insert("module".into(), module_path.display().to_string());
        if let Some(existing) = ctx.module_bindings.iter().find(|e| e.get("key") == m.get("key")) {
            // Same identity, different meaning (e.g. own `function x` plus
            // `export { x } from ...`): the exported name is ambiguous.
            let same = existing.get("kind") == m.get("kind")
                && existing.get("target_ns") == m.get("target_ns")
                && existing.get("target_name") == m.get("target_name");
            if !same {
                anyhow::bail!(
                    "ambiguous export `{}` in {}: locally defined and re-exported; rename one",
                    name,
                    module_path.display()
                );
            }
            return Ok(());
        }
        ctx.module_bindings.push(m);
        Ok(())
    }

    /// Seed one module-level name into the frame (`name` →
    /// `app::<ns>::<safe_name>`). A different existing mapping is
    /// an ambiguity hard error; an identical one is a harmless re-seed.
    /// Never touches `seeded` (companion names like shared setters must
    /// not trip the explicit-import ambiguity gate); callers track
    /// explicitly-listed names themselves.
    fn seed_frame_name(
        frame: &mut InstanceFrame,
        module_path: &Path,
        name: &str,
        qualified: &str,
    ) -> anyhow::Result<()> {
        if let Some(existing) = frame.vars.get(name) {
            if existing != qualified {
                anyhow::bail!(
                    "ambiguous binding `{name}` in {}: bound by two different modules; import it from only one module",
                    module_path.display()
                );
            }
            return Ok(());
        }
        frame.vars.insert(name.to_string(), qualified.to_string());
        Ok(())
    }

    /// Register one event binding's C++ emission metadata, deduped by its
    /// identity key (module path + event name). The build TU emits one
    /// static `Channel` per entry and lowers string channel references
    /// to the namespace accessor.
    fn register_event(module_path: &Path, ns: &str, name: &str, ctx: &mut BuilderCtx) {
        let mut m = HashMap::new();
        m.insert("key".into(), binding_identity(module_path, name));
        m.insert("ns".into(), ns.to_string());
        m.insert("accessor".into(), event_channel_accessor(name));
        m.insert("event".into(), name.to_string());
        m.insert("channel".into(), event_channel_id(module_path, name));
        m.insert("module".into(), module_path.display().to_string());
        if !ctx.event_entries.iter().any(|e| e.get("key") == m.get("key")) {
            ctx.event_entries.push(m);
        }
    }

    /// Validate a `mid` (Morph ID) attribute value. `mid` exists only at
    /// component use-sites (`<Hero mid="something" />`) for native C++
    /// identification — never inside a component definition, never on
    /// native elements (frontend identity is `id`; the two coexist on one
    /// component). Literal-only, letters-only, canonicalized to
    /// lowercase: `mid="hero"` is valid; `mid={x}` / `mid="item1"` / bare
    /// `mid` are hard errors.
    fn validate_mid(
        tag: &str,
        value: &morph_parser::JsxPropValue,
        line: usize,
        col: usize,
    ) -> anyhow::Result<String> {
        let raw = match value {
            morph_parser::JsxPropValue::String(s) => s.clone(),
            _ => {
                anyhow::bail!(
                    "`mid` on <{tag}> ({line}:{col}) must be a string literal (`mid=\"hero\"`); dynamic values (`mid={{...}}`) are rejected so instance identity always resolves at build time"
                );
            }
        };
        if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_alphabetic()) {
            anyhow::bail!(
                "`mid=\"{raw}\"` on <{tag}> ({line}:{col}) is invalid: letters only (`[a-zA-Z]`, any case), no digits or symbols; use descriptive names like `heroPrimary`"
            );
        }
        Ok(raw.to_lowercase())
    }

    /// C++ constant name for a `mid` value: `hero` → `MID_HERO`.
    fn mid_const_name(mid: &str) -> String {
        let safe: String = mid
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
            .collect();
        format!("MID_{}", safe.to_uppercase())
    }

    /// Emit one assignment entry per (tagged instance × state slot) for
    /// indexed native access. Index is the ordinal among TAGGED instances
    /// of the component type (untagged instances never shift `MID_*`
    /// values). Entries carry everything codegen needs: component
    /// namespace, constant, index, backing signal, type init, and source
    /// location for header mapping comments.
    fn mid_assignments(
        graph: &morph_parser::ModuleGraph,
        ctx: &BuilderCtx,
        // Matches `seed_state_var`: `"__st_"` for entry globals,
        // `"ctx->"` for route mount contexts.
        signal_prefix: &str,
    ) -> anyhow::Result<Vec<HashMap<String, String>>> {
        let mut out = Vec::new();
        let mut types: Vec<(&(PathBuf, String), &Vec<(String, usize, usize, usize, PathBuf)>)> =
            ctx.mid_tags.iter().collect();
        types.sort_by(|a, b| a.0.cmp(b.0));
        for ((module, comp_name), type_tags) in types {
            let module_ns = ns_of(graph, module)?;
            // Component scope: module stem already names single-component
            // modules (`Counter.mx` → `...::counter`), so only append the
            // component name when it differs.
            let stem_last = module_ns.rsplit("::").next().unwrap_or("");
            let comp_seg: String = comp_name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect::<String>()
                .to_lowercase();
            let comp_ns = if comp_seg == stem_last {
                module_ns.clone()
            } else {
                format!("{module_ns}::{comp_seg}")
            };
            let mut tags = type_tags.clone();
            tags.sort_by_key(|(_, instance_no, _, _, _)| *instance_no);
            for (index, (mid, instance_no, line, col, use_site)) in tags.iter().enumerate() {
                let Some(slots) = ctx.mid_states.get(instance_no) else {
                    continue;
                };
                for (suffix_getter, suffix_setter, init) in slots {
                    let mut m = HashMap::new();
                    m.insert("key".into(), format!("{}::{comp_name}::{mid}", module.display()));
                    m.insert("ns".into(), comp_ns.clone());
                    m.insert("comp".into(), comp_name.clone());
                    m.insert("mid".into(), mid.clone());
                    m.insert("const".into(), Self::mid_const_name(mid));
                    m.insert("index".into(), index.to_string());
                    m.insert(
                        "signal".into(),
                        format!("{signal_prefix}inst{instance_no}_{suffix_getter}"),
                    );
                    m.insert("getter".into(), suffix_getter.clone());
                    m.insert("setter".into(), suffix_setter.clone());
                    m.insert("init".into(), init.clone());
                    m.insert("module".into(), use_site.display().to_string());
                    m.insert("loc".into(), format!("{line}:{col}"));
                    out.push(m);
                }
            }
        }
        Ok(out)
    }

    /// Expand one `<Tag ... />` instantiation into its root IR node.
    ///
    /// # Errors
    /// Rejects children, unresolvable tags, render cycles, and bad props.
    #[allow(clippy::too_many_arguments)]
    fn expand_instance(
        &self,
        graph: &morph_parser::ModuleGraph,
        ctx: &mut BuilderCtx,
        parent_frame: &InstanceFrame,
        tag: &str,
        call_props: &HashMap<String, morph_parser::JsxPropValue>,
        children: &[morph_parser::JsxNode],
        line: usize,
        col: usize,
        css_rules: &[(String, morph_parser::CssRule)],
        depth: usize,
        ancestors: &[AncestorHint],
        extra_headers: &mut Vec<String>,
        keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<IRNode> {
        if call_props.contains_key("ref") {
            anyhow::bail!(
                "`ref` on component <{tag}> ({line}:{col}) is not supported; attach `ref={{handle}}` to a native element inside the component instead"
            );
        }
        if call_props.contains_key("children") {
            anyhow::bail!(
                "mx-component-children: `<{tag}>` was given a `children=` attribute ({line}:{col}); nest the content between the tags instead — `children` is a compile-time slot, not a prop value"
            );
        }
        // Synthetic layout tags resolve through the registry (layouts
        // are never imported by the page); everything else resolves
        // the ordinary way from the caller's module.
        let layout_target = ctx.layout_registry.get(tag).cloned();
        let (target_module, comp) = match &layout_target {
            Some((module, name)) => {
                let comp = graph
                    .modules
                    .get(module)
                    .and_then(|m| m.source.components.iter().find(|c| &c.name == name))
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("layout component `{name}` is missing"))?;
                (module.clone(), comp)
            }
            None => resolve_binding(graph, &parent_frame.module, tag)
                .map_err(|e| anyhow::anyhow!("{e} (used at {line}:{col})"))?,
        };
        if !children.is_empty() && !comp.accepts_children() {
            anyhow::bail!(
                "mx-component-children: component <{tag}> does not accept children ({line}:{col}); declare `children: MorphChildren` on `{}` and render `{{children}}`, or pass content via props",
                comp.name
            );
        }
        // Prop values are caller code too: reading the caller's own
        // slot as a value here is the same runtime misuse.
        for value in call_props.values() {
            let src = match value {
                morph_parser::JsxPropValue::Expr(s)
                | morph_parser::JsxPropValue::Template(s)
                | morph_parser::JsxPropValue::Ref(s)
                | morph_parser::JsxPropValue::Fn(s) => Some(s.as_str()),
                _ => None,
            };
            if let Some(src) = src {
                reject_children_value(src, parent_frame)
                    .map_err(|e| anyhow::anyhow!("{e} (prop on <{tag}> at {line}:{col})"))?;
            }
        }
        if ctx.stack.iter().any(|(m, c)| m == &target_module && c == &comp.name) {
            let mut chain: Vec<String> = ctx.stack.iter().map(|(_, c)| c.clone()).collect();
            chain.push(comp.name.clone());
            anyhow::bail!("cyclic component instantiation: {}", chain.join(" → "));
        }
        if comp.props.iter().any(|p| p.name == "mid") || comp.props_param == "mid" {
            anyhow::bail!(
                "component `{}` declares a prop named `mid` ({}): `mid` is reserved for native instance identity; rename it",
                comp.name,
                target_module.display()
            );
        }
        let instance_no = ctx.next_instance;
        ctx.next_instance += 1;
        let prefix = format!("inst{instance_no}");
        // `mid` is reserved (like `key`): claim it here so it never
        // reaches prop binding, and record the tag for native indexing.
        let bound_props: HashMap<String, morph_parser::JsxPropValue> = call_props
            .iter()
            .filter(|(k, _)| k.as_str() != "mid")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Some(mid_value) = call_props.get("mid") {
            // Canonical form: lowercased (`Hero` ≡ `hero`).
            let mid = Self::validate_mid(tag, mid_value, line, col)?;
            if ctx.list_depth > 0 {
                anyhow::bail!(
                    "`mid=\"{mid}\"` on <{tag}> ({line}:{col}): list items share one state slot per template, so per-item identity does not exist; remove `mid` here"
                );
            }
            let tags = ctx.mid_tags.entry((target_module.clone(), comp.name.clone())).or_default();
            if let Some((_, _, first_line, first_col, _)) =
                tags.iter().find(|(m, _, _, _, _)| m == &mid)
            {
                anyhow::bail!(
                    "duplicate `mid=\"{mid}\"` on <{tag}> ({line}:{col}): already used at {first_line}:{first_col}; `mid` must be unique per component type"
                );
            }
            tags.push((mid, instance_no, line, col, parent_frame.module.clone()));
        }
        ctx.stack.push((target_module.clone(), comp.name.clone()));

        if !ctx.modules_emitted.contains(&target_module) {
            ctx.modules_emitted.insert(target_module.clone());
            if let Some(module) = graph.modules.get(&target_module) {
                let mut neutral = InstanceFrame::root(module.path.clone());
                Self::seed_module_bindings(&module.source, &module.path, graph, &mut neutral, ctx)?;
                let snapshot = std::mem::take(&mut ctx.premain);
                self.translate_module_globals(&module.source, &mut neutral, ctx, extra_headers)?;
                let mut added = std::mem::replace(&mut ctx.premain, snapshot);
                added.retain(|p| !ctx.premain.contains(p));
                ctx.premain.extend(added);
                for log in &module.source.console_logs {
                    if !ctx.logs.contains(log) {
                        ctx.logs.push(log.clone());
                    }
                }
            }
        }

        let comp_module_source = graph
            .modules
            .get(&target_module)
            .map(|m| &m.source)
            .ok_or_else(|| anyhow::anyhow!("module for <{tag}> is missing from the graph"))?;
        let mut frame = InstanceFrame::instance(target_module.clone());
        frame.props_param.clone_from(&comp.props_param);
        frame.children_accessors = comp.children_accessors();
        if comp.accepts_children() {
            frame.children_payload = Some(Box::new(ChildrenPayload {
                nodes: children.to_vec(),
                frame: Box::new(parent_frame.clone()),
            }));
        }

        Self::seed_module_bindings(comp_module_source, &target_module, graph, &mut frame, ctx)?;

        for sv in &comp.state_vars {
            let getter = format!("{prefix}_{}", sv.getter);
            let setter = format!("{prefix}_{}", sv.setter);
            ctx.push_state_slot(state_slot(
                &getter,
                &setter,
                &sv.init,
                true,
                &ns_of(graph, &target_module).unwrap_or_default(),
            ));
            if !sv.getter.is_empty() {
                Self::seed_state_var(
                    &mut frame,
                    &sv.getter,
                    &sv.setter,
                    &sv.init,
                    &getter,
                    &setter,
                    ctx.signal_prefix,
                );
                // State slots backing indexed native access (`mid`).
                ctx.mid_states.entry(instance_no).or_default().push((
                    sv.getter.clone(),
                    sv.setter.clone(),
                    sv.init.clone(),
                ));
            }
        }
        Self::seed_ref_vars(
            &comp.refs,
            &mut frame,
            ctx,
            Some(&prefix),
            ctx.signal_prefix == "ctx->",
        );
        Self::preseed_sibling_names(
            &comp,
            &mut frame,
            Some(&prefix),
            !ctx.item_state_stack.is_empty(),
        );
        Self::seed_mutable_locals(
            &comp,
            &mut frame,
            ctx,
            Some(&prefix),
            &ns_of(graph, &target_module).unwrap_or_default(),
        );
        self.bind_props(
            ctx,
            &comp,
            &bound_props,
            &mut frame,
            parent_frame,
            extra_headers,
            &prefix,
            tag,
            line,
            col,
        )?;
        self.expand_component_sources(&comp, &mut frame, ctx, extra_headers)?;
        for log in &comp.console_logs {
            if !ctx.logs.contains(log) {
                ctx.logs.push(log.clone());
            }
        }

        let node = self.build_node_in(
            &comp.jsx,
            css_rules,
            depth,
            ancestors,
            &frame,
            ctx,
            extra_headers,
            keyframes,
        )?;
        ctx.stack.pop();
        Ok(node)
    }

    /// Bind call-site JSX attributes to a component's declared props.
    /// `frame` must already carry the instance's states + sibling names.
    ///
    /// # Errors
    /// Rejects missing required props, unknown props, and props on
    /// components that declare none.
    #[allow(clippy::too_many_arguments)]
    fn bind_props(
        &self,
        ctx: &mut BuilderCtx,
        comp: &morph_parser::MxComponent,
        call_props: &HashMap<String, morph_parser::JsxPropValue>,
        frame: &mut InstanceFrame,
        parent_frame: &InstanceFrame,
        extra_headers: &mut Vec<String>,
        prefix: &str,
        tag: &str,
        line: usize,
        col: usize,
    ) -> anyhow::Result<()> {
        let call: HashMap<&String, &morph_parser::JsxPropValue> =
            call_props.iter().filter(|(k, _)| k.as_str() != "key").collect();
        if comp.props.is_empty() && comp.props_param.is_empty() {
            if let Some((name, _)) = call.iter().next() {
                anyhow::bail!(
                    "component <{tag}> takes no props but got `{name}` ({}:{}); declare `props: {{ ... }}` on `{}` to accept it",
                    line,
                    col,
                    comp.name
                );
            }
            return Ok(());
        }
        if comp.props.is_empty() {
            for (name, value) in &call {
                let expr = self.translate_call_prop(
                    ctx,
                    value,
                    parent_frame,
                    extra_headers,
                    None,
                    prefix,
                    tag,
                    line,
                    col,
                )?;
                frame.vars.insert((*name).clone(), expr.clone());
                frame.prop_binds.insert((*name).clone(), format!("({expr})"));
            }
            return Ok(());
        }
        for prop in &comp.props {
            // The children slot arrives as nested JSX (see the payload
            // on the instance frame), never as a bound attribute; it
            // is also never "missing" when the caller nests nothing.
            if prop.name == "children" {
                continue;
            }
            // The body reads a renamed destructure by its local name
            // (`{ title: t }` reads `t`); bind under that name.
            let local = prop.local_name().to_string();
            match call.get(&prop.name) {
                Some(value) => {
                    let expr = self.translate_call_prop(
                        ctx,
                        value,
                        parent_frame,
                        extra_headers,
                        Some(prop),
                        prefix,
                        tag,
                        line,
                        col,
                    )?;
                    frame.vars.insert(local.clone(), expr.clone());
                    if !prop.is_function() {
                        let class = ts_type_class(&prop.prop_type);
                        if !class.is_empty() {
                            frame.types.insert(local.clone(), class);
                        }
                    }
                    frame.prop_binds.insert(local.clone(), format!("({expr})"));
                }
                None if prop.optional => match prop_zero_value(prop) {
                    Some((expr, class)) => {
                        frame.vars.insert(local.clone(), expr.clone());
                        frame.types.insert(local.clone(), class);
                        frame.prop_binds.insert(local.clone(), format!("({expr})"));
                    }
                    None => {
                        anyhow::bail!(
                                "optional prop `{}` of <{tag}> was omitted ({}:{}) but has no synthesizable default (type `{}`); pass it explicitly",
                                prop.name,
                                line,
                                col,
                                prop.prop_type
                            );
                    }
                },
                None => {
                    anyhow::bail!(
                        "component <{tag}> is missing required prop `{}` ({}:{}); declared props of `{}`: {}",
                        prop.name,
                        line,
                        col,
                        comp.name,
                        comp.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
                    );
                }
            }
        }
        for name in call.keys() {
            if comp.prop(name).is_none() {
                let known =
                    comp.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
                anyhow::bail!(
                    "unknown prop `{name}` on <{tag}> ({}:{}); `{}` declares: {known}",
                    line,
                    col,
                    comp.name
                );
            }
        }
        Ok(())
    }

    /// Translate one call-site prop value against the parent scope.
    ///
    /// Inline arrows on function-typed props become mangled premain
    /// functions typed from the declared signature.
    ///
    /// # Errors
    /// Rejects untranslatable values, inline functions on non-function
    /// props, and style objects as props.
    #[allow(clippy::too_many_arguments)]
    fn translate_call_prop(
        &self,
        ctx: &mut BuilderCtx,
        value: &morph_parser::JsxPropValue,
        parent_frame: &InstanceFrame,
        extra_headers: &mut Vec<String>,
        declared: Option<&morph_parser::ComponentProp>,
        prefix: &str,
        tag: &str,
        line: usize,
        col: usize,
    ) -> anyhow::Result<String> {
        match value {
            morph_parser::JsxPropValue::String(s) => {
                // `"1"` vs `1`: quote only for string-ish (or unknown) props.
                let string_like = declared
                    .is_none_or(|p| p.prop_type.is_empty() || p.prop_type.contains("string"));
                if string_like {
                    Ok(format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
                } else {
                    Ok(s.clone())
                }
            }
            morph_parser::JsxPropValue::Bool => Ok("true".to_string()),
            morph_parser::JsxPropValue::Ref(name) => self
                .translate_logic(
                    name,
                    &parent_frame.vars,
                    &parent_frame.types,
                    &parent_frame.events,
                    &parent_frame.classes,
                    &parent_frame.namespace_aliases,
                )
                .map(|out| {
                    extra_headers.extend(include_lines(&out.includes));
                    normalize_item_member_expr(
                        out.body.trim().trim_end_matches(';').trim(),
                        parent_frame,
                    )
                })
                .filter(|b| !b.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("cannot resolve prop value `{name}` on <{tag}> ({line}:{col})")
                }),
            morph_parser::JsxPropValue::Expr(src) | morph_parser::JsxPropValue::Template(src) => {
                let src = subst_props_refs(src, parent_frame);
                self.translate_logic(
                    &src,
                    &parent_frame.vars,
                    &parent_frame.types,
                    &parent_frame.events,
                    &parent_frame.classes,
                    &parent_frame.namespace_aliases,
                )
                .map(|out| {
                    extra_headers.extend(include_lines(&out.includes));
                    normalize_item_member_expr(
                        out.body.trim().trim_end_matches(';').trim(),
                        parent_frame,
                    )
                })
                .filter(|b| !b.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("cannot translate prop value on <{tag}> ({line}:{col})")
                })
            }
            morph_parser::JsxPropValue::Fn(src) => {
                let prop = declared.filter(|p| p.is_function()).ok_or_else(|| {
                    anyhow::anyhow!(
                        "inline function passed to non-function prop on <{tag}> ({line}:{col}); declare the prop as `(...) => ...` to accept it"
                    )
                })?;
                self.synthesize_adapter(
                    ctx,
                    prop,
                    src,
                    parent_frame,
                    extra_headers,
                    prefix,
                    tag,
                    line,
                    col,
                )
            }
            morph_parser::JsxPropValue::Style(_) => {
                anyhow::bail!("style objects cannot be passed as props on <{tag}> ({line}:{col})");
            }
        }
    }

    /// Turn an inline arrow into a mangled premain function typed from the
    /// declared prop signature. The body captures the call site, so it
    /// translates against the parent frame.
    ///
    /// # Errors
    /// Rejects unsupported signatures (generics, optional/rest params),
    /// async bodies, arity mismatches, and untranslatable bodies.
    #[allow(clippy::too_many_arguments)]
    fn synthesize_adapter(
        &self,
        ctx: &mut BuilderCtx,
        prop: &morph_parser::ComponentProp,
        arrow_src: &str,
        parent_frame: &InstanceFrame,
        extra_headers: &mut Vec<String>,
        prefix: &str,
        tag: &str,
        line: usize,
        col: usize,
    ) -> anyhow::Result<String> {
        let (sig_params, ret) = parse_fn_type(&prop.prop_type).map_err(|e| {
            anyhow::anyhow!("function prop `{}` on <{tag}> ({}:{}): {e}", prop.name, line, col)
        })?;
        let (params_src, body, is_block) = parse_callable_parts(arrow_src).map_err(|e| {
            anyhow::anyhow!("function prop `{}` on <{tag}> ({}:{}): {e}", prop.name, line, col)
        })?;
        let callback_params: Vec<String> = if params_src.trim().is_empty() {
            Vec::new()
        } else {
            split_top_level_commas(params_src.trim())
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .collect()
        };
        if callback_params.len() > sig_params.len() {
            anyhow::bail!(
                "function prop `{}` on <{tag}> ({}:{}) takes {} parameter(s) but the callback declares {}",
                prop.name, line, col, sig_params.len(), callback_params.len()
            );
        }
        // Signature: callback names (what the body references) with declared
        // types positionally; pad missing trailing params as unused. A
        // destructured parameter lowers to one synthetic argument plus a
        // `const <pattern> = __argN;` prelude, matching event payloads.
        let mut params: Vec<String> = Vec::new();
        let mut prelude: Vec<String> = Vec::new();
        let mut shadowed = HashSet::new();
        for (i, (_, ptype, _)) in sig_params.iter().enumerate() {
            let Some(raw) = callback_params.get(i) else {
                params.push(format!("_unused{i}: {ptype}"));
                continue;
            };
            let raw = raw.trim();
            if raw.starts_with("...") {
                anyhow::bail!(
                    "function prop `{}` on <{tag}> ({}:{}): rest parameters are not supported",
                    prop.name,
                    line,
                    col
                );
            }
            if raw.starts_with('{') || raw.starts_with('[') {
                // A whole-pattern default is unreachable for this adapter:
                // the prop signature always supplies one payload argument.
                // Strip it and destructure that argument as usual.
                let pattern = destructured_param_pattern(raw);
                let arg = format!("__arg{i}");
                params.push(format!("{arg}: {ptype}"));
                prelude.push(format!("const {pattern} = {arg};"));
                shadowed.extend(destructured_binding_names(pattern));
            } else {
                let name = simple_param_name(raw).ok_or_else(|| {
                    anyhow::anyhow!(
                        "function prop `{}` on <{tag}> ({}:{}): unsupported parameter `{raw}`",
                        prop.name,
                        line,
                        col
                    )
                })?;
                shadowed.insert(name.clone());
                params.push(format!("{name}: {ptype}"));
            }
        }
        // Payload bindings shadow same-named state/props/import aliases for
        // the callback scope, just like a normal JS parameter.
        let local_frame = scope_frame(parent_frame, &shadowed);
        // Defaults and computed keys inside the pattern may reference ambient
        // props/state/imports; rewrite them now that the shadowed names are
        // removed from the frame.
        let prelude: Vec<String> =
            prelude.into_iter().map(|line| prepare_pattern_source(&line, &local_frame)).collect();
        let ret_ann = if ret.is_empty() { "void".to_string() } else { ret };
        let body_src = if is_block {
            let inner = body.trim();
            let inner =
                inner.strip_prefix('{').and_then(|s| s.strip_suffix('}')).map_or(inner, str::trim);
            let prepared = prepare_source(inner, &local_frame);
            if prelude.is_empty() {
                prepared
            } else {
                format!("{}\n{prepared}", prelude.join("\n"))
            }
        } else if ret_ann.trim() == "void" {
            let prepared = prepare_source(&body, &local_frame);
            if prelude.is_empty() {
                format!("{prepared};")
            } else {
                format!("{}\n{prepared};", prelude.join("\n"))
            }
        } else {
            let prepared = prepare_source(&body, &local_frame);
            if prelude.is_empty() {
                format!("return ({prepared});")
            } else {
                format!("{}\nreturn ({prepared});", prelude.join("\n"))
            }
        };
        let mangled = format!("{prefix}_prop_{}", prop.name);
        let ts_src =
            format!("function {mangled}({}): {ret_ann} {{ {body_src} }}", params.join(", "));
        let Some(out) = self.translate_logic(
            &ts_src,
            &local_frame.vars,
            &local_frame.types,
            &local_frame.events,
            &local_frame.classes,
            &local_frame.namespace_aliases,
        ) else {
            anyhow::bail!(
                "function prop `{}` on <{tag}> ({}:{}) could not be translated",
                prop.name,
                line,
                col
            );
        };
        let cpp = strip_static_linkage(&out.body);
        if morpher::contains_unsupported_marker(&cpp) {
            anyhow::bail!(
                "function prop `{}` on <{tag}> ({}:{}): the destructured parameter could not be lowered (unsupported pattern shape)",
                prop.name,
                line,
                col
            );
        }
        if cpp.is_empty() {
            anyhow::bail!(
                "function prop `{}` on <{tag}> ({}:{}) translated to nothing",
                prop.name,
                line,
                col
            );
        }
        extra_headers.extend(include_lines(&out.includes));
        if !ctx.premain.contains(&cpp) {
            ctx.premain.push(cpp);
        }
        Ok(mangled)
    }

    /// Legacy single-file entry point: custom tags pass through as plain
    /// elements (no module graph). Preserved for `build()` and existing tests.
    fn build_node(
        &self,
        jsx: &morph_parser::JsxNode,
        css_rules: &[(String, morph_parser::CssRule)],
        depth: usize,
        ancestors: &[AncestorHint],
        ambient_vars: &HashMap<String, String>,
        ambient_types: &HashMap<String, String>,
        ambient_classes: &morpher::ClassMetadata,
        extra_headers: &mut Vec<String>,
        keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> IRNode {
        let empty_graph = morph_parser::ModuleGraph {
            entry: PathBuf::new(),
            ns_base: PathBuf::new(),
            modules: HashMap::new(),
            order: Vec::new(),
            package_bases: Vec::new(),
        };
        let mut ctx = BuilderCtx::new(&empty_graph);
        let mut frame = InstanceFrame::root(PathBuf::new());
        frame.vars.clone_from(ambient_vars);
        frame.types.clone_from(ambient_types);
        frame.classes.clone_from(ambient_classes);
        // Infallible here: with an empty graph, instance expansion never
        // triggers, and capture/subst helpers cannot fail.
        self.build_node_in(
            jsx,
            css_rules,
            depth,
            ancestors,
            &frame,
            &mut ctx,
            extra_headers,
            keyframes,
        )
        .expect("legacy build_node without a module graph cannot fail")
    }

    #[allow(clippy::too_many_arguments)]
    // Splitting this builder function risks behavior change.
    #[allow(clippy::too_many_lines)]
    fn build_node_in(
        &self,
        jsx: &morph_parser::JsxNode,
        css_rules: &[(String, morph_parser::CssRule)],
        depth: usize,
        ancestors: &[AncestorHint],
        frame: &InstanceFrame,
        ctx: &mut BuilderCtx,
        extra_headers: &mut Vec<String>,
        keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> anyhow::Result<IRNode> {
        match jsx {
            morph_parser::JsxNode::Element { tag, props, children, line, col, .. } => {
                // ── Component instantiation ──
                if is_custom_tag(tag) && !ctx.graph.modules.is_empty() {
                    let graph: &morph_parser::ModuleGraph = ctx.graph;
                    return self.expand_instance(
                        graph,
                        ctx,
                        frame,
                        tag,
                        props,
                        children,
                        *line,
                        *col,
                        css_rules,
                        depth,
                        ancestors,
                        extra_headers,
                        keyframes,
                    );
                }
                // `mid` is C++-side identity for component instances
                // only. Frontend elements use `id`. The two coexist on
                // one component (`<Comp id="x" mid="y" />`) but `mid`
                // never appears on a native element.
                if props.contains_key("mid") {
                    anyhow::bail!(
                        "`mid` on `<{tag}>` ({line}:{col}): `mid` is only for component use-sites (`<Name mid=\"...\" />`), never native elements and never inside a component definition; frontend identity is `id`"
                    );
                }
                for (prop_name, value) in props {
                    let src = match value {
                        morph_parser::JsxPropValue::Expr(s)
                        | morph_parser::JsxPropValue::Template(s)
                        | morph_parser::JsxPropValue::Ref(s)
                        | morph_parser::JsxPropValue::Fn(s) => Some(s.as_str()),
                        _ => None,
                    };
                    if let Some(src) = src {
                        reject_children_value(src, frame).map_err(|e| {
                            anyhow::anyhow!("{e} (prop `{prop_name}` on <{tag}> at {line}:{col})")
                        })?;
                    }
                }
                let node_id = self.next_id();
                let mut node = IRNode {
                    node_id,
                    node_type: tag.clone(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                let mut hover_style = IRStyle::new();
                let mut active_style = IRStyle::new();
                // A `className={props.className}` expression resolves to a
                // static literal once the prop is bound at the call site, so
                // feed it into build-time class matching (icon components
                // rely on this for `.spin-slow`-style utility/animation CSS).
                let resolved_static_class: Option<String> =
                    match props.get("className").or_else(|| props.get("class")) {
                        Some(morph_parser::JsxPropValue::String(c)) => Some(c.clone()),
                        Some(
                            morph_parser::JsxPropValue::Expr(src)
                            | morph_parser::JsxPropValue::Template(src)
                            | morph_parser::JsxPropValue::Ref(src),
                        ) => resolve_static_class_source(src, frame),
                        _ => None,
                    };
                let (mut classes, id) = element_classes_id(props);
                if classes.is_empty() {
                    if let Some(cls) = &resolved_static_class {
                        classes = cls.split_whitespace().map(str::to_string).collect();
                    }
                }
                // Cascade: collect every matching declaration with its
                // specificity and source order, then apply weakest-first so
                // the winner writes last. Stable sort keeps source order
                // among equal specificities (later sheets win ties). Media
                // rules keep their width condition; the base bucket skips
                // them and full breakpoint variants are built below.
                let mut declarations: Vec<(
                    Specificity,
                    usize,
                    String,
                    String,
                    PseudoKind,
                    Option<morph_parser::CssMedia>,
                )> = Vec::new();
                let mut attr_map = element_attr_map(props);
                if !classes.is_empty() {
                    attr_map.insert("class".to_string(), classes.join(" "));
                }
                for (order, (selector, rule)) in css_rules.iter().enumerate() {
                    if let Some((pseudo, specificity)) = match_selector_detailed_with_attrs(
                        tag,
                        &classes,
                        id.as_deref(),
                        Some(&attr_map),
                        ancestors,
                        selector,
                    ) {
                        for (prop, val) in &rule.properties {
                            declarations.push((
                                specificity,
                                order,
                                prop.clone(),
                                val.clone(),
                                pseudo,
                                rule.media.clone(),
                            ));
                        }
                    }
                }
                declarations.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
                // Author declarations outrank UA state defaults regardless of
                // specificity in the browser cascade, so a UA :hover/:active
                // value may only fill properties the author left untouched.
                let mut author_props: HashSet<String> = declarations
                    .iter()
                    .filter(|(_, _, prop, _, _, _)| css_registry::is_known_property(prop))
                    .map(|(_, _, prop, _, _, _)| prop.clone())
                    .collect();
                if let Some(cls) = &resolved_static_class {
                    author_props.extend(self.tailwind.resolve_many(cls).into_keys());
                }
                if let Some(morph_parser::JsxPropValue::Style(map)) = props.get("style") {
                    author_props.extend(map.keys().cloned());
                }
                if tag != "a" {
                    for hint in ["width", "height"] {
                        if props.contains_key(hint) {
                            author_props.insert(hint.to_string());
                        }
                    }
                }
                for (prop, val) in ua_hover_defaults(tag) {
                    if !author_overrides_ua_state_prop(&author_props, prop) {
                        apply_css_prop(&mut hover_style, prop, val);
                    }
                }
                for (prop, val) in ua_active_defaults(tag) {
                    if !author_overrides_ua_state_prop(&author_props, prop) {
                        apply_css_prop(&mut active_style, prop, val);
                    }
                }
                // Winning declarations per bucket, for animation parsing
                // (Python: matched CSS merged before tailwind/attrs/inline).
                let mut base_props: HashMap<String, String> = HashMap::new();
                let mut hover_props: HashMap<String, String> = HashMap::new();
                for (_, _, prop, val, pseudo, media) in &declarations {
                    if media.is_some() {
                        continue;
                    }
                    let target = match pseudo {
                        PseudoKind::Base => continue,
                        PseudoKind::Hover => &mut hover_style,
                        PseudoKind::Active => &mut active_style,
                    };
                    apply_css_prop(target, prop, val);
                    if *pseudo == PseudoKind::Hover {
                        hover_props.insert(prop.clone(), val.clone());
                    }
                }
                for (_, _, prop, val, pseudo, media) in &declarations {
                    if media.is_none() && *pseudo == PseudoKind::Base {
                        base_props.insert(prop.clone(), val.clone());
                    }
                }

                // Compose the complete static base style for one viewport
                // width (`None` = no media rules). Every breakpoint variant is
                // a full style, so the runtime can swap variants on resize
                // without replaying declarations and losing cascade order.
                let build_static_style = |width: Option<f32>| -> IRStyle {
                    let mut st = IRStyle::new();
                    apply_ua_defaults(&mut st, tag);
                    for (_, _, prop, val, pseudo, media) in &declarations {
                        if *pseudo != PseudoKind::Base {
                            continue;
                        }
                        if let Some(condition) = media {
                            if !condition.supported {
                                continue;
                            }
                            let Some(w) = width else {
                                continue;
                            };
                            if !condition.matches(w) {
                                continue;
                            }
                        }
                        apply_css_prop(&mut st, prop, val);
                    }
                    if let Some(cls) = &resolved_static_class {
                        for (prop, val) in self.tailwind.resolve_many(cls) {
                            apply_css_prop(&mut st, &prop, &val);
                        }
                    }
                    // Presentational hints lose to every stylesheet rule:
                    // HTML width/height attributes apply only when the
                    // cascade left the property unset.
                    if tag != "a" && st.width.is_none() {
                        if let Some(morph_parser::JsxPropValue::String(raw)) = props.get("width") {
                            if let Some(len) = parse_length(raw) {
                                if matches!(len, Length::Px(_) | Length::Pct(_)) {
                                    st.width = Some(len);
                                }
                            }
                        }
                    }
                    if tag != "a" && st.height.is_none() {
                        if let Some(morph_parser::JsxPropValue::String(raw)) = props.get("height") {
                            if let Some(len) = parse_length(raw) {
                                if matches!(len, Length::Px(_) | Length::Pct(_)) {
                                    st.height = Some(len);
                                }
                            }
                        }
                    }
                    if let Some(morph_parser::JsxPropValue::Style(map)) = props.get("style") {
                        for (prop, val) in map {
                            if let morph_parser::StyleValue::Static(s) = val {
                                apply_css_prop(&mut st, prop, s);
                            }
                        }
                    }
                    st
                };
                let mut style = build_static_style(None);

                // Build breakpoint intervals from supported width conditions.
                // Conditions are monotonic in viewport width, so every region
                // between threshold starts has a constant truth vector.
                let media_conditions: Vec<morph_parser::CssMedia> = declarations
                    .iter()
                    .filter_map(|(_, _, _, _, _, media)| media.clone())
                    .filter(|media| media.supported)
                    .collect();
                if !media_conditions.is_empty() {
                    let mut starts: Vec<u32> = vec![0];
                    for condition in &media_conditions {
                        if let Some(max) = condition.max_width {
                            let cut = max.floor() as i64 + 1;
                            if cut > 0 {
                                starts.push(cut as u32);
                            }
                        }
                        if let Some(min) = condition.min_width {
                            let cut = min.ceil() as i64;
                            if cut > 0 {
                                starts.push(cut as u32);
                            }
                        }
                    }
                    starts.sort_unstable();
                    starts.dedup();
                    let mut variants = Vec::new();
                    for (idx, start) in starts.iter().enumerate() {
                        let min_width = *start;
                        let max_width = starts.get(idx + 1).map(|next| next.saturating_sub(1));
                        if max_width.is_some_and(|max| min_width > max) {
                            continue;
                        }
                        variants.push(crate::IRMediaStyle {
                            min_width,
                            max_width,
                            style: build_static_style(Some(min_width as f32)),
                        });
                    }
                    node.media_styles = variants;
                }

                // Presentational hints / Tailwind / inline style also feed
                // animation parsing, independent of the resolved style above.
                if let Some(cls) = &resolved_static_class {
                    for (prop, val) in self.tailwind.resolve_many(cls) {
                        base_props.insert(prop, val);
                    }
                }
                if tag != "a" && style.width.is_none() {
                    if let Some(morph_parser::JsxPropValue::String(raw)) = props.get("width") {
                        if let Some(len) = parse_length(raw) {
                            if matches!(len, Length::Px(_) | Length::Pct(_)) {
                                style.width = Some(len);
                                base_props.insert("width".to_string(), raw.clone());
                            }
                        }
                    }
                }
                if tag != "a" && style.height.is_none() {
                    if let Some(morph_parser::JsxPropValue::String(raw)) = props.get("height") {
                        if let Some(len) = parse_length(raw) {
                            if matches!(len, Length::Px(_) | Length::Pct(_)) {
                                style.height = Some(len);
                                base_props.insert("height".to_string(), raw.clone());
                            }
                        }
                    }
                }
                if let Some(morph_parser::JsxPropValue::Style(map)) = props.get("style") {
                    for (prop, val) in map {
                        if let morph_parser::StyleValue::Static(s) = val {
                            base_props.insert(prop.clone(), s.clone());
                        }
                    }
                }
                node.style = style;
                if let Some(morph_parser::JsxPropValue::Style(map)) = props.get("style") {
                    for (prop, val) in map {
                        if let morph_parser::StyleValue::Expr(expr) = val {
                            node.reactive_style.insert(prop.clone(), capture_raw(expr, frame));
                        }
                    }
                }
                if !hover_style.is_empty_style() {
                    node.hover_style = Some(hover_style);
                }
                if !active_style.is_empty_style() {
                    node.active_style = Some(active_style);
                }
                // CSS animations from merged declarations; keyframe names
                // unknown to the build are dropped like browsers do.
                node.animations = parse_animations(&base_props)
                    .into_iter()
                    .filter(|anim| keyframes.contains_key(&anim.name))
                    .collect();
                node.hover_animations = parse_animations(&hover_props)
                    .into_iter()
                    .filter(|anim| keyframes.contains_key(&anim.name))
                    .collect();
                // CSS transitions from merged declarations; the emitter
                // and serializer skip these unless the duration is > 0.
                let (transition_duration, transition_easing) = parse_transition(&base_props);
                node.transition_duration = transition_duration;
                node.transition_easing = transition_easing;
                // `<a href>` desugar (navigation links): when `href` is
                // present the link keys are consumed here — never rendered
                // as node attrs — and synthesized into a click event.
                // Internal paths lower to navigate/new-window placeholders
                // (manifest-checked at codegen); external schemes open the
                // OS browser. Props ride `data={…}` (never query strings).
                let link_href = if tag == "a" {
                    match props.iter().find(|(k, _)| k.as_str() == "href") {
                        Some((_, morph_parser::JsxPropValue::String(href))) => Some(href.clone()),
                        Some(_) => anyhow::bail!(
                            "link `href` must be a string literal ({line}:{col}); dynamic hrefs cannot be manifest-checked"
                        ),
                        None => None,
                    }
                } else {
                    None
                };
                if let Some(href) = link_href {
                    let target_blank = matches!(
                        props.iter().find(|(k, _)| k.as_str() == "target"),
                        Some((_, morph_parser::JsxPropValue::String(t))) if t == "_blank"
                    );
                    let data_src = match props.iter().find(|(k, _)| k.as_str() == "data") {
                        Some((_, morph_parser::JsxPropValue::Expr(e))) => Some(e.clone()),
                        Some(_) => anyhow::bail!(
                            "link `data` must be an object expression ({line}:{col}); props ride `data={{…}}`"
                        ),
                        None => None,
                    };
                    let body = if is_external_href(&href) {
                        format!(
                            "() => {{ __morph_open_browser(\"{}\") }}",
                            href.replace('"', "\\\"")
                        )
                    } else if target_blank {
                        let mut cfg = Vec::new();
                        for key in ["width", "height", "title"] {
                            if let Some((_, value)) = props.iter().find(|(k, _)| k.as_str() == key)
                            {
                                match value {
                                    // Numeric literals arrive as strings —
                                    // emit them raw so strict runtime
                                    // coercion (`as_int`, no parsing) works.
                                    morph_parser::JsxPropValue::String(s)
                                        if s.parse::<f64>().is_ok() =>
                                    {
                                        cfg.push(format!("{key}: {s}"));
                                    }
                                    morph_parser::JsxPropValue::String(s) => {
                                        cfg.push(format!("{key}: \"{}\"", s.replace('"', "\\\"")));
                                    }
                                    morph_parser::JsxPropValue::Expr(e) => {
                                        cfg.push(format!("{key}: {e}"));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        // Ownership rides along: parent id/route/auto as a
                        // string literal, modal as a bare flag, role as a
                        // string literal. Dynamic values fail the build —
                        // WIDs cannot be computed from markup.
                        if let Some((_, value)) = props.iter().find(|(k, _)| k.as_str() == "parent")
                        {
                            match value {
                                morph_parser::JsxPropValue::String(s) => {
                                    cfg.push(format!("parent: \"{}\"", s.replace('"', "\\\"")));
                                }
                                _ => anyhow::bail!(
                                    "link `parent` must be a string literal ({line}:{col}); pass a window id, route, or \"auto\""
                                ),
                            }
                        }
                        if props.iter().any(|(k, v)| {
                            k.as_str() == "modal" && matches!(v, morph_parser::JsxPropValue::Bool)
                        }) {
                            cfg.push("modal: true".to_string());
                        }
                        if let Some((_, value)) = props.iter().find(|(k, _)| k.as_str() == "role") {
                            match value {
                                morph_parser::JsxPropValue::String(s) => {
                                    cfg.push(format!("role: \"{}\"", s.replace('"', "\\\"")));
                                }
                                _ => anyhow::bail!(
                                    "link `role` must be a string literal ({line}:{col}); expected \"default\", \"dialog\", or \"popup\""
                                ),
                            }
                        }
                        if let Some(data) = data_src {
                            cfg.push(format!("data: {data}"));
                        }
                        format!(
                            "() => {{ const __w = new Window(\"{href}\", {{{}}}) }}",
                            cfg.join(", ")
                        )
                    } else {
                        format!(
                            "() => {{ const __w = useWindow(); __w.navigate(\"{href}\"{}) }}",
                            data_src.map_or_else(String::new, |data| format!(", {data}"))
                        )
                    };
                    node.events.push(IREvent {
                        trigger: "click".into(),
                        action: "call".into(),
                        target: capture_raw(&body, frame),
                        shadowed: vec!["e".into()],
                        rest_functions: rest_function_shapes(&frame.classes),
                        rest_constructors: rest_constructor_shapes(&frame.classes),
                        enums: frame.classes.enums.clone(),
                        classes: frame.classes.names.clone(),
                        class_accessors: frame.classes.accessors.clone(),
                        namespace_aliases: frame.namespace_aliases.clone(),
                    });
                }
                for (k, v) in props {
                    if k == "ref" {
                        apply_ref_prop(&mut node, v, tag, *line, *col, frame, ctx.list_depth)?;
                        continue;
                    }
                    if tag == "a"
                        && (k == "href"
                            || k == "target"
                            || k == "data"
                            || k == "width"
                            || k == "height"
                            || k == "title"
                            || k == "parent"
                            || k == "modal"
                            || k == "role")
                    {
                        continue;
                    }
                    // Bare identifier refs (`onChange={handleChange}`) wire
                    // like arrows; a Ref synthesizes the event call.
                    // <viewport> binding props are never handlers:
                    // `driver={Class}` is a class ref, `texture={handle}`
                    // a value ref — both handled by the viewport arm below.
                    let handler_src: Option<(String, Vec<String>)> =
                        if tag.as_str() == "viewport"
                            && matches!(k.as_str(), "driver" | "texture")
                        {
                            None
                        } else {
                            match v {
                                morph_parser::JsxPropValue::Fn(f) => {
                                    Some(capture_event_handler(f, frame))
                                }
                                morph_parser::JsxPropValue::Ref(r) => {
                                    let call = if frame.fn_arity.get(r) == Some(&0) {
                                        format!("{r}()")
                                    } else {
                                        format!("{r}(e)")
                                    };
                                    Some((capture_raw(&call, frame), vec!["e".into()]))
                                }
                                _ => None,
                            }
                        };
                    if let Some((src, shadowed)) = handler_src {
                        if let Some(trigger) = event_trigger(k) {
                            if let Some(event) = find_event_subscription(&src, &frame.events) {
                                anyhow::bail!(
                                    "mx-event-scope: `{event}.on(...)` inside the `{k}` handler on <{tag}> ({line}:{col}) has no cleanup scope; move the subscription to the component body so it is removed on unmount\n  Learn more: https://morph.levizr.com/docs/errors/mx-event-scope"
                                );
                            }
                            node.events.push(IREvent {
                                trigger: trigger.into(),
                                action: "call".into(),
                                target: src,
                                shadowed,
                                rest_functions: rest_function_shapes(&frame.classes),
                                rest_constructors: rest_constructor_shapes(&frame.classes),
                                enums: frame.classes.enums.clone(),
                                classes: frame.classes.names.clone(),
                                class_accessors: frame.classes.accessors.clone(),
                                namespace_aliases: frame.namespace_aliases.clone(),
                            });
                            continue;
                        }
                    }
                    match (k.as_str(), v) {
                        // ── <viewport> binding props ──────────────────
                        // Exactly one of driver/texture (checked after the
                        // loop). `driver` keeps its raw expression (a
                        // class name from a C++ import); `texture` keeps its
                        // raw expression (a handle: getter call or state).
                        // width/height literals become the layout box below;
                        // every other prop is a driver param (literal values
                        // ride `attrs` as `__vp_param_<name>=<literal>`).
                        _ if tag.as_str() == "viewport"
                            && !matches!(
                                k.as_str(),
                                "id" | "className" | "class" | "key" | "style" | "width" | "height"
                            )
                            && !(k.starts_with("on")
                                && k.len() > 2
                                && k[2..].chars().next().is_some_and(|c| c.is_ascii_uppercase())) =>
                        {
                            match (k.as_str(), v) {
                                ("driver", morph_parser::JsxPropValue::Ref(s))
                                | ("driver", morph_parser::JsxPropValue::Expr(s)) => {
                                    node.attrs.insert("__vp_driver".into(), s.clone());
                                }
                                ("texture", morph_parser::JsxPropValue::Expr(s))
                                | ("texture", morph_parser::JsxPropValue::Ref(s))
                                | ("texture", morph_parser::JsxPropValue::Fn(s)) => {
                                    node.reactive_attrs
                                        .insert("texture".into(), capture_raw(s, frame));
                                }
                                ("texture", morph_parser::JsxPropValue::String(s)) => {
                                    node.attrs.insert("__vp_texture_const".into(), s.clone());
                                }
                                (_, morph_parser::JsxPropValue::String(s)) => {
                                    node.attrs.insert(format!("__vp_param_{k}"), s.clone());
                                }
                                (_, morph_parser::JsxPropValue::Bool) => {
                                    // Boolean shorthand props (`showGrid`)
                                    // arrive as unit Bool meaning true.
                                    node.attrs
                                        .insert(format!("__vp_param_{k}"), "true".to_string());
                                }
                                (_, morph_parser::JsxPropValue::Expr(s))
                                | (_, morph_parser::JsxPropValue::Template(s)) => {
                                    // Dynamic params unsupported in v1:
                                    // record the expression as a raw binding
                                    // the emitter turns into a param write.
                                    node.reactive_attrs
                                        .insert(format!("__vp_param_{k}"), capture_raw(s, frame));
                                }
                                _ => {}
                            }
                        }
                        ("id", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("id".into(), s.clone());
                        }
                        ("src", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("src".into(), s.clone());
                        }
                        // State-bound image source (`src={url}`): React-style
                        // identity. The codegen effect only reloads when the
                        // resulting string changes.
                        (
                            "src",
                            morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Ref(s)
                            | morph_parser::JsxPropValue::Template(s),
                        ) => {
                            if tag.as_str() == "img" {
                                node.reactive_attrs.insert("src".into(), capture_raw(s, frame));
                            }
                        }
                        // Explicit same-path refresh (`reloadKey={rev}`).
                        (
                            "reloadKey",
                            morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Ref(s)
                            | morph_parser::JsxPropValue::Template(s),
                        ) => {
                            if tag.as_str() == "img" {
                                node.reactive_attrs
                                    .insert("reloadKey".into(), capture_raw(s, frame));
                            }
                        }
                        ("placeholder", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("placeholder".into(), s.clone());
                        }
                        ("type", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("type".into(), s.clone());
                        }
                        // Range bounds/step (`<input type="range" min max step>`):
                        // literal numbers ride attrs for codegen to parse.
                        (
                            "min" | "max" | "step",
                            morph_parser::JsxPropValue::String(s)
                            | morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Template(s)
                            | morph_parser::JsxPropValue::Ref(s),
                        ) => {
                            if tag.as_str() == "input" {
                                node.attrs.insert(k.clone(), s.clone());
                            }
                        }
                        // Static input value (`value="prefilled"`).
                        ("value", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("value".into(), s.clone());
                        }
                        // Controlled input (`value={name}`): re-applied by a
                        // state effect in codegen.
                        (
                            "value",
                            morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Ref(s)
                            | morph_parser::JsxPropValue::Template(s),
                        ) => {
                            if matches!(tag.as_str(), "input" | "textarea" | "select") {
                                node.reactive_attrs.insert("value".into(), capture_raw(s, frame));
                            }
                        }
                        // `disabled`, `disabled="true"`, `disabled={true}`.
                        ("disabled", morph_parser::JsxPropValue::Bool)
                        | ("disabled", morph_parser::JsxPropValue::String(_)) => {
                            let on = match v {
                                morph_parser::JsxPropValue::Bool => true,
                                morph_parser::JsxPropValue::String(s) => {
                                    s.eq_ignore_ascii_case("true") || s == "1"
                                }
                                _ => false,
                            };
                            node.attrs.insert(
                                "disabled".into(),
                                (if on { "true" } else { "false" }).into(),
                            );
                        }
                        (
                            "disabled",
                            morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Ref(s)
                            | morph_parser::JsxPropValue::Template(s),
                        ) => {
                            if matches!(tag.as_str(), "input" | "textarea" | "select") {
                                node.reactive_attrs
                                    .insert("disabled".into(), capture_raw(s, frame));
                            }
                        }
                        ("maxLength", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("maxLength".into(), s.clone());
                        }
                        ("minLength", morph_parser::JsxPropValue::String(s)) => {
                            node.attrs.insert("minLength".into(), s.clone());
                        }
                        (
                            "rows" | "cols" | "start",
                            morph_parser::JsxPropValue::String(s)
                            | morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Template(s)
                            | morph_parser::JsxPropValue::Ref(s),
                        ) => {
                            node.attrs.insert(k.clone(), s.clone());
                        }
                        (
                            "for" | "htmlFor",
                            morph_parser::JsxPropValue::String(s)
                            | morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Template(s),
                        ) => {
                            node.attrs.insert("htmlFor".into(), s.clone());
                        }
                        ("selected", morph_parser::JsxPropValue::Bool)
                        | ("selected", morph_parser::JsxPropValue::String(_)) => {
                            let on = match v {
                                morph_parser::JsxPropValue::Bool => true,
                                morph_parser::JsxPropValue::String(s) => {
                                    s.eq_ignore_ascii_case("true") || s == "1"
                                }
                                _ => false,
                            };
                            node.attrs.insert(
                                "selected".into(),
                                (if on { "true" } else { "false" }).into(),
                            );
                        }
                        // Static class strings only drive build-time matching;
                        // only dynamic className={...} becomes a reactive
                        // expression (translated with state at emit time).
                        // Stuffing static strings through JS translation
                        // mangles any word colliding with state (`key op`
                        // with an `op` signal became `key __st_op.get()`).
                        (
                            "className" | "class",
                            morph_parser::JsxPropValue::Expr(s)
                            | morph_parser::JsxPropValue::Template(s)
                            | morph_parser::JsxPropValue::Ref(s),
                        ) => {
                            // Runtime class string via the full translator.
                            // (Instance `props.x` refs are rewritten to bare
                            // names and own locals pre-renamed so the
                            // ambient map resolves them.)
                            let class_src = prepare_source(s, frame);
                            if let Some(out) = self.translate_logic(
                                &class_src,
                                &frame.vars,
                                &frame.types,
                                &frame.events,
                                &frame.classes,
                                &frame.namespace_aliases,
                            ) {
                                extra_headers.extend(include_lines(&out.includes));
                                let body = out.body.trim().trim_end_matches(';').trim().to_string();
                                if !body.is_empty() {
                                    node.reactive_class = body;
                                }
                            }
                            // Build-time branch resolution for ternary arms.
                            let mut fx = analyze_dynamic_class(
                                &class_src,
                                tag,
                                css_rules,
                                &self.tailwind,
                                &frame.vars,
                                &frame.types,
                                self.type_mode,
                                &frame.namespace_aliases,
                                &self.env,
                                extra_headers,
                            );
                            node.class_conditional_effects.append(&mut fx);
                            // Fully-dynamic segments (`thumb-${item.x}`)
                            // resolve no branch above, so precompile every
                            // stylesheet rule this element's runtime class
                            // string could activate; codegen applies them
                            // by token presence, like a browser cascade.
                            if !node.reactive_class.is_empty() {
                                node.dynamic_class_rules =
                                    dynamic_class_candidates(tag, css_rules);
                            }
                        }
                        _ => {}
                    }
                }
                let text_parts: Vec<String> = children
                    .iter()
                    .filter_map(|c| {
                        if let morph_parser::JsxNode::Text(t) = c {
                            Some(t.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                if !text_parts.is_empty() {
                    node.text_content = text_parts.join("");
                }
                if tag == "textarea" {
                    // Textarea children are its initial value, not child
                    // boxes. HTML drops one leading newline after the tag.
                    let mut raw = text_parts.join("");
                    if let Some(rest) = raw.strip_prefix("\r\n") {
                        raw = rest.to_string();
                    } else if let Some(rest) = raw.strip_prefix('\n') {
                        raw = rest.to_string();
                    }
                    node.attrs.entry("value".into()).or_insert(raw);
                    return Ok(node);
                }
                if tag == "svg" {
                    // Root presentation CSS (fill/stroke/etc.) inherits into
                    // the scene; root `transform`/`opacity` stay with the
                    // MorphNode pipeline above. Hover paint state rides the
                    // scene sampler's transition path.
                    let mut root_css: Vec<(String, String)> = base_props
                        .iter()
                        .filter(|(p, _)| {
                            SVG_CSS_PROPS.contains(&p.as_str())
                                && !matches!(p.as_str(), "transform" | "opacity")
                        })
                        .map(|(p, v)| (p.clone(), v.clone()))
                        .collect();
                    root_css.sort();
                    let mut root_hover_css: Vec<(String, String)> = hover_props
                        .iter()
                        .filter(|(p, _)| SVG_STATE_PROPS.contains(&p.as_str()))
                        .map(|(p, v)| (p.clone(), v.clone()))
                        .collect();
                    root_hover_css.sort();
                    let scene = build_inline_svg_scene(
                        tag,
                        props,
                        children,
                        *line,
                        &frame.module,
                        css_rules,
                        keyframes,
                        ancestors,
                        &self.tailwind,
                        &root_css,
                        &root_hover_css,
                        &node.animations.clone(),
                        (node.transition_duration, node.transition_easing.clone()),
                    )?;
                    node.node_type = "svg".into();
                    apply_svg_default_size(&mut node, &scene);
                    node.svg_scene = Some(Box::new(scene));
                    return Ok(node);
                }
                // ── <viewport> validation (after the prop loop) ──────
                // Exactly one binding: driver (class expr) or texture
                // (handle expr). width/height literals already became the
                // node's explicit style size via the generic prop arms.
                if tag.as_str() == "viewport" {
                    let has_driver = node.attrs.contains_key("__vp_driver");
                    let has_texture = node.reactive_attrs.contains_key("texture")
                        || node.attrs.contains_key("__vp_texture_const");
                    if has_driver == has_texture {
                        anyhow::bail!(
                            "<viewport> ({line}:{col}) needs exactly one of `driver={{…}}` \
                             or `texture={{…}}` — got {}",
                            if has_driver { "both" } else { "neither" }
                        );
                    }
                }
                let mut child_ancestors = ancestors.to_vec();
                child_ancestors.insert(0, AncestorHint { tag: tag.clone(), classes, id });
                for child in children {
                    let child_node = self.build_node_in(
                        child,
                        css_rules,
                        depth + 1,
                        &child_ancestors,
                        frame,
                        ctx,
                        extra_headers,
                        keyframes,
                    )?;
                    if child_node.node_type == "__text__"
                        && (child_node.text_content.is_empty()
                            || (child_node.text_content.trim().is_empty()
                                && child_node.text_content != " "))
                    {
                        continue;
                    }
                    // A slot is transparent in its parent: splicing
                    // keeps the caller's root in this formatting
                    // context instead of interposing a fragment box.
                    if matches!(child, morph_parser::JsxNode::Children)
                        && child_node.node_type == "__fragment__"
                    {
                        node.children.extend(child_node.children);
                        continue;
                    }
                    node.children.push(child_node);
                }
                Ok(node)
            }
            morph_parser::JsxNode::Fragment { children, .. } => {
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__fragment__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                for child in children {
                    let child_node = self.build_node_in(
                        child,
                        css_rules,
                        depth,
                        ancestors,
                        frame,
                        ctx,
                        extra_headers,
                        keyframes,
                    )?;
                    if matches!(child, morph_parser::JsxNode::Children)
                        && child_node.node_type == "__fragment__"
                    {
                        node.children.extend(child_node.children);
                        continue;
                    }
                    node.children.push(child_node);
                }
                Ok(node)
            }
            morph_parser::JsxNode::LayoutSlot => {
                ctx.slot_count += 1;
                if ctx.list_depth > 0 {
                    ctx.slot_in_list = true;
                }
                ctx.slot_ancestors = ancestors.to_vec();
                let node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__layout_slot__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                Ok(node)
            }
            morph_parser::JsxNode::Children => {
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__fragment__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                // The caller's JSX builds in the caller's frame (its
                // state/props/imports), at this slot's position in the
                // ancestor chain (the wrapper's DOM ancestry decides
                // CSS descendant matching, not the call-site's).
                if let Some(payload) = &frame.children_payload {
                    for child in &payload.nodes {
                        let built = self.build_node_in(
                            child,
                            css_rules,
                            depth,
                            ancestors,
                            &payload.frame,
                            ctx,
                            extra_headers,
                            keyframes,
                        )?;
                        // Forwarding (`{props.children}` handed to an
                        // inner component) nests one fragment per hop;
                        // flatten so wrappers stay transparent.
                        if matches!(child, morph_parser::JsxNode::Children)
                            && built.node_type == "__fragment__"
                        {
                            node.children.extend(built.children);
                            continue;
                        }
                        node.children.push(built);
                    }
                }
                Ok(node)
            }
            morph_parser::JsxNode::Text(t) => {
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__text__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                node.text_content = t.clone();
                Ok(node)
            }
            morph_parser::JsxNode::Expression(e) => {
                reject_children_value(e, frame)?;
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__expr__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                node.reactive_text = capture_raw(e, frame);
                Ok(node)
            }
            morph_parser::JsxNode::Conditional { condition, then_branch, else_branch, .. } => {
                reject_children_value(condition, frame)?;
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__conditional__".into(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                node.condition_expr = capture_raw(condition, frame);
                for c in then_branch {
                    node.then_nodes.push(self.build_node_in(
                        c,
                        css_rules,
                        depth,
                        ancestors,
                        frame,
                        ctx,
                        extra_headers,
                        keyframes,
                    )?);
                }
                for c in else_branch {
                    node.else_nodes.push(self.build_node_in(
                        c,
                        css_rules,
                        depth,
                        ancestors,
                        frame,
                        ctx,
                        extra_headers,
                        keyframes,
                    )?);
                }
                Ok(node)
            }
            morph_parser::JsxNode::List {
                array_expr,
                key_expr,
                item_template,
                item_param,
                index_param,
                ..
            } => {
                reject_children_value(array_expr, frame)?;
                reject_children_value(key_expr, frame)?;
                let mut node = IRNode {
                    node_id: self.next_id(),
                    node_type: "__list__".into(),
                    // Preserve the map callback's parameter names
                    // (`items.map((it, i) => ...)`): codegen binds them to
                    // `__it` / `__index` in item factories.
                    list_item_param: if item_param.is_empty() {
                        "item".to_string()
                    } else {
                        item_param.clone()
                    },
                    list_index_param: index_param.clone(),
                    enums: frame.classes.enums.clone(),
                    classes: frame.classes.names.clone(),
                    class_accessors: frame.classes.accessors.clone(),
                    namespace_aliases: frame.namespace_aliases.clone(),
                    rest_functions: rest_function_shapes(&frame.classes),
                    rest_constructors: rest_constructor_shapes(&frame.classes),
                    ..Default::default()
                };
                node.list_expr = capture_raw(array_expr, frame);
                node.list_key_expr = capture_raw(key_expr, frame);
                // Item templates resolve the map callback's parameters to
                // the factory's `__it` / `__index` bindings during build,
                // so reactive class/style expressions and component props
                // see the item instead of an unbound callback name.
                let mut item_frame = frame.clone();
                let item_name = if item_param.is_empty() { "item" } else { item_param.as_str() };
                item_frame.vars.insert(item_name.to_string(), "__it".to_string());
                // Leave the item's type unknown so string methods inside
                // item templates (`m.indexOf(...)`, `m.slice(...)`) lower to
                // the native strutil helpers. Typing it as JsValue selects
                // JsValue::indexOf, which only implements array lookup and
                // silently returns -1 for strings.
                item_frame.types.remove(item_name);
                if !index_param.is_empty() {
                    item_frame.vars.insert(index_param.clone(), "__index".to_string());
                    item_frame.types.insert(index_param.clone(), "int".to_string());
                }
                // Component state created inside the item template belongs
                // to the row, not the window: collect it on a scoped bucket
                // and address it through the factory's `__state` object.
                let prev_prefix = ctx.signal_prefix;
                ctx.item_state_stack.push(ItemTemplateScope::default());
                ctx.signal_prefix = "__state->";
                ctx.list_depth += 1;
                let template = self.build_node_in(
                    item_template,
                    css_rules,
                    depth,
                    ancestors,
                    &item_frame,
                    ctx,
                    extra_headers,
                    keyframes,
                );
                ctx.list_depth -= 1;
                ctx.signal_prefix = prev_prefix;
                let item_scope = ctx.item_state_stack.pop().unwrap_or_default();
                node.list_state_vars = item_scope.state_vars;
                node.list_helper_fns = item_scope.helper_fns;
                node.item_template = Some(Box::new(template?));
                Ok(node)
            }
        }
    }

    fn convert_keyframes(
        &self,
        css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ) -> HashMap<String, Vec<crate::node::IRKeyframe>> {
        let mut result: HashMap<String, Vec<crate::node::IRKeyframe>> = HashMap::new();
        for (name, kfs) in css_keyframes {
            let mut converted = Vec::new();
            for kf in kfs {
                let mut raw: HashMap<String, String> = HashMap::new();
                let mut style = IRStyle::new();
                let mut declared: Vec<String> = Vec::new();
                for (prop, val) in &kf.properties {
                    if !is_animatable(prop) {
                        continue;
                    }
                    // Gradient backgrounds ride the css-string path (like
                    // transforms): the runtime parses and interpolates them.
                    if (prop == "background" || prop == "background-image")
                        && val.contains("gradient(")
                    {
                        raw.insert("background-image".to_string(), val.clone());
                        continue;
                    }
                    // Gradient borders ride the same css-string path as
                    // gradient backgrounds (runtime parses/interpolates).
                    if prop == "border-image" && val.contains("gradient(") {
                        raw.insert("border-image".to_string(), val.clone());
                        continue;
                    }
                    // Shadows ride the css-string path too: the runtime
                    // parses and interpolates them (parseShadowCss).
                    if prop == "box-shadow" {
                        raw.insert("box-shadow".to_string(), val.clone());
                        continue;
                    }
                    // Grid rides the css-string path like transforms: the
                    // runtime parses and discretely flips it (midpoint).
                    if prop.starts_with("grid-")
                        || prop == "grid-area"
                        || prop == "grid-column"
                        || prop == "grid-row"
                        || prop == "align-content"
                        || prop == "justify-items"
                        || prop == "justify-self"
                        || prop == "row-gap"
                        || prop == "column-gap"
                    {
                        raw.insert(prop.clone(), val.clone());
                        continue;
                    }
                    // SVG paint/opacity ride raw CSS like transforms: the SVG
                    // sampler parses and interpolates them (colors stay
                    // unparsed here so `none`/`currentColor` survive).
                    if matches!(
                        prop.as_str(),
                        "fill" | "stroke" | "fill-opacity" | "stroke-opacity"
                    ) {
                        raw.insert(prop.clone(), val.clone());
                        continue;
                    }
                    if prop == "transform" || needs_layout(val) {
                        raw.insert(prop.clone(), val.clone());
                        continue;
                    }
                    if let Some(field) = apply_css_prop(&mut style, prop, val) {
                        declared.push(field.to_string());
                    }
                }
                converted.push(crate::node::IRKeyframe { offset: kf.offset, style, declared, raw });
            }
            result.insert(name.clone(), converted);
        }
        result
    }
}

/// Scope frame for JSX expansion. Components are closed over their own
/// scope + props: parent-scope names stay invisible here and cross-component
/// data flows exclusively through props.
#[derive(Clone)]
struct InstanceFrame {
    module: PathBuf,
    vars: HashMap<String, String>,
    types: HashMap<String, String>,
    /// Field/accessor metadata for classes visible in this scope. Snippets
    /// translate separately from class declarations, so lowering needs the
    /// metadata up front to emit method calls instead of bracket access.
    classes: morpher::ClassMetadata,
    /// Visible event channel ids keyed by local name (own exports + imports).
    events: HashMap<String, String>,
    /// Declared parameter counts of visible functions (inner + module
    /// level), keyed by local name. Drives identifier handler refs:
    /// zero-param handlers are called as `f()`, others as `f(e)`.
    fn_arity: HashMap<String, usize>,
    /// `props` in `function C(props: {...})`; empty when destructured/absent.
    props_param: String,
    renames: HashMap<String, String>,
    prop_binds: HashMap<String, String>,
    /// `import * as ns` aliases → C++ namespace prefix (`::app::<module>::`).
    namespace_aliases: HashMap<String, String>,
    /// Caller JSX offered as this instance's `children` slot, paired
    /// with the caller's frame. The slot keeps the caller's lexical
    /// bindings (state, props, imports); only the conditions and
    /// wrapper markup around it belong to this frame. `None` outside
    /// component instances and for instances given no children.
    children_payload: Option<Box<ChildrenPayload>>,
    /// Source accessors naming this instance's slot (`children`,
    /// `props.children`). Runtime-value uses are build errors — the
    /// slot is substituted at compile time, never a JS value.
    children_accessors: Vec<String>,
}

/// One instance's children payload: the call-site JSX plus the frame
/// it was authored in. Boxed in the frame because frames nest
/// (a forwarding wrapper's payload frame carries its own payload).
#[derive(Clone)]
struct ChildrenPayload {
    nodes: Vec<morph_parser::JsxNode>,
    frame: Box<InstanceFrame>,
}

impl InstanceFrame {
    fn root(module: PathBuf) -> Self {
        Self {
            module,
            vars: HashMap::new(),
            types: HashMap::new(),
            classes: morpher::ClassMetadata::default(),
            events: HashMap::new(),
            fn_arity: HashMap::new(),
            props_param: String::new(),
            renames: HashMap::new(),
            prop_binds: HashMap::new(),
            namespace_aliases: HashMap::new(),
            children_payload: None,
            children_accessors: Vec::new(),
        }
    }

    fn instance(module: PathBuf) -> Self {
        Self {
            module,
            vars: HashMap::new(),
            types: HashMap::new(),
            classes: morpher::ClassMetadata::default(),
            events: HashMap::new(),
            fn_arity: HashMap::new(),
            props_param: String::new(),
            renames: HashMap::new(),
            prop_binds: HashMap::new(),
            namespace_aliases: HashMap::new(),
            children_payload: None,
            children_accessors: Vec::new(),
        }
    }
}

struct BuilderCtx<'a> {
    graph: &'a morph_parser::ModuleGraph,
    next_instance: usize,
    next_channel: usize,
    stack: Vec<(PathBuf, String)>,
    channels: Vec<HashMap<String, String>>,
    states: Vec<HashMap<String, String>>,
    /// `morphRef()` declarations: source/name/scope/expr (see IRWindow).
    ref_vars: Vec<HashMap<String, String>>,
    /// Monotonic id for ref handle identifiers (unique per declaration
    /// site and per component instance).
    next_ref: usize,
    const_names: Vec<String>,
    const_types: HashMap<String, String>,
    fn_types: HashMap<String, String>,
    /// Function return types per defining module, cached during module
    /// translation for later component instance frames.
    module_fn_types: HashMap<PathBuf, HashMap<String, String>>,
    premain: Vec<String>,
    effects: Vec<HashMap<String, String>>,
    logs: Vec<String>,
    modules_emitted: HashSet<PathBuf>,
    shared_entries: Vec<HashMap<String, String>>,
    event_entries: Vec<HashMap<String, String>>,
    /// Function/var/class bindings (universal module-namespace rule).
    module_bindings: Vec<HashMap<String, String>>,
    /// Depth inside `.map()` item templates (`mid` is rejected there).
    list_depth: usize,
    /// State slots and helpers owned by the item template currently being
    /// built. Each nested list pushes its own scope so item-scoped component
    /// artifacts attach to the innermost list node.
    item_state_stack: Vec<ItemTemplateScope>,
    /// Tagged instances: (module, component) →
    /// [(mid, instance_no, line, col, use_site module)]. The use-site
    /// module is where the `<Tag mid="…">` was written (mapping comments);
    /// the key module owns the component type.
    mid_tags: HashMap<(PathBuf, String), Vec<(String, usize, usize, usize, PathBuf)>>,
    /// Instance states for indexed native access: instance_no →
    /// [(suffix getter, suffix setter, init)].
    mid_states: HashMap<usize, Vec<(String, String, String)>>,
    /// Mutable body locals across all components: `name` (emitted,
    /// instance-mangled), `init`, `type` (C++), `ns`.
    mutable_locals: Vec<HashMap<String, String>>,
    /// Body-flow setup effects, emitted before node construction.
    body_effects: Vec<String>,
    /// Signal owner expression prefix (`"__st_"` for entry globals,
    /// `"ctx->"` for route mount contexts). Threaded to instance
    /// seeding so shared expansion paths stay build-agnostic.
    signal_prefix: &'static str,
    /// Fully-qualified module initializer calls emitted by this build.
    module_init_calls: Vec<String>,
    /// Namespace-wrapped `void __morph_module_init();` prototypes,
    /// prepended to premain so BFS order (entry first) can call later
    /// dependency definitions.
    module_init_protos: Vec<String>,
    /// Synthetic layout tags (`MorphLayout0`, …) for the wrapped
    /// builds: tag → (owning module, component name). Layouts are not
    /// imported by the page, so ordinary binding resolution cannot
    /// reach them; the registry routes the synthetic tags instead.
    layout_registry: HashMap<String, (PathBuf, String)>,
    /// Ancestor chain captured where a standalone layout segment's
    /// slot rendered (segment builds only): the next segment down
    /// builds with these as its initial CSS ancestors.
    slot_ancestors: Vec<AncestorHint>,
    /// How many layout slots rendered during this build (segment
    /// builds require exactly one, outside list templates).
    slot_count: usize,
    slot_in_list: bool,
}

#[derive(Default)]
struct ItemTemplateScope {
    state_vars: Vec<HashMap<String, String>>,
    helper_fns: Vec<String>,
}

impl<'a> BuilderCtx<'a> {
    /// Record a state slot on the active list item template when inside a
    /// `.map()` item, otherwise as a window-level signal.
    fn push_state_slot(&mut self, slot: HashMap<String, String>) {
        if let Some(scope) = self.item_state_stack.last_mut() {
            scope.state_vars.push(slot);
        } else {
            self.states.push(slot);
        }
    }

    fn push_helper_fn(&mut self, body: String) {
        if let Some(scope) = self.item_state_stack.last_mut() {
            scope.helper_fns.push(body);
        } else if !self.premain.contains(&body) {
            self.premain.push(body);
        }
    }

    fn new(graph: &'a morph_parser::ModuleGraph) -> Self {
        Self {
            graph,
            next_instance: 0,
            next_channel: 0,
            stack: Vec::new(),
            channels: Vec::new(),
            states: Vec::new(),
            ref_vars: Vec::new(),
            next_ref: 0,
            const_names: Vec::new(),
            const_types: HashMap::new(),
            fn_types: HashMap::new(),
            module_fn_types: HashMap::new(),
            premain: Vec::new(),
            effects: Vec::new(),
            logs: Vec::new(),
            modules_emitted: HashSet::new(),
            shared_entries: Vec::new(),
            event_entries: Vec::new(),
            module_bindings: Vec::new(),
            list_depth: 0,
            item_state_stack: Vec::new(),
            mid_tags: HashMap::new(),
            mid_states: HashMap::new(),
            mutable_locals: Vec::new(),
            body_effects: Vec::new(),
            signal_prefix: "__st_",
            module_init_calls: Vec::new(),
            module_init_protos: Vec::new(),
            layout_registry: HashMap::new(),
            slot_ancestors: Vec::new(),
            slot_count: 0,
            slot_in_list: false,
        }
    }
}

/// A `window.state_vars` entry. The emitter derives `__st_<getter>` from the
/// getter, so instance signals only need mangled names. The `instance` mark
/// keeps them out of the native interop header (ambiguous across instances);
/// `ns` (empty for legacy slots) selects the wrapper namespace in the header.
fn state_slot(
    getter: &str,
    setter: &str,
    init: &str,
    instance: bool,
    ns: &str,
) -> HashMap<String, String> {
    let mut m = HashMap::new();
    m.insert("getter".into(), getter.to_string());
    m.insert("setter".into(), setter.to_string());
    m.insert("init".into(), init.to_string());
    if instance {
        m.insert("instance".into(), "1".to_string());
    }
    if !ns.is_empty() {
        m.insert("ns".into(), ns.to_string());
    }
    m
}

/// True for per-instance state slots.
pub fn is_instance_slot(slot: &HashMap<String, String>) -> bool {
    slot.get("instance").is_some_and(|v| v == "1")
}

fn is_custom_tag(tag: &str) -> bool {
    tag.chars().next().is_some_and(char::is_uppercase)
}

/// Split a `grid-template-areas` value into its quoted rows
/// (`"a a" "b b"` → `["a a", "b b"]`). Unquoted garbage yields nothing.
fn split_quoted_rows(s: &str) -> Vec<String> {
    let mut rows = Vec::new();
    let mut cur: Option<String> = None;
    for c in s.chars() {
        match (cur.is_some(), c) {
            (false, '"' | '\'') => cur = Some(String::new()),
            (true, '"' | '\'') => {
                rows.push(cur.take().unwrap());
            }
            (true, _) => cur.as_mut().unwrap().push(c),
            (false, _) if c.is_whitespace() => {}
            (false, _) => return Vec::new(),
        }
    }
    rows
}

/// Attach a `ref={handle}` to a native node, validating that the value is a
/// `morphRef()` handle declared in this component.
///
/// Kept out of `build_node_in` (which recurses once per nested element) so the
/// diagnostics and temporaries here do not enlarge that already large frame.
#[inline(never)]
fn apply_ref_prop(
    node: &mut IRNode,
    value: &morph_parser::JsxPropValue,
    tag: &str,
    line: usize,
    col: usize,
    frame: &InstanceFrame,
    list_depth: usize,
) -> anyhow::Result<()> {
    let source = match value {
        morph_parser::JsxPropValue::Ref(name) => name.as_str(),
        _ => anyhow::bail!(
            "`ref` on <{tag}> ({line}:{col}) must be a bare `morphRef()` handle (`ref={{handle}}`); expressions and callbacks are not supported"
        ),
    };
    let is_handle = frame.types.get(source).is_some_and(|ty| ty == "NodeHandle");
    let Some(expr) = frame.vars.get(source).filter(|_| is_handle) else {
        anyhow::bail!(
            "`ref={{ {source} }}` on <{tag}> ({line}:{col}) does not name a `const {source} = morphRef()` in this component"
        );
    };
    if list_depth > 0 {
        anyhow::bail!(
            "`ref={{ {source} }}` on <{tag}> ({line}:{col}): refs are not supported inside keyed list items (one handle cannot track many rows)"
        );
    }
    if node.node_ref.is_some() {
        anyhow::bail!(
            "duplicate `ref` on <{tag}> ({line}:{col}); one node can only attach to one handle"
        );
    }
    node.node_ref = Some(expr.clone().into_boxed_str());
    Ok(())
}

/// Resolve `<Tag />` used in `module` to (owning module, component).
/// Module-local components shadow imports.
///
/// # Errors
/// Rejects unknown tags, default imports of modules without a default
/// export, and named imports of non-exported components.
fn resolve_binding(
    graph: &morph_parser::ModuleGraph,
    module: &Path,
    local: &str,
) -> anyhow::Result<(PathBuf, morph_parser::MxComponent)> {
    let src = graph
        .modules
        .get(module)
        .ok_or_else(|| anyhow::anyhow!("unknown module {}", module.display()))?;
    if let Some(c) = src.source.components.iter().find(|c| c.name == local) {
        return Ok((module.to_path_buf(), c.clone()));
    }
    for imp in &src.source.imports {
        let (raw, default, specifiers) = match &imp.kind {
            morph_parser::MxImportKind::Component { path, default, specifiers, .. }
                if path != "morph" =>
            {
                (path, default, specifiers)
            }
            _ => continue,
        };
        let is_default_binding = default.as_deref() == Some(local);
        let is_named = specifiers.iter().any(|(l, _)| l == local);
        if !is_default_binding && !is_named {
            continue;
        }
        let target = src.module_imports.iter().find(|(p, _)| p == raw).map(|(_, t)| t.clone());
        let Some(target) = target else { continue };
        if is_default_binding {
            if let Some((owner, c)) =
                morph_parser::resolve_component_export(graph, &target, "default")
            {
                return Ok((owner, c));
            }
            anyhow::bail!(
                "`{}` has no default export (imported by {})",
                target.display(),
                module.display()
            );
        }
        // Named specifiers carry (local, imported): alias lookup follows
        // the target's export name, including `export { Card as Button }`
        // and re-export chains through barrel modules.
        let imported = specifiers.iter().find(|(l, _)| l == local).map(|(_, i)| i.as_str());
        if let Some(imported) = imported {
            if let Some((owner, c)) =
                morph_parser::resolve_component_export(graph, &target, imported)
            {
                return Ok((owner, c));
            }
        }
        anyhow::bail!(
            "`{}` has no exported component `{}` (imported by {})",
            target.display(),
            imported.unwrap_or(local),
            module.display()
        );
    }
    anyhow::bail!("unknown component `<{local}>` in {}", module.display())
}

/// Rewrite `props.x` → `x` for identifier-form props.
fn subst_props_refs(src: &str, frame: &InstanceFrame) -> String {
    if frame.props_param.is_empty() {
        return src.to_string();
    }
    let param = frame.props_param.as_str();
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == '`' {
            let (end, _) = copy_template(src, i, &HashMap::new(), frame);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if is_ident_start(c) && src[i..].starts_with(param) {
            let after_param = i + param.len();
            let boundary_before = i == 0 || !is_ident_char_at(src, i - 1);
            let preceded_by_dot = i > 0 && bytes[i - 1] == b'.';
            if boundary_before && !preceded_by_dot {
                let mut j = after_param;
                if j < bytes.len() && bytes[j] == b'.' {
                    j += 1;
                    let name_start = j;
                    while j < bytes.len() && is_ident_char_at(src, j) {
                        j += src[j..].chars().next().map_or(1, char::len_utf8);
                    }
                    if j > name_start {
                        out.push_str(&src[name_start..j]);
                        i = j;
                        continue;
                    }
                }
            }
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Word-boundary rename, skipping literals, comments, and member accesses.
fn rename_symbols(src: &str, renames: &HashMap<String, String>, frame: &InstanceFrame) -> String {
    if renames.is_empty() {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == '`' {
            let (end, rendered) = copy_template(src, i, renames, frame);
            out.push_str(&rendered);
            i = end;
            continue;
        }
        if c == '/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                if let Some(nl) = src[i..].find('\n') {
                    out.push_str(&src[i..i + nl]);
                    i += nl;
                    continue;
                }
                out.push_str(&src[i..]);
                break;
            }
            if bytes[i + 1] == b'*' {
                if let Some(end) = src[i..].find("*/") {
                    out.push_str(&src[i..i + end + 2]);
                    i += end + 2;
                    continue;
                }
                out.push_str(&src[i..]);
                break;
            }
        }
        if is_ident_start(c) {
            let mut j = i + c.len_utf8();
            while j < bytes.len() && is_ident_char_at(src, j) {
                let ch_len = src[j..].chars().next().map_or(1, char::len_utf8);
                j += ch_len;
            }
            let word = &src[i..j];
            let preceded_by_dot = i > 0 && bytes[i - 1] == b'.';
            if !preceded_by_dot {
                if let Some(repl) = renames.get(word) {
                    // `console.log(x)\nwin.title = …` relies on automatic
                    // semicolon insertion, but `win` maps to a
                    // parenthesized window expression. Without the guard
                    // the substituted line starts with `(` and continues
                    // the previous call instead of starting a statement.
                    if (repl.starts_with('(') || repl.starts_with('['))
                        && at_statement_line_start(&out)
                    {
                        out.push(';');
                    }
                    out.push_str(repl);
                    i = j;
                    continue;
                }
            }
            out.push_str(word);
            i = j;
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// True when the cursor is at the start of a new line whose previous
/// non-whitespace token can end a statement. Replacing an identifier there
/// with a parenthesized expression would otherwise change ASI semantics:
/// the line would continue the previous expression instead of starting a
/// statement.
fn at_statement_line_start(out: &str) -> bool {
    // Only whitespace may sit between the last token and the cursor, and a
    // newline must be part of it.
    let mut saw_newline = false;
    for ch in out.chars().rev() {
        if ch == '\n' {
            saw_newline = true;
            break;
        }
        if !ch.is_whitespace() {
            break;
        }
    }
    if !saw_newline {
        return false;
    }
    let Some(last) = out.trim_end().chars().last() else {
        return true;
    };
    matches!(last, ';' | '{' | '}' | ')' | ']')
        || last.is_alphanumeric()
        || last == '_'
        || last == '$'
}

/// Normalize a JSX event handler to the codegen contract: one `e` parameter
/// (the DOM event is always passed as `e`) plus a local binding for the
/// user's parameter name/pattern. Both build and dev emitters strip the
/// arrow and wrap the remaining body in `[](JsObject e) { … }`, so without
/// this pass `(evt) => evt.key` or `({ key }) => key` leaves `evt`/`key`
/// unbound in the generated lambda.
///
/// `evt.type` → `evt["type"]` for a plain JSX handler parameter. The DOM
/// event is a `JsObject`/`JsValue` with no C++ members; the codegen
/// normalizer only knows the reserved `e` name, so alias-bound parameters
/// need the same treatment before they reach it. Method calls and property
/// names after a dot stay untouched.
fn normalize_event_param_members(src: &str, name: &str) -> String {
    if name == "e" || name.is_empty() {
        return src.to_string();
    }
    let mut needle = String::with_capacity(name.len() + 1);
    needle.push_str(name);
    needle.push('.');
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' || bytes[i] == b'`' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if src[i..].starts_with(&needle)
            && (i == 0 || (!is_ident_char_at(src, i - 1) && bytes[i - 1] != b'.'))
        {
            let mut j = i + needle.len();
            while j < bytes.len() && is_ident_char_at(src, j) {
                j += 1;
            }
            let is_call = j < bytes.len() && bytes[j] == b'(';
            if !is_call {
                out.push_str(name);
                out.push_str("[\"");
                out.push_str(&src[i + needle.len()..j]);
                out.push_str("\"]");
                i = j;
                continue;
            }
        }
        let Some(ch) = src[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn capture_event_handler(raw: &str, frame: &InstanceFrame) -> (String, Vec<String>) {
    let fallback = || (capture_raw(raw, frame), vec!["e".to_string()]);
    let Ok((params_src, body, is_block)) = parse_callable_parts(raw) else {
        return fallback();
    };
    let params: Vec<String> = if params_src.trim().is_empty() {
        Vec::new()
    } else {
        split_top_level_commas(params_src.trim())
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect()
    };
    if params.len() != 1 {
        return fallback();
    }
    let raw_param = params[0].trim();
    if raw_param.starts_with("...") {
        return fallback();
    }
    let mut shadowed: HashSet<String> = HashSet::from(["e".to_string()]);
    let mut payload_name: Option<String> = None;
    let prelude = if raw_param.starts_with('{') || raw_param.starts_with('[') {
        // The event object is always supplied, so a whole-pattern default is
        // unreachable; strip it and destructure the event as usual.
        let pattern = destructured_param_pattern(raw_param);
        shadowed.extend(destructured_binding_names(pattern));
        Some(format!("const {pattern} = e;"))
    } else if let Some(name) = simple_param_name(raw_param) {
        shadowed.insert(name.clone());
        payload_name = Some(name.clone());
        if name == "e" {
            None
        } else {
            Some(format!("const {name} = e;"))
        }
    } else {
        return fallback();
    };
    // The DOM event parameter itself shadows any same-named outer binding.
    let local_frame = scope_frame(frame, &shadowed);
    let inner = if is_block {
        let trimmed = body.trim();
        trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')).map_or(trimmed, str::trim)
    } else {
        body.trim()
    };
    let captured = capture_raw(inner, &local_frame);
    let captured = if let Some(name) = payload_name {
        normalize_event_param_members(&captured, &name)
    } else {
        captured
    };
    // Defaults and computed keys inside a destructured payload must see the
    // same prop/state/import rewrites as the handler body.
    let prelude =
        prelude.map(|line| prepare_pattern_source(&line, &local_frame)).unwrap_or_default();
    let target = if is_block {
        if prelude.is_empty() {
            format!("(e) => {{ {captured} }}")
        } else {
            format!("(e) => {{ {prelude} {captured} }}")
        }
    } else {
        format!("(e) => {{ {prelude} {captured}; }}")
    };
    (target, shadowed.into_iter().collect())
}

/// Rest-parameter shapes visible at a handler site. Event handlers are
/// translated by codegen from stored source text, so each event carries
/// the callable metadata its snippet translation needs.
fn rest_function_shapes(classes: &morpher::ClassMetadata) -> HashMap<String, usize> {
    classes
        .functions
        .iter()
        .filter(|(_, sig)| sig.rest)
        .map(|(name, sig)| (name.clone(), sig.fixed))
        .collect()
}

fn rest_constructor_shapes(classes: &morpher::ClassMetadata) -> HashMap<String, usize> {
    classes
        .constructors
        .iter()
        .filter(|(_, sig)| sig.rest)
        .map(|(name, sig)| (name.clone(), sig.fixed))
        .collect()
}

/// Prepare a raw JSX-captured expression for emit-time translation.
/// Prop bindings inline last so bound text is never re-scanned.
fn capture_raw(raw: &str, frame: &InstanceFrame) -> String {
    let reemit = rewrite_event_emits(raw, &frame.events);
    let emit = rewrite_emit_for_cpp(&reemit);
    let sub = subst_props_refs(&emit, frame);
    let renamed = rename_symbols(&sub, &frame.renames, frame);
    let renamed = rename_symbols(&renamed, &frame.prop_binds, frame);
    // Emit-time translation has no type map, so `user.name` on a JsObject
    // or `JSON.parse(...)` result would render `.name` (those types have no
    // such member). Rewrite typed field access to JS bracket access while
    // the type is known.
    normalize_object_members(&renamed, &frame.types)
}

/// Properties the translator lowers as member calls (`.length` → `.size()`,
/// string methods, array push/pop) and must keep dotted.
fn is_method_member(name: &str) -> bool {
    matches!(
        name,
        "toUpperCase"
            | "toLowerCase"
            | "charAt"
            | "indexOf"
            | "substring"
            | "slice"
            | "trim"
            | "replace"
            | "split"
            | "toString"
            | "length"
            | "push"
            | "pop"
    )
}

fn normalize_item_member_expr(src: &str, frame: &InstanceFrame) -> String {
    if !src.contains("__it") {
        return src.to_string();
    }
    let mut types = frame.types.clone();
    types.entry("__it".to_string()).or_insert_with(|| "JsValue".to_string());
    normalize_object_members(src, &types)
}

/// `user.name` / `user?.name` → `user["name"]` / `user?.["name"]` when
/// `user` is a known `JsObject`/`JsValue`/`JsLateValue`. Nested fields keep
/// bracketing because the runtime `JsValue::operator[]` resolves objects and
/// arrays. Strings, templates, and comments are copied verbatim; method
/// names stay dotted.
fn normalize_object_members(src: &str, types: &HashMap<String, String>) -> String {
    if types.is_empty() {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == '`' {
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'`' {
                    j += 1;
                    break;
                }
                j += 1;
            }
            out.push_str(&src[i..j.min(bytes.len())]);
            i = j.min(bytes.len());
            continue;
        }
        if c == '/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                if let Some(nl) = src[i..].find('\n') {
                    out.push_str(&src[i..i + nl]);
                    i += nl;
                    continue;
                }
                out.push_str(&src[i..]);
                break;
            }
            if bytes[i + 1] == b'*' {
                if let Some(end) = src[i..].find("*/") {
                    out.push_str(&src[i..i + end + 2]);
                    i += end + 2;
                    continue;
                }
                out.push_str(&src[i..]);
                break;
            }
        }
        if is_ident_start(c) {
            let start = i;
            let mut j = i + c.len_utf8();
            while j < bytes.len() && is_ident_char_at(src, j) {
                let ch_len = src[j..].chars().next().map_or(1, char::len_utf8);
                j += ch_len;
            }
            let word = &src[start..j];
            let preceded_by_dot = start > 0 && bytes[start - 1] == b'.';
            let ty = types.get(word);
            let is_object = !preceded_by_dot
                && ty.is_some_and(|ty| {
                    matches!(ty.as_str(), "JsObject" | "JsValue" | "JsLateValue")
                });
            let is_collection = !preceded_by_dot
                && ty.is_some_and(|ty| matches!(ty.as_str(), "morph::Map" | "morph::Set"));
            if is_collection {
                // Emit-time translation loses the module-global type map;
                // `.size` is a property in JS but a method in the runtime.
                out.push_str(word);
                i = j;
                if src[i..].starts_with(".size")
                    && !src[i + 5..].starts_with('(')
                    && !src[i + 5..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    out.push_str(".size()");
                    i += 5;
                }
                continue;
            }
            if is_object {
                out.push_str(word);
                i = j;
                while i < bytes.len() {
                    let optional = src[i..].starts_with("?.");
                    if !optional && !src[i..].starts_with('.') {
                        break;
                    }
                    let prop_start = i + if optional { 2 } else { 1 };
                    let prop_start_ok = src[prop_start.min(bytes.len())..]
                        .chars()
                        .next()
                        .is_some_and(is_ident_start);
                    if prop_start >= bytes.len() || !prop_start_ok {
                        break;
                    }
                    let mut k = prop_start + 1;
                    while k < bytes.len() && is_ident_char_at(src, k) {
                        let ch_len = src[k..].chars().next().map_or(1, char::len_utf8);
                        k += ch_len;
                    }
                    let prop = &src[prop_start..k];
                    if is_method_member(prop) {
                        out.push_str(&src[i..k]);
                        i = k;
                        break;
                    }
                    out.push_str(if optional { "?.[\"" } else { "[\"" });
                    out.push_str(prop);
                    out.push_str("\"]");
                    i = k;
                }
                continue;
            }
            out.push_str(word);
            i = j;
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Declaration order for module functions: callees before callers.
/// JavaScript hoists function declarations, but a C++ call cannot use a
/// function whose deduced return type is not defined yet. Source order
/// breaks ties and cycles (which keep their existing failure mode).
fn function_definition_order(functions: &[morph_parser::InnerFunction]) -> Vec<usize> {
    let dependencies: Vec<Vec<usize>> = functions
        .iter()
        .enumerate()
        .map(|(index, function)| {
            functions
                .iter()
                .enumerate()
                .filter(|(other_index, other)| {
                    *other_index != index
                        && !other.name.is_empty()
                        && source_calls_function(&function.source, &other.name)
                })
                .map(|(other_index, _)| other_index)
                .collect()
        })
        .collect();
    fn visit(index: usize, dependencies: &[Vec<usize>], state: &mut [u8], out: &mut Vec<usize>) {
        if state[index] != 0 {
            return;
        }
        state[index] = 1;
        for &dependency in &dependencies[index] {
            if state[dependency] == 0 {
                visit(dependency, dependencies, state, out);
            }
        }
        state[index] = 2;
        out.push(index);
    }
    let mut state = vec![0u8; functions.len()];
    let mut out = Vec::with_capacity(functions.len());
    for index in 0..functions.len() {
        visit(index, &dependencies, &mut state, &mut out);
    }
    out
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

/// True when `source` contains an unqualified call to `name`. Used only to
/// order function definitions; a false positive merely adds an ordering
/// edge, and a comment/string mention is harmless.
fn source_calls_function(source: &str, name: &str) -> bool {
    let bytes = source.as_bytes();
    let mut start = 0;
    while let Some(offset) = source[start..].find(name) {
        let index = start + offset;
        let before_ok = index
            .checked_sub(1)
            .is_none_or(|previous| !is_identifier_byte(bytes[previous]) && bytes[previous] != b'.');
        let mut cursor = index + name.len();
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if before_ok && bytes.get(cursor) == Some(&b'(') {
            return true;
        }
        start = index + name.len();
    }
    false
}

/// True when a variable declaration's initializer starts with a direct
/// call to `name` (`const c = make()`, `const c = (make())`).
fn initializer_calls(source: &str, name: &str) -> bool {
    let bytes = source.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'=' {
            index += 1;
            continue;
        }
        let previous = index.checked_sub(1).map(|position| bytes[position]);
        let next = bytes.get(index + 1).copied();
        if next == Some(b'=')
            || next == Some(b'>')
            || previous.is_some_and(|byte| {
                matches!(
                    byte,
                    b'=' | b'!'
                        | b'<'
                        | b'>'
                        | b'+'
                        | b'-'
                        | b'*'
                        | b'/'
                        | b'%'
                        | b'&'
                        | b'|'
                        | b'^'
                )
            })
        {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'(') {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
        }
        if source[cursor..].starts_with(name) {
            let mut call = cursor + name.len();
            while call < bytes.len() && bytes[call].is_ascii_whitespace() {
                call += 1;
            }
            if bytes.get(call) == Some(&b'(') {
                return true;
            }
        }
        index += 1;
    }
    false
}

/// True when a C++ type spells one of the module's function-local classes.
fn type_names_local_class(ty: &str, local_classes: &HashSet<String>) -> bool {
    ty.split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
        .any(|token| local_classes.contains(token))
}

/// A namespace-scope binding cannot use `auto` before a deduced return
/// type is available, and a function-local class cannot be named there.
/// Report the construct instead of emitting C++ that cannot compile.
fn reject_module_globals_from_local_classes(
    source: &morph_parser::MxSource,
    classes: &morpher::ClassMetadata,
    fn_types: &HashMap<String, String>,
) -> anyhow::Result<()> {
    if classes.local_names.is_empty() {
        return Ok(());
    }
    let factories: Vec<&str> = fn_types
        .iter()
        .filter(|(_, ty)| type_names_local_class(ty, &classes.local_names))
        .map(|(name, _)| name.as_str())
        .collect();
    if factories.is_empty() {
        return Ok(());
    }
    for snippet in
        source.global_vars.iter().chain(source.exported_vars.iter().map(|var| &var.source))
    {
        for factory in &factories {
            if initializer_calls(snippet, factory) {
                anyhow::bail!(
                    "mx-js-syntax: a module-scope binding is initialized from `{factory}()`, which returns a class declared inside `{factory}`; move the class to module scope or initialize the binding inside a function"
                );
            }
        }
    }
    Ok(())
}

/// Reactive-const ambient type. `JsValue` is normally dropped because most
/// reads infer their own shape, but RegExp exec results are array-like
/// `JsValue`s whose properties must lower to bracket access
/// (`m()["index"]`). Keep the type for `.exec(...)` results and aliases of
/// one; everything else keeps the previous behavior.
fn reactive_const_type(
    rhs: &str,
    ty: Option<&str>,
    ambient_types: &HashMap<String, String>,
) -> Option<String> {
    let ty = ty?;
    if ty == "JsValue" {
        let rhs = rhs.trim();
        let exec_result = rhs.contains(".exec(")
            || ambient_types.get(rhs).is_some_and(|known| known == "JsValue");
        if !exec_result {
            return None;
        }
    }
    Some(ty.to_string())
}

/// C++ type for a `new Class(...)` const initializer. The snippet
/// translator has no module class table, so its inferred type is
/// `JsValue`; the class name is still right there in the source. Member
/// access only needs the `shared_ptr<...>` shape to pick `->`.
fn class_instance_type(rhs: &str) -> Option<String> {
    let rest = rhs.trim_start().strip_prefix("new ")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$' || *c == '.')
        .collect();
    if name.is_empty() || name.ends_with('.') {
        None
    } else {
        Some(format!("std::shared_ptr<{name}>"))
    }
}

/// C++ type for `new Map(...)` / `new Set(...)` when the constructor name
/// is not a user-declared class. Collections must keep a single identity
/// across reads, so their consts lower to a static-returning lambda.
fn collection_const_type(rhs: &str, classes: &morpher::ClassMetadata) -> Option<String> {
    let rest = rhs.trim_start().strip_prefix("new ")?;
    let name: String =
        rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$').collect();
    if name.is_empty() || classes.names.contains(&name) {
        return None;
    }
    match name.as_str() {
        "Map" => Some("morph::Map".to_string()),
        "Set" => Some("morph::Set".to_string()),
        _ => None,
    }
}

/// Prepare a component-definition source for morpher translation.
/// Pre-renaming removes the need for a post-pass over morpher output.
fn prepare_source(src: &str, frame: &InstanceFrame) -> String {
    let sub = subst_props_refs(src, frame);
    rename_symbols(&sub, &frame.renames, frame)
}

/// Pattern-specific preparation: prop bindings are applied after the usual
/// state/import rewrites, matching `capture_raw`. Defaults and computed keys
/// inside a destructuring pattern need this because they are not part of the
/// handler body that goes through `capture_raw`.
fn prepare_pattern_source(src: &str, frame: &InstanceFrame) -> String {
    let trimmed = src.trim();
    let (head, pattern, tail) = split_pattern_decl(trimmed);
    let prepared = prepare_pattern_exprs(pattern, frame);
    if head.is_empty() && tail.is_empty() {
        prepared
    } else {
        format!("{head}{prepared}{tail}")
    }
}

/// Apply ambient rewrites (including prop bindings) to one expression.
fn prepare_ambient_source(src: &str, frame: &InstanceFrame) -> String {
    let prepared = prepare_source(src, frame);
    rename_symbols(&prepared, &frame.prop_binds, frame)
}

/// Split a synthetic `const <pattern> = <source>;` prelude into its pattern
/// and surrounding text. A bare pattern is returned unchanged.
fn split_pattern_decl(src: &str) -> (&str, &str, &str) {
    let Some(rest) = src.strip_prefix("const ") else {
        return ("", src, "");
    };
    let bytes = rest.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' | b'`' => {
                i = str_lit_end(rest, i);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b'=' if depth == 0 && bytes.get(i + 1) != Some(&b'>') => {
                let raw_pattern = &rest[..i];
                let pattern = raw_pattern.trim();
                let tail_start = raw_pattern.trim_end().len();
                return ("const ", pattern, &rest[tail_start..]);
            }
            _ => {}
        }
        i += 1;
    }
    ("const ", rest.trim(), "")
}

/// Rewrite only the expression positions of a binding pattern: computed
/// keys and default initializers. Static keys and binding identifiers stay
/// verbatim, so a prop named like a property key cannot corrupt the pattern.
fn prepare_pattern_exprs(pattern: &str, frame: &InstanceFrame) -> String {
    if !pattern.contains('=') && !pattern.contains('[') {
        return pattern.to_string();
    }
    let synthetic = format!("const {pattern} = __morph_destructure_source;");
    let allocator = Allocator::default();
    let source_type =
        SourceType::from_path("destructure.ts").unwrap_or_default().with_typescript(true);
    let parsed = Parser::new(&allocator, &synthetic, source_type).parse();
    if parsed.panicked || !parsed.diagnostics.is_empty() {
        return prepare_ambient_source(pattern, frame);
    }
    let Some(decl) = parsed.program.body.first().and_then(|stmt| match stmt {
        Statement::VariableDeclaration(decl) => decl.declarations.first(),
        _ => None,
    }) else {
        return prepare_ambient_source(pattern, frame);
    };
    let mut ranges = Vec::new();
    collect_pattern_prep_ranges(&decl.id, &mut ranges);
    if ranges.is_empty() {
        return pattern.to_string();
    }
    ranges.sort_unstable();
    let prefix_len = "const ".len();
    let mut out = String::with_capacity(pattern.len());
    let mut cursor = 0usize;
    for (start, end) in ranges {
        let Some(local_start) = (start as usize).checked_sub(prefix_len) else {
            return prepare_ambient_source(pattern, frame);
        };
        let Some(local_end) = (end as usize).checked_sub(prefix_len) else {
            return prepare_ambient_source(pattern, frame);
        };
        if local_start < cursor || local_end > pattern.len() || local_start > local_end {
            return prepare_ambient_source(pattern, frame);
        }
        out.push_str(&pattern[cursor..local_start]);
        out.push_str(&prepare_ambient_source(&pattern[local_start..local_end], frame));
        cursor = local_end;
    }
    out.push_str(&pattern[cursor..]);
    out
}

fn collect_pattern_prep_ranges(pattern: &BindingPattern<'_>, ranges: &mut Vec<(u32, u32)>) {
    match pattern {
        BindingPattern::BindingIdentifier(_) => {}
        BindingPattern::AssignmentPattern(assign) => {
            let span = assign.right.span();
            ranges.push((span.start, span.end));
            collect_pattern_prep_ranges(&assign.left, ranges);
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                if property.computed {
                    if let Some(expression) = property.key.as_expression() {
                        let span = expression.span();
                        ranges.push((span.start, span.end));
                    }
                }
                collect_pattern_prep_ranges(&property.value, ranges);
            }
            if let Some(rest) = &object.rest {
                collect_pattern_prep_ranges(&rest.argument, ranges);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().flatten() {
                collect_pattern_prep_ranges(element, ranges);
            }
            if let Some(rest) = &array.rest {
                collect_pattern_prep_ranges(&rest.argument, ranges);
            }
        }
    }
}

/// Copy a template literal, renaming inside `${...}` interpolations only.
fn copy_template(
    src: &str,
    start: usize,
    renames: &HashMap<String, String>,
    frame: &InstanceFrame,
) -> (usize, String) {
    let bytes = src.as_bytes();
    let mut out = String::from("`");
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            out.push_str(&src[i..(i + 2).min(src.len())]);
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            out.push('`');
            return (i + 1, out);
        }
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            // Balanced scan to the matching `}` (nesting + strings aware).
            let mut j = i + 2;
            let mut depth = 1i32;
            let mut in_str: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = in_str {
                    if b == b'\\' {
                        j += 2;
                        continue;
                    }
                    if b == q {
                        in_str = None;
                    }
                    j += 1;
                    continue;
                }
                match b {
                    b'"' | b'\'' | b'`' => in_str = Some(b),
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let inner = &src[i + 2..j.min(src.len())];
            out.push_str("${");
            out.push_str(&rename_symbols(inner, renames, frame));
            out.push('}');
            i = (j + 1).min(src.len());
            continue;
        }
        let ch_len = src[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&src[i..i + ch_len]);
        i += ch_len;
    }
    (i, out)
}

/// End index (exclusive) of a `"` / `'` literal starting at `start`.
const fn str_lit_end(src: &str, start: usize) -> usize {
    let bytes = src.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char_at(src: &str, byte_idx: usize) -> bool {
    src[byte_idx..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Human-computable C++ namespace path for a module: source-root-relative
/// segments joined with `::` (`src/components/ShopStore.mx` →
/// `components::shopstore`). No hash leaf — `mx-naming` hard gates make
/// the mapping 1:1 (see `validate_namespaces`). Route graphs are rebased
/// to `src/` so shared components stay in-tree.
fn ns_of(graph: &morph_parser::ModuleGraph, module: &Path) -> anyhow::Result<String> {
    graph.ns_path(module).map_err(|msg| anyhow::anyhow!("{msg}"))
}

/// Reject normalized namespace collisions across the graph before
/// emitting code (mirrors the `mx-naming` lint; `morph build` does not
/// run the linter).
fn validate_namespaces(graph: &morph_parser::ModuleGraph) -> anyhow::Result<()> {
    let mut seen: HashMap<String, PathBuf> = HashMap::new();
    for path in graph.all_paths() {
        let ns = ns_of(graph, path)?;
        if let Some(first) = seen.get(&ns) {
            anyhow::bail!(
                "mx-naming: `{}` and `{}` both normalize to `{ns}` — rename one. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
                short_ns_path(graph.ns_base(), path),
                short_ns_path(graph.ns_base(), first)
            );
        }
        seen.insert(ns, path.clone());
    }
    Ok(())
}

/// Source with string/template literals and comments blanked, so
/// token scans see code only.
fn code_without_literals(src: &str) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' || c == '`' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                let done = chars[i] == c;
                i += 1;
                if done {
                    break;
                }
            }
            out.push(' ');
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            out.push(' ');
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// First children accessor used as a value in `src` (word-boundary
/// match in code only — the slot itself parses to `JsxNode::Children`
/// and never reaches this scan).
fn find_children_accessor(src: &str, accessors: &[String]) -> Option<String> {
    if accessors.is_empty() {
        return None;
    }
    let code = code_without_literals(src);
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    for acc in accessors {
        for (idx, _) in code.match_indices(acc.as_str()) {
            let before = code[..idx].chars().next_back();
            let after = code[idx + acc.len()..].chars().next();
            let before_ok = before.is_none_or(|c| !is_ident(c) && c != '.');
            let after_ok = after.is_none_or(|c| !is_ident(c));
            if before_ok && after_ok {
                return Some(acc.clone());
            }
        }
    }
    None
}

/// Error when `src` (a condition, expression, list source, or prop
/// value) reads the frame's children slot as a runtime value.
fn reject_children_value(src: &str, frame: &InstanceFrame) -> anyhow::Result<()> {
    if let Some(acc) = find_children_accessor(src, &frame.children_accessors) {
        anyhow::bail!(
            "mx-component-children: `{acc}` is a compile-time children slot, not a runtime value — render it directly as JSX (`{{{acc}}}`) or gate it (`{{condition && {acc}}}`)"
        );
    }
    Ok(())
}

/// Collect every expression-bearing string of a component (JSX
/// expressions/conditions/keys, prop values, consts, body statements,
/// state/effect sources) for textual prop-read scans.
fn collect_component_sources(comp: &morph_parser::MxComponent) -> Vec<String> {
    fn prop_value(v: &morph_parser::JsxPropValue, out: &mut Vec<String>) {
        match v {
            morph_parser::JsxPropValue::Expr(s)
            | morph_parser::JsxPropValue::Ref(s)
            | morph_parser::JsxPropValue::Fn(s)
            | morph_parser::JsxPropValue::Template(s) => out.push(s.clone()),
            morph_parser::JsxPropValue::Style(map) => {
                for val in map.values() {
                    if let morph_parser::StyleValue::Expr(s) = val {
                        out.push(s.clone());
                    }
                }
            }
            morph_parser::JsxPropValue::String(_) | morph_parser::JsxPropValue::Bool => {}
        }
    }
    fn jsx(node: &morph_parser::JsxNode, out: &mut Vec<String>) {
        match node {
            morph_parser::JsxNode::Element { props, children, .. }
            | morph_parser::JsxNode::Fragment { props, children, .. } => {
                for v in props.values() {
                    prop_value(v, out);
                }
                for child in children {
                    jsx(child, out);
                }
            }
            morph_parser::JsxNode::Expression(e) => out.push(e.clone()),
            morph_parser::JsxNode::Conditional { condition, then_branch, else_branch, .. } => {
                out.push(condition.clone());
                then_branch.iter().chain(else_branch).for_each(|n| jsx(n, out));
            }
            morph_parser::JsxNode::List { array_expr, key_expr, item_template, .. } => {
                out.push(array_expr.clone());
                out.push(key_expr.clone());
                jsx(item_template, out);
            }
            morph_parser::JsxNode::Text(_)
            | morph_parser::JsxNode::Children
            | morph_parser::JsxNode::LayoutSlot => {}
        }
    }
    let mut out = Vec::new();
    jsx(&comp.jsx, &mut out);
    out.extend(comp.consts.iter().map(|c| c.rhs.clone()));
    out.extend(comp.body_stmts.iter().cloned());
    out.extend(comp.mutable_locals.iter().map(|m| m.init.clone()));
    out.extend(comp.state_vars.iter().map(|s| s.init.clone()));
    for e in &comp.effects {
        out.push(e.callback.clone());
        out.push(e.deps.clone());
    }
    out.extend(comp.inner_functions.iter().map(|f| f.source.clone()));
    out.extend(comp.console_logs.iter().cloned());
    out
}

/// First read of a layout's props parameter other than the `children`
/// slot (`props.title`, `props["title"]`, or the whole `props` object),
/// rendered for the error message. Layouts receive only `children`, so
/// any other read would dangle at C++ time once the segment frame
/// (which binds no props) rewrites it.
fn layout_extra_prop_read(comp: &morph_parser::MxComponent) -> Option<String> {
    let param = comp.props_param.as_str();
    if param.is_empty() {
        return None;
    }
    let param_chars: Vec<char> = param.chars().collect();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    for src in collect_component_sources(comp) {
        let code = code_without_literals(&src);
        let chars: Vec<char> = code.chars().collect();
        if chars.len() < param_chars.len() {
            continue;
        }
        for start in 0..=chars.len() - param_chars.len() {
            if chars[start..start + param_chars.len()] != param_chars[..] {
                continue;
            }
            let before_ok = start == 0 || (!is_ident(chars[start - 1]) && chars[start - 1] != '.');
            if !before_ok {
                continue;
            }
            let after = start + param_chars.len();
            match chars.get(after) {
                Some('.') => {
                    let mut end = after + 1;
                    while end < chars.len() && is_ident(chars[end]) {
                        end += 1;
                    }
                    let member: String = chars[after + 1..end].iter().collect();
                    if member == "children" {
                        continue;
                    }
                    if member.is_empty() {
                        return Some(param.to_string());
                    }
                    return Some(format!("{param}.{member}"));
                }
                Some('[') => return Some(format!("{param}[...]")),
                _ => return Some(param.to_string()),
            }
        }
    }
    None
}

/// Register and validate the layout chain for a wrapped build.
///
/// Layouts are ordinary components with three extra rules: no
/// `windowConfig` (chrome belongs to the route), no props other than
/// `children`, and the slot must actually render — a layout that
/// drops `{children}` would silently delete the page.
/// Resolve and validate one layout file's default component: no
/// `windowConfig`, no props beyond `children`, slot rendered.
fn layout_component(
    graph: &morph_parser::ModuleGraph,
    file: &Path,
) -> anyhow::Result<(PathBuf, morph_parser::MxComponent)> {
    let target = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let module_path = graph
        .all_paths()
        .find(|p| *p == &target || p.canonicalize().unwrap_or_else(|_| p.to_path_buf()) == target)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "layout `{}` is not in the module graph (build error)",
                short_ns_path(graph.ns_base(), file)
            )
        })?
        .clone();
    let source = &graph.modules[&module_path].source;
    let shown = short_ns_path(graph.ns_base(), &module_path);
    if source.window_config.is_some() {
        anyhow::bail!(
            "layout `{shown}` must not export `windowConfig` — window chrome belongs to the route file it wraps"
        );
    }
    let comp = source.components.iter().find(|c| c.is_default).ok_or_else(|| {
        anyhow::anyhow!(
            "layout `{shown}` has no default-export component (expected `export default function Layout({{ children }})`)"
        )
    })?;
    for prop in &comp.props {
        if prop.name != "children" {
            anyhow::bail!(
                "layout `{shown}` declares prop `{}` — layouts receive only `children`; route props stay on the page",
                prop.name
            );
        }
    }
    if let Some(rest) = &comp.rest_prop {
        anyhow::bail!(
            "layout `{shown}` declares rest props `...{rest}` — layouts receive only `children`; route props stay on the page"
        );
    }
    // Identifier-form layouts can read props they never declared
    // (`props.title` in JSX, consts, handlers…): catch those here
    // instead of emitting dangling identifiers into the segment.
    if let Some(read) = layout_extra_prop_read(comp) {
        anyhow::bail!(
            "layout `{shown}` reads `{read}` — layouts receive only `children`; route props stay on the page"
        );
    }
    // Reading the slot itself as a value (`kids.length`,
    // `props.children.length`) is a slot misuse, not a missing slot.
    let accessors = comp.children_accessors();
    for src in collect_component_sources(comp) {
        if let Some(acc) = find_children_accessor(&src, &accessors) {
            anyhow::bail!(
                "mx-component-children: layout `{shown}` reads `{acc}` as a runtime value — the children slot is compile-time only; render it directly as JSX or gate it"
            );
        }
    }
    if !morph_parser::jsx_contains_children(&comp.jsx) {
        anyhow::bail!(
            "layout `{shown}` never renders its `children` slot — the wrapped page would be dropped"
        );
    }
    Ok((module_path, comp.clone()))
}

fn register_layouts(
    graph: &morph_parser::ModuleGraph,
    layout_files: &[PathBuf],
    ctx: &mut BuilderCtx,
) -> anyhow::Result<()> {
    for (idx, file) in layout_files.iter().enumerate() {
        let (module_path, comp) = layout_component(graph, file)?;
        ctx.layout_registry.insert(format!("MorphLayout{idx}"), (module_path, comp.name.clone()));
    }
    Ok(())
}

/// Nest `root` inside the synthetic layout tags, outermost first, so
/// one ordinary build expands the whole chain with the page frame as
/// the slot's lexical parent at every level.
fn wrap_layouts(root: &morph_parser::JsxNode, count: usize) -> morph_parser::JsxNode {
    let mut node = root.clone();
    for idx in (0..count).rev() {
        node = morph_parser::JsxNode::Element {
            tag: format!("MorphLayout{idx}"),
            props: HashMap::new(),
            children: vec![node],
            self_closing: false,
            line: 0,
            col: 0,
        };
    }
    node
}

/// Pages and entry components receive no children: a slot or a
/// declared `children` prop there has nothing to render.
fn reject_root_children_slot(
    comp: &morph_parser::MxComponent,
    kind: &str,
    module: &Path,
) -> anyhow::Result<()> {
    if comp.prop("children").is_some() {
        anyhow::bail!(
            "mx-component-children: {kind} `{}` must not declare a `children` prop ({}); layouts receive the page as children, not the other way round",
            comp.name,
            module.display()
        );
    }
    if morph_parser::jsx_contains_children(&comp.jsx) {
        anyhow::bail!(
            "mx-component-children: {kind} `{}` renders a `children` slot ({}), but {kind}s receive no children",
            comp.name,
            module.display()
        );
    }
    Ok(())
}

/// `src/…`-relative display for namespace errors (never an absolute path).
fn short_ns_path(base: &Path, module: &Path) -> String {
    if let Ok(rel) = module.strip_prefix(base) {
        let root = base.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if root.is_empty() {
            return rel.display().to_string();
        }
        return format!("{root}/{}", rel.display());
    }
    module
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| module.display().to_string())
}

/// C++ identifier for a module-level binding name. Must match what
/// morpher emits for the same source name exactly (it preserves
/// `[A-Za-z0-9_$]`, which g++ accepts as an extension); anything else
/// becomes `_`. Shared by the builder (frame maps) and codegen
/// (reactive-text substitution) so both sides agree.
pub fn binding_ident(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '$' { c } else { '_' })
        .collect();
    if safe.is_empty() {
        "binding".to_string()
    } else {
        safe
    }
}

/// Root namespace for generated module bindings (`app::<path…>`): short
/// for user DX, isolated from the `morph::` runtime namespace and the
/// global scope (a module literally named like a runtime entity can
/// never collide). Single source of truth — every emitter builds
/// qualified names and namespace blocks from this.
pub const MODULE_NS_ROOT: &str = "app";

/// Fully-qualified `<root>::<ns>::<binding>` reference.
pub fn qualified_binding_ref(ns: &str, name: &str) -> String {
    if ns.is_empty() {
        binding_ident(name)
    } else {
        format!("::{MODULE_NS_ROOT}::{ns}::{}", binding_ident(name))
    }
}

/// Internal identity of a binding: canonical module path + binding name.
fn binding_identity(module: &Path, name: &str) -> String {
    format!("{}::{name}", module.display())
}

/// C++ identifier of a module's signal accessor function. Lives inside the
/// module namespace, so only getter names within one file must differ.
fn shared_signal_accessor(getter: &str) -> String {
    let safe: String = getter
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    let safe = if safe.is_empty() { "sig".to_string() } else { safe };
    format!("shared_{safe}")
}

/// C++ type of a shared binding from its explicit type argument, inferred
/// from its initializer, or `auto` when unknowable.
fn shared_binding_type(type_arg: &Option<String>, init: &str) -> String {
    if let Some(arg) = type_arg {
        let t = arg.trim();
        match t {
            "string" => return "std::string".to_string(),
            "boolean" => return "bool".to_string(),
            "number" => {
                // Match the init's numeric kind when present, else double.
                if let Some(ty) = infer_state_type(init) {
                    if ty == "int" || ty == "double" {
                        return ty;
                    }
                }
                return "double".to_string();
            }
            "any" | "unknown" => return "auto".to_string(),
            _ => {}
        }
    }
    infer_state_type(init).unwrap_or_else(|| "auto".to_string())
}

/// C++ identifier of a module's event channel accessor function. Lives
/// inside the module namespace, so only event names within one file
/// must differ.
fn event_channel_accessor(name: &str) -> String {
    let safe: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let safe = if safe.is_empty() { "evt".to_string() } else { safe };
    format!("evt_{safe}")
}

/// Runtime channel id of an event binding: `evt:<module path>:<name>`.
/// Used by the dev TU string registry only; the build TU lowers every
/// reference to the namespace accessor.
fn event_channel_id(module: &Path, name: &str) -> String {
    format!("evt:{}::{name}", module.display())
}

/// Escape a runtime channel id for embedding in a C++ string literal.
fn escape_channel(id: &str) -> String {
    id.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Byte index of a top-level callee call, skipping strings, comments, and
/// member calls.
fn find_emit_callee(src: &str, callee: &str, from: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' || c == '`' {
            i = str_lit_end(src, i);
            continue;
        }
        if c == '/' && i + 1 < bytes.len() && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            if bytes[i + 1] == b'/' {
                i = src[i..].find('\n').map_or(bytes.len(), |n| i + n);
            } else {
                i = src[i..].find("*/").map_or(bytes.len(), |n| i + n + 2);
            }
            continue;
        }
        if is_ident_start(c) && src[i..].starts_with(callee) {
            let end = i + callee.len();
            let before_ok = i == 0 || {
                let b = bytes[i - 1];
                !(b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'.')
            };
            let after_ok = src[end..].chars().next().is_some_and(|nc| nc == '(');
            if before_ok && after_ok {
                return Some(i);
            }
        }
        i += c.len_utf8();
    }
    None
}

/// Split the argument list of the call opening at `open`.
fn split_call_args(src: &str, open: usize) -> Option<(Vec<String>, usize)> {
    let bytes = src.as_bytes();
    if bytes.get(open) != Some(&b'(') {
        return None;
    }
    let mut args = Vec::new();
    let mut start = open + 1;
    let mut depth = 0i32;
    let mut i = open + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' || b == b'`' {
            i = str_lit_end(src, i);
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' if depth == 0 => {
                args.push(src[start..i].trim().to_string());
                return Some((args, i + 1));
            }
            b')' | b']' | b'}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b',' if depth == 0 => {
                args.push(src[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Rewrite `{event}.emit(x)` to a `morphEmit("<channel_id>", x)` placeholder
/// for every event name visible in `events`, so the shared emit pipeline
/// lowers it to `morph::channel("<channel_id>").emit(x)`. Only top-level
/// identifiers are matched (never member expressions); strings and comments
/// are skipped, and arguments are scanned for nested event emits.
fn rewrite_event_emits(src: &str, events: &HashMap<String, String>) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' || c == '`' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == '/' && i + 1 < bytes.len() && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            if bytes[i + 1] == b'/' {
                let nl = src[i..].find('\n').map_or(bytes.len(), |n| i + n);
                out.push_str(&src[i..nl]);
                i = nl;
            } else {
                let end = src[i..].find("*/").map_or(bytes.len(), |n| i + n + 2);
                out.push_str(&src[i..end]);
                i = end;
            }
            continue;
        }
        // Event names become C++ identifiers, so only ASCII names can match;
        // skipping other chars also keeps the scan advancing past Unicode
        // source (`ident_end` stops at non-ASCII bytes).
        if c.is_ascii() && is_ident_start(c) {
            let j = ident_end(src, i);
            if let Some(id) = events.get(&src[i..j]) {
                let before_ok = i == 0
                    || !(bytes[i - 1].is_ascii_alphanumeric()
                        || bytes[i - 1] == b'_'
                        || bytes[i - 1] == b'$'
                        || bytes[i - 1] == b'.');
                if before_ok {
                    let mut k = j;
                    while k < bytes.len() && (bytes[k] as char).is_whitespace() {
                        k += 1;
                    }
                    if bytes.get(k) == Some(&b'.') {
                        let mut m = k + 1;
                        while m < bytes.len() && (bytes[m] as char).is_whitespace() {
                            m += 1;
                        }
                        if src[m..].starts_with("emit") {
                            let mut o = m + 4;
                            while o < bytes.len() && (bytes[o] as char).is_whitespace() {
                                o += 1;
                            }
                            if bytes.get(o) == Some(&b'(') {
                                out.push_str(&format!("morphEmit(\"{}\", ", escape_channel(id)));
                                i = o + 1;
                                continue;
                            }
                        }
                    }
                }
            }
            out.push_str(&src[i..j]);
            i = j;
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// End index (exclusive) of an identifier token starting at `start`.
const fn ident_end(src: &str, start: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Find an `<event>.on(…)` call for a channel visible in `events`.
///
/// Top-level subscriptions are lifted by the parser into `event_subs` and get
/// lifecycle-managed cleanup. One nested inside an effect/handler has no
/// such owner, so it would keep running after the component unmounts. Detect
/// it before translation so the failure is a clear Morph error instead of
/// undeclared C++ identifiers or a leaked listener.
fn find_event_subscription<'a>(src: &'a str, events: &HashMap<String, String>) -> Option<&'a str> {
    let bytes = src.as_bytes();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let ch = src[cursor..].chars().next()?;
        if ch == '"' || ch == '\'' || ch == '`' {
            cursor = str_lit_end(src, cursor);
            continue;
        }
        if ch == '/'
            && cursor + 1 < bytes.len()
            && (bytes[cursor + 1] == b'/' || bytes[cursor + 1] == b'*')
        {
            if bytes[cursor + 1] == b'/' {
                cursor = src[cursor..].find('\n').map_or(bytes.len(), |n| cursor + n);
            } else {
                cursor = src[cursor..].find("*/").map_or(bytes.len(), |n| cursor + n + 2);
            }
            continue;
        }
        // Event names become C++ identifiers, so only ASCII names are
        // interesting here. Skipping a full char keeps Unicode source safe.
        if !(ch.is_ascii_alphabetic() || ch == '_' || ch == '$') {
            cursor += ch.len_utf8();
            continue;
        }
        let name_end = ident_end(src, cursor);
        let name = &src[cursor..name_end];
        let before_ok = cursor == 0
            || src[..cursor].chars().next_back().is_some_and(|before| {
                !(before.is_alphanumeric() || before == '_' || before == '$' || before == '.')
            });
        if before_ok && events.contains_key(name) {
            let mut dot_cursor = name_end;
            while let Some(ws) = src[dot_cursor..].chars().next().filter(|ch| ch.is_whitespace()) {
                dot_cursor += ws.len_utf8();
            }
            if bytes.get(dot_cursor) == Some(&b'.') {
                let mut method_cursor = dot_cursor + 1;
                while let Some(ws) =
                    src[method_cursor..].chars().next().filter(|ch| ch.is_whitespace())
                {
                    method_cursor += ws.len_utf8();
                }
                if src[method_cursor..].starts_with("on") {
                    let after_on = method_cursor + 2;
                    let on_boundary = src[after_on..]
                        .chars()
                        .next()
                        .is_none_or(|next| !(next.is_alphanumeric() || next == '_' || next == '$'));
                    let mut paren_cursor = after_on;
                    while let Some(ws) =
                        src[paren_cursor..].chars().next().filter(|ch| ch.is_whitespace())
                    {
                        paren_cursor += ws.len_utf8();
                    }
                    if on_boundary && bytes.get(paren_cursor) == Some(&b'(') {
                        return Some(name);
                    }
                }
            }
        }
        cursor = name_end;
    }
    None
}

/// Rewrite `morphEmit(a, b)` to a morpher-safe placeholder for the JS
/// context.
fn rewrite_emit_for_js(src: &str) -> String {
    rewrite_emit_calls(src, "morphEmit", false)
}

/// Rewrite emit calls to `morph::channel(a).emit(b)` for the C++ context.
/// Malformed calls are left untouched to fail loudly downstream.
fn rewrite_emit_for_cpp(src: &str) -> String {
    rewrite_emit_calls(&rewrite_emit_calls(src, "__morphEmit", true), "morphEmit", true)
}

fn rewrite_emit_calls(src: &str, callee: &str, to_channel: bool) -> String {
    let placeholder = "__morphEmit";
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while let Some(found) = find_emit_callee(src, callee, i) {
        out.push_str(&src[i..found]);
        let open = found + callee.len();
        match split_call_args(src, open) {
            Some((args, end)) if args.len() == 2 => {
                if to_channel {
                    out.push_str(&format!("morph::channel({}).emit({})", args[0], args[1]));
                } else {
                    out.push_str(placeholder);
                    out.push_str(&src[open..end]);
                }
                i = end;
            }
            _ => {
                out.push_str(&src[found..open]);
                i = open;
            }
        }
    }
    out.push_str(&src[i..]);
    out
}

/// Rewrite `p.field` → `p["field"]` for a channel payload param.
fn rewrite_channel_access(src: &str, param: &str) -> String {
    if param.is_empty() {
        return src.to_string();
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(c) = src[i..].chars().next() else { break };
        if c == '"' || c == '\'' || c == '`' {
            let end = str_lit_end(src, i);
            out.push_str(&src[i..end]);
            i = end;
            continue;
        }
        if c == '/' && i + 1 < bytes.len() && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') {
            if bytes[i + 1] == b'/' {
                let end = src[i..].find('\n').map_or(bytes.len(), |n| i + n);
                out.push_str(&src[i..end]);
                i = end;
            } else {
                let end = src[i..].find("*/").map_or(bytes.len(), |n| i + n + 2);
                out.push_str(&src[i..end]);
                i = end;
            }
            continue;
        }
        if is_ident_start(c) && src[i..].starts_with(param) {
            let end = i + param.len();
            let after = &src[end..];
            let boundary = after
                .chars()
                .next()
                .map_or(true, |nc| !nc.is_alphanumeric() && nc != '_' && nc != '$');
            if boundary {
                // Skip whitespace, expect `.ident`.
                let mut j = end;
                while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'.' {
                    let mut k = j + 1;
                    while k < bytes.len() && (bytes[k] as char).is_whitespace() {
                        k += 1;
                    }
                    let name_start = k;
                    while k < bytes.len() && is_ident_char_at(src, k) {
                        let ch_len = src[k..].chars().next().map_or(1, char::len_utf8);
                        k += ch_len;
                    }
                    if k > name_start {
                        out.push_str(&format!("{param}[\"{}\"]", &src[name_start..k]));
                        i = k;
                        continue;
                    }
                }
            }
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Map a declared TS prop type to a morpher operand class (`int`,
/// `double`, `bool`, `std::string`, `JsArray`). Empty = unknown, omit it
/// and let morpher infer.
fn ts_type_class(t: &str) -> String {
    let lower = t.trim().to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.contains(&"string") {
        return "std::string".to_string();
    }
    if tokens.iter().any(|t| *t == "boolean" || *t == "bool") {
        return "bool".to_string();
    }
    if t.contains("[]") || tokens.contains(&"array") {
        return "JsArray".to_string();
    }
    if tokens.iter().any(|t| *t == "int" || *t == "integer") {
        return "int".to_string();
    }
    if tokens.iter().any(|t| *t == "number" || *t == "double" || *t == "float") {
        return "double".to_string();
    }
    String::new()
}

fn find_top_level_arrow(src: &str) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' || b == b'`' {
            i = str_lit_end(src, i);
            continue;
        }
        match b {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b'=' if depth == 0 && i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' || b == b'`' {
            i = str_lit_end(s, i);
            continue;
        }
        match b {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b',' if depth == 0 => {
                out.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(s[start..].trim().to_string());
    out
}

/// Parse `(params) => return` into ([(name, type, optional)], return).
///
/// # Errors
/// Rejects generics, optional/rest params, and untyped parameters (C++
/// arity is fixed).
fn parse_fn_type(t: &str) -> anyhow::Result<(Vec<(String, String, bool)>, String)> {
    let s = t.trim();
    if s.starts_with('<') {
        anyhow::bail!("generic function types are not supported: `{s}`");
    }
    let Some(arrow) = find_top_level_arrow(s) else {
        anyhow::bail!("`{s}` is not a function type (expected `(params) => return`)");
    };
    let (left, right) = (s[..arrow].trim(), s[arrow + 2..].trim().to_string());
    if !left.starts_with('(') || !left.ends_with(')') || left.len() < 2 {
        anyhow::bail!("function type parameters must be parenthesized in `{s}`");
    }
    let inner = left[1..left.len() - 1].trim();
    let mut params = Vec::new();
    if !inner.is_empty() {
        for p in split_top_level_commas(inner) {
            let p = p.trim().to_string();
            if p.starts_with("...") {
                anyhow::bail!("rest parameters are not supported in `{s}`");
            }
            let name_end = p
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            if name_end == 0 {
                anyhow::bail!("cannot parse parameter `{p}` in `{s}`");
            }
            let name = p[..name_end].to_string();
            let rest = p[name_end..].trim_start();
            let (optional, rest) = match rest.strip_prefix('?') {
                Some(r) => (true, r.trim_start()),
                None => (false, rest),
            };
            if optional {
                anyhow::bail!(
                    "optional parameter `{name}` is not supported in `{s}` (C++ arity is fixed)"
                );
            }
            let Some(ty) = rest.strip_prefix(':') else {
                anyhow::bail!("parameter `{name}` needs a type in `{s}`");
            };
            params.push((name, ty.trim().to_string(), false));
        }
    }
    Ok((params, right))
}

/// Parse an inline arrow or `function` expression into (params, body,
/// is_block).
///
/// # Errors
/// Rejects async callables, non-arrow references, and destructured params.
/// Parameter count for handler-ref arity, including async functions.
/// `parse_callable_source` deliberately rejects async callable props; event
/// handlers only need the arity, and `async function f()` still takes zero
/// event arguments.
fn callable_arity(src: &str) -> Option<usize> {
    let src = src.trim();
    let src = src
        .strip_prefix("async")
        .filter(|rest| rest.starts_with(char::is_whitespace) || rest.starts_with('('))
        .map(str::trim_start)
        .unwrap_or(src);
    parse_callable_source(src).ok().map(|(params, _, _)| params.len())
}

/// Rest-parameter shape of a function declaration source.
///
/// Only the fixed-parameter count and the presence of a trailing rest
/// element matter: codegen always lowers a rest to one `JsArray`.
fn callable_signature(src: &str) -> Option<morpher::CallableSignature> {
    let src = src.trim();
    let src = src
        .strip_prefix("async")
        .filter(|rest| rest.starts_with(char::is_whitespace) || rest.starts_with('('))
        .map(str::trim_start)
        .unwrap_or(src);
    let (params_src, _, _) = parse_callable_parts(src).ok()?;
    let params = params_src.trim();
    if params.is_empty() {
        return Some(morpher::CallableSignature::default());
    }
    let parts = split_top_level_commas(params);
    let rest = parts.last().is_some_and(|part| part.trim_start().starts_with("..."));
    let fixed = parts.len().saturating_sub(usize::from(rest));
    Some(morpher::CallableSignature { fixed, rest })
}

fn parse_callable_source(src: &str) -> anyhow::Result<(Vec<String>, String, bool)> {
    let (params_src, body, is_block) = parse_callable_parts(src)?;
    Ok((param_names(&params_src)?, body, is_block))
}

/// Parse a callable into its raw parameter source, body, and block flag.
///
/// Unlike [`parse_callable_source`], this keeps destructured parameter
/// patterns intact so callers that can consume a pattern (event
/// subscriptions) do not have to reject them as function-prop parameters.
fn parse_callable_parts(src: &str) -> anyhow::Result<(String, String, bool)> {
    let mut s = src.trim();
    if s.starts_with("async ") || s.starts_with("async(") || s.starts_with("async{") {
        anyhow::bail!("async function props are not supported");
    }
    if let Some(rest) = s.strip_prefix("function") {
        // `function name?(params) body` — skip an optional name.
        let mut rest = rest.trim_start();
        if !rest.starts_with('(') {
            let name_end = rest
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            rest = rest[name_end..].trim_start();
        }
        s = rest;
        let Some(open) = s.find('(') else {
            anyhow::bail!("cannot parse function parameters in `{src}`");
        };
        // Balance from the open paren.
        let (params_src, body_src) = split_paren_body(&s[open..])
            .ok_or_else(|| anyhow::anyhow!("cannot parse function shape in `{src}`"))?;
        return Ok((
            params_src.trim().to_string(),
            body_src.trim().to_string(),
            is_block_body(&body_src),
        ));
    }
    let Some(arrow) = find_top_level_arrow(s) else {
        anyhow::bail!("`{src}` is not an arrow/function (expected `(params) => body`)");
    };
    let (left, right) = (s[..arrow].trim(), s[arrow + 2..].trim().to_string());
    let params_src = if left.starts_with('(') && left.ends_with(')') && left.len() >= 2 {
        left[1..left.len() - 1].trim()
    } else {
        left
    };
    Ok((params_src.to_string(), right.trim().to_string(), is_block_body(&right)))
}

fn split_paren_body(src: &str) -> Option<(String, String)> {
    let bytes = src.as_bytes();
    if bytes.first() != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' | b'`' => {
                i = str_lit_end(src, i);
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((src[1..i].to_string(), src[i + 1..].trim().to_string()));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_block_body(body: &str) -> bool {
    let b = body.trim();
    b.starts_with('{') && b.ends_with('}') && b.len() >= 2
}

/// Clone a frame with identifiers shadowed by a destructured callback
/// parameter removed from every ambient rewrite map.
fn scope_frame(frame: &InstanceFrame, shadowed: &HashSet<String>) -> InstanceFrame {
    if shadowed.is_empty() {
        return frame.clone();
    }
    let mut scoped = frame.clone();
    for name in shadowed {
        scoped.renames.remove(name);
        scoped.prop_binds.remove(name);
        scoped.namespace_aliases.remove(name);
        scoped.vars.remove(name);
        scoped.types.remove(name);
        scoped.fn_arity.remove(name);
        scoped.events.remove(name);
    }
    if shadowed.contains(&scoped.props_param) {
        scoped.props_param.clear();
    }
    scoped
}

/// Names bound by a destructured parameter, parsed from a synthetic
/// declaration so nested patterns and aliases are handled by Oxc rather
/// than by a hand-rolled scanner.
fn destructured_binding_names(pattern: &str) -> HashSet<String> {
    let source = format!("const {pattern} = __morph_destructure_source;");
    let allocator = Allocator::default();
    let source_type =
        SourceType::from_path("destructure.ts").unwrap_or_default().with_typescript(true);
    let parsed = Parser::new(&allocator, &source, source_type).parse();
    let mut names = HashSet::new();
    if parsed.panicked || !parsed.diagnostics.is_empty() {
        return names;
    }
    if let Some(Statement::VariableDeclaration(decl)) = parsed.program.body.first() {
        for declarator in &decl.declarations {
            collect_binding_names(&declarator.id, &mut names);
        }
    }
    names
}

fn collect_binding_names(pattern: &BindingPattern<'_>, out: &mut HashSet<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            out.insert(id.name.to_string());
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().flatten() {
                collect_binding_names(element, out);
            }
            if let Some(rest) = &array.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_binding_names(&assign.left, out);
        }
    }
}

/// Strip a destructured parameter's top-level `: Type` annotation and
/// `= default` initializer, leaving only the binding pattern.
fn destructured_param_pattern(param: &str) -> &str {
    let s = param.trim();
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' | b'`' => {
                i = str_lit_end(s, i);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b':' | b'=' if depth == 0 => return s[..i].trim(),
            _ => {}
        }
        i += 1;
    }
    s
}

/// Bare identifier name from one callable parameter, with an optional
/// `: Type`, `?`, or `= default` suffix. Returns `None` for patterns or
/// anything that cannot be mapped to one C++ name.
fn simple_param_name(param: &str) -> Option<String> {
    let part = param.trim().trim_start_matches("...").trim();
    let name_end = part
        .char_indices()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let name = part[..name_end].trim();
    if name.is_empty() {
        return None;
    }
    let rest = part[name_end..].trim_start();
    if rest.is_empty() || rest.starts_with(':') || rest.starts_with('=') || rest.starts_with('?') {
        Some(name.to_string())
    } else {
        None
    }
}

/// Bare identifier names from a parameter list.
///
/// # Errors
/// Rejects destructured/complex parameters (positional mapping needs names).
fn param_names(params_src: &str) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    let p = params_src.trim();
    if p.is_empty() {
        return Ok(out);
    }
    for part in split_top_level_commas(p) {
        let part = part.trim().trim_start_matches("...").trim();
        // Strip any `: type` / `= default` annotation, keep the name.
        let name_end = part
            .char_indices()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '$')
            .map(|(i, c)| i + c.len_utf8())
            .last()
            .unwrap_or(0);
        let name = part[..name_end].trim();
        if name.is_empty()
            || name_end < part.len() && {
                let rest = part[name_end..].trim_start();
                !(rest.starts_with(':') || rest.starts_with('=') || rest.starts_with('?'))
            }
        {
            anyhow::bail!("destructured/complex parameters like `{part}` are not supported in function props (use plain names)");
        }
        out.push(name.to_string());
    }
    Ok(out)
}

/// Zero value for an omitted optional prop, or `None` for types without
/// one (functions, objects), which must be passed explicitly.
fn prop_zero_value(prop: &morph_parser::ComponentProp) -> Option<(String, String)> {
    let class = ts_type_class(&prop.prop_type);
    match class.as_str() {
        "std::string" => Some(("std::string{}".to_string(), class)),
        "bool" => Some(("false".to_string(), class)),
        "JsArray" => Some(("JsArray{}".to_string(), class)),
        "int" => Some(("0".to_string(), class)),
        "double" => Some(("0.0".to_string(), class)),
        _ => None,
    }
}

/// Which style bucket a matched CSS rule targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PseudoKind {
    Base,
    Hover,
    Active,
}

fn is_animatable(prop: &str) -> bool {
    matches!(
        prop,
        "opacity"
            | "background-color"
            | "background"
            | "background-image"
            | "color"
            | "border-color"
            | "border-width"
            | "border-image"
            | "box-shadow"
            | "border-radius"
            | "font-size"
            | "width"
            | "height"
            | "left"
            | "top"
            | "transform"
            // SVG presentation attributes (Phase 2): sampled by the SVG
            // element sampler, ignored by the MorphNode style sampler.
            | "fill"
            | "stroke"
            | "fill-opacity"
            | "stroke-opacity"
            // Grid tracks/placement/alignment are discretely animatable
            // (flip at the midpoint, like browsers): keyframes carry them
            // as raw CSS, the runtime snaps them.
            | "grid-template-columns"
            | "grid-template-rows"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-template-areas"
            | "grid-area"
            | "grid-column"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-row"
            | "grid-row-start"
            | "grid-row-end"
            | "align-content"
            | "justify-items"
            | "justify-self"
            | "row-gap"
            | "column-gap"
    )
}

fn needs_layout(val: &str) -> bool {
    let v = val.trim().to_ascii_lowercase();
    if v.is_empty() || v == "auto" {
        return true;
    }
    // Any relative length unit forces the runtime (layout-aware) path:
    // `%`, viewport (`vw/vh/vmin/vmax` + `sv*/lv*/dv*` aliases) and
    // font-relative (`em/rem/ex/ch`). The digit guard keeps bare words
    // like `system` from matching the `em` suffix.
    const REL: &[&str] = &[
        "%", "vmin", "vmax", "vh", "vw", "svh", "lvh", "dvh", "svw", "lvw", "dvw", "svmin",
        "svmax", "lvmin", "lvmax", "dvmin", "dvmax", "rem", "em", "ex", "ch",
    ];
    REL.iter().any(|u| {
        v.ends_with(u) && v.len() > u.len() && {
            let c = v.as_bytes()[v.len() - u.len() - 1] as char;
            c.is_ascii_digit() || c == '.'
        }
    })
}

/// User-agent default styles for HTML tags (lowest priority — overridden by
/// every later cascade stage). Mirrors Python's `_UA_DEFAULTS` verbatim; the
/// `color: #010101` near-black sentinel on form controls signals "explicit
/// value, never inherit the parent's color".
fn ua_defaults(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        // ── Document ────────────────────────────────────────────
        "html" => &[("display", "block")],
        "body" => &[("display", "block"), ("padding", "8px")],

        // ── Headings ────────────────────────────────────────────
        "h1" => &[
            ("display", "block"),
            ("font-size", "32px"),
            ("font-weight", "bold"),
            ("margin", "21.44px 0"),
        ],
        "h2" => &[
            ("display", "block"),
            ("font-size", "24px"),
            ("font-weight", "bold"),
            ("margin", "19.92px 0"),
        ],
        "h3" => &[
            ("display", "block"),
            ("font-size", "18.72px"),
            ("font-weight", "bold"),
            ("margin", "18.72px 0"),
        ],
        "h4" => &[
            ("display", "block"),
            ("font-size", "16px"),
            ("font-weight", "bold"),
            ("margin", "21.28px 0"),
        ],
        "h5" => &[
            ("display", "block"),
            ("font-size", "13.28px"),
            ("font-weight", "bold"),
            ("margin", "22.18px 0"),
        ],
        "h6" => &[
            ("display", "block"),
            ("font-size", "10.72px"),
            ("font-weight", "bold"),
            ("margin", "24.97px 0"),
        ],

        // ── Grouping ────────────────────────────────────────────
        "div" => &[("display", "block")],
        "p" => &[("display", "block"), ("margin", "16px 0")],
        "pre" => &[("display", "block"), ("margin", "16px 0")],
        "blockquote" => &[("display", "block"), ("margin", "16px 40px")],
        "hr" => &[
            ("display", "block"),
            ("height", "0"),
            ("margin", "8px 0"),
            ("border-top-width", "1px"),
            ("border-style", "solid"),
            ("border-color", "#c0c0c0"),
        ],
        "figure" => &[("display", "block"), ("margin", "16px 40px")],
        "figcaption" => &[("display", "block")],
        "main" => &[("display", "block")],
        "header" => &[("display", "block")],
        "footer" => &[("display", "block")],
        "nav" => &[("display", "block")],
        "section" => &[("display", "block")],
        "article" => &[("display", "block")],
        "aside" => &[("display", "block")],

        // ── Lists ───────────────────────────────────────────────
        "ul" => &[
            ("display", "block"),
            ("margin", "16px 0"),
            ("padding-left", "40px"),
            ("list-style-type", "disc"),
        ],
        "ol" => &[
            ("display", "block"),
            ("margin", "16px 0"),
            ("padding-left", "40px"),
            ("list-style-type", "decimal"),
        ],
        "li" => &[("display", "block")],
        "dl" => &[("display", "block"), ("margin", "16px 0")],
        "dt" => &[("display", "block")],
        "dd" => &[("display", "block"), ("margin-left", "40px")],

        // ── Text-level ──────────────────────────────────────────
        "span" => &[("display", "inline")],
        "br" => &[("display", "inline")],
        "a" => &[("display", "inline"), ("color", "#0000ee"), ("cursor", "pointer")],
        "strong" => &[("font-weight", "bold")],
        "b" => &[("font-weight", "bold")],
        "small" => &[("font-size", "13.28px")],
        "mark" => &[("background-color", "#ffff00"), ("color", "#000000")],
        "sub" => &[("font-size", "13.28px")],
        "sup" => &[("font-size", "13.28px")],
        "code" => &[("display", "inline")],
        "kbd" => &[("display", "inline")],
        "samp" => &[("display", "inline")],
        "em" => &[("display", "inline")],
        "i" => &[("display", "inline")],
        "ins" => &[("display", "inline")],
        "u" => &[("display", "inline")],
        "del" => &[("display", "inline")],
        "s" => &[("display", "inline")],
        "q" => &[("display", "inline")],

        // ── Embedded ────────────────────────────────────────────
        "img" => &[("display", "inline-block")],
        "svg" => &[("display", "inline-block")],
        // <viewport> is a block-level replaced box (like a canvas):
        // explicit width/height props give it a definite size and
        // successive viewports stack vertically.
        "viewport" => &[("display", "block")],

        // ── Forms ───────────────────────────────────────────────
        "button" => &[
            ("display", "inline-block"),
            ("background-color", "#efefef"),
            ("color", "#010101"),
            ("border-width", "2px"),
            ("border-style", "solid"),
            ("border-color", "#767676"),
            // Raised bevel: top/left highlight, bottom/right shadow. Chrome
            // paints its default 2px `outset` black border in exactly these
            // two tones (#a8a8a8 / #545454), so the default button matches.
            ("border-top-color", "#a8a8a8"),
            ("border-left-color", "#a8a8a8"),
            ("border-right-color", "#545454"),
            ("border-bottom-color", "#545454"),
            ("border-radius", "4px"),
            ("padding", "1px 6px"),
            ("font-size", "13.33px"),
            ("text-align", "center"),
        ],
        "input" => &[
            ("display", "inline-block"),
            // Transparent by default (deliberate deviation from the
            // browser's white field): an unstyled input — notably
            // type=range sliders, which paint no track of their own —
            // must show its container, not a white slab. Author
            // backgrounds (e.g. `.search-input`) still win.
            ("background-color", "transparent"),
            ("color", "#010101"),
            ("border-width", "1px"),
            ("border-style", "solid"),
            ("border-color", "#767676"),
            ("border-radius", "4px"),
            ("padding", "1px 6px"),
            ("font-size", "13.33px"),
            ("cursor", "text"),
        ],
        "select" => &[
            ("display", "inline-block"),
            ("position", "relative"),
            ("background-color", "#ffffff"),
            ("color", "#010101"),
            ("border-width", "1px"),
            ("border-style", "solid"),
            ("border-color", "#767676"),
            ("border-radius", "4px"),
            ("padding", "1px 22px 1px 6px"),
            ("font-size", "13.33px"),
        ],
        "textarea" => &[
            ("display", "inline-block"),
            ("background-color", "#ffffff"),
            ("color", "#010101"),
            ("border-width", "1px"),
            ("border-style", "solid"),
            ("border-color", "#767676"),
            ("padding", "2px"),
            ("font-size", "13.33px"),
            ("cursor", "text"),
        ],
        "label" => &[("display", "inline")],
        "fieldset" => &[
            ("display", "block"),
            ("border-width", "2px"),
            ("border-style", "groove"),
            ("margin", "0 2px"),
            ("padding", "5px 12px 10px"),
        ],
        "legend" => &[("display", "block"), ("padding", "0 2px")],
        "form" => &[("display", "block")],

        // ── Tables ──────────────────────────────────────────────
        "table" => &[("display", "block")],
        "caption" => &[("display", "block")],
        "thead" => &[("display", "block")],
        "tbody" => &[("display", "block")],
        "tfoot" => &[("display", "block")],
        "tr" => &[("display", "block")],
        "td" => &[("display", "block")],
        "th" => &[("display", "block"), ("font-weight", "bold"), ("text-align", "center")],

        // ── Interactive ─────────────────────────────────────────
        "details" => &[("display", "block")],
        "summary" => &[("display", "block")],
        "dialog" => &[("display", "block")],

        _ => &[],
    }
}

/// User-agent default :hover styles (lowest priority — merged FIRST, any
/// matching user `:hover` rule overrides per-property, like browsers).
fn ua_hover_defaults(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        "button" => &[("background-color", "#e6e6e6")],
        _ => &[],
    }
}

/// User-agent default :active styles (pressed state — inverted bevel and
/// darker face, mirroring the browser's raised → sunken button shift).
fn ua_active_defaults(tag: &str) -> &'static [(&'static str, &'static str)] {
    match tag {
        "button" => &[
            ("background-color", "#d4d4d4"),
            ("border-top-color", "#545454"),
            ("border-left-color", "#545454"),
            ("border-right-color", "#a8a8a8"),
            ("border-bottom-color", "#a8a8a8"),
        ],
        _ => &[],
    }
}

/// Whether an author declaration covers the property a UA state default sets.
/// Shorthands (`background`, `border`, `border-top`, ...) cover their
/// longhands.
fn author_overrides_ua_state_prop(author_props: &HashSet<String>, prop: &str) -> bool {
    let uniform_border = author_props.contains("border") || author_props.contains("border-color");
    match prop {
        "background-color" => {
            author_props.contains("background-color") || author_props.contains("background")
        }
        "border-color" => uniform_border,
        "border-top-color" => {
            uniform_border
                || author_props.contains("border-top-color")
                || author_props.contains("border-top")
        }
        "border-right-color" => {
            uniform_border
                || author_props.contains("border-right-color")
                || author_props.contains("border-right")
        }
        "border-bottom-color" => {
            uniform_border
                || author_props.contains("border-bottom-color")
                || author_props.contains("border-bottom")
        }
        "border-left-color" => {
            uniform_border
                || author_props.contains("border-left-color")
                || author_props.contains("border-left")
        }
        _ => author_props.contains(prop),
    }
}

fn apply_ua_defaults(style: &mut IRStyle, tag: &str) {
    for (prop, val) in ua_defaults(tag) {
        apply_css_prop(style, prop, val);
    }
}

/// Build the canonical SVG scene for an inline `<svg>` JSX subtree.
/// Layout props (`width`, `height`, `className`, `style`, events, `ref`)
/// stay with the normal node/style pipeline; everything else is lowered by
/// `morph-svg` into normalized shapes, with hard diagnostics naming the
/// offending element and source line.
#[allow(clippy::too_many_arguments)]
fn build_inline_svg_scene(
    tag: &str,
    props: &HashMap<String, morph_parser::JsxPropValue>,
    children: &[morph_parser::JsxNode],
    line: usize,
    module: &Path,
    css_rules: &[(String, morph_parser::CssRule)],
    keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    ancestors: &[AncestorHint],
    tailwind: &TailwindResolver,
    root_css: &[(String, String)],
    root_hover_css: &[(String, String)],
    root_animations: &[crate::node::IRAnimation],
    root_transition: (f32, String),
) -> anyhow::Result<morph_svg::SvgScene> {
    let mut diagnostics: Vec<String> = Vec::new();
    let mut attrs = Vec::new();
    for (k, v) in props {
        if matches!(k.as_str(), "className" | "class" | "style" | "ref" | "key") {
            continue;
        }
        if matches!(k.as_str(), "width" | "height")
            && matches!(v, morph_parser::JsxPropValue::String(_))
        {
            // Consumed as the root's layout box, not SVG scene data.
            continue;
        }
        if k.starts_with("on")
            && matches!(v, morph_parser::JsxPropValue::Fn(_) | morph_parser::JsxPropValue::Ref(_))
        {
            // Event handlers ride the normal node event pipeline.
            continue;
        }
        match v {
            morph_parser::JsxPropValue::String(s) => attrs.push((k.clone(), s.clone())),
            morph_parser::JsxPropValue::Bool => attrs.push((k.clone(), "true".to_string())),
            morph_parser::JsxPropValue::Expr(_)
            | morph_parser::JsxPropValue::Ref(_)
            | morph_parser::JsxPropValue::Template(_)
            | morph_parser::JsxPropValue::Fn(_)
            | morph_parser::JsxPropValue::Style(_) => diagnostics.push(format!(
                "line {line}: <{tag}>: `{k}` must be a static literal; dynamic SVG attributes are not supported in the Phase 0 subset"
            )),
        }
    }
    attrs.sort_by(|a, b| a.0.cmp(&b.0));

    let (root_classes, root_id) = element_classes_id(props);
    let mut child_ancestors =
        vec![AncestorHint { tag: tag.to_string(), classes: root_classes, id: root_id }];
    child_ancestors.extend(ancestors.iter().cloned());
    let mut child_elements = Vec::new();
    for child in children {
        if let Some(el) = jsx_svg_element_with_css(
            child,
            tag,
            line,
            &mut diagnostics,
            &child_ancestors,
            css_rules,
            keyframes,
            tailwind,
        ) {
            child_elements.push(el);
        }
    }
    let root = morph_svg::SvgElement {
        tag: tag.to_string(),
        attrs,
        children: child_elements,
        line,
        text: String::new(),
        css: root_css.to_vec(),
        hover_css: root_hover_css.to_vec(),
        active_css: Vec::new(),
        animations: svg_root_anim_configs(root_animations, keyframes, tag, line, &mut diagnostics),
        transition_duration: root_transition.0,
        transition_easing: root_transition.1,
    };
    let parsed = morph_svg::build_scene(&root);
    for d in &parsed.diagnostics {
        diagnostics.push(format!("line {}: <{}>: {}", d.line, d.element, d.message));
    }
    if !diagnostics.is_empty() {
        anyhow::bail!("svg {}: {}", module.display(), diagnostics.join("; "));
    }
    Ok(parsed.scene)
}

/// Capability usage found in inline `<svg>` subtrees of one source module.
/// Keys are capability names (`path`, `gradient`, ...); values are the
/// sorted element/construct labels that triggered them (`linearGradient`,
/// `clipPath`, ...). `morph check` uses this for size attribution.
#[derive(Debug, Clone, Default)]
pub struct InlineSvgUsage {
    pub capabilities: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl InlineSvgUsage {
    pub fn is_empty(&self) -> bool {
        self.capabilities.is_empty()
    }

    pub fn add(&mut self, capability: &str, label: &str) {
        self.capabilities.entry(capability.to_string()).or_default().insert(label.to_string());
    }

    pub fn merge(&mut self, other: &Self) {
        for (cap, labels) in &other.capabilities {
            let entry = self.capabilities.entry(cap.clone()).or_default();
            entry.extend(labels.iter().cloned());
        }
    }
}

/// Scan a parsed source module for inline `<svg>` scenes and report which
/// SVG capabilities they need. Invalid SVG subtrees produce no attribution
/// here (their hard diagnostics come from the builder/linter).
pub fn scan_inline_svg_usage(source: &morph_parser::MxSource) -> InlineSvgUsage {
    let mut out = InlineSvgUsage::default();
    for comp in &source.components {
        scan_jsx_svg_usage(&comp.jsx, &mut out, &source.filename);
    }
    out
}

fn scan_jsx_svg_usage(node: &morph_parser::JsxNode, out: &mut InlineSvgUsage, module: &str) {
    match node {
        morph_parser::JsxNode::Element { tag, props, children, line, .. } => {
            if tag == "img" {
                // Linked `.svg` files attribute their capabilities exactly
                // like inline scenes. Missing/invalid files attribute
                // nothing here; the builder's hard diagnostic covers them.
                if let Some(morph_parser::JsxPropValue::String(src)) = props.get("src") {
                    if let Some(path_part) = svg_image_file_candidate(src) {
                        let rel = Path::new(&path_part);
                        let mut candidates = Vec::new();
                        if rel.is_absolute() {
                            candidates.push(rel.to_path_buf());
                        } else {
                            if let Some(dir) = Path::new(module).parent() {
                                if !dir.as_os_str().is_empty() {
                                    candidates.push(dir.join(rel));
                                }
                            }
                            candidates.push(rel.to_path_buf());
                        }
                        if let Some(text) = candidates
                            .iter()
                            .find(|c| c.is_file())
                            .and_then(|p| std::fs::read_to_string(p).ok())
                        {
                            let parsed = morph_svg::parse_svg_str_as_image(&text);
                            if parsed.diagnostics.is_empty() {
                                for feature in &parsed.scene.features {
                                    out.add(feature, &capability_default_label(feature));
                                }
                            }
                        }
                    }
                }
            }
            if tag == "svg" {
                let mut diagnostics = Vec::new();
                let mut attrs = Vec::new();
                for (k, v) in props {
                    if matches!(k.as_str(), "className" | "class" | "style" | "ref" | "key") {
                        continue;
                    }
                    if matches!(k.as_str(), "width" | "height")
                        && matches!(v, morph_parser::JsxPropValue::String(_))
                    {
                        continue;
                    }
                    if k.starts_with("on")
                        && matches!(
                            v,
                            morph_parser::JsxPropValue::Fn(_) | morph_parser::JsxPropValue::Ref(_)
                        )
                    {
                        continue;
                    }
                    match v {
                        morph_parser::JsxPropValue::String(s) => {
                            attrs.push((k.clone(), s.clone()));
                        }
                        morph_parser::JsxPropValue::Bool => {
                            attrs.push((k.clone(), "true".to_string()));
                        }
                        _ => {}
                    }
                }
                attrs.sort_by(|a, b| a.0.cmp(&b.0));
                let mut child_elements = Vec::new();
                for child in children {
                    if let Some(el) = jsx_svg_element(child, tag, *line, &mut diagnostics) {
                        child_elements.push(el);
                    }
                }
                let root = morph_svg::SvgElement {
                    tag: tag.clone(),
                    attrs,
                    children: child_elements,
                    line: *line,
                    text: String::new(),
                    ..Default::default()
                };
                let parsed = morph_svg::build_scene(&root);
                if parsed.diagnostics.is_empty() {
                    let mut labels = collect_svg_element_labels(&root);
                    // Derive gradient element names from resolved gradients so
                    // an unused `<linearGradient>` in `<defs>` is not blamed.
                    if let Some(set) = labels.get_mut("gradient") {
                        set.clear();
                        for g in &parsed.scene.gradients {
                            set.insert(match g.kind {
                                morph_svg::SvgGradientKind::Linear { .. } => {
                                    "linearGradient".to_string()
                                }
                                morph_svg::SvgGradientKind::Radial { .. } => {
                                    "radialGradient".to_string()
                                }
                            });
                        }
                    }
                    for feature in &parsed.scene.features {
                        let mut used = false;
                        if let Some(set) = labels.get(feature.as_str()) {
                            for label in set {
                                out.add(feature, label);
                                used = true;
                            }
                        }
                        if !used {
                            out.add(feature, &capability_default_label(feature));
                        }
                    }
                }
                return;
            }
            for child in children {
                scan_jsx_svg_usage(child, out, module);
            }
        }
        morph_parser::JsxNode::Fragment { children, .. } => {
            for child in children {
                scan_jsx_svg_usage(child, out, module);
            }
        }
        morph_parser::JsxNode::Conditional { then_branch, else_branch, .. } => {
            for child in then_branch.iter().chain(else_branch.iter()) {
                scan_jsx_svg_usage(child, out, module);
            }
        }
        morph_parser::JsxNode::List { item_template, .. } => {
            scan_jsx_svg_usage(item_template, out, module);
        }
        _ => {}
    }
}

fn capability_default_label(feature: &str) -> String {
    match feature {
        "arc" => "path".to_string(),
        "stroke" => "stroke".to_string(),
        "use" => "use".to_string(),
        "gradient" => "gradient".to_string(),
        "clip" => "clip".to_string(),
        "mask" => "mask".to_string(),
        "pattern" => "pattern".to_string(),
        "text" => "text".to_string(),
        "image" => "image".to_string(),
        "nested" => "svg".to_string(),
        "animate_css" => "animation".to_string(),
        _ => "path".to_string(),
    }
}

fn collect_svg_element_labels(
    root: &morph_svg::SvgElement,
) -> std::collections::BTreeMap<&'static str, std::collections::BTreeSet<String>> {
    fn walk(
        el: &morph_svg::SvgElement,
        depth: usize,
        out: &mut std::collections::BTreeMap<&'static str, std::collections::BTreeSet<String>>,
    ) {
        let tag = el.tag.as_str();
        if depth > 0 && tag == "svg" {
            out.entry("nested").or_default().insert("svg".to_string());
        }
        match tag {
            "linearGradient" => {
                out.entry("gradient").or_default().insert("linearGradient".to_string());
            }
            "radialGradient" => {
                out.entry("gradient").or_default().insert("radialGradient".to_string());
            }
            "clipPath" => {
                out.entry("clip").or_default().insert("clipPath".to_string());
            }
            "mask" => {
                out.entry("mask").or_default().insert("mask".to_string());
            }
            "pattern" => {
                out.entry("pattern").or_default().insert("pattern".to_string());
            }
            "text" => {
                out.entry("text").or_default().insert("text".to_string());
            }
            "image" => {
                out.entry("image").or_default().insert("image".to_string());
            }
            "use" => {
                out.entry("use").or_default().insert("use".to_string());
            }
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                out.entry("path").or_default().insert(tag.to_string());
                if el.attr("d").is_some_and(|d| d.bytes().any(|b| matches!(b, b'a' | b'A'))) {
                    out.entry("arc").or_default().insert("path".to_string());
                }
            }
            _ => {}
        }
        for (k, v) in &el.attrs {
            let has_stroke = k == "stroke" && v.trim() != "none" && !v.trim().is_empty();
            let styled_stroke = k == "style"
                && v.split(';').any(|decl| {
                    let mut parts = decl.splitn(2, ':');
                    let name = parts.next().unwrap_or("").trim();
                    let value = parts.next().unwrap_or("").trim();
                    name == "stroke" && !value.is_empty() && value != "none"
                });
            if has_stroke || styled_stroke {
                out.entry("stroke").or_default().insert("stroke".to_string());
            }
        }
        for child in &el.children {
            walk(child, depth + 1, out);
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, 0, &mut out);
    out
}

/// Whether the SVG scene builder knows this element. Used only to decide
/// whether stray text inside a JSX SVG subtree is reported here or left for
/// the builder's unsupported-element diagnostic (so `<text>` reports
/// "unsupported element <text>" instead of a text-content error).
fn svg_known_tag(tag: &str) -> bool {
    matches!(
        tag,
        "svg"
            | "g"
            | "defs"
            | "symbol"
            | "use"
            | "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "title"
            | "desc"
            | "text"
            | "image"
    )
}

/// Convert one JSX child node into the engine's neutral `SvgElement` tree.
/// `parent_tag`/`parent_line` let `<title>`/`<desc>` swallow their text
/// content and attribute text errors to the enclosing element's source line.
/// Errors are accumulated rather than thrown so every problem in the SVG
/// subtree is reported in one build failure.
fn jsx_svg_element(
    node: &morph_parser::JsxNode,
    parent_tag: &str,
    parent_line: usize,
    diagnostics: &mut Vec<String>,
) -> Option<morph_svg::SvgElement> {
    match node {
        morph_parser::JsxNode::Text(text) => {
            if matches!(parent_tag, "title" | "desc" | "text") || text.trim().is_empty() {
                return None;
            }
            if svg_known_tag(parent_tag) {
                diagnostics.push(format!(
                    "line {parent_line}: <{parent_tag}>: stray text content inside SVG (only `<text>`, `<title>`, and `<desc>` may contain text)"
                ));
            }
            None
        }
        morph_parser::JsxNode::Element { tag, props, children, line, .. } => {
            let mut attrs = Vec::new();
            for (k, v) in props {
                match v {
                    morph_parser::JsxPropValue::String(s) => attrs.push((k.clone(), s.clone())),
                    morph_parser::JsxPropValue::Bool => {
                        attrs.push((k.clone(), "true".to_string()))
                    }
                    morph_parser::JsxPropValue::Style(map) => {
                        // Usage scanning has no CSS context: fold static
                        // inline styles into a `style` attribute so the
                        // scene builder still sees stroke/fill usage.
                        let mut parts = Vec::new();
                        for (k, v) in map {
                            if let morph_parser::StyleValue::Static(s) = v {
                                parts.push(format!("{}: {}", svg_style_key(k), s));
                            }
                        }
                        if !parts.is_empty() {
                            attrs.push(("style".to_string(), parts.join("; ")));
                        }
                    }
                    morph_parser::JsxPropValue::Expr(_)
                    | morph_parser::JsxPropValue::Ref(_)
                    | morph_parser::JsxPropValue::Template(_)
                    | morph_parser::JsxPropValue::Fn(_) => diagnostics.push(format!(
                        "line {line}: <{tag}>: `{k}` must be a static literal; dynamic SVG attributes are not supported in the Phase 0 subset"
                    )),
                }
            }
            attrs.sort_by(|a, b| a.0.cmp(&b.0));
            let mut child_elements = Vec::new();
            let mut text = String::new();
            for child in children {
                if let morph_parser::JsxNode::Text(t) = child {
                    if matches!(tag.as_str(), "text" | "title" | "desc") {
                        text.push_str(t);
                        continue;
                    }
                }
                if let Some(el) = jsx_svg_element(child, tag, *line, diagnostics) {
                    child_elements.push(el);
                }
            }
            Some(morph_svg::SvgElement {
                tag: tag.clone(),
                attrs,
                children: child_elements,
                line: *line,
                text,
                ..Default::default()
            })
        }
        morph_parser::JsxNode::Fragment { line, .. }
        | morph_parser::JsxNode::Conditional { line, .. }
        | morph_parser::JsxNode::List { line, .. } => {
            diagnostics.push(format!(
                "line {line}: <{parent_tag}>: dynamic SVG children are not supported in the Phase 0 subset"
            ));
            None
        }
        morph_parser::JsxNode::Expression(_)
        | morph_parser::JsxNode::Children
        | morph_parser::JsxNode::LayoutSlot => {
            diagnostics.push(format!(
                "line {parent_line}: <{parent_tag}>: dynamic SVG children are not supported in the Phase 0 subset"
            ));
            None
        }
    }
}

/// CSS properties the SVG scene builder consumes from an element's cascade
/// (presentation attributes plus Phase-2 animation/transition plumbing).
const SVG_CSS_PROPS: &[&str] = &[
    "fill",
    "fill-rule",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "transform",
    "transform-box",
    "transform-origin",
    "color",
    "clip-path",
    "mask",
    "font-size",
    "font-family",
    "font-weight",
    "text-anchor",
    "stop-color",
    "stop-opacity",
];

/// Properties carried into `:hover`/`:active` state styles (Phase 2).
const SVG_STATE_PROPS: &[&str] =
    &["fill", "stroke", "fill-opacity", "stroke-opacity", "opacity", "transform"];

/// Canonicalize a JSX style-object key to a CSS property name
/// (`fillOpacity` → `fill-opacity`; kebab keys pass through).
fn svg_style_key(key: &str) -> String {
    if key.contains('-') || key.chars().all(|c| !c.is_ascii_uppercase()) {
        return key.to_string();
    }
    let mut out = String::with_capacity(key.len() + 4);
    for ch in key.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn svg_anim_config(anim: &crate::node::IRAnimation) -> morph_svg::SvgAnimConfig {
    morph_svg::SvgAnimConfig {
        name: anim.name.clone(),
        duration: anim.duration,
        delay: anim.delay,
        iterations: anim.iterations,
        easing: anim.easing.clone(),
        direction: anim.direction.clone(),
        fill_mode: anim.fill_mode.clone(),
        running: anim.play_state != "paused",
    }
}

/// Keyframe properties an SVG element animation references that the Phase 2
/// sampler cannot honor. `d` morphing is explicitly out of scope and paint
/// server references cannot resolve per-shape at sample time; both are hard
/// diagnostics rather than silent misrenders. Other listed properties are
/// discrete/computed geometry the sampler does not carry.
const SVG_UNSUPPORTED_ANIM_PROPS: &[&str] = &[
    "stroke-width",
    "stroke-dasharray",
    "stroke-dashoffset",
    "fill-rule",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "transform-box",
    "transform-origin",
];

fn svg_anim_configs_for(
    merged: &HashMap<String, String>,
    keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    tag: &str,
    line: usize,
    diagnostics: &mut Vec<String>,
) -> Vec<morph_svg::SvgAnimConfig> {
    let mut out = Vec::new();
    let mut reported: HashSet<(String, String)> = HashSet::new();
    for anim in parse_animations(merged).into_iter().filter(|a| keyframes.contains_key(&a.name)) {
        if let Some(kfs) = keyframes.get(&anim.name) {
            for kf in kfs {
                for (prop, val) in &kf.properties {
                    let problem = if prop == "d" {
                        Some("animating `d` (path morphing) is not supported; keep `d` static and animate paint/transform/opacity instead".to_string())
                    } else if matches!(prop.as_str(), "fill" | "stroke")
                        && val.trim().to_ascii_lowercase().starts_with("url(")
                    {
                        Some(format!("animating `{prop}` to a paint-server reference is not supported; animate solid paints instead"))
                    } else if SVG_UNSUPPORTED_ANIM_PROPS.contains(&prop.as_str()) {
                        Some(format!("animating `{prop}` is not supported on SVG elements in the Phase 2 subset"))
                    } else {
                        None
                    };
                    if let Some(msg) = problem {
                        if reported.insert((anim.name.clone(), prop.clone())) {
                            diagnostics.push(format!(
                                "line {line}: <{tag}>: animation `{}` {msg}",
                                anim.name
                            ));
                        }
                    }
                }
            }
        }
        out.push(svg_anim_config(&anim));
    }
    out
}

/// Root `<svg>` animations whose keyframes touch SVG paint properties ride
/// the scene sampler (the MorphNode sampler still owns transform/opacity).
fn svg_root_anim_configs(
    anims: &[crate::node::IRAnimation],
    keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    tag: &str,
    line: usize,
    diagnostics: &mut Vec<String>,
) -> Vec<morph_svg::SvgAnimConfig> {
    let mut out = Vec::new();
    for anim in anims {
        let Some(kfs) = keyframes.get(&anim.name) else { continue };
        let touches_paint = kfs.iter().any(|kf| {
            kf.properties.keys().any(|p| {
                matches!(p.as_str(), "fill" | "stroke" | "fill-opacity" | "stroke-opacity")
            })
        });
        if !touches_paint {
            continue;
        }
        let mut reported = false;
        for kf in kfs {
            for (prop, val) in &kf.properties {
                if matches!(prop.as_str(), "fill" | "stroke")
                    && val.trim().to_ascii_lowercase().starts_with("url(")
                    && !reported
                {
                    reported = true;
                    diagnostics.push(format!(
                        "line {line}: <{tag}>: animation `{}` animating `{prop}` to a paint-server reference is not supported; animate solid paints instead",
                        anim.name
                    ));
                }
            }
        }
        out.push(svg_anim_config(anim));
    }
    out
}

/// Convert one JSX SVG child into the engine tree, resolving its CSS
/// cascade (stylesheet rules + Tailwind + inline style) with the shared
/// selector matcher. Mirrors [`jsx_svg_element`] for structure/text rules.
#[allow(clippy::too_many_arguments)]
fn jsx_svg_element_with_css(
    node: &morph_parser::JsxNode,
    parent_tag: &str,
    parent_line: usize,
    diagnostics: &mut Vec<String>,
    ancestors: &[AncestorHint],
    css_rules: &[(String, morph_parser::CssRule)],
    keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
    tailwind: &TailwindResolver,
) -> Option<morph_svg::SvgElement> {
    match node {
        morph_parser::JsxNode::Text(text) => {
            if matches!(parent_tag, "title" | "desc" | "text") || text.trim().is_empty() {
                return None;
            }
            if svg_known_tag(parent_tag) {
                diagnostics.push(format!(
                    "line {parent_line}: <{parent_tag}>: stray text content inside SVG (only `<text>`, `<title>`, and `<desc>` may contain text)"
                ));
            }
            None
        }
        morph_parser::JsxNode::Element { tag, props, children, line, .. } => {
            let (classes, id) = element_classes_id(props);
            let mut attrs = Vec::new();
            let mut inline_decls: Vec<(String, String)> = Vec::new();
            for (k, v) in props {
                match v {
                    morph_parser::JsxPropValue::String(s) => attrs.push((k.clone(), s.clone())),
                    morph_parser::JsxPropValue::Bool => {
                        attrs.push((k.clone(), "true".to_string()))
                    }
                    morph_parser::JsxPropValue::Style(map) => {
                        for (prop, val) in map {
                            match val {
                                morph_parser::StyleValue::Static(s) => {
                                    inline_decls.push((svg_style_key(prop), s.clone()));
                                }
                                morph_parser::StyleValue::Expr(_) => diagnostics.push(format!(
                                    "line {line}: <{tag}>: dynamic inline `style` values on SVG children are not supported; use static values, presentation attributes, or CSS classes"
                                )),
                            }
                        }
                    }
                    morph_parser::JsxPropValue::Expr(_)
                    | morph_parser::JsxPropValue::Ref(_)
                    | morph_parser::JsxPropValue::Template(_)
                    | morph_parser::JsxPropValue::Fn(_) => diagnostics.push(format!(
                        "line {line}: <{tag}>: `{k}` must be a static literal; dynamic SVG attributes are not supported"
                    )),
                }
            }
            attrs.sort_by(|a, b| a.0.cmp(&b.0));

            // Cascade: matched declarations weakest-first (specificity, then
            // source order), then Tailwind, then inline style.
            let mut matched: Vec<(Specificity, usize, String, String, PseudoKind)> = Vec::new();
            let svg_attr_map: HashMap<String, String> =
                attrs.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect();
            for (order, (selector, rule)) in css_rules.iter().enumerate() {
                if let Some((pseudo, specificity)) = match_selector_detailed_with_attrs(
                    tag,
                    &classes,
                    id.as_deref(),
                    Some(&svg_attr_map),
                    ancestors,
                    selector,
                ) {
                    for (prop, val) in &rule.properties {
                        matched.push((specificity, order, prop.clone(), val.clone(), pseudo));
                    }
                }
            }
            matched.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
            let mut base_map: HashMap<String, String> = HashMap::new();
            let mut css: Vec<(String, String)> = Vec::new();
            let mut hover_css: Vec<(String, String)> = Vec::new();
            let mut active_css: Vec<(String, String)> = Vec::new();
            for (_, _, prop, val, pseudo) in &matched {
                match pseudo {
                    PseudoKind::Base => {
                        base_map.insert(prop.clone(), val.clone());
                        if SVG_CSS_PROPS.contains(&prop.as_str()) {
                            css.push((prop.clone(), val.clone()));
                        }
                    }
                    PseudoKind::Hover => {
                        if SVG_STATE_PROPS.contains(&prop.as_str()) {
                            hover_css.push((prop.clone(), val.clone()));
                        }
                    }
                    PseudoKind::Active => {
                        if SVG_STATE_PROPS.contains(&prop.as_str()) {
                            active_css.push((prop.clone(), val.clone()));
                        }
                    }
                }
            }
            if let Some(morph_parser::JsxPropValue::String(cls)) =
                props.get("className").or_else(|| props.get("class"))
            {
                for (prop, val) in tailwind.resolve_many(cls) {
                    base_map.insert(prop.clone(), val.clone());
                    if SVG_CSS_PROPS.contains(&prop.as_str()) {
                        css.push((prop, val));
                    }
                }
            }
            for (prop, val) in &inline_decls {
                base_map.insert(prop.clone(), val.clone());
                if SVG_CSS_PROPS.contains(&prop.as_str()) {
                    css.push((prop.clone(), val.clone()));
                }
            }
            let animations = svg_anim_configs_for(&base_map, keyframes, tag, *line, diagnostics);
            let (transition_duration, transition_easing) = parse_transition(&base_map);

            let mut child_ancestors =
                vec![AncestorHint { tag: tag.clone(), classes: classes.clone(), id: id.clone() }];
            child_ancestors.extend(ancestors.iter().cloned());
            let mut child_elements = Vec::new();
            let mut text = String::new();
            for child in children {
                if let morph_parser::JsxNode::Text(t) = child {
                    if matches!(tag.as_str(), "text" | "title" | "desc") {
                        text.push_str(t);
                        continue;
                    }
                }
                if let Some(el) = jsx_svg_element_with_css(
                    child,
                    tag,
                    *line,
                    diagnostics,
                    &child_ancestors,
                    css_rules,
                    keyframes,
                    tailwind,
                ) {
                    child_elements.push(el);
                }
            }
            Some(morph_svg::SvgElement {
                tag: tag.clone(),
                attrs,
                children: child_elements,
                line: *line,
                text,
                css,
                hover_css,
                active_css,
                animations,
                transition_duration,
                transition_easing,
            })
        }
        morph_parser::JsxNode::Fragment { line, .. }
        | morph_parser::JsxNode::Conditional { line, .. }
        | morph_parser::JsxNode::List { line, .. } => {
            diagnostics.push(format!(
                "line {line}: <{parent_tag}>: dynamic SVG children are not supported"
            ));
            None
        }
        morph_parser::JsxNode::Expression(_)
        | morph_parser::JsxNode::Children
        | morph_parser::JsxNode::LayoutSlot => {
            diagnostics.push(format!(
                "line {parent_line}: <{parent_tag}>: dynamic SVG children are not supported"
            ));
            None
        }
    }
}

/// Apply browser-like intrinsic sizing for the `<svg>` root box when CSS and
/// props left dimensions unset: both auto → 300×150; one dimension set in px
/// with a viewBox → derive the other from the viewBox aspect ratio.
fn apply_svg_default_size(node: &mut IRNode, scene: &morph_svg::SvgScene) {
    let ratio = scene.view_box.filter(|vb| vb[2] > 0.0 && vb[3] > 0.0).map(|vb| (vb[2], vb[3]));
    match (node.style.width, node.style.height) {
        (None, None) => {
            node.style.width = Some(Length::Px(300.0));
            node.style.height = Some(Length::Px(150.0));
        }
        (Some(Length::Px(w)), None) => {
            let h = ratio.map_or(150.0, |(vw, vh)| w * vh / vw);
            node.style.height = Some(Length::Px(h));
        }
        (None, Some(Length::Px(h))) => {
            let w = ratio.map_or(300.0, |(vw, vh)| h * vw / vh);
            node.style.width = Some(Length::Px(w));
        }
        (None, Some(h)) => {
            node.style.width = Some(Length::Px(300.0));
            node.style.height = Some(h);
        }
        (Some(w), None) => {
            node.style.width = Some(w);
            node.style.height = Some(Length::Px(150.0));
        }
        (w, h) => {
            node.style.width = w;
            node.style.height = h;
        }
    }
}

/// The local file path behind an `<img>` source when it names an `.svg`
/// file (query/fragment suffixes stripped, like the raster texture cache).
/// `data:` sources are not files and stay on the raster path.
fn svg_image_file_candidate(src: &str) -> Option<String> {
    let src = src.trim();
    if src.is_empty() || src.to_ascii_lowercase().starts_with("data:") {
        return None;
    }
    let path = src.split(['?', '#']).next().unwrap_or(src);
    path.to_ascii_lowercase().ends_with(".svg").then(|| path.to_string())
}

/// Module directories in resolution order for `.svg` file lookup: the
/// entry module first, then every other graph module (component files
/// reference their assets relative to themselves).
fn graph_module_dirs(graph: &morph_parser::ModuleGraph) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |dir: &Path| {
        let dir = dir.to_path_buf();
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(entry) = graph.entry_module() {
        push(&entry.dir);
    }
    for path in graph.all_paths() {
        if let Some(module) = graph.get(path) {
            push(&module.dir);
        }
    }
    dirs
}

/// Post-pass: bake every `<img>` whose source is a `.svg` file into an
/// `SvgNode` with a sealed image-context scene.
///
/// Runs once per finished window, outside the recursive node builder
/// (whose stack frame is load-bearing). A provably static literal source
/// (direct string, or a literal captured into the reactive attr at build)
/// is parsed once through the shared XML frontend and becomes the same
/// `SvgScene` the inline engine emits; the node's style, width/height
/// hints, events, and refs were already computed by the normal pipeline.
/// Dynamic sources stay raster `ImageNode`s — a runtime-chosen path
/// cannot be baked, and `reloadKey` has no effect on a baked scene (the
/// dev watcher reloads on `.svg` edits instead).
fn bake_svg_images(
    window: &mut IRWindow,
    module_dirs: &[PathBuf],
    project_root: Option<&Path>,
) -> anyhow::Result<()> {
    fn walk(
        node: &mut IRNode,
        module_dirs: &[PathBuf],
        project_root: Option<&Path>,
    ) -> anyhow::Result<()> {
        if node.node_type == "img" {
            bake_svg_image_node(node, module_dirs, project_root)?;
        }
        for child in &mut node.children {
            walk(child, module_dirs, project_root)?;
        }
        for child in &mut node.then_nodes {
            walk(child, module_dirs, project_root)?;
        }
        for child in &mut node.else_nodes {
            walk(child, module_dirs, project_root)?;
        }
        if let Some(template) = &mut node.item_template {
            walk(template, module_dirs, project_root)?;
        }
        Ok(())
    }
    for node in &mut window.nodes {
        walk(node, module_dirs, project_root)?;
    }
    Ok(())
}

fn bake_svg_image_node(
    node: &mut IRNode,
    module_dirs: &[PathBuf],
    project_root: Option<&Path>,
) -> anyhow::Result<()> {
    // Static literal sources only: the `src` attr (string prop) or a
    // reactive attr that captured as a plain string literal. State-bound
    // expressions capture as signal reads and never match.
    let static_src = node
        .attrs
        .get("src")
        .cloned()
        .or_else(|| node.reactive_attrs.get("src").and_then(|raw| static_class_literal(raw)));
    let Some(src) = static_src else { return Ok(()) };
    if svg_image_file_candidate(&src).is_none() {
        return Ok(());
    }
    let (scene, resolved) = load_svg_image_scene(&src, module_dirs, project_root)?;
    node.attrs.insert("src".into(), src);
    // Build-cache identity for the fingerprint: changing the .svg file
    // must regenerate C++.
    node.attrs.insert("__svg_src".into(), resolved.display().to_string());
    node.reactive_attrs.remove("src");
    node.reactive_attrs.remove("reloadKey");
    apply_svg_image_size(node, &scene);
    node.node_type = "svg".into();
    node.svg_scene = Some(Box::new(scene));
    Ok(())
}

/// Parse a referenced `.svg` file in image context. Resolution mirrors
/// local stylesheet imports: relative to a referencing module directory
/// first, then the project root, then the working directory. Every
/// failure names the SVG file; scene diagnostics also name the offending
/// element + line inside the file.
fn load_svg_image_scene(
    src: &str,
    module_dirs: &[PathBuf],
    project_root: Option<&Path>,
) -> anyhow::Result<(morph_svg::SvgScene, PathBuf)> {
    let path_part = svg_image_file_candidate(src)
        .ok_or_else(|| anyhow::anyhow!("not a .svg file source: `{src}`"))?;
    let lower = path_part.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || path_part.starts_with("//")
    {
        anyhow::bail!(
            "svg image `{src}`: remote SVG sources are not supported in `<img>`; use a local `.svg` file"
        );
    }
    let rel = Path::new(&path_part);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if rel.is_absolute() {
        candidates.push(rel.to_path_buf());
    } else {
        for dir in module_dirs {
            candidates.push(dir.join(rel));
        }
        if let Some(root) = project_root {
            candidates.push(root.join(rel));
        }
        candidates.push(rel.to_path_buf());
    }
    candidates.dedup();
    let resolved = candidates.iter().find(|c| c.is_file()).cloned().ok_or_else(|| {
        anyhow::anyhow!(
            "svg image `{src}` not found; looked in {}",
            candidates.iter().map(|c| c.display().to_string()).collect::<Vec<_>>().join(", ")
        )
    })?;
    let text = std::fs::read_to_string(&resolved).map_err(|e| {
        anyhow::anyhow!(
            "svg image `{}` (referenced by `<img src=\"{src}\">`): {e}",
            resolved.display()
        )
    })?;
    let parsed = morph_svg::parse_svg_str_as_image(&text);
    if !parsed.diagnostics.is_empty() {
        let details: Vec<String> = parsed
            .diagnostics
            .iter()
            .map(|d| {
                if d.element.is_empty() {
                    format!("line {}: {}", d.line, d.message)
                } else {
                    format!("line {}: <{}>: {}", d.line, d.element, d.message)
                }
            })
            .collect();
        anyhow::bail!("svg {} (referenced by <img>): {}", resolved.display(), details.join("; "));
    }
    Ok((parsed.scene, resolved))
}

/// Intrinsic sizing for an `<img>` whose source is a baked SVG scene,
/// mirroring `ImageNode`'s aspect derivation: unset dimensions come from
/// the document's intrinsic size; one absolute dimension derives the other
/// from the intrinsic ratio. Percentage/em dimensions are left unset —
/// the runtime `SvgNode` derives the missing side from its intrinsic size
/// after layout resolves the declared side.
fn apply_svg_image_size(node: &mut IRNode, scene: &morph_svg::SvgScene) {
    let intrinsic = scene.intrinsic_size();
    let ratio = intrinsic.filter(|[w, h]| *w > 0.0 && *h > 0.0).map(|[w, h]| w / h);
    match (node.style.width, node.style.height) {
        (None, None) => {
            let [w, h] = intrinsic.unwrap_or([300.0, 150.0]);
            node.style.width = Some(Length::Px(w));
            node.style.height = Some(Length::Px(h));
        }
        (Some(Length::Px(w)), None) => {
            let h = ratio.map_or(150.0, |r| w / r);
            node.style.height = Some(Length::Px(h));
        }
        (None, Some(Length::Px(h))) => {
            let w = ratio.map_or(300.0, |r| h * r);
            node.style.width = Some(Length::Px(w));
        }
        _ => {}
    }
}

/// Infer a C++ type for a state init literal so snippet translations get
/// operand classes and member-access style for ambient reads. Mirrors the
/// init-based inference in `morph-codegen`'s emitter.
fn infer_state_type(init: &str) -> Option<String> {
    let s = init.trim();
    if s == "true" || s == "false" {
        return Some("bool".to_string());
    }
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        return Some("std::string".to_string());
    }
    if s.starts_with('[') && s.ends_with(']') {
        return Some("JsArray".to_string());
    }
    if s.parse::<i64>().is_ok() {
        return Some("int".to_string());
    }
    if s.parse::<f64>().is_ok() {
        return Some("double".to_string());
    }
    None
}

/// Fully-qualified module initializer symbol.
fn module_init_name(ns: &str) -> String {
    if ns.is_empty() {
        "__morph_module_init".to_string()
    } else {
        format!("::{MODULE_NS_ROOT}::{ns}::__morph_module_init")
    }
}

/// Dependency initializers for one module, in import order. Every graph
/// module emits an init (even with an empty body), so calls are uniform.
fn module_dep_init_calls(graph: &morph_parser::ModuleGraph, module: &Path) -> Vec<String> {
    let Some(resolved) = graph.modules.get(module) else {
        return Vec::new();
    };
    let mut calls = Vec::new();
    for (_, target) in &resolved.module_imports {
        if target == module {
            continue;
        }
        let Ok(dep_ns) = ns_of(graph, target) else {
            continue;
        };
        let call = module_init_name(&dep_ns);
        if !calls.contains(&call) {
            calls.push(call);
        }
    }
    calls
}

fn wrap_in_ns(ns: &str, body: &str) -> String {
    if ns.is_empty() {
        body.to_string()
    } else {
        format!("namespace {MODULE_NS_ROOT} {{\nnamespace {ns} {{\n{body}\n}}\n}}")
    }
}

/// Strip `static` from hoisted variable declarations so they keep the
/// external linkage `morph/api.h`'s `extern` declarations expect. Leaves
/// `static inline` function prototypes alone.
fn strip_static_vars(cpp: &str) -> String {
    cpp.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("static ")
                && !trimmed.starts_with("static inline ")
                && !trimmed.starts_with("static constexpr ")
            {
                let indent = &line[..line.len() - trimmed.len()];
                format!("{indent}{}", &trimmed["static ".len()..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn indent_block(code: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    code.lines()
        .map(|line| if line.trim().is_empty() { String::new() } else { format!("{pad}{line}") })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Remove `static`/`static inline` linkage from a translated top-level
/// function so it gets external linkage in the app TU (mirrors Python's
/// `strip_static_function`, visible to user .cpp code).
fn strip_static_linkage(cpp: &str) -> String {
    // morpher may emit multiple top-level declarations (e.g. a forward
    // declaration followed by the definition). Strip `static`/`static inline`
    // from the start of each top-level declaration (separated by blank lines).
    // Forward-declaration-only blocks are dropped outright: each snippet
    // holds a single function whose definition follows in the same body,
    // so the prototype is redundant — and downstream string passes
    // (namespace computation, call rewriting) mistake `name();` protos
    // for zero-arg call sites.
    let mut out = String::new();
    for block in cpp.split("\n\n") {
        let mut block = block.trim().to_string();
        for prefix in ["static inline", "static"] {
            if block.starts_with(prefix)
                && block[prefix.len()..].chars().next().is_some_and(char::is_whitespace)
            {
                block = block[prefix.len()..].trim_start().to_string();
                break;
            }
        }
        // Keep prototypes that carry defaults: `morph/api.h` derives its
        // declarations from these entries, and the header must advertise
        // the default. Codegen strips the duplicate from the generated
        // application translation unit.
        if block.contains('(') && block.trim_end().ends_with(';') && block_is_prototype(&block) {
            if block.contains('=') {
                // Header needs the default (src/app.cpp strips it).
            } else {
                continue;
            }
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&block);
    }
    out
}

/// True when `block` is a declaration (no top-level `{` body). Braces that
/// belong to parameter defaults (`x = {}`) are nested inside the parameter
/// list and do not make it a definition.
fn block_is_prototype(block: &str) -> bool {
    let bytes = block.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_quoted(bytes, i);
                continue;
            }
            b'{' if depth == 0 => return false,
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    block.trim_end().ends_with(';')
}

fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// Stylesheet rules a runtime `className` string may activate on this
/// element, in source order: single-compound, non-pseudo, non-media
/// rules whose required class tokens are all present at runtime
/// (e.g. `.thumb-cyan`, `.clip.selected`) and whose tag part (if any)
/// matches. Codegen turns each into a token-presence check; this is
/// what makes fully-dynamic classes (`` `thumb ${item.thumb}` ``)
/// style the node like a browser would.
fn dynamic_class_candidates(
    tag: &str,
    css_rules: &[(String, morph_parser::CssRule)],
) -> Vec<crate::node::IRDynamicClassRule> {
    let mut out = Vec::new();
    for (selector, rule) in css_rules {
        if rule.media.is_some() || rule.properties.is_empty() {
            continue;
        }
        for alternative in selector.split(',') {
            let alternative = alternative.trim();
            if alternative.is_empty() {
                continue;
            }
            let (structural, pseudo) = match split_trailing_pseudo(alternative) {
                Some(split) => split,
                None => (alternative, None),
            };
            if pseudo.is_some() {
                continue;
            }
            let Some(steps) = split_selector_sequence(structural) else {
                continue;
            };
            if steps.len() != 1 {
                continue;
            }
            let Some(required) = compound_required_classes(tag, &steps[0].1) else {
                continue;
            };
            if required.is_empty() {
                continue;
            }
            out.push(crate::node::IRDynamicClassRule {
                required_classes: required,
                styles: rule.properties.clone(),
            });
        }
    }
    out
}

/// Class tokens a single compound selector requires, when the compound
/// is only `[tag|*]` followed by `.class` parts and the tag (if present)
/// matches `tag` (case-insensitive). Anything else (ids, attributes,
/// pseudos) yields `None` — those rules stay build-time-only.
fn compound_required_classes(tag: &str, sel: &str) -> Option<Vec<String>> {
    let sel = sel.trim();
    if sel.is_empty() || sel == "*" {
        return Some(Vec::new());
    }
    let mut classes = Vec::new();
    let mut rest = sel;
    if let Some(after) = rest.strip_prefix('*') {
        rest = after;
    } else if !rest.starts_with('.') {
        // Leading tag name up to the first class/id/attr marker.
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .unwrap_or(rest.len());
        if end == 0 || !rest[..end].eq_ignore_ascii_case(tag) {
            return None;
        }
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        let after_dot = rest.strip_prefix('.')?;
        let end = after_dot
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .unwrap_or(after_dot.len());
        if end == 0 {
            return None;
        }
        classes.push(after_dot[..end].to_string());
        rest = &after_dot[end..];
    }
    Some(classes)
}

/// Analyze a dynamic `className` template/expression for ternary branches
/// with string-literal arms (`... ${cond ? "a" : "b"}`). Each branch's
/// classes resolve to CSS declarations at build time (Tailwind + matching
/// stylesheet rules, pseudo rules skipped), and the condition becomes a
/// translated C++ bool expression. Mirrors Python's
/// `_analyze_class_template` / `_analyze_class_expression`.
/// Returns the conditional effects; best-effort (unparseable input yields none).
fn analyze_dynamic_class(
    source: &str,
    tag: &str,
    css_rules: &[(String, morph_parser::CssRule)],
    tailwind: &TailwindResolver,
    ambient_vars: &HashMap<String, String>,
    ambient_types: &HashMap<String, String>,
    type_mode: morpher::TypeMode,
    namespace_aliases: &HashMap<String, String>,
    env: &HashMap<String, String>,
    extra_headers: &mut Vec<String>,
) -> Vec<crate::node::IRConditionalClassEffect> {
    let mut effects = Vec::new();
    let allocator = Allocator::default();
    let source_type = SourceType::from_path("snippet.ts").unwrap_or_default().with_typescript(true);
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.panicked || !parsed.diagnostics.is_empty() {
        return effects;
    }
    let first = parsed.program.body.first();
    let expr = match first {
        Some(Statement::ExpressionStatement(stmt)) => &stmt.expression,
        _ => return effects,
    };
    // Collect top-level ternary expressions: the template's ${...} parts
    // plus a bare ternary expression. For template parts, carry the
    // surrounding static text: resolving the arm alone ("on" / "") would
    // match no rule, while the full branch string ("chip on" / "chip ")
    // resolves to the real declarations.
    let mut ternaries: Vec<(&ConditionalExpression, String, String)> = Vec::new();
    match expr {
        Expression::TemplateLiteral(tpl) => {
            for (i, part) in tpl.expressions.iter().enumerate() {
                if let Expression::ConditionalExpression(cond) = part {
                    let quasi_text = |q: &TemplateElement| {
                        q.value
                            .cooked
                            .as_ref()
                            .map(|c| c.as_str().to_string())
                            .unwrap_or_else(|| q.value.raw.as_str().to_string())
                    };
                    let prefix: String = tpl.quasis.iter().take(i + 1).map(quasi_text).collect();
                    let suffix: String = tpl.quasis.iter().skip(i + 1).map(quasi_text).collect();
                    ternaries.push((cond, prefix, suffix));
                }
            }
        }
        Expression::ConditionalExpression(cond) => {
            ternaries.push((cond, String::new(), String::new()))
        }
        _ => {}
    }
    for (ternary, prefix, suffix) in ternaries {
        let on_str = format!("{prefix}{}{suffix}", string_branch(&ternary.consequent));
        let off_str = format!("{prefix}{}{suffix}", string_branch(&ternary.alternate));
        let on_styles = resolve_branch_classes(&on_str, tag, css_rules, tailwind);
        let off_styles = resolve_branch_classes(&off_str, tag, css_rules, tailwind);
        if on_styles.is_empty() && off_styles.is_empty() {
            continue;
        }
        let cond_src =
            &source[ternary.test.span().start as usize..ternary.test.span().end as usize];
        let mut options = morpher::TranslateOptions::default();
        options.type_mode = type_mode;
        options.state_vars = ambient_vars.clone();
        options.state_types = ambient_types.clone();
        options.namespace_aliases = namespace_aliases.clone();
        options.env = env.clone();
        let cond_cpp = morpher::translate_snippet(cond_src, "snippet.ts", options)
            .ok()
            .map(|out| {
                extra_headers.extend(include_lines(&out.includes));
                out.body.trim().trim_end_matches(';').trim().to_string()
            })
            .unwrap_or_default();
        if cond_cpp.is_empty() {
            continue;
        }
        effects.push(crate::node::IRConditionalClassEffect {
            condition: cond_cpp,
            on_styles,
            off_styles,
        });
    }
    effects
}

/// The class string of a ternary branch when it is a plain string literal.
fn string_branch(expr: &Expression) -> String {
    match expr {
        Expression::StringLiteral(lit) => lit.value.to_string(),
        _ => String::new(),
    }
}

/// Resolve a branch's class tokens to CSS declarations: Tailwind first,
/// then matching non-pseudo stylesheet rules (later winners overwrite).
fn resolve_branch_classes(
    class_str: &str,
    tag: &str,
    css_rules: &[(String, morph_parser::CssRule)],
    tailwind: &TailwindResolver,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let tokens: Vec<String> = class_str
        .split_whitespace()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    for token in &tokens {
        for (prop, val) in tailwind.resolve(token) {
            out.insert(prop, val);
        }
    }
    for (selector, rule) in css_rules {
        if selector.contains(":hover") || selector.contains(":active") {
            continue;
        }
        if match_selector_detailed(tag, &tokens, None, &[], selector).is_some() {
            for (prop, val) in &rule.properties {
                out.insert(prop.clone(), val.clone());
            }
        }
    }
    out
}

/// Collect bare `#include` specs (`<string>`, `"x.h"`) from a snippet's
/// split-off header block. The app template adds the `#include` keyword
/// itself, mirroring Python's translator `_needed` set.
fn include_lines(header: &str) -> Vec<String> {
    header
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("#include"))
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}
/// Split a leading/trailing `:hover` / `:active` pseudo-class off a simple or
/// compound selector. Only the *last* component's pseudo applies to the element
/// itself; earlier-ancestor pseudos are not handled by this builder.
fn split_trailing_pseudo(sel: &str) -> Option<(&str, Option<PseudoKind>)> {
    let mut pseudo: Option<PseudoKind> = None;
    let mut s = sel;
    loop {
        let t = s.trim_end();
        if let Some(rest) = t.strip_suffix(":hover") {
            pseudo = Some(PseudoKind::Hover);
            s = rest;
        } else if let Some(rest) = t.strip_suffix(":active") {
            pseudo = Some(PseudoKind::Active);
            s = rest;
        } else {
            break;
        }
    }
    Some((s.trim_end(), pseudo))
}

/// One `[...]` requirement: `name`, `name=value`, `name~=value`,
/// `name|=value`, `name^=value`, `name$=value`, `name*=value` (quoted or
/// bare value). Names match case-insensitively, values exactly.
fn attr_requirement_matches(content: &str, attrs: Option<&HashMap<String, String>>) -> bool {
    let Some(attrs) = attrs else { return false };
    let content = content.trim();
    let (name, op, value) = {
        let mut split_at: Option<(usize, &str)> = None;
        for op in ["~=", "|=", "^=", "$=", "*=", "="] {
            if let Some(pos) = content.find(op) {
                split_at = Some((pos, op));
                break;
            }
        }
        match split_at {
            Some((pos, op)) => {
                let v = content[pos + op.len()..].trim();
                let v = v
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(v);
                (content[..pos].trim().to_lowercase(), Some(op), v.to_string())
            }
            None => (content.to_lowercase(), None, String::new()),
        }
    };
    if name.is_empty() {
        return false;
    }
    let Some(actual) = attrs.get(&name).or_else(|| {
        // Keys built from JSX props keep source casing for a few
        // camelCase names; fall back to a case-folded scan.
        attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(&name)).map(|(_, v)| v)
    }) else {
        return false;
    };
    match op {
        None => true,
        Some("=") => actual == &value,
        Some("~=") => actual.split_whitespace().any(|t| t == value),
        Some("|=") => actual == &value || actual.starts_with(&format!("{value}-")),
        Some("^=") => !value.is_empty() && actual.starts_with(&value),
        Some("$=") => !value.is_empty() && actual.ends_with(&value),
        Some("*=") => !value.is_empty() && actual.contains(&value),
        Some(_) => false,
    }
}

/// True when `sel` carries a pseudo-class colon outside any `[...]`.
fn has_top_level_colon(sel: &str) -> bool {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for ch in sel.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' if depth > 0 => quote = Some(ch),
                '[' => depth += 1,
                ']' => depth -= 1,
                ':' if depth == 0 => return true,
                _ => {}
            },
        }
    }
    false
}

/// Match a single (possibly compound, pseudo-stripped) selector against the
/// element. No combinators/descendant selectors are supported here.
/// `attrs` carries the element's own attributes for `[name=value]`
/// requirements; `None` (ancestor compounds) makes any attribute
/// requirement fail, matching the old "unsupported" behavior there.
fn match_selector_compound(
    tag: &str,
    classes: &[String],
    id: Option<&str>,
    attrs: Option<&HashMap<String, String>>,
    sel: &str,
) -> bool {
    let sel = sel.trim();
    if sel.is_empty() {
        return false;
    }
    if sel == "*" {
        return true;
    }

    let mut matched_tag = false;
    let mut tag_found = false;
    let mut required_classes: Vec<&str> = Vec::new();
    let mut has_id = false;
    let mut id_ok = true;

    let bytes = sel.as_bytes();
    let mut i = 0;
    let mut buf = String::new();

    while i < bytes.len() {
        let ch = sel[i..].chars().next().unwrap();
        match ch {
            '.' => {
                flush_tag(&mut buf, &mut tag_found, &mut matched_tag, tag);
                i += 1;
                let start = i;
                while i < bytes.len() && !" .#:[]>~+*".contains(sel[i..].chars().next().unwrap()) {
                    i += sel[i..].chars().next().unwrap().len_utf8();
                }
                if i > start {
                    required_classes.push(&sel[start..i]);
                }
            }
            '#' => {
                flush_tag(&mut buf, &mut tag_found, &mut matched_tag, tag);
                i += 1;
                let start = i;
                while i < bytes.len() && !" .#:[]>~+*".contains(sel[i..].chars().next().unwrap()) {
                    i += sel[i..].chars().next().unwrap().len_utf8();
                }
                has_id = true;
                if id.is_some_and(|v| v == &sel[start..i]) {
                    // id matches
                } else {
                    id_ok = false;
                }
            }
            '[' => {
                flush_tag(&mut buf, &mut tag_found, &mut matched_tag, tag);
                // Find the closing bracket, ignoring `]` inside quotes.
                let mut j = i + 1;
                let mut q: Option<char> = None;
                while j < bytes.len() {
                    let c = sel[j..].chars().next().unwrap();
                    match q {
                        Some(qc) if c == qc => q = None,
                        Some(_) => {}
                        None if c == '"' || c == '\'' => q = Some(c),
                        None if c == ']' => break,
                        None => {}
                    }
                    j += c.len_utf8();
                }
                if j >= bytes.len() || !attr_requirement_matches(&sel[i + 1..j], attrs) {
                    return false;
                }
                i = j + 1;
            }
            ':' | '>' | '~' | '+' | ' ' => {
                // Unsupported pseudo/descendant — remaining structural
                // tail is not a valid element matcher for this builder.
                break;
            }
            _ => {
                buf.push(ch);
                i += 1;
            }
        }
    }
    // Trailing tag text after the last class/id token.
    flush_tag(&mut buf, &mut tag_found, &mut matched_tag, tag);

    if has_id && !id_ok {
        return false;
    }
    if tag_found && !matched_tag {
        return false;
    }
    for c in required_classes {
        if !classes.iter().any(|cl| cl.as_str() == c) {
            return false;
        }
    }
    true
}

/// True for external link targets: any URI scheme (`https:`, `http:`,
/// `mailto:`, …). Everything else is an internal route id.
fn is_external_href(href: &str) -> bool {
    if href.contains("://") {
        return true;
    }
    href.find(':').is_some_and(|i| {
        href[..i].chars().enumerate().all(|(n, c)| {
            c.is_ascii_alphabetic() || (n > 0 && (c.is_ascii_digit() || "+.-".contains(c)))
        })
    })
}

/// Map a JSX event prop to its trigger name. Anything unlisted is not
/// an event the runtime wires, so it falls through to attribute handling.
fn event_trigger(prop: &str) -> Option<&'static str> {
    match prop {
        "onClick" => Some("click"),
        "onDoubleClick" => Some("dblclick"),
        "onInput" => Some("input"),
        "onChange" => Some("change"),
        "onFocus" => Some("focus"),
        "onBlur" => Some("blur"),
        "onKeyUp" => Some("keyup"),
        "onKeyDown" => Some("keydown"),
        "onMouseEnter" => Some("mouseenter"),
        "onMouseLeave" => Some("mouseleave"),
        "onMouseDown" => Some("mousedown"),
        "onMouseUp" => Some("mouseup"),
        "onMouseMove" => Some("mousemove"),
        "onWheel" => Some("scroll"),
        "onScroll" => Some("scroll"),
        "onContextMenu" => Some("contextmenu"),
        "onPointerDown" => Some("pointerdown"),
        "onPointerMove" => Some("pointermove"),
        "onPointerUp" => Some("pointerup"),
        _ => None,
    }
}

/// Class list and id of an element, shared by matching and ancestry.
/// Strip balanced outer parentheses from a trimmed expression literal.
fn strip_outer_parens(mut t: &str) -> &str {
    t = t.trim().trim_end_matches(';').trim();
    loop {
        let b = t.as_bytes();
        if b.len() < 2 || b[0] != b'(' || b[b.len() - 1] != b')' {
            break;
        }
        // Only strip when the opening paren closes at the very end.
        let mut depth = 0i32;
        let mut in_q: Option<u8> = None;
        let mut closes_early = false;
        let mut i = 0usize;
        while i < b.len() {
            let c = b[i];
            if let Some(q) = in_q {
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == q {
                    in_q = None;
                }
            } else if c == b'"' || c == b'\'' || c == b'`' {
                in_q = Some(c);
            } else if c == b'(' {
                depth += 1;
            } else if c == b')' {
                depth -= 1;
                if depth == 0 && i + 1 != b.len() {
                    closes_early = true;
                    break;
                }
            }
            i += 1;
        }
        if closes_early || depth != 0 {
            break;
        }
        t = t[1..t.len() - 1].trim();
    }
    t
}

/// Resolve a class expression to a static literal when possible: prop refs
/// become bare identifiers that resolve through `frame.vars` (which hold
/// the call-site prop expressions), so `className={props.className}` with
/// `className="spin-slow"` at the use-site is static for CSS matching.
fn resolve_static_class_source(src: &str, frame: &InstanceFrame) -> Option<String> {
    let sub = subst_props_refs(src, frame);
    let renamed = rename_symbols(&sub, &frame.renames, frame);
    let mut candidate = strip_outer_parens(&renamed).to_string();
    for _ in 0..4 {
        if let Some(lit) = static_class_literal(&candidate) {
            return Some(lit);
        }
        // Template literal with interpolations: the literal segments
        // outside `${...}` are present in every evaluation, so they
        // resolve as static classes (e.g. `` `media-thumb ${x}` ``
        // always carries `media-thumb`). Dynamic segments still
        // resolve nothing at build time — there is no runtime
        // selector matching — but the static base must not be lost
        // with them.
        if let Some(prefix) = static_template_text(&candidate) {
            if !prefix.trim().is_empty() {
                return Some(prefix);
            }
        }
        let t = strip_outer_parens(&candidate);
        let is_ident = t.chars().next().is_some_and(is_ident_start)
            && t.char_indices().all(|(i, _)| is_ident_char_at(t, i));
        if !is_ident {
            return None;
        }
        let bound = frame.vars.get(t)?;
        let trimmed = strip_outer_parens(bound).to_string();
        if trimmed == candidate || trimmed == t {
            return None;
        }
        candidate = trimmed;
    }
    static_class_literal(&candidate)
}

/// Extract the text of a static class expression after prop substitution:
/// `("spin-slow")`, `'a b'`, or a backtick template with no interpolation.
/// Returns `None` for dynamic expressions (state, ternaries, concatenation).
fn static_class_literal(src: &str) -> Option<String> {
    let t = strip_outer_parens(src);
    let b = t.as_bytes();
    let quote = *b.first()?;
    if !matches!(quote, b'"' | b'\'' | b'`') || b.len() < 2 || b[b.len() - 1] != quote {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            }
        } else if c as u32 == quote as u32 {
            // An unescaped quote in the middle means concatenation or
            // multiple expressions, not a single static literal.
            return None;
        } else if quote == b'`' && c == '$' && chars.clone().next() == Some('{') {
            return None;
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Literal segments of a backtick template outside `${...}` — the
/// classes present in every evaluation. Returns `None` when `src` is
/// not a backtick template. Escapes in literal segments are unescaped
/// like `static_class_literal`; interpolation bodies are skipped with
/// brace balancing (quotes inside are not tracked — class templates
/// never contain braces in strings).
fn static_template_text(src: &str) -> Option<String> {
    let t = strip_outer_parens(src);
    let b = t.as_bytes();
    if b.len() < 2 || b[0] != b'`' || b[b.len() - 1] != b'`' {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                let len = inner[i..].chars().next().map_or(1, |c| c.len_utf8());
                i += len;
                if i >= bytes.len() {
                    break;
                }
                let c = inner[i..].chars().next()?;
                match c {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    other => out.push(other),
                }
                i += c.len_utf8();
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                // Skip the interpolation (balanced braces).
                let mut depth = 0usize;
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            i += 1;
                            if depth == 0 {
                                break;
                            }
                            continue;
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => {
                let len = inner[i..].chars().next().map_or(1, |c| c.len_utf8());
                out.push_str(&inner[i..i + len]);
                i += len;
            }
        }
    }
    Some(out)
}

fn element_classes_id(
    props: &HashMap<String, morph_parser::JsxPropValue>,
) -> (Vec<String>, Option<String>) {
    let classes = match props.get("className").or_else(|| props.get("class")) {
        Some(morph_parser::JsxPropValue::String(c)) => {
            c.split_whitespace().map(std::string::ToString::to_string).collect()
        }
        _ => Vec::new(),
    };
    let id = props.get("id").and_then(|v| match v {
        morph_parser::JsxPropValue::String(s) => Some(s.clone()),
        _ => None,
    });
    (classes, id)
}

/// Flush a buffered bare tag token (e.g. `button` in `button.btn.ghost`).
fn flush_tag(buf: &mut String, tag_found: &mut bool, matched_tag: &mut bool, tag: &str) {
    let s = buf.trim();
    if !s.is_empty() && s != "*" {
        *tag_found = true;
        if s == tag {
            *matched_tag = true;
        }
    }
    buf.clear();
}

/// One ancestor step for descendant-selector matching.
#[derive(Clone, Default)]
struct AncestorHint {
    tag: String,
    classes: Vec<String>,
    id: Option<String>,
}

/// Selector specificity as (ids, classes, tags): higher wins regardless
/// of source order, matching browser cascade. Pseudo-classes count as
/// classes. `!important` is not tracked (the parser merges it away), and
/// sibling combinators are unsupported (see below).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
struct Specificity(u32, u32, u32);

/// Count specificity of one comma-free alternative: `#` per id, `.` and
/// `:` runs per class/pseudo-class, bare leading words per tag.
fn selector_specificity(alternative: &str) -> Specificity {
    let mut ids = 0;
    let mut classes = 0;
    let mut tags = 0;
    let mut word_start = true;
    let mut chars = alternative.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '#' => {
                ids += 1;
                word_start = false;
            }
            '.' => {
                classes += 1;
                word_start = false;
            }
            ':' => {
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                classes += 1;
                word_start = false;
            }
            '[' => {
                classes += 1;
                word_start = false;
            }
            ' ' | '>' | '+' | '~' | ',' | '*' => {
                word_start = true;
            }
            _ => {
                if word_start && ch.is_alphabetic() {
                    tags += 1;
                }
                word_start = false;
            }
        }
    }
    Specificity(ids, classes, tags)
}

/// How one compound attaches to the previous one. Sibling combinators
/// (`+`, `~`) have no meaning in a flat single-node walk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

/// Split `div > p` into per-compound steps with their combinators.
/// `None` for sibling combinators and attribute selectors: ignoring the
/// rule beats applying it to the wrong element.
fn split_selector_sequence(selector: &str) -> Option<Vec<(Option<Combinator>, String)>> {
    let mut steps: Vec<(Option<Combinator>, String)> = Vec::new();
    let mut current = String::new();
    let mut pending = None;
    // Attribute selectors `[...]` ride along verbatim: combinators and
    // whitespace inside brackets (or their quoted values) never split.
    let mut bracket_depth = 0i32;
    let mut quote: Option<char> = None;
    for ch in selector.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' if bracket_depth > 0 => {
                quote = Some(ch);
                current.push(ch);
            }
            '[' => {
                bracket_depth += 1;
                current.push(ch);
            }
            ']' => {
                bracket_depth -= 1;
                current.push(ch);
            }
            ' ' | '\t' if bracket_depth == 0 => {
                if !current.trim().is_empty() {
                    steps.push((pending.take(), current.trim().to_string()));
                    current = String::new();
                }
                if pending.is_none() {
                    pending = Some(Combinator::Descendant);
                }
            }
            '>' if bracket_depth == 0 => {
                if !current.trim().is_empty() {
                    steps.push((pending.take(), current.trim().to_string()));
                    current = String::new();
                }
                pending = Some(Combinator::Child);
            }
            '+' | '~' if bracket_depth == 0 => {
                return None;
            }
            _ => {
                current.push(ch);
            }
        }
    }
    if !current.trim().is_empty() {
        steps.push((pending.take(), current.trim().to_string()));
    }
    if steps.is_empty() {
        return None;
    }
    Some(steps)
}

/// Match full steps right-to-left: the last compound hits the element,
/// the rest walk the ancestor chain (`ancestors[0]` is the parent).
fn match_sequence(
    tag: &str,
    classes: &[String],
    id: Option<&str>,
    attrs: Option<&HashMap<String, String>>,
    ancestors: &[AncestorHint],
    steps: &[(Option<Combinator>, String)],
) -> bool {
    let Some((_, last)) = steps.last() else {
        return false;
    };
    if !match_selector_compound(tag, classes, id, attrs, last) {
        return false;
    }
    let mut ancestor_at = 0;
    for index in (1..steps.len()).rev() {
        let compound = &steps[index - 1].1;
        match steps[index].0 {
            None | Some(Combinator::Child) => {
                let Some(ancestor) = ancestors.get(ancestor_at) else {
                    return false;
                };
                if !match_selector_compound(
                    &ancestor.tag,
                    &ancestor.classes,
                    ancestor.id.as_deref(),
                    None,
                    compound,
                ) {
                    return false;
                }
                ancestor_at += 1;
            }
            Some(Combinator::Descendant) => {
                let mut found = false;
                while let Some(ancestor) = ancestors.get(ancestor_at) {
                    ancestor_at += 1;
                    if match_selector_compound(
                        &ancestor.tag,
                        &ancestor.classes,
                        ancestor.id.as_deref(),
                        None,
                        compound,
                    ) {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return false;
                }
            }
        }
    }
    true
}

/// Match with specificity of the winning alternative. Unknown pseudos
/// never match; attribute selectors match against `attrs` (the element's
/// own attributes). Among matching alternatives the most specific one
/// counts, not the first.
fn match_selector_detailed_with_attrs(
    tag: &str,
    classes: &[String],
    id: Option<&str>,
    attrs: Option<&HashMap<String, String>>,
    ancestors: &[AncestorHint],
    selector: &str,
) -> Option<(PseudoKind, Specificity)> {
    let mut best: Option<(PseudoKind, Specificity)> = None;
    for alternative in selector.trim().split(',') {
        let alternative = alternative.trim();
        if alternative.is_empty() {
            continue;
        }
        let (structural, pseudo) = match split_trailing_pseudo(alternative) {
            Some(split) => split,
            None => (alternative, None),
        };
        if has_top_level_colon(structural) {
            continue;
        }
        let Some(steps) = split_selector_sequence(structural) else {
            continue;
        };
        if match_sequence(tag, classes, id, attrs, ancestors, &steps) {
            let specificity = selector_specificity(alternative);
            let better = best.map_or(true, |(_, held)| specificity > held);
            if better {
                best = Some((pseudo.unwrap_or(PseudoKind::Base), specificity));
            }
        }
    }
    best
}

fn match_selector_detailed(
    tag: &str,
    classes: &[String],
    id: Option<&str>,
    ancestors: &[AncestorHint],
    selector: &str,
) -> Option<(PseudoKind, Specificity)> {
    match_selector_detailed_with_attrs(tag, classes, id, None, ancestors, selector)
}

/// Attribute map for selector matching from an element's JSX props:
/// string/bool props by (lowercased) name, with React's `className`/
/// `htmlFor` spelled as HTML `class`/`for`. Dynamic expressions have no
/// build-time value and never match.
fn element_attr_map(props: &HashMap<String, morph_parser::JsxPropValue>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (k, v) in props {
        let value = match v {
            morph_parser::JsxPropValue::String(s) => s.clone(),
            morph_parser::JsxPropValue::Bool => "true".to_string(),
            _ => continue,
        };
        let name = match k.as_str() {
            "className" => "class".to_string(),
            "htmlFor" => "for".to_string(),
            _ => k.to_lowercase(),
        };
        out.insert(name, value);
    }
    out
}

/// Apply a CSS property to a style, returning the IR field name that was set
/// (used for `@keyframes` declared-field tracking), or None if unsupported.
/// Substitute CSS custom properties (`var(--name)` /
/// `var(--name, fallback)`) in one declaration value. Substitution
/// repeats so values referencing other variables resolve transitively,
/// with a round cap against cycles. Returns `None` when a reference has
/// no definition and no fallback — the declaration is invalid at
/// computed-value time and is dropped by the caller, like a browser.
/// `var(` inside quoted strings is left untouched.
fn substitute_css_vars(value: &str, vars: &HashMap<String, String>) -> Option<String> {
    fn find_var_call(s: &str) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut i = 0;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(q) => {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                }
                None => {
                    if b == b'"' || b == b'\'' {
                        quote = Some(b);
                    } else if s[i..].starts_with("var(")
                        && (i == 0
                            || !(bytes[i - 1].is_ascii_alphanumeric()
                                || bytes[i - 1] == b'_'
                                || bytes[i - 1] == b'-'))
                    {
                        return Some(i);
                    }
                }
            }
            i += 1;
        }
        None
    }
    fn matching_close(s: &str, open: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut depth = 0usize;
        let mut quote: Option<u8> = None;
        let mut i = open;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(q) => {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                }
                None => match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => {}
                },
            }
            i += 1;
        }
        None
    }
    fn top_level_comma(s: &str) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut depth = 0i32;
        let mut quote: Option<u8> = None;
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match quote {
                Some(q) => {
                    if b == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                }
                None => match b {
                    b'"' | b'\'' => quote = Some(b),
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b',' if depth == 0 => return Some(i),
                    _ => {}
                },
            }
            i += 1;
        }
        None
    }
    let mut s = value.to_string();
    for _ in 0..16 {
        let Some(start) = find_var_call(&s) else {
            return Some(s);
        };
        let Some(close) = matching_close(&s, start + 3) else {
            return None;
        };
        let inner = &s[start + 4..close];
        let (name, fallback) = match top_level_comma(inner) {
            Some(idx) => (inner[..idx].trim(), Some(inner[idx + 1..].trim().to_string())),
            None => (inner.trim(), None),
        };
        let replacement = match vars.get(name) {
            Some(v) => v.clone(),
            None => fallback?,
        };
        let mut next = String::with_capacity(s.len());
        next.push_str(&s[..start]);
        next.push_str(&replacement);
        next.push_str(&s[close + 1..]);
        s = next;
    }
    None
}

/// Harvest `:root` custom properties and substitute `var()` references
/// in every declaration (rules + keyframes), returning rewritten
/// copies. `:root` custom properties are the document-wide inherited
/// set; per-element custom-property scoping is not modeled (a scoped
/// `--x` on a component class would need the full cascade). Later
/// `:root` declarations win, matching cascade order.
fn resolve_css_vars(
    css_rules: &[(String, morph_parser::CssRule)],
    css_keyframes: &HashMap<String, Vec<morph_parser::CssKeyframe>>,
) -> (
    Vec<(String, morph_parser::CssRule)>,
    HashMap<String, Vec<morph_parser::CssKeyframe>>,
) {
    let mut vars: HashMap<String, String> = HashMap::new();
    for (selector, rule) in css_rules {
        if !selector.split(',').any(|p| p.trim() == ":root") {
            continue;
        }
        for (prop, value) in &rule.properties {
            if prop.starts_with("--") {
                vars.insert(prop.clone(), value.clone());
            }
        }
    }
    if vars.is_empty()
        && !css_rules.iter().any(|(_, r)| {
            r.properties.iter().any(|(_, v)| v.contains("var("))
        })
    {
        return (css_rules.to_vec(), css_keyframes.clone());
    }
    let rules: Vec<(String, morph_parser::CssRule)> = css_rules
        .iter()
        .map(|(selector, rule)| {
            let properties: Vec<(String, String)> = rule
                .properties
                .iter()
                .filter_map(|(k, v)| {
                    substitute_css_vars(v, &vars).map(|value| (k.clone(), value))
                })
                .collect();
            (
                selector.clone(),
                morph_parser::CssRule {
                    selector: rule.selector.clone(),
                    properties,
                    media: rule.media.clone(),
                },
            )
        })
        .collect();
    let keyframes: HashMap<String, Vec<morph_parser::CssKeyframe>> = css_keyframes
        .iter()
        .map(|(name, frames)| {
            (
                name.clone(),
                frames
                    .iter()
                    .map(|kf| morph_parser::CssKeyframe {
                        offset: kf.offset,
                        properties: kf
                            .properties
                            .iter()
                            .filter_map(|(k, v)| {
                                substitute_css_vars(v, &vars)
                                    .map(|value| (k.clone(), value))
                            })
                            .collect(),
                    })
                    .collect(),
            )
        })
        .collect();
    (rules, keyframes)
}

fn apply_css_prop(style: &mut IRStyle, prop: &str, val: &str) -> Option<&'static str> {
    if !css_registry::is_known_property(prop) {
        return None;
    }
    match prop {
        "background-color" => {
            if let Some(c) = parse_color(val) {
                style.bg_color = c;
                style.bg_gradient = None;
                Some("bg_color")
            } else {
                None
            }
        }
        "background" | "background-image" => {
            if val.contains("gradient(") {
                if let Some(g) = crate::gradient::parse_gradient(val) {
                    style.bg_color = g.fallback_color();
                    style.bg_gradient = Some(g);
                    Some("bg_gradient")
                } else {
                    None
                }
            } else if let Some(c) = parse_color(val) {
                style.bg_color = c;
                style.bg_gradient = None;
                Some("bg_color")
            } else {
                None
            }
        }
        "accent-color" => {
            // `auto` (the initial value) clears back to the platform accent.
            if val.trim().eq_ignore_ascii_case("auto") {
                style.accent_color = None;
                Some("accent_color")
            } else if let Some(c) = parse_color(val) {
                style.accent_color = Some(c);
                Some("accent_color")
            } else {
                None
            }
        }
        "color" => {
            // `inherit` restores the initial sentinel. Codegen treats a
            // default-colored non-text node as an inheritance hop, which is
            // how form controls opt out of their UA `#010101` color.
            if val.trim().eq_ignore_ascii_case("inherit") {
                style.color = [0.0, 0.0, 0.0, 1.0];
                Some("color")
            } else if let Some(c) = parse_color(val) {
                style.color = c;
                Some("color")
            } else {
                None
            }
        }
        "width" => {
            if let Some(v) = parse_length(val) {
                style.width = Some(v);
                Some("width")
            } else {
                None
            }
        }
        "height" => {
            if let Some(v) = parse_length(val) {
                style.height = Some(v);
                Some("height")
            } else {
                None
            }
        }
        "min-width" => {
            if let Some(v) = parse_length(val) {
                style.min_width = Some(v);
                Some("min_width")
            } else {
                None
            }
        }
        "max-width" => {
            if let Some(v) = parse_length(val) {
                style.max_width = Some(v);
                Some("max_width")
            } else {
                None
            }
        }
        "min-height" => {
            if let Some(v) = parse_length(val) {
                style.min_height = Some(v);
                Some("min_height")
            } else {
                None
            }
        }
        "max-height" => {
            if let Some(v) = parse_length(val) {
                style.max_height = Some(v);
                Some("max_height")
            } else {
                None
            }
        }
        "padding" => {
            if let Some(v) = parse_box_sides(val) {
                style.padding = v;
                Some("padding")
            } else {
                None
            }
        }
        "margin" => {
            if let Some((v, auto_flags)) = parse_margin_sides(val) {
                style.margin = v;
                style.margin_auto = auto_flags;
                Some("margin")
            } else {
                None
            }
        }
        "border-radius" => {
            if let Some(v) = parse_border_radius(val) {
                style.border_radius = v[0];
                style.border_top_left_radius = Some(v[0]);
                style.border_top_right_radius = Some(v[1]);
                style.border_bottom_right_radius = Some(v[2]);
                style.border_bottom_left_radius = Some(v[3]);
                Some("border_radius")
            } else {
                None
            }
        }
        "border-top-left-radius" => {
            if let Some(v) = parse_length(val) {
                style.border_top_left_radius = Some(v);
                Some("border_top_left_radius")
            } else {
                None
            }
        }
        "border-top-right-radius" => {
            if let Some(v) = parse_length(val) {
                style.border_top_right_radius = Some(v);
                Some("border_top_right_radius")
            } else {
                None
            }
        }
        "border-bottom-right-radius" => {
            if let Some(v) = parse_length(val) {
                style.border_bottom_right_radius = Some(v);
                Some("border_bottom_right_radius")
            } else {
                None
            }
        }
        "border-bottom-left-radius" => {
            if let Some(v) = parse_length(val) {
                style.border_bottom_left_radius = Some(v);
                Some("border_bottom_left_radius")
            } else {
                None
            }
        }
        "font-size" => {
            if let Some(v) = parse_length(val) {
                style.font_size = v;
                Some("font_size")
            } else {
                None
            }
        }
        "font-weight" => {
            style.font_weight = val.to_string();
            Some("font_weight")
        }
        "text-align" => {
            style.text_align = val.to_string();
            Some("text_align")
        }
        "letter-spacing" => {
            if val.trim().eq_ignore_ascii_case("normal") {
                style.letter_spacing = Some(Length::Px(0.0));
                Some("letter_spacing")
            } else if let Some(v) = parse_length_no_pct(val) {
                style.letter_spacing = Some(v);
                Some("letter_spacing")
            } else {
                None
            }
        }
        "display" => {
            style.display = val.to_string();
            Some("display")
        }
        "flex-direction" => {
            style.flex_dir = val.to_string();
            Some("flex_dir")
        }
        "gap" => {
            // `gap: <row> <column>` is valid for both grid and flex. Grid
            // keeps the two axes in their longhand fields so it can apply
            // different row/column values; the legacy single `gap` field
            // remains the one-value / fallback path. A two-value shorthand
            // therefore does not populate the single field.
            let parts: Vec<&str> = val.split_whitespace().collect();
            match parts.as_slice() {
                [one] => {
                    if let Some(v) = parse_length(one) {
                        style.gap = v;
                        Some("gap")
                    } else {
                        None
                    }
                }
                [row, column] => {
                    let (Some(row), Some(column)) = (parse_length(row), parse_length(column))
                    else {
                        return None;
                    };
                    style.row_gap = Some(row);
                    style.column_gap = Some(column);
                    Some("gap")
                }
                _ => None,
            }
        }
        "position" => {
            style.position = val.to_string();
            Some("position")
        }
        "left" => {
            style.left = parse_length(val);
            if style.left.is_some() {
                Some("left")
            } else {
                None
            }
        }
        "right" => {
            style.right = parse_length(val);
            if style.right.is_some() {
                Some("right")
            } else {
                None
            }
        }
        "top" => {
            style.top = parse_length(val);
            if style.top.is_some() {
                Some("top")
            } else {
                None
            }
        }
        "bottom" => {
            style.bottom = parse_length(val);
            if style.bottom.is_some() {
                Some("bottom")
            } else {
                None
            }
        }
        "justify-content" => {
            style.justify_content = val.to_string();
            Some("justify_content")
        }
        "align-items" => {
            style.align_items = val.to_string();
            Some("align_items")
        }
        "align-self" => {
            style.align_self = val.to_string();
            Some("align_self")
        }
        "flex-wrap" => {
            style.flex_wrap = val.to_string();
            Some("flex_wrap")
        }
        "flex-grow" => {
            if let Ok(v) = val.trim().parse::<f32>() {
                style.flex_grow = v;
                Some("flex_grow")
            } else {
                None
            }
        }
        "flex-shrink" => {
            if let Ok(v) = val.trim().parse::<f32>() {
                style.flex_shrink = v;
                Some("flex_shrink")
            } else {
                None
            }
        }
        "flex-basis" => {
            let v = val.trim();
            style.flex_basis = if v == "auto" {
                "auto".to_string()
            } else if let Some(len) = parse_length(v) {
                len.to_css()
            } else {
                v.to_string()
            };
            Some("flex_basis")
        }
        "flex" => {
            parse_flex_shorthand(&mut *style, val);
            Some("flex")
        }
        "border" => {
            parse_border_shorthand(&mut *style, val);
            Some("border")
        }
        "border-top" => {
            parse_border_side_shorthand(&mut *style, 0, val);
            Some("border_top_width")
        }
        "border-right" => {
            parse_border_side_shorthand(&mut *style, 1, val);
            Some("border_right_width")
        }
        "border-bottom" => {
            parse_border_side_shorthand(&mut *style, 2, val);
            Some("border_bottom_width")
        }
        "border-left" => {
            parse_border_side_shorthand(&mut *style, 3, val);
            Some("border_left_width")
        }
        "margin-top" => {
            if val.trim().eq_ignore_ascii_case("auto") {
                style.margin[0] = Length::Px(0.0);
                style.margin_auto[0] = true;
                Some("margin")
            } else if let Some(v) = parse_length(val) {
                style.margin[0] = v;
                style.margin_auto[0] = false;
                Some("margin")
            } else {
                None
            }
        }
        "margin-right" => {
            if val.trim().eq_ignore_ascii_case("auto") {
                style.margin[1] = Length::Px(0.0);
                style.margin_auto[1] = true;
                Some("margin")
            } else if let Some(v) = parse_length(val) {
                style.margin[1] = v;
                style.margin_auto[1] = false;
                Some("margin")
            } else {
                None
            }
        }
        "margin-bottom" => {
            if val.trim().eq_ignore_ascii_case("auto") {
                style.margin[2] = Length::Px(0.0);
                style.margin_auto[2] = true;
                Some("margin")
            } else if let Some(v) = parse_length(val) {
                style.margin[2] = v;
                style.margin_auto[2] = false;
                Some("margin")
            } else {
                None
            }
        }
        "margin-left" => {
            if val.trim().eq_ignore_ascii_case("auto") {
                style.margin[3] = Length::Px(0.0);
                style.margin_auto[3] = true;
                Some("margin")
            } else if let Some(v) = parse_length(val) {
                style.margin[3] = v;
                style.margin_auto[3] = false;
                Some("margin")
            } else {
                None
            }
        }
        "padding-top" => {
            if let Some(v) = parse_padding_length(val) {
                style.padding[0] = v;
                Some("padding")
            } else {
                None
            }
        }
        "padding-right" => {
            if let Some(v) = parse_padding_length(val) {
                style.padding[1] = v;
                Some("padding")
            } else {
                None
            }
        }
        "padding-bottom" => {
            if let Some(v) = parse_padding_length(val) {
                style.padding[2] = v;
                Some("padding")
            } else {
                None
            }
        }
        "padding-left" => {
            if let Some(v) = parse_padding_length(val) {
                style.padding[3] = v;
                Some("padding")
            } else {
                None
            }
        }
        "cursor" => {
            style.cursor = val.to_string();
            Some("cursor")
        }
        "list-style-type" => {
            let v = val.trim().to_ascii_lowercase();
            match v.as_str() {
                "disc" | "circle" | "square" | "decimal" | "lower-alpha" | "upper-alpha"
                | "lower-roman" | "upper-roman" | "none" => {
                    style.list_style_type = v;
                    Some("list-style-type")
                }
                "inherit" | "initial" => {
                    style.list_style_type.clear();
                    Some("list-style-type")
                }
                _ => None,
            }
        }
        "list-style-position" => {
            let v = val.trim().to_ascii_lowercase();
            match v.as_str() {
                "outside" | "inside" => {
                    style.list_style_position = v;
                    Some("list-style-position")
                }
                "inherit" | "initial" => {
                    style.list_style_position.clear();
                    Some("list-style-position")
                }
                _ => None,
            }
        }
        "scrollbar-width" => match parse_length_no_pct(val.trim()) {
            Some(Length::Px(v)) if v >= 0.0 => {
                style.scrollbar_width = v;
                Some("scrollbar-width")
            }
            _ => None,
        },
        "scrollbar-track-color" => match parse_color(val.trim()) {
            Some(c) => {
                style.scrollbar_track_color = c;
                Some("scrollbar-track-color")
            }
            _ => None,
        },
        "scrollbar-thumb-color" => match parse_color(val.trim()) {
            Some(c) => {
                style.scrollbar_thumb_color = c;
                Some("scrollbar-thumb-color")
            }
            _ => None,
        },
        "scrollbar-border-radius" => match parse_length_no_pct(val.trim()) {
            Some(Length::Px(v)) if v >= 0.0 => {
                style.scrollbar_border_radius = v;
                Some("scrollbar-border-radius")
            }
            _ => None,
        },
        "scrollbar-color" => {
            // Standard shorthand: one color sets the thumb, two set
            // thumb then track. Unknown colors drop the declaration.
            let parts: Vec<&str> = val.split_whitespace().collect();
            if parts.len() == 1 {
                match parse_color(parts[0]) {
                    Some(c) => {
                        style.scrollbar_thumb_color = c;
                        Some("scrollbar-color")
                    }
                    _ => None,
                }
            } else if parts.len() == 2 {
                match (parse_color(parts[0]), parse_color(parts[1])) {
                    (Some(thumb), Some(track)) => {
                        style.scrollbar_thumb_color = thumb;
                        style.scrollbar_track_color = track;
                        Some("scrollbar-color")
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        "scroll-behavior" => match val.trim() {
            // Only `auto` (instant steps) and `smooth` (wheel glide) exist;
            // anything else drops the declaration like a browser.
            "smooth" => {
                style.scroll_behavior_smooth = true;
                Some("scroll-behavior")
            }
            "auto" => {
                style.scroll_behavior_smooth = false;
                Some("scroll-behavior")
            }
            _ => None,
        },
        "overflow" => {
            // Shorthand sets both axes (one value) or x then y (two values,
            // per spec). Unknown keywords drop the whole declaration.
            fn axis_keyword(v: &str) -> Option<&str> {
                match v {
                    "visible" | "hidden" | "clip" | "scroll" | "auto" => Some(v),
                    _ => None,
                }
            }
            let parts: Vec<&str> = val.split_whitespace().collect();
            if parts.len() == 1 {
                let k = axis_keyword(parts[0])?;
                style.overflow_x = k.to_string();
                style.overflow_y = k.to_string();
            } else if parts.len() == 2 {
                let x = axis_keyword(parts[0])?;
                let y = axis_keyword(parts[1])?;
                style.overflow_x = x.to_string();
                style.overflow_y = y.to_string();
            } else {
                return None;
            }
            Some("overflow")
        }
        "overflow-x" => match val.trim() {
            "visible" | "hidden" | "clip" | "scroll" | "auto" => {
                style.overflow_x = val.trim().to_string();
                Some("overflow-x")
            }
            _ => None,
        },
        "overflow-y" => match val.trim() {
            "visible" | "hidden" | "clip" | "scroll" | "auto" => {
                style.overflow_y = val.trim().to_string();
                Some("overflow-y")
            }
            _ => None,
        },
        "opacity" => {
            if let Ok(v) = val.trim().parse::<f32>() {
                style.opacity = v;
                Some("opacity")
            } else {
                None
            }
        }
        "transform" => {
            // Resolve at build time so the emitted style carries a concrete
            // matrix (Python resolves via its layout engine in dev; prod leaves
            // it unresolved, so Rust is strictly a superset here).
            match transforms::parse_transform(val) {
                Some(ops) => {
                    style.transform_ops = Some(ops.clone());
                    if !ops.is_empty() {
                        style.transform_matrix =
                            Some(transforms::compose_transform(&ops, 0.0, 0.0));
                        // Percentages have no valid base at build time; keep
                        // the source so layout can resolve them against the
                        // element's final border box.
                        if transforms::uses_percentage(&ops) {
                            style.transform_raw = Some(val.trim().to_string());
                        }
                    }
                    Some("transform")
                }
                None => None,
            }
        }
        "transform-origin" => match transforms::parse_transform_origin(val) {
            Some((raw, resolved)) => {
                style.transform_origin = Some(raw);
                style.transform_origin_resolved = resolved;
                Some("transform_origin")
            }
            None => None,
        },
        "z-index" => {
            if let Ok(v) = val.parse::<i32>() {
                style.z_index = Some(v);
                Some("z_index")
            } else {
                None
            }
        }
        "border-width" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.border_width = v;
                Some("border_width")
            } else {
                None
            }
        }
        "border-color" => {
            if let Some(c) = parse_color(val) {
                style.border_color = c;
                // A uniform color overrides every earlier per-side longhand.
                style.border_top_color = None;
                style.border_right_color = None;
                style.border_bottom_color = None;
                style.border_left_color = None;
                Some("border_color")
            } else {
                None
            }
        }
        "border-style" => {
            style.border_style = val.to_string();
            Some("border_style")
        }
        "box-sizing" => {
            style.box_sizing = val.to_string();
            Some("box_sizing")
        }
        // Per-side border width
        "border-top-width" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.border_top_width = Some(v);
                Some("border_top_width")
            } else {
                None
            }
        }
        "border-right-width" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.border_right_width = Some(v);
                Some("border_right_width")
            } else {
                None
            }
        }
        "border-bottom-width" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.border_bottom_width = Some(v);
                Some("border_bottom_width")
            } else {
                None
            }
        }
        "border-left-width" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.border_left_width = Some(v);
                Some("border_left_width")
            } else {
                None
            }
        }
        // Per-side border color
        "border-top-color" => {
            if let Some(c) = parse_color(val) {
                style.border_top_color = Some(c);
                Some("border_top_color")
            } else {
                None
            }
        }
        "border-right-color" => {
            if let Some(c) = parse_color(val) {
                style.border_right_color = Some(c);
                Some("border_right_color")
            } else {
                None
            }
        }
        "border-bottom-color" => {
            if let Some(c) = parse_color(val) {
                style.border_bottom_color = Some(c);
                Some("border_bottom_color")
            } else {
                None
            }
        }
        "border-left-color" => {
            if let Some(c) = parse_color(val) {
                style.border_left_color = Some(c);
                Some("border_left_color")
            } else {
                None
            }
        }
        // Per-side border style
        "border-top-style" => {
            style.border_top_style = Some(val.to_string());
            Some("border_top_style")
        }
        "border-right-style" => {
            style.border_right_style = Some(val.to_string());
            Some("border_right_style")
        }
        "border-bottom-style" => {
            style.border_bottom_style = Some(val.to_string());
            Some("border_bottom_style")
        }
        "border-left-style" => {
            style.border_left_style = Some(val.to_string());
            Some("border_left_style")
        }
        // border-image
        "border-image" => {
            style.border_image = Some(val.to_string());
            // A trailing slice (`... 1`) is not part of the gradient.
            let grad_src = val
                .rsplit_once(')')
                .map(|(head, _)| format!("{head})"))
                .unwrap_or_else(|| val.to_string());
            if let Some(g) = crate::gradient::parse_gradient(&grad_src) {
                style.border_gradient = Some(g);
            }
            Some("border_image")
        }
        "border-image-slice" => {
            if let Ok(v) = val.parse::<f32>() {
                style.border_image_slice = Some(v);
                Some("border_image_slice")
            } else {
                None
            }
        }
        // box-shadow: `none` clears; otherwise a comma-separated layer list.
        "box-shadow" => {
            if let Some(shadows) = crate::shadow::parse_box_shadow(val) {
                style.box_shadows = Some(shadows);
                Some("box_shadow")
            } else {
                None
            }
        }
        "outline" => {
            parse_outline_shorthand(style, val);
            Some("outline")
        }
        "outline-width" => {
            if let Some(v) = parse_outline_width(val) {
                style.outline_width = Some(v);
                Some("outline_width")
            } else {
                None
            }
        }
        "outline-color" => {
            if val.trim().eq_ignore_ascii_case("currentcolor") {
                style.outline_color = None;
                style.outline_color_current = true;
                Some("outline_color")
            } else if let Some(c) = parse_color(val) {
                style.outline_color = Some(c);
                style.outline_color_current = false;
                Some("outline_color")
            } else {
                None
            }
        }
        "outline-style" => {
            let v = val.trim().to_ascii_lowercase();
            if matches!(v.as_str(), "none" | "solid" | "dashed" | "dotted" | "double") {
                style.outline_style = Some(v);
                Some("outline_style")
            } else {
                None
            }
        }
        "outline-offset" => {
            if let Some(v) = parse_length_no_pct(val) {
                style.outline_offset = Some(v);
                Some("outline_offset")
            } else {
                None
            }
        }
        "text-shadow" => {
            if let Some(shadows) = crate::text_shadow::parse_text_shadow(val) {
                style.text_shadows = Some(shadows);
                Some("text_shadows")
            } else {
                None
            }
        }
        // ── Text ──
        "white-space" => {
            let v = val.trim().to_ascii_lowercase();
            match v.as_str() {
                "normal" | "nowrap" | "pre" | "pre-wrap" | "pre-line" | "break-spaces" => {
                    style.white_space = v;
                    Some("white_space")
                }
                _ => None,
            }
        }
        // ── Sizing ──
        "aspect-ratio" => {
            let v = val.trim();
            if v.eq_ignore_ascii_case("auto") || v.is_empty() {
                style.aspect_ratio = None;
                Some("aspect_ratio")
            } else {
                // `<a> / <b>` or a single number (`<a>` means `<a> / 1`).
                let num = |s: &str| s.trim().parse::<f32>().ok().filter(|n| *n > 0.0);
                let mut parts = v.split('/');
                let parsed = match (parts.next().and_then(num), parts.next()) {
                    (Some(a), None) => Some(format!("{a} / 1")),
                    (Some(a), Some(b)) if parts.next().is_none() => {
                        num(b).map(|b| format!("{a} / {b}"))
                    }
                    _ => None,
                };
                match parsed {
                    Some(ratio) => {
                        style.aspect_ratio = Some(ratio);
                        Some("aspect_ratio")
                    }
                    None => None,
                }
            }
        }
        // ── Grid ──
        "grid-template-columns" => {
            if let Some(list) = crate::grid::parse_track_list(val) {
                style.grid_template_columns = Some(list);
                Some("grid_template_columns")
            } else {
                None
            }
        }
        "grid-template-rows" => {
            if let Some(list) = crate::grid::parse_track_list(val) {
                style.grid_template_rows = Some(list);
                Some("grid_template_rows")
            } else {
                None
            }
        }
        "grid-auto-columns" => {
            if let Some(list) = crate::grid::parse_track_list(val) {
                style.grid_auto_columns = Some(list);
                Some("grid_auto_columns")
            } else {
                None
            }
        }
        "grid-auto-rows" => {
            if let Some(list) = crate::grid::parse_track_list(val) {
                style.grid_auto_rows = Some(list);
                Some("grid_auto_rows")
            } else {
                None
            }
        }
        "grid-auto-flow" => {
            let flow = match val.trim().to_ascii_lowercase().as_str() {
                "row" => crate::grid::GridAutoFlow::Row,
                "column" => crate::grid::GridAutoFlow::Column,
                "row dense" | "dense row" => crate::grid::GridAutoFlow::RowDense,
                "column dense" | "dense column" => crate::grid::GridAutoFlow::ColumnDense,
                "dense" => crate::grid::GridAutoFlow::RowDense,
                _ => return None,
            };
            style.grid_auto_flow = flow;
            Some("grid_auto_flow")
        }
        "grid-template-areas" => {
            // Rows arrive like `"a a" "b b"` (quoted strings).
            let rows: Vec<String> = split_quoted_rows(val);
            if rows.is_empty() {
                // `none` clears any areas.
                if val.trim().eq_ignore_ascii_case("none") {
                    style.grid_template_areas = None;
                    style.grid_area_cols = 0;
                    style.grid_area_rows = 0;
                    Some("grid_template_areas")
                } else {
                    None
                }
            } else if let Some((areas, ncols, nrows)) = crate::grid::parse_grid_areas(&rows) {
                style.grid_template_areas = if areas.is_empty() { None } else { Some(areas) };
                style.grid_area_cols = ncols;
                style.grid_area_rows = nrows;
                Some("grid_template_areas")
            } else {
                None
            }
        }
        "grid-area" => {
            if let Some(area) = crate::grid::parse_grid_area(val) {
                match area {
                    crate::grid::GridAreaValue::Named(name) => {
                        style.grid_area = Some(name);
                    }
                    crate::grid::GridAreaValue::Lines(rs, cs, re, ce) => {
                        style.grid_area = None;
                        style.grid_row_start = rs;
                        style.grid_col_start = cs;
                        style.grid_row_end = re;
                        style.grid_col_end = ce;
                    }
                }
                Some("grid_area")
            } else {
                None
            }
        }
        "grid-column-start" => {
            if let Some(l) = crate::grid::parse_grid_line(val) {
                style.grid_col_start = l;
                style.grid_area = None;
                Some("grid_col_start")
            } else {
                None
            }
        }
        "grid-column-end" => {
            if let Some(l) = crate::grid::parse_grid_line(val) {
                style.grid_col_end = l;
                style.grid_area = None;
                Some("grid_col_end")
            } else {
                None
            }
        }
        "grid-row-start" => {
            if let Some(l) = crate::grid::parse_grid_line(val) {
                style.grid_row_start = l;
                style.grid_area = None;
                Some("grid_row_start")
            } else {
                None
            }
        }
        "grid-row-end" => {
            if let Some(l) = crate::grid::parse_grid_line(val) {
                style.grid_row_end = l;
                style.grid_area = None;
                Some("grid_row_end")
            } else {
                None
            }
        }
        "grid-column" => {
            if let Some((s, e)) = crate::grid::parse_grid_placement(val) {
                style.grid_col_start = s;
                style.grid_col_end = e;
                style.grid_area = None;
                Some("grid_col_start")
            } else {
                None
            }
        }
        "grid-row" => {
            if let Some((s, e)) = crate::grid::parse_grid_placement(val) {
                style.grid_row_start = s;
                style.grid_row_end = e;
                style.grid_area = None;
                Some("grid_row_start")
            } else {
                None
            }
        }
        "align-content" => {
            style.align_content = val.trim().to_ascii_lowercase();
            Some("align_content")
        }
        "justify-items" => {
            style.justify_items = val.trim().to_ascii_lowercase();
            Some("justify_items")
        }
        "justify-self" => {
            style.justify_self = val.trim().to_ascii_lowercase();
            Some("justify_self")
        }
        "row-gap" => {
            if let Some(l) = parse_length(val) {
                style.row_gap = Some(l);
                Some("row_gap")
            } else {
                None
            }
        }
        "column-gap" => {
            if let Some(l) = parse_length(val) {
                style.column_gap = Some(l);
                Some("column_gap")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Parse the CSS `flex` shorthand into grow/shrink/basis.
///
/// The grammar is `<'flex-grow'> <'flex-shrink'>? || <'flex-basis'>`:
/// either the grow/shrink pair or the basis may come first, and a lone
/// basis implies `1 1 <basis>`. Lightning CSS canonicalizes
/// `flex: 0 1 100px` to `0 100px` and `flex: 1 30px` to `30px` before
/// the builder sees it, so the two-value number/basis form is required.
fn parse_flex_shorthand(style: &mut IRStyle, val: &str) {
    let kw = val.trim();
    let parts: Vec<&str> = kw.split_whitespace().collect();
    let num =
        |s: &str| -> Option<f32> { s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0) };
    let is_basis = |s: &str| !s.is_empty() && s.parse::<f32>().is_err();
    let (grow, shrink, basis): (f32, f32, &str) = if kw.eq_ignore_ascii_case("none") {
        (0.0, 0.0, "auto")
    } else if kw.eq_ignore_ascii_case("auto") {
        (1.0, 1.0, "auto")
    } else if kw.eq_ignore_ascii_case("initial") {
        (0.0, 1.0, "auto")
    } else {
        match parts.as_slice() {
            [one] => match (num(one), is_basis(one)) {
                (Some(g), _) => (g, 1.0, "0%"),
                (_, true) => (1.0, 1.0, one),
                _ => return,
            },
            [a, b] => match (num(a), num(b)) {
                (Some(g), Some(s)) => (g, s, "0%"),
                (Some(g), None) if is_basis(b) => (g, 1.0, b),
                (None, Some(g)) if is_basis(a) => (g, 1.0, a),
                _ => return,
            },
            [a, b, c] if is_basis(c) => match (num(a), num(b)) {
                (Some(g), Some(s)) => (g, s, c),
                _ => return,
            },
            _ => return,
        }
    };
    style.flex_grow = grow;
    style.flex_shrink = shrink;
    style.flex_basis = basis.to_string();
}

/// `outline-width` keywords map to the CSS initial medium scale.
fn parse_outline_width(s: &str) -> Option<Length> {
    match s.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(Length::Px(1.0)),
        "medium" => Some(Length::Px(3.0)),
        "thick" => Some(Length::Px(5.0)),
        _ => parse_length_no_pct(s),
    }
}

/// Parse the `outline` shorthand. Omitted width/style/color reset to their
/// initial values (medium 3px, none, currentcolor), matching CSS shorthand rules.
/// `outline-offset` is a separate longhand and is left untouched.
fn parse_outline_shorthand(style: &mut IRStyle, val: &str) {
    let mut width: Option<Length> = None;
    let mut outline_style: Option<String> = None;
    let mut color: Option<[f32; 4]> = None;
    // CSS initial `outline-color` is `currentcolor`.
    let mut color_current = true;
    for part in val.split_whitespace() {
        let lower = part.to_ascii_lowercase();
        if lower == "none" || matches!(lower.as_str(), "solid" | "dashed" | "dotted" | "double") {
            outline_style = Some(lower);
        } else if part.eq_ignore_ascii_case("currentcolor") {
            color = None;
            color_current = true;
        } else if let Some(w) = parse_outline_width(part) {
            width = Some(w);
        } else if let Some(c) = parse_color(part) {
            color = Some(c);
            color_current = false;
        }
    }
    let effective_style = outline_style.unwrap_or_else(|| "none".to_string());
    style.outline_style = Some(effective_style);
    // The shorthand resets omitted width to the initial `medium` even when
    // the style is `none`; the style alone controls whether it paints.
    style.outline_width = Some(width.unwrap_or(Length::Px(3.0)));
    style.outline_color = color;
    style.outline_color_current = color_current;
}

/// Split a CSS value into top-level tokens, keeping parenthesized
/// groups (rgba(...), var(...)) intact even when they contain
/// spaces — `border: 1px solid rgba(255, 255, 255, 0.16)` must
/// tokenize as width/style/color, not fragments.
fn split_css_tokens(val: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in val.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Split the CSS `border` shorthand (`1px solid #232b3d`) into
/// width/style/color. Mirrors Python's `_css_to_ir_kw` branch.
fn parse_border_shorthand(style: &mut IRStyle, val: &str) {
    for part in split_css_tokens(val) {
        let part = part.as_str();
        if matches!(part, "solid" | "dashed" | "dotted" | "double" | "none") {
            style.border_style = part.to_string();
        } else if let Some(w) = parse_length_no_pct(part) {
            style.border_width = w;
        } else if let Some(c) = parse_color(part) {
            style.border_color = c;
            // The all-side shorthand resets per-side color longhands.
            style.border_top_color = None;
            style.border_right_color = None;
            style.border_bottom_color = None;
            style.border_left_color = None;
        }
    }
}

/// Parse a per-side border shorthand (`border-top: 1px dashed red`):
/// same parts as `border`, applied to one side's width/style/color.
/// Unknown parts are ignored like the all-side shorthand.
fn parse_border_side_shorthand(style: &mut IRStyle, side: usize, val: &str) {
    let (width, color, bstyle) = match side {
        0 => {
            (&mut style.border_top_width, &mut style.border_top_color, &mut style.border_top_style)
        }
        1 => (
            &mut style.border_right_width,
            &mut style.border_right_color,
            &mut style.border_right_style,
        ),
        2 => (
            &mut style.border_bottom_width,
            &mut style.border_bottom_color,
            &mut style.border_bottom_style,
        ),
        _ => (
            &mut style.border_left_width,
            &mut style.border_left_color,
            &mut style.border_left_style,
        ),
    };
    for part in split_css_tokens(val) {
        let part = part.as_str();
        if matches!(part, "solid" | "dashed" | "dotted" | "double" | "none") {
            *bstyle = Some(part.to_string());
        } else if let Some(w) = parse_length_no_pct(part) {
            *width = Some(w);
        } else if let Some(c) = parse_color(part) {
            *color = Some(c);
        }
    }
}

/// Parse `border-radius` (1-4 lengths, clockwise from top-left:
/// TL TR BR BL). Elliptical `h / v` syntax keeps the horizontal
/// radii; vertical radii are not supported yet.
fn parse_border_radius(s: &str) -> Option<[Length; 4]> {
    let horizontal = s.split('/').next().unwrap_or(s);
    let parts: Vec<Option<Length>> = horizontal.split_whitespace().map(parse_length).collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(std::option::Option::is_none) {
        return None;
    }
    let v: Vec<Length> = parts.into_iter().map(|p| p.unwrap_or(Length::Px(0.0))).collect();
    Some(match v.len() {
        1 => [v[0], v[0], v[0], v[0]],
        2 => [v[0], v[1], v[0], v[1]],
        3 => [v[0], v[1], v[2], v[1]],
        _ => [v[0], v[1], v[2], v[3]],
    })
}

/// Parse a CSS padding length. Negative values are invalid, so browsers
/// drop the declaration instead of applying them.
fn parse_padding_length(s: &str) -> Option<Length> {
    let v = parse_length(s)?;
    let n = v.number();
    (n.is_finite() && n >= 0.0).then_some(v)
}

/// Parse CSS 1-4 value padding shorthand into [top, right, bottom, left].
fn parse_box_sides(s: &str) -> Option<[Length; 4]> {
    let parts: Vec<Option<Length>> = s.split_whitespace().map(parse_padding_length).collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(std::option::Option::is_none) {
        return None;
    }
    let v: Vec<Length> = parts.into_iter().map(|p| p.unwrap_or(Length::Px(0.0))).collect();
    Some(match v.len() {
        1 => [v[0], v[0], v[0], v[0]],
        2 => [v[0], v[1], v[0], v[1]],
        3 => [v[0], v[1], v[2], v[1]],
        _ => [v[0], v[1], v[2], v[3]],
    })
}

/// Parse a CSS `margin` shorthand where each side is a length or `auto`.
/// Returns the values (auto reads as 0) plus per-side auto flags.
fn parse_margin_sides(s: &str) -> Option<([Length; 4], [bool; 4])> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut values = Vec::with_capacity(parts.len());
    let mut autos = Vec::with_capacity(parts.len());
    for part in &parts {
        if part.eq_ignore_ascii_case("auto") {
            values.push(Length::Px(0.0));
            autos.push(true);
        } else if let Some(v) = parse_length(part) {
            values.push(v);
            autos.push(false);
        } else {
            return None;
        }
    }
    let idx: [usize; 4] = match values.len() {
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        _ => [0, 1, 2, 3],
    };
    Some((
        [values[idx[0]], values[idx[1]], values[idx[2]], values[idx[3]]],
        [autos[idx[0]], autos[idx[1]], autos[idx[2]], autos[idx[3]]],
    ))
}

/// Parse a CSS time (`0.3s` / `500ms` / unitless seconds) to seconds.
fn parse_css_time(raw: &str) -> Option<f32> {
    let s = raw.trim().to_lowercase();
    if let Some(ms) = s.strip_suffix("ms") {
        return ms.trim().parse::<f32>().ok().map(|v| v / 1000.0);
    }
    if let Some(sec) = s.strip_suffix('s') {
        return sec.trim().parse::<f32>().ok();
    }
    s.parse::<f32>().ok()
}

fn map_easing(low: &str) -> Option<&'static str> {
    // The runtime has no separate `ease` curve: it is ease-in-out,
    // mirroring Python's _EASING_KEYWORDS.
    Some(match low {
        "linear" => "linear",
        "ease" | "ease-in-out" => "ease-in-out",
        "ease-in" => "ease-in",
        "ease-out" => "ease-out",
        _ => return None,
    })
}

/// Split `animation: a, b` on top-level commas (ignores parens).
fn split_animation_list(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in raw.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                if !cur.trim().is_empty() {
                    parts.push(cur.trim().to_string());
                }
                cur = String::new();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    parts
}

/// Parse one comma-separated `animation` shorthand value. Mirrors Python's
/// `_parse_animation_component` (first time = duration, second = delay,
/// bare numbers = iteration count, first unclassified token = name).
fn parse_animation_component(raw: &str) -> crate::node::IRAnimation {
    let mut anim = crate::node::IRAnimation::default();
    let mut unclassified: Vec<String> = Vec::new();
    for tok in raw.split_whitespace() {
        let low = tok.to_lowercase();
        if let Some(easing) = map_easing(&low) {
            anim.easing = easing.to_string();
        } else if matches!(low.as_str(), "normal" | "reverse" | "alternate" | "alternate-reverse") {
            anim.direction = low;
        } else if matches!(low.as_str(), "none" | "forwards" | "backwards" | "both") {
            anim.fill_mode = low;
        } else if matches!(low.as_str(), "running" | "paused") {
            anim.play_state = low;
        } else if low == "infinite" {
            anim.iterations = -1.0;
        } else if low.parse::<f32>().is_ok() {
            // Fractional counts (2.5) must not misparse as times.
            anim.iterations = low.parse::<f32>().unwrap_or(1.0);
        } else if let Some(t) = parse_css_time(&low) {
            if anim.duration == 0.0 {
                anim.duration = t;
            } else {
                anim.delay = t;
            }
        } else if !low.contains('(') {
            // Unsupported easing functions (cubic-bezier, steps) ignored.
            unclassified.push(tok.to_string());
        }
    }
    if !unclassified.is_empty() {
        anim.name = unclassified.into_iter().next().unwrap_or_default();
    }
    anim
}

fn parse_animation_shorthand(raw: &str) -> Vec<crate::node::IRAnimation> {
    split_animation_list(raw)
        .iter()
        .map(|part| parse_animation_component(part))
        .filter(|anim| !anim.name.is_empty())
        .collect()
}

const ANIMATION_LONGHANDS: &[&str] = &[
    "animation-name",
    "animation-duration",
    "animation-timing-function",
    "animation-delay",
    "animation-iteration-count",
    "animation-direction",
    "animation-fill-mode",
    "animation-play-state",
];

fn apply_animation_longhand(anim: &mut crate::node::IRAnimation, prop: &str, value: &str) -> bool {
    let val = value.trim().to_lowercase();
    match prop {
        "animation-name" => anim.name = val,
        "animation-duration" => {
            anim.duration = parse_css_time(&val).unwrap_or(anim.duration);
            if parse_css_time(&val).is_none() {
                return false;
            }
        }
        "animation-timing-function" => {
            if let Some(easing) = map_easing(&val) {
                anim.easing = easing.to_string();
            }
        }
        "animation-delay" => {
            if parse_css_time(&val).is_none() {
                return false;
            }
            anim.delay = parse_css_time(&val).unwrap_or(anim.delay);
        }
        "animation-iteration-count" => {
            if val == "infinite" {
                anim.iterations = -1.0;
            } else if let Ok(n) = val.parse::<f32>() {
                anim.iterations = n;
            } else {
                return false;
            }
        }
        "animation-direction" => {
            if matches!(val.as_str(), "normal" | "reverse" | "alternate" | "alternate-reverse") {
                anim.direction = val;
            }
        }
        "animation-fill-mode" => {
            if matches!(val.as_str(), "none" | "forwards" | "backwards" | "both") {
                anim.fill_mode = val;
            }
        }
        "animation-play-state" => {
            if matches!(val.as_str(), "running" | "paused") {
                anim.play_state = val;
            }
        }
        _ => {}
    }
    true
}

/// Duration + easing for the `transition` shorthand and the
/// `transition-duration` / `transition-timing-function` longhands.
/// The shorthand takes the first time token as duration and the first
/// known easing token; longhands override. transition-property/delay
/// are informational only: the runtime interpolates the whole state
/// delta, with no delay support.
fn parse_transition(merged: &HashMap<String, String>) -> (f32, String) {
    let mut duration = 0.0f32;
    let mut easing = "ease-in-out".to_string();
    if let Some(sh) = merged.get("transition") {
        for tok in sh.split_whitespace() {
            if duration <= 0.0 {
                if let Some(t) = parse_css_time(tok) {
                    duration = t;
                    continue;
                }
            }
            if let Some(e) = map_easing(&tok.to_lowercase()) {
                easing = e.to_string();
            }
        }
    }
    if let Some(d) = merged.get("transition-duration") {
        if let Some(t) = parse_css_time(d) {
            duration = t;
        }
    }
    if let Some(e) = merged.get("transition-timing-function") {
        if let Some(m) = map_easing(&e.trim().to_lowercase()) {
            easing = m.to_string();
        }
    }
    (duration, easing)
}

/// Build a node's animation list from merged CSS declarations: the
/// `animation` shorthand first, then longhands as per-index overrides
/// (CSS list semantics: the last value repeats). Animations without a
/// name are dropped; play-state alone never creates one.
fn parse_animations(merged: &HashMap<String, String>) -> Vec<crate::node::IRAnimation> {
    let mut anims: Vec<crate::node::IRAnimation> =
        merged.get("animation").map(|raw| parse_animation_shorthand(raw)).unwrap_or_default();
    let mut longhands: Vec<(&str, Vec<String>)> = Vec::new();
    for prop in ANIMATION_LONGHANDS {
        if let Some(raw) = merged.get(*prop) {
            longhands.push((prop, split_animation_list(raw)));
        }
    }
    if longhands.is_empty() {
        return anims.into_iter().filter(|a| !a.name.is_empty()).collect();
    }
    let count =
        longhands.iter().map(|(_, values)| values.len()).max().unwrap_or(0).max(anims.len());
    while anims.len() < count {
        anims.push(crate::node::IRAnimation::default());
    }
    for (prop, values) in &longhands {
        for (i, anim) in anims.iter_mut().enumerate().take(count) {
            let val = values.get(i).or_else(|| values.last());
            if let Some(val) = val {
                apply_animation_longhand(anim, prop, val);
            }
        }
    }
    anims.into_iter().filter(|a| !a.name.is_empty()).collect()
}

/// Parse a CSS length with browser-style units into an IR `Length`.
///
/// Supported: `px`, bare numbers (= px, lenient), `%`, font-relative
/// (`em/rem/ex/ch`), viewport (`vw/vh/vmin/vmax` plus `sv*/lv*/dv*`
/// aliases, which all mean the layout viewport here). Absolute physical
/// units fold to px at 96dpi (`in/cm/mm/q/pt/pc`).
/// Returns `None` for anything else (keywords like `auto` are handled by
/// the callers, so the declaration is dropped like browsers do).
pub(crate) fn parse_length(s: &str) -> Option<Length> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(num) = t.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(Length::Pct);
    }
    let low = t.to_ascii_lowercase();
    // Longest suffixes first: "rem" before "em", "vmin/vmax" before "vh".
    let table: &[(&str, f32, fn(f32) -> Length)] = &[
        ("vmin", 1.0, Length::Vmin),
        ("vmax", 1.0, Length::Vmax),
        ("svmin", 1.0, Length::Vmin),
        ("svmax", 1.0, Length::Vmax),
        ("lvmin", 1.0, Length::Vmin),
        ("lvmax", 1.0, Length::Vmax),
        ("dvmin", 1.0, Length::Vmin),
        ("dvmax", 1.0, Length::Vmax),
        ("svh", 1.0, Length::Vh),
        ("lvh", 1.0, Length::Vh),
        ("dvh", 1.0, Length::Vh),
        ("svw", 1.0, Length::Vw),
        ("lvw", 1.0, Length::Vw),
        ("dvw", 1.0, Length::Vw),
        ("rem", 1.0, Length::Rem),
        ("vh", 1.0, Length::Vh),
        ("vw", 1.0, Length::Vw),
        ("em", 1.0, Length::Em),
        ("ex", 1.0, Length::Ex),
        ("ch", 1.0, Length::Ch),
        ("px", 1.0, Length::Px),
        ("in", 96.0, Length::Px),
        ("cm", 96.0 / 2.54, Length::Px),
        ("mm", 96.0 / 25.4, Length::Px),
        ("pt", 96.0 / 72.0, Length::Px),
        ("pc", 16.0, Length::Px),
        ("q", 96.0 / 101.6, Length::Px),
    ];
    for (suffix, scale, ctor) in table {
        if let Some(num) = low.strip_suffix(suffix) {
            // Guard against bare identifiers that merely end with a unit
            // spelling ("system" is not "syste"+"m"... "em" needs a digit).
            let num = num.trim();
            if num.is_empty()
                || !(num.ends_with(|c: char| c.is_ascii_digit()) || num.ends_with('.'))
            {
                continue;
            }
            return num.parse::<f32>().ok().map(|v| ctor(v * scale));
        }
    }
    t.parse::<f32>().ok().map(Length::Px)
}

/// Parse a length for properties where `%` is invalid CSS (`border-width`).
/// Relative font/viewport units stay; percentages drop the declaration.
pub(crate) fn parse_length_no_pct(s: &str) -> Option<Length> {
    match parse_length(s)? {
        Length::Pct(_) => None,
        v => Some(v),
    }
}

pub(crate) fn parse_color(s: &str) -> Option<[f32; 4]> {
    let s = s.trim().to_lowercase();
    if s.starts_with('#') {
        let hex = s.trim_start_matches('#');
        let (r, g, b, a) = match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
                let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
                let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
                (r, g, b, 255)
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
                let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
                let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
                let a = u8::from_str_radix(&hex[3..4].repeat(2), 16).ok()?;
                (r, g, b, a)
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                (r, g, b, 255)
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                (r, g, b, a)
            }
            _ => return None,
        };
        return Some([
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            f32::from(a) / 255.0,
        ]);
    }
    if s.starts_with("rgb") {
        return parse_rgb(&s);
    }
    match s.as_str() {
        "transparent" => Some([0.0, 0.0, 0.0, 0.0]),
        "white" => Some([1.0, 1.0, 1.0, 1.0]),
        "black" => Some([0.0, 0.0, 0.0, 1.0]),
        "red" => Some([1.0, 0.0, 0.0, 1.0]),
        "green" => Some([0.0, 0.5, 0.0, 1.0]),
        "blue" => Some([0.0, 0.0, 1.0, 1.0]),
        "gray" | "grey" => Some([0.5, 0.5, 0.5, 1.0]),
        _ => None,
    }
}

/// Parse `rgb(r,g,b)` / `rgba(r,g,b,a)` — components may be ints (0-255) or
/// percentages, and alpha may be a 0..1 float or percentage.
fn parse_rgb(s: &str) -> Option<[f32; 4]> {
    let inner = s.find('(')?;
    let end = s.rfind(')')?;
    let args = &s[inner + 1..end];
    let parts: Vec<&str> = args.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }

    let comp = |p: &str| -> Option<f32> {
        let p = p.trim();
        if let Some(v) = p.strip_suffix('%') {
            Some(v.trim().parse::<f32>().ok()? / 100.0)
        } else {
            Some(p.parse::<f32>().ok()? / 255.0)
        }
    };

    let r = comp(parts[0])?;
    let g = comp(parts[1])?;
    let b = comp(parts[2])?;
    let a = if parts.len() >= 4 {
        let p = parts[3].trim();
        if let Some(v) = p.strip_suffix('%') {
            v.trim().parse::<f32>().ok()? / 100.0
        } else {
            p.parse::<f32>().ok()?
        }
    } else {
        1.0
    };
    Some([r, g, b, a])
}

impl Default for IRBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use morph_parser::JsxPropValue;

    fn match_sel(sel: &str, cls: &[&str]) -> bool {
        let mut props = HashMap::new();
        props.insert("className".to_string(), JsxPropValue::String(cls.join(" ")));
        let (classes, id) = element_classes_id(&props);
        match_selector_detailed("button", &classes, id.as_deref(), &[], sel).is_some()
    }

    #[test]
    fn compound_ghost() {
        assert!(match_sel(".btn.ghost", &["btn", "ghost"]), ".btn.ghost should match btn ghost");
        assert!(!match_sel(".btn.ghost", &["btn"]), ".btn.ghost should NOT match btn only");
        assert!(match_sel(".btn", &["btn", "ghost"]), ".btn should match btn ghost");
        assert!(match_sel(".btn.ghost:hover", &["btn", "ghost"]), "hover compound should match");
    }

    #[test]
    fn event_rewrite_handles_non_ascii_source() {
        // The scanner must advance over UTF-8 source; regex literals and
        // strings may contain non-ASCII text (`/é/`, astral characters).
        let source = "const re = /é/;\nconst text = \"😀\";\nconsole.log(re.test(text));";
        assert_eq!(rewrite_event_emits(source, &HashMap::new()), source);

        let events = HashMap::from([("bus".to_string(), "evt_bus".to_string())]);
        let with_event = "const re = /é/;\nbus.emit(\"x\");";
        assert_eq!(
            rewrite_event_emits(with_event, &events),
            "const re = /é/;\nmorphEmit(\"evt_bus\", \"x\");"
        );
    }

    #[test]
    fn window_rename_preserves_asi_statement_boundaries() {
        let frame = InstanceFrame::root(PathBuf::new());
        let renames =
            HashMap::from([("win".to_string(), "(__morph_current_window())".to_string())]);
        // Newline after a completed call: the original identifier starts a
        // statement via ASI, and the parenthesized replacement must keep it
        // separate instead of continuing the previous call.
        let out = rename_symbols("console.log(\"bye\")\n  win.title = \"x\"", &renames, &frame);
        assert!(out.contains(")\n  ;(__morph_current_window()).title"), "{out}");
        // Same-line use and continuation inside a call stay untouched.
        let inline = rename_symbols("const t = win.title", &renames, &frame);
        assert_eq!(inline, "const t = (__morph_current_window()).title");
        let in_call = rename_symbols("foo(\n  win.title\n)", &renames, &frame);
        assert_eq!(in_call, "foo(\n  (__morph_current_window()).title\n)");
    }

    #[test]
    fn overflow_axes_expand_and_validate() {
        let mut s = IRStyle::default();
        assert_eq!(apply_css_prop(&mut s, "overflow", "hidden auto"), Some("overflow"));
        assert_eq!(s.overflow_x, "hidden");
        assert_eq!(s.overflow_y, "auto");
        assert_eq!(apply_css_prop(&mut s, "overflow", "scroll"), Some("overflow"));
        assert_eq!(s.overflow_x, "scroll");
        assert_eq!(s.overflow_y, "scroll");
        assert_eq!(apply_css_prop(&mut s, "overflow-x", "visible"), Some("overflow-x"));
        assert_eq!(s.overflow_x, "visible");
        assert_eq!(s.overflow_y, "scroll");
        // Unknown keywords drop the declaration, leaving prior values.
        assert_eq!(apply_css_prop(&mut s, "overflow", "hidden garbage"), None);
        assert_eq!(s.overflow_x, "visible");
        assert_eq!(apply_css_prop(&mut s, "overflow-y", "bounce"), None);
        assert_eq!(s.overflow_y, "scroll");
    }

    #[test]
    fn scrollbar_longhands_parse_and_validate() {
        let mut s = IRStyle::default();
        assert_eq!(apply_css_prop(&mut s, "scrollbar-width", "12px"), Some("scrollbar-width"));
        assert_eq!(s.scrollbar_width, 12.0);
        assert_eq!(apply_css_prop(&mut s, "scrollbar-width", "-2px"), None);
        assert_eq!(
            apply_css_prop(&mut s, "scrollbar-track-color", "#ffffff"),
            Some("scrollbar-track-color")
        );
        assert_eq!(s.scrollbar_track_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(apply_css_prop(&mut s, "scrollbar-thumb-color", "bogus"), None);
        assert_eq!(apply_css_prop(&mut s, "scrollbar-color", "#f00 #0f0"), Some("scrollbar-color"));
        assert_eq!(s.scrollbar_thumb_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(s.scrollbar_track_color, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(
            apply_css_prop(&mut s, "scrollbar-border-radius", "6px"),
            Some("scrollbar-border-radius")
        );
        assert_eq!(s.scrollbar_border_radius, 6.0);
    }

    #[test]
    fn scroll_behavior_parses_smooth_and_auto() {
        let mut s = IRStyle::default();
        assert!(!s.scroll_behavior_smooth);
        assert_eq!(apply_css_prop(&mut s, "scroll-behavior", "smooth"), Some("scroll-behavior"));
        assert!(s.scroll_behavior_smooth);
        assert_eq!(apply_css_prop(&mut s, "scroll-behavior", "auto"), Some("scroll-behavior"));
        assert!(!s.scroll_behavior_smooth);
        assert_eq!(apply_css_prop(&mut s, "scroll-behavior", "bogus"), None);
    }

    #[test]
    fn transparent_parsed() {
        // lightningcss serializes `background-color: transparent` as #0000 (4-digit)
        // and `rgba(79,123,255,0)` as #4f7cff00 (8-digit). Both must parse to alpha 0.
        let close = |a: Option<[f32; 4]>, b: [f32; 4]| -> bool {
            match a {
                Some(v) => (0..4).all(|i| (v[i] - b[i]).abs() < 0.001),
                None => false,
            }
        };
        assert!(close(parse_color("transparent"), [0.0, 0.0, 0.0, 0.0]));
        assert!(close(parse_color("#0000"), [0.0, 0.0, 0.0, 0.0]));
        assert!(close(parse_color("#4f7cff00"), [0.3098, 0.4863, 1.0, 0.0]));
        assert!(close(parse_color("rgba(79, 124, 255, 0)"), [0.3098, 0.4863, 1.0, 0.0]));
        assert!(close(parse_color("rgba(255,255,255,0.5)"), [1.0, 1.0, 1.0, 0.5]));
        assert!(close(parse_color("rgb(255,0,0)"), [1.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn specificity_orders_id_over_class_over_tag() {
        assert!(selector_specificity("#a") > selector_specificity(".b.c.d"));
        assert!(selector_specificity(".b") > selector_specificity("div"));
        assert!(selector_specificity("div p") > selector_specificity("p"));
        assert_eq!(selector_specificity(".a"), selector_specificity(".b"));
    }

    fn detailed(
        tag: &str,
        classes: &[&str],
        ancestors: &[(&str, &[&str])],
        selector: &str,
    ) -> Option<(PseudoKind, Specificity)> {
        let owned_classes: Vec<String> =
            classes.iter().map(std::string::ToString::to_string).collect();
        let owned_ancestors: Vec<AncestorHint> = ancestors
            .iter()
            .map(|(tag, classes)| AncestorHint {
                tag: tag.to_string(),
                classes: classes.iter().map(std::string::ToString::to_string).collect(),
                id: None,
            })
            .collect();
        match_selector_detailed(tag, &owned_classes, None, &owned_ancestors, selector)
    }

    #[test]
    fn descendant_matches_through_ancestors() {
        let wrap: &[&str] = &["wrap"];
        let ancestors = [("div", wrap)];
        assert!(detailed("p", &[], &ancestors, "div p").is_some());
        assert!(detailed("p", &[], &[], "div p").is_none());
        assert!(detailed("span", &[], &ancestors, "div > span").is_some());
    }

    #[test]
    fn sibling_combinators_never_match() {
        let empty: &[&str] = &[];
        let ancestors = [("h2", empty)];
        assert!(detailed("p", &[], &ancestors, "h2 + p").is_none());
        assert!(detailed("p", &[], &ancestors, "h2 ~ p").is_none());
    }

    #[test]
    fn grouped_alternatives_use_matching_specificity() {
        let matched = detailed("p", &["note"], &[], ".note, #other").unwrap();
        assert_eq!(matched.1, selector_specificity(".note"));
    }

    #[test]
    fn width_attribute_loses_to_stylesheet() {
        let builder = IRBuilder::new();
        let mut props = HashMap::new();
        props.insert("width".to_string(), JsxPropValue::String("400".to_string()));
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "img".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &[],
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert_eq!(node.style.width, Some(Length::Px(400.0)));

        let mut props = HashMap::new();
        props.insert("width".to_string(), JsxPropValue::String("400".to_string()));
        let rules = vec![(
            ".wide".to_string(),
            morph_parser::CssRule {
                selector: ".wide".to_string(),
                properties: [("width".to_string(), "100px".to_string())].into_iter().collect(),
                media: None,
            },
        )];
        props.insert("className".to_string(), JsxPropValue::String("wide".to_string()));
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "img".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert_eq!(node.style.width, Some(Length::Px(100.0)));
    }

    fn button_node(
        props: HashMap<String, JsxPropValue>,
        rules: &[(String, morph_parser::CssRule)],
    ) -> IRNode {
        IRBuilder::new().build_node(
            &morph_parser::JsxNode::Element {
                tag: "button".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        )
    }

    fn css_rule(selector: &str, properties: &[(&str, &str)]) -> (String, morph_parser::CssRule) {
        (
            selector.to_string(),
            morph_parser::CssRule {
                selector: selector.to_string(),
                properties: properties
                    .iter()
                    .map(|(prop, val)| ((*prop).to_string(), (*val).to_string()))
                    .collect(),
                media: None,
            },
        )
    }

    fn button_props(class_name: &str) -> HashMap<String, JsxPropValue> {
        HashMap::from([("className".to_string(), JsxPropValue::String(class_name.to_string()))])
    }

    #[test]
    fn authored_button_background_wins_over_ua_state_defaults() {
        let rules = [css_rule(".btn", &[("background-color", "#0000ff")])];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.bg_color, parse_color("#0000ff").unwrap());
        assert!(node.hover_style.is_none(), "UA hover background must not override author base");
        let active = node.active_style.expect("UA active bevel should remain");
        assert_eq!(active.bg_color, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(active.border_top_color, parse_color("#545454"));
        assert_eq!(active.border_left_color, parse_color("#545454"));
        assert_eq!(active.border_right_color, parse_color("#a8a8a8"));
        assert_eq!(active.border_bottom_color, parse_color("#a8a8a8"));
    }

    #[test]
    fn button_defaults_use_browser_bevel() {
        let node = button_node(HashMap::new(), &[]);
        assert_eq!(node.style.border_width, Length::Px(2.0));
        assert_eq!(node.style.border_top_color, parse_color("#a8a8a8"));
        assert_eq!(node.style.border_left_color, parse_color("#a8a8a8"));
        assert_eq!(node.style.border_right_color, parse_color("#545454"));
        assert_eq!(node.style.border_bottom_color, parse_color("#545454"));
    }

    fn input_node(
        props: HashMap<String, JsxPropValue>,
        rules: &[(String, morph_parser::CssRule)],
    ) -> IRNode {
        IRBuilder::new().build_node(
            &morph_parser::JsxNode::Element {
                tag: "input".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        )
    }

    #[test]
    fn unstyled_input_background_is_transparent_by_default() {
        // Deliberate deviation from the browser's white field: an
        // unstyled input (e.g. a bare type=range slider) shows its
        // container instead of a white slab.
        let node = input_node(HashMap::new(), &[]);
        assert_eq!(node.style.bg_color, [0.0, 0.0, 0.0, 0.0]);

        // An explicit author background still wins over the UA default.
        let rules = [css_rule(".search-input", &[("background", "#020612")])];
        let node = input_node(button_props("search-input"), &rules);
        assert_eq!(node.style.bg_color, parse_color("#020612").unwrap());
    }

    #[test]
    fn attribute_selector_matches_range_inputs_only() {
        let rules = [css_rule(
            "input[type=\"range\"]",
            &[("height", "4px"), ("accent-color", "#38bdf8")],
        )];
        let mut props = HashMap::new();
        props.insert("type".to_string(), JsxPropValue::String("range".to_string()));
        props.insert("min".to_string(), JsxPropValue::String("10".to_string()));
        props.insert("max".to_string(), JsxPropValue::String("200".to_string()));
        props.insert("step".to_string(), JsxPropValue::String("5".to_string()));
        let node = input_node(props, &rules);
        assert_eq!(node.style.height, Some(Length::Px(4.0)));
        assert_eq!(node.style.accent_color, Some(parse_color("#38bdf8").unwrap()));
        assert_eq!(node.attrs.get("min").map(String::as_str), Some("10"));
        assert_eq!(node.attrs.get("max").map(String::as_str), Some("200"));
        assert_eq!(node.attrs.get("step").map(String::as_str), Some("5"));

        // A text input must not pick up the range-only declarations.
        let text = input_node(HashMap::new(), &rules);
        assert_eq!(text.style.height, None);
        assert_eq!(text.style.accent_color, None);
    }

    #[test]
    fn dynamic_class_candidates_cover_data_driven_tokens() {
        let rules = [
            css_rule(".media-thumb", &[("border-radius", "5px")]),
            css_rule(
                ".thumb-cyan",
                &[("background", "linear-gradient(135deg, #0c4a6e, #0284c7)")],
            ),
            css_rule(".clip.selected", &[("border-color", "#ffffff")]),
        ];
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            JsxPropValue::Template("`media-thumb ${item.thumb}`".to_string()),
        );
        let node = button_node(props, &rules);
        assert!(!node.reactive_class.is_empty(), "template className is reactive");
        let cyan = node
            .dynamic_class_rules
            .iter()
            .find(|r| r.required_classes == ["thumb-cyan"])
            .expect("thumb-cyan candidate precompiled");
        assert!(
            cyan.styles
                .iter()
                .any(|(p, v)| p == "background" && v.contains("gradient(")),
            "{cyan:?}"
        );

        // Compound selectors require all of their tokens.
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            JsxPropValue::Expr("sel ? \"clip selected\" : \"clip\"".to_string()),
        );
        let node = button_node(props, &rules);
        assert!(
            node.dynamic_class_rules
                .iter()
                .any(|r| r.required_classes == ["clip", "selected"]),
            "{:?}",
            node.dynamic_class_rules
        );
    }

    #[test]
    fn unstyled_button_keeps_ua_state_defaults() {
        let node = button_node(HashMap::new(), &[]);
        let hover = node.hover_style.expect("UA hover style");
        assert_eq!(hover.bg_color, parse_color("#e6e6e6").unwrap());
        let active = node.active_style.expect("UA active style");
        assert_eq!(active.bg_color, parse_color("#d4d4d4").unwrap());
        assert_eq!(active.border_top_color, parse_color("#545454"));
        assert_eq!(active.border_left_color, parse_color("#545454"));
        assert_eq!(active.border_right_color, parse_color("#a8a8a8"));
        assert_eq!(active.border_bottom_color, parse_color("#a8a8a8"));
    }

    #[test]
    fn author_state_rules_still_override_ua_defaults() {
        let rules = [
            css_rule(".btn", &[("background-color", "#0000ff")]),
            css_rule(".btn:hover", &[("background-color", "#00ff00")]),
            css_rule(".btn:active", &[("background-color", "#ff0000")]),
        ];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.bg_color, parse_color("#0000ff").unwrap());
        let hover = node.hover_style.expect("author hover style");
        assert_eq!(hover.bg_color, parse_color("#00ff00").unwrap());
        let active = node.active_style.expect("author active style");
        assert_eq!(active.bg_color, parse_color("#ff0000").unwrap());
        assert_eq!(active.border_top_color, parse_color("#545454"));
    }

    #[test]
    fn author_shorthand_background_suppresses_ua_state_background() {
        let rules = [css_rule(".btn", &[("background", "#0000ff")])];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.bg_color, parse_color("#0000ff").unwrap());
        assert!(node.hover_style.is_none());
        let active = node.active_style.expect("UA active border-color should remain");
        assert_eq!(active.bg_color, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn author_border_shorthand_suppresses_ua_active_border() {
        let rules = [css_rule(".btn", &[("border", "1px solid #123456")])];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.border_top_color, None);
        let active = node.active_style.expect("UA active background should remain");
        assert_eq!(active.bg_color, parse_color("#d4d4d4").unwrap());
        assert_eq!(active.border_color, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(active.border_top_color, None);
        assert_eq!(active.border_bottom_color, None);
    }

    #[test]
    fn author_border_color_clears_ua_bevel() {
        let rules = [css_rule(".btn", &[("border-color", "#123456")])];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.border_color, parse_color("#123456").unwrap());
        assert_eq!(node.style.border_top_color, None);
        assert_eq!(node.style.border_right_color, None);
        assert_eq!(node.style.border_bottom_color, None);
        assert_eq!(node.style.border_left_color, None);
        let active = node.active_style.expect("UA active background should remain");
        assert_eq!(active.border_top_color, None);
        assert_eq!(active.border_right_color, None);
        assert_eq!(active.border_bottom_color, None);
        assert_eq!(active.border_left_color, None);
    }

    #[test]
    fn author_side_border_color_overrides_only_that_side() {
        let rules = [css_rule(".btn", &[("border-top-color", "#123456")])];
        let node = button_node(button_props("btn"), &rules);
        assert_eq!(node.style.border_top_color, parse_color("#123456"));
        assert_eq!(node.style.border_left_color, parse_color("#a8a8a8"));
        assert_eq!(node.style.border_right_color, parse_color("#545454"));
        assert_eq!(node.style.border_bottom_color, parse_color("#545454"));
        let active = node.active_style.expect("UA active background should remain");
        assert_eq!(active.border_top_color, None);
        assert_eq!(active.border_left_color, parse_color("#545454"));
        assert_eq!(active.border_right_color, parse_color("#a8a8a8"));
        assert_eq!(active.border_bottom_color, parse_color("#a8a8a8"));
    }

    #[test]
    fn tailwind_and_inline_backgrounds_suppress_ua_state_background() {
        let node = button_node(button_props("bg-blue-500"), &[]);
        assert_eq!(node.style.bg_color, parse_color("#3b82f6").unwrap());
        assert!(node.hover_style.is_none());
        assert_eq!(
            node.active_style.expect("UA active border-color").bg_color,
            [0.0, 0.0, 0.0, 0.0]
        );

        use morph_parser::StyleValue;
        let style = HashMap::from([(
            "background-color".to_string(),
            StyleValue::Static("#0000ff".to_string()),
        )]);
        let node =
            button_node(HashMap::from([("style".to_string(), JsxPropValue::Style(style))]), &[]);
        assert_eq!(node.style.bg_color, parse_color("#0000ff").unwrap());
        assert!(node.hover_style.is_none());

        let style = HashMap::from([(
            "background-color".to_string(),
            StyleValue::Expr("accent".to_string()),
        )]);
        let node =
            button_node(HashMap::from([("style".to_string(), JsxPropValue::Style(style))]), &[]);
        assert!(node.reactive_style.contains_key("background-color"));
        assert!(node.hover_style.is_none());
    }

    #[test]
    fn embedded_logic_transpiles_to_cpp_premain() {
        use morph_parser::{
            ComponentConst, InnerFunction, MxComponent, MxEffect, MxSource, StateVar,
        };
        let source = MxSource {
            filename: "app.mx".to_string(),
            imports: Vec::new(),
            window_config: None,
            jsx_spread_issues: Vec::new(),
            components: vec![MxComponent {
                name: "App".to_string(),
                exported: true,
                event_subs: Vec::new(),
                is_default: true,
                props_param: String::new(),
                props: Vec::new(),
                rest_prop: None,
                params: Vec::new(),
                jsx: morph_parser::JsxNode::Text("hi".to_string()),
                state_vars: vec![StateVar {
                    getter: "count".to_string(),
                    setter: "setCount".to_string(),
                    init: "0".to_string(),
                    type_arg: None,
                }],
                refs: Vec::new(),
                effects: vec![
                    MxEffect {
                        callback: "() => { console.log(count); }".to_string(),
                        deps: "[]".to_string(),
                    },
                    MxEffect {
                        callback: "() => { console.log(count); }".to_string(),
                        deps: "[count]".to_string(),
                    },
                ],
                inner_functions: vec![InnerFunction {
                    name: "doLogin".to_string(),
                    source: "function doLogin() { setCount(count + 1); }".to_string(),
                    exported: false,
                }],
                consts: vec![
                    ComponentConst {
                        name: "doubled".to_string(),
                        rhs: "count * 2".to_string(),
                        local_bindings: Vec::new(),
                    },
                    ComponentConst {
                        name: "found".to_string(),
                        rhs: "[3, 1].find((x) => x > 2)".to_string(),
                        local_bindings: Vec::new(),
                    },
                ],
                console_logs: vec!["body log".to_string()],
                body_stmts: Vec::new(),
                mutable_locals: Vec::new(),
            }],
            shared_bindings: Vec::new(),
            event_bindings: Vec::new(),
            state_vars: Vec::new(),
            effects: Vec::new(),
            inner_functions: Vec::new(),
            function_declarations: vec![InnerFunction {
                name: "helper".to_string(),
                source: "function helper() { return 1; }".to_string(),
                exported: false,
            }],
            class_declarations: Vec::new(),
            enum_declarations: Vec::new(),
            exported_vars: Vec::new(),
            named_exports: Vec::new(),
            default_export: None,
            re_exports: Vec::new(),
            global_vars: vec!["const API_URL = \"https://api.test\";".to_string()],
            global_var_names: vec!["API_URL".to_string()],
            module_statements: Vec::new(),
            global_var_types: HashMap::new(),
            console_logs: vec!["module log".to_string()],
            extra_headers: Vec::new(),
            cpp_imports: Vec::new(),
        };
        let windows = IRBuilder::new().build(&source, &[], &HashMap::new());
        assert_eq!(windows.len(), 1);
        let win = &windows[0];
        let premain = win.premain_functions.join("\n");
        // Raw JS must never reach the app TU: functions are transpiled and
        // stripped of internal linkage, consts become reactive lambdas.
        assert!(premain.contains("void doLogin()"), "handler transpiled: {premain}");
        assert!(premain.contains("int64_t helper"), "module fn transpiled: {premain}");
        assert!(premain.contains("API_URL"), "global transpiled: {premain}");
        assert!(!premain.contains("function "), "no raw JS: {premain}");
        assert!(
            premain.contains("auto doubled = []() { return ("),
            "const is reactive lambda: {premain}"
        );
        assert!(premain.contains("__st_count.get()"), "ambient state mapped: {premain}");
        assert!(!premain.contains("static "), "external linkage: {premain}");
        // A const expression that compares values carries the comparison
        // helpers; the IR builder must keep them at namespace scope.
        assert!(premain.contains("namespace morph::js_cmp"), "comparison helpers: {premain}");
        assert!(
            premain.contains("auto found = []() { return ("),
            "comparison const is reactive lambda: {premain}"
        );
        assert_eq!(win.reactive_consts, vec!["doubled".to_string(), "found".to_string()]);
        // Effects carry transpiled lambdas, not JS callbacks.
        assert_eq!(win.effect_decls.len(), 2);
        assert!(win.effect_decls[0].get("lambda").unwrap().starts_with('['));
        assert!(!win.effect_decls[0].get("lambda").unwrap().contains("=>"));
        assert_eq!(win.effect_decls[0].get("deps").unwrap(), "[]");
        assert_eq!(win.effect_decls[1].get("deps").unwrap(), "[count]");
        // Snippet headers (e.g. <print> for console.log) merge upward.
        assert!(win.extra_headers.iter().any(|h| h.contains("print")), "{:?}", win.extra_headers);
        // Logs merge: module first, then component body.
        assert_eq!(win.startup_logs, vec!["module log".to_string(), "body log".to_string()]);
    }

    #[test]
    fn box_shorthands_expand_per_side() {
        use Length::*;
        assert_eq!(parse_box_sides("18px"), Some([Px(18.0), Px(18.0), Px(18.0), Px(18.0)]));
        assert_eq!(parse_box_sides("10px 6px"), Some([Px(10.0), Px(6.0), Px(10.0), Px(6.0)]));
        assert_eq!(
            parse_box_sides("36px 32px 28px 32px"),
            Some([Px(36.0), Px(32.0), Px(28.0), Px(32.0)])
        );
        assert_eq!(parse_box_sides("1px 2px 3px"), Some([Px(1.0), Px(2.0), Px(3.0), Px(2.0)]));
        assert_eq!(parse_box_sides("10% 2rem"), Some([Pct(10.0), Rem(2.0), Pct(10.0), Rem(2.0)]));
        assert_eq!(parse_box_sides("10px auto"), None);
        assert_eq!(parse_box_sides("-5px"), None);
        assert_eq!(parse_box_sides("10px -2px"), None);
        assert_eq!(parse_box_sides(""), None);
        assert_eq!(parse_border_radius("16px"), Some([Px(16.0), Px(16.0), Px(16.0), Px(16.0)]));
        let mut style = IRStyle::default();
        style.padding = [Px(4.0), Px(4.0), Px(4.0), Px(4.0)];
        assert_eq!(apply_css_prop(&mut style, "padding", "-5px"), None);
        assert_eq!(style.padding, [Px(4.0), Px(4.0), Px(4.0), Px(4.0)]);
        assert_eq!(apply_css_prop(&mut style, "padding-left", "-1em"), None);
        assert_eq!(style.padding[3], Px(4.0));
        assert_eq!(apply_css_prop(&mut style, "padding", "0 2px"), Some("padding"));
        assert_eq!(style.padding, [Px(0.0), Px(2.0), Px(0.0), Px(2.0)]);
        assert_eq!(parse_border_radius("4px 16px"), Some([Px(4.0), Px(16.0), Px(4.0), Px(16.0)]));
        assert_eq!(
            parse_border_radius("4px 16px 28px 40px"),
            Some([Px(4.0), Px(16.0), Px(28.0), Px(40.0)])
        );
        assert_eq!(
            parse_border_radius("10px 20px / 30px 40px"),
            Some([Px(10.0), Px(20.0), Px(10.0), Px(20.0)])
        );
        assert_eq!(parse_border_radius("50%"), Some([Pct(50.0), Pct(50.0), Pct(50.0), Pct(50.0)]));
        assert_eq!(parse_border_radius("10px auto"), None);
    }

    #[test]
    fn margin_longhand_clears_auto() {
        let mut style = IRStyle::default();
        assert_eq!(apply_css_prop(&mut style, "margin", "auto"), Some("margin"));
        assert_eq!(style.margin_auto, [true, true, true, true]);
        assert_eq!(apply_css_prop(&mut style, "margin-left", "10px"), Some("margin"));
        assert_eq!(style.margin[3], Length::Px(10.0));
        assert_eq!(style.margin_auto, [true, true, true, false]);
        assert_eq!(apply_css_prop(&mut style, "margin-left", "auto"), Some("margin"));
        assert_eq!(style.margin_auto, [true, true, true, true]);
    }

    #[test]
    fn length_units_parse_like_browsers() {
        use Length::*;
        assert_eq!(parse_length("12px"), Some(Px(12.0)));
        assert_eq!(parse_length("12"), Some(Px(12.0)));
        assert_eq!(parse_length("0"), Some(Px(0.0)));
        assert_eq!(parse_length("50%"), Some(Pct(50.0)));
        assert_eq!(parse_length("1.5em"), Some(Em(1.5)));
        assert_eq!(parse_length("2rem"), Some(Rem(2.0)));
        assert_eq!(parse_length("10vw"), Some(Vw(10.0)));
        assert_eq!(parse_length("20vh"), Some(Vh(20.0)));
        assert_eq!(parse_length("5vmin"), Some(Vmin(5.0)));
        assert_eq!(parse_length("5vmax"), Some(Vmax(5.0)));
        assert_eq!(parse_length("3ch"), Some(Ch(3.0)));
        assert_eq!(parse_length("2ex"), Some(Ex(2.0)));
        assert_eq!(parse_length("10DVW"), Some(Vw(10.0)));
        assert_eq!(parse_length("10svh"), Some(Vh(10.0)));
        // Physical units fold to px at 96dpi.
        assert_eq!(parse_length("1in"), Some(Px(96.0)));
        assert_eq!(parse_length("2.54cm"), Some(Px(96.0)));
        assert_eq!(parse_length("25.4mm"), Some(Px(96.0)));
        assert_eq!(parse_length("72pt"), Some(Px(96.0)));
        assert_eq!(parse_length("6pc"), Some(Px(96.0)));
        // Case-insensitive; bare words and garbage drop.
        assert_eq!(parse_length("10PX"), Some(Px(10.0)));
        assert_eq!(parse_length("auto"), None);
        assert_eq!(parse_length("system"), None);
        assert_eq!(parse_length("10pxx"), None);
        assert_eq!(parse_length(""), None);
        // Serializer round-trip spellings.
        assert_eq!(Length::Pct(50.0).to_css(), "50%");
        assert_eq!(Length::Em(1.5).to_css(), "1.5em");
        assert_eq!(Length::Vw(10.0).to_css(), "10vw");
        assert_eq!(Length::Px(12.0).to_css(), "12");
    }

    #[test]
    fn gap_shorthand_keeps_two_axes() {
        let mut style = IRStyle::default();
        assert_eq!(apply_css_prop(&mut style, "gap", "10px"), Some("gap"));
        assert_eq!(style.gap, Length::Px(10.0));
        assert_eq!(style.row_gap, None);
        assert_eq!(style.column_gap, None);

        assert_eq!(apply_css_prop(&mut style, "gap", "10px 14px"), Some("gap"));
        assert_eq!(style.row_gap, Some(Length::Px(10.0)));
        assert_eq!(style.column_gap, Some(Length::Px(14.0)));

        assert_eq!(apply_css_prop(&mut style, "gap", "10px 14px 20px"), None);
    }

    #[test]
    fn flex_and_border_shorthands_map() {
        let builder = IRBuilder::new();
        let mut style = IRStyle::default();
        apply_css_prop(&mut style, "flex-grow", "1");
        apply_css_prop(&mut style, "flex-shrink", "0");
        assert_eq!(style.flex_grow, 1.0);
        assert_eq!(style.flex_shrink, 0.0);
        apply_css_prop(&mut style, "flex", "2");
        assert_eq!(style.flex_grow, 2.0);
        assert_eq!(style.flex_shrink, 1.0);
        assert_eq!(style.flex_basis, "0%");
        // Lightning CSS canonicalizes these before the builder sees them:
        // a bare basis implies `1 1`, and `grow basis` drops the implicit
        // shrink 1 from the serialized shorthand.
        apply_css_prop(&mut style, "flex", "0 100px");
        assert_eq!(style.flex_grow, 0.0);
        assert_eq!(style.flex_shrink, 1.0);
        assert_eq!(style.flex_basis, "100px");
        apply_css_prop(&mut style, "flex", "30px");
        assert_eq!(style.flex_grow, 1.0);
        assert_eq!(style.flex_shrink, 1.0);
        assert_eq!(style.flex_basis, "30px");
        apply_css_prop(&mut style, "flex", "2 3");
        assert_eq!(style.flex_grow, 2.0);
        assert_eq!(style.flex_shrink, 3.0);
        assert_eq!(style.flex_basis, "0%");
        apply_css_prop(&mut style, "flex", "1 0 30px");
        assert_eq!(style.flex_grow, 1.0);
        assert_eq!(style.flex_shrink, 0.0);
        assert_eq!(style.flex_basis, "30px");
        // Negative grow/shrink and surplus values are invalid.
        apply_css_prop(&mut style, "flex", "-1");
        assert_eq!(style.flex_grow, 1.0);
        apply_css_prop(&mut style, "flex", "1 2 3 4");
        assert_eq!(style.flex_grow, 1.0);
        apply_css_prop(&mut style, "border", "1px solid #232b3d");
        assert_eq!(style.border_width, Length::Px(1.0));
        assert_eq!(style.border_style, "solid");
        assert!(style.border_color[0] > 0.1 && style.border_color[0] < 0.2);
        apply_css_prop(&mut style, "margin-top", "50px");
        apply_css_prop(&mut style, "padding-left", "6px");
        assert_eq!(style.margin[0], Length::Px(50.0));
        assert_eq!(style.padding[3], Length::Px(6.0));
        // Relative units land on every box property, not just insets.
        apply_css_prop(&mut style, "margin-top", "10%");
        assert_eq!(style.margin[0], Length::Pct(10.0));
        apply_css_prop(&mut style, "padding-left", "2rem");
        assert_eq!(style.padding[3], Length::Rem(2.0));
        apply_css_prop(&mut style, "gap", "5vw");
        assert_eq!(style.gap, Length::Vw(5.0));
        apply_css_prop(&mut style, "font-size", "1.5em");
        assert_eq!(style.font_size, Length::Em(1.5));
        apply_css_prop(&mut style, "min-width", "50vmin");
        assert_eq!(style.min_width, Some(Length::Vmin(50.0)));
        apply_css_prop(&mut style, "border-width", "50%");
        assert_eq!(style.border_width, Length::Px(1.0));
        let _ = builder;
    }

    #[test]
    fn border_side_shorthands_map() {
        let mut style = IRStyle::default();
        assert_eq!(
            apply_css_prop(&mut style, "border-top", "1px dashed #1c2942"),
            Some("border_top_width")
        );
        assert_eq!(style.border_top_width, Some(Length::Px(1.0)));
        assert_eq!(style.border_top_style.as_deref(), Some("dashed"));
        assert!(style.border_top_color.is_some());
        // Other sides untouched.
        assert!(style.border_right_width.is_none());
        assert!(style.border_bottom_width.is_none());
        assert!(style.border_left_width.is_none());
        // Parts in any order, partial declarations keep the rest.
        assert_eq!(
            apply_css_prop(&mut style, "border-bottom", "red 2px"),
            Some("border_bottom_width")
        );
        assert_eq!(style.border_bottom_width, Some(Length::Px(2.0)));
        assert_eq!(style.border_bottom_color, Some([1.0, 0.0, 0.0, 1.0]));
        assert!(style.border_bottom_style.is_none());
        apply_css_prop(&mut style, "border-left", "solid");
        assert_eq!(style.border_left_style.as_deref(), Some("solid"));
        assert!(style.border_left_width.is_none());
    }

    #[test]
    fn static_class_names_stay_out_of_reactive_class() {
        // `key op` with an `op` signal must survive verbatim; only
        // className={...} becomes a reactive expression.
        let builder = IRBuilder::new();
        let mut props = HashMap::new();
        props.insert("className".to_string(), JsxPropValue::String("key op".to_string()));
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "button".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &[],
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert!(node.reactive_class.is_empty());
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            JsxPropValue::Expr("op === 1 ? \"a\" : \"b\"".to_string()),
        );
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "button".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &[],
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert!(!node.reactive_class.is_empty());
    }

    #[test]
    fn inline_style_expressions_become_reactive_styles() {
        use morph_parser::StyleValue;
        let builder = IRBuilder::new();
        let mut style = HashMap::new();
        style.insert(
            "color".to_string(),
            StyleValue::Expr("theme == \"dark\" ? \"#ffffff\" : \"#000000\"".to_string()),
        );
        style.insert("padding".to_string(), StyleValue::Static("8px".to_string()));
        let mut props = HashMap::new();
        props.insert("style".to_string(), JsxPropValue::Style(style));
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "div".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &[],
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert_eq!(
            node.reactive_style.get("color").map(String::as_str),
            Some("theme == \"dark\" ? \"#ffffff\" : \"#000000\"")
        );
        assert!(!node.reactive_style.contains_key("padding"));
    }

    #[test]
    fn css_custom_properties_resolve_from_root() {
        // Regression: `:root` custom properties were never harvested, so
        // every `var(--x)` declaration failed its value parser and was
        // silently dropped (transparent panels, missing accents).
        let css = morph_parser::parse_css(
            ":root { --panel: #060b19; --line: rgba(1, 2, 3, 0.5); --alias: var(--panel); } \
             .panel { background: var(--panel); border: 1px solid var(--line); } \
             .alias { background: var(--alias); } \
             .fb { color: var(--missing, #ffffff); } \
             .gone { color: var(--missing); }",
        )
        .unwrap();
        let (rules, _) = resolve_css_vars(&css.rules, &css.keyframes);
        let style_for = |selector: &str| {
            let mut style = IRStyle::new();
            let (_, rule) = rules.iter().find(|(s, _)| s == selector).unwrap();
            for (prop, value) in &rule.properties {
                apply_css_prop(&mut style, prop, value);
            }
            style
        };
        let panel = style_for(".panel");
        assert_eq!(panel.bg_color, parse_color("#060b19").unwrap(), "var() background");
        let expect_border = parse_color("rgba(1, 2, 3, 0.5)").unwrap();
        for (got, want) in panel.border_color.iter().zip(expect_border.iter()) {
            assert!((got - want).abs() < 0.01, "var() inside shorthand: {got} vs {want}");
        }
        assert_eq!(
            style_for(".alias").bg_color,
            parse_color("#060b19").unwrap(),
            "var() referencing var()"
        );
        assert_eq!(
            style_for(".fb").color,
            parse_color("#ffffff").unwrap(),
            "var() fallback"
        );
        assert_eq!(
            style_for(".gone").color,
            IRStyle::new().color,
            "unresolved var() declaration dropped"
        );
    }

    #[test]
    fn aspect_ratio_parses_to_canonical_text() {
        let mut style = IRStyle::new();
        assert_eq!(
            apply_css_prop(&mut style, "aspect-ratio", "16 / 9"),
            Some("aspect_ratio")
        );
        assert_eq!(style.aspect_ratio.as_deref(), Some("16 / 9"));
        assert_eq!(
            apply_css_prop(&mut style, "aspect-ratio", "1.5"),
            Some("aspect_ratio")
        );
        assert_eq!(style.aspect_ratio.as_deref(), Some("1.5 / 1"));
        assert_eq!(
            apply_css_prop(&mut style, "aspect-ratio", "auto"),
            Some("aspect_ratio")
        );
        assert_eq!(style.aspect_ratio, None);
        assert_eq!(apply_css_prop(&mut style, "aspect-ratio", "wide"), None);
    }

    #[test]
    fn static_template_text_keeps_always_present_classes() {
        assert_eq!(
            static_template_text("`media-thumb ${item.thumb}`").as_deref(),
            Some("media-thumb ")
        );
        assert_eq!(
            static_template_text("`a ${cond ? \"x\" : \"y\"} b`").as_deref(),
            Some("a  b")
        );
        assert_eq!(static_template_text("\"plain\""), None);
    }

    #[test]
    fn template_className_analyzes_ternary_branches() {
        use morph_parser::{MxComponent, MxSource, StateVar};
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            JsxPropValue::Template(
                "`header ${theme == \"light\" ? \"bg-white\" : \"bg-gray-900\"}`".to_string(),
            ),
        );
        let source = MxSource {
            filename: "app.mx".to_string(),
            imports: Vec::new(),
            window_config: None,
            jsx_spread_issues: Vec::new(),
            components: vec![MxComponent {
                name: "App".to_string(),
                exported: true,
                event_subs: Vec::new(),
                is_default: true,
                props_param: String::new(),
                props: Vec::new(),
                rest_prop: None,
                params: Vec::new(),
                jsx: morph_parser::JsxNode::Element {
                    tag: "div".to_string(),
                    props,
                    children: Vec::new(),
                    self_closing: true,
                    line: 0,
                    col: 0,
                },
                state_vars: vec![StateVar {
                    getter: "theme".to_string(),
                    setter: "setTheme".to_string(),
                    init: "\"light\"".to_string(),
                    type_arg: None,
                }],
                refs: Vec::new(),
                effects: Vec::new(),
                inner_functions: Vec::new(),
                consts: Vec::new(),
                console_logs: Vec::new(),
                body_stmts: Vec::new(),
                mutable_locals: Vec::new(),
            }],
            shared_bindings: Vec::new(),
            event_bindings: Vec::new(),
            state_vars: Vec::new(),
            effects: Vec::new(),
            inner_functions: Vec::new(),
            function_declarations: Vec::new(),
            class_declarations: Vec::new(),
            enum_declarations: Vec::new(),
            exported_vars: Vec::new(),
            named_exports: Vec::new(),
            default_export: None,
            re_exports: Vec::new(),
            global_vars: Vec::new(),
            global_var_names: Vec::new(),
            module_statements: Vec::new(),
            global_var_types: HashMap::new(),
            console_logs: Vec::new(),
            extra_headers: Vec::new(),
            cpp_imports: Vec::new(),
        };
        let windows = IRBuilder::new().build(&source, &[], &HashMap::new());
        let node = &windows[0].nodes[0];
        assert_eq!(node.class_conditional_effects.len(), 1);
        let fx = &node.class_conditional_effects[0];
        assert!(fx.condition.contains("__st_theme"), "cond mapped: {}", fx.condition);
        assert_eq!(fx.on_styles.get("background-color").map(String::as_str), Some("#ffffff"));
        assert_eq!(fx.off_styles.get("background-color").map(String::as_str), Some("#111827"));
        assert!(!node.reactive_class.is_empty());
    }

    #[test]
    fn animation_shorthand_parses_and_filters_unknown_keyframes() {
        use morph_parser::{CssKeyframe, CssRule};
        let rules = vec![(
            ".pulse".to_string(),
            CssRule {
                selector: ".pulse".to_string(),
                properties: [(
                    "animation".to_string(),
                    "pulse 2s ease-in-out infinite".to_string(),
                )]
                .into_iter()
                .collect(),
                media: None,
            },
        )];
        let mut keyframes = HashMap::new();
        keyframes.insert("pulse".to_string(), Vec::<CssKeyframe>::new());
        let mut props = HashMap::new();
        props.insert("className".to_string(), JsxPropValue::String("pulse".to_string()));
        let jsx = morph_parser::JsxNode::Element {
            tag: "div".to_string(),
            props,
            children: Vec::new(),
            self_closing: true,
            line: 0,
            col: 0,
        };
        let builder = IRBuilder::new();
        let node = builder.build_node(
            &jsx,
            &rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &keyframes,
        );
        assert_eq!(node.animations.len(), 1);
        let anim = &node.animations[0];
        assert_eq!(anim.name, "pulse");
        assert_eq!(anim.duration, 2.0);
        assert_eq!(anim.easing, "ease-in-out");
        assert_eq!(anim.iterations, -1.0);
        // Unknown keyframe names are dropped like browsers do.
        let rules = vec![(
            ".ghost".to_string(),
            CssRule {
                selector: ".ghost".to_string(),
                properties: [("animation".to_string(), "nope 1s linear infinite".to_string())]
                    .into_iter()
                    .collect(),
                media: None,
            },
        )];
        let mut props = HashMap::new();
        props.insert("className".to_string(), JsxPropValue::String("ghost".to_string()));
        let jsx = morph_parser::JsxNode::Element {
            tag: "div".to_string(),
            props,
            children: Vec::new(),
            self_closing: true,
            line: 0,
            col: 0,
        };
        let node = builder.build_node(
            &jsx,
            &rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &keyframes,
        );
        assert!(node.animations.is_empty());
    }

    #[test]
    fn tailwind_class_names_flow_into_style() {
        let builder = IRBuilder::new();
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            JsxPropValue::String("bg-red-500 text-lg".to_string()),
        );
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "div".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &[],
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert!((node.style.bg_color[0] - 0xef as f32 / 255.0).abs() < 0.001);
        assert!((node.style.bg_color[1] - 0x44 as f32 / 255.0).abs() < 0.001);
        assert_eq!(node.style.bg_color[3], 1.0);
        assert_eq!(node.style.font_size, Length::Px(18.0));
    }
}

#[cfg(test)]
mod component_tests {
    use super::*;
    use std::fmt::Write as _;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("morph_ir_comp_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut f = String::new();
        write!(f, "{content}").unwrap();
        std::fs::write(p, f).unwrap();
    }

    const APP: &str = r#"
import { morphState } from 'morph'
import Counter from './Counter.mx'
import { Badge } from './Badge.mx'

export const windowConfig = { title: "Comp", width: 400, height: 300 }

export default function App() {
  const [total, setTotal] = morphState(0)
  function handleReset() { setTotal(0) }
  return (
    <body>
      <div>{total}</div>
      <Counter label="A" step={1} onStep={setTotal} />
      <Counter label="B" step={2} onStep={setTotal} />
      <Badge text={total} />
      <button onClick={() => handleReset()}>reset</button>
    </body>
  )
}
"#;

    const COUNTER: &str = r"
import { morphState } from 'morph'

export default function Counter(props: { label: string, step?: number, onStep: (v: number) => void }) {
  const [count, setCount] = morphState(0)
  function bump() { setCount(count + props.step) }
  return (
    <div>
      <span>{props.label}: {count}</span>
      <button onClick={() => bump()}>+</button>
      <button onClick={() => props.onStep(count)}>send</button>
    </div>
  )
}
";

    const BADGE: &str = r"
export function Badge(props: { text: number }) {
  return <span>total={props.text}</span>
}
";

    fn fixture_root(name: &str) -> PathBuf {
        let root = scratch(name);
        write_file(&root, "App.mx", APP);
        write_file(&root, "Counter.mx", COUNTER);
        write_file(&root, "Badge.mx", BADGE);
        root
    }

    fn build_root(root: &Path) -> Vec<IRWindow> {
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), root).unwrap();
        IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("build_with_graph")
    }

    fn find_node<'a>(node: &'a IRNode, node_type: &str) -> Option<&'a IRNode> {
        if node.node_type == node_type {
            return Some(node);
        }
        let nested = node
            .children
            .iter()
            .chain(node.then_nodes.iter())
            .chain(node.else_nodes.iter())
            .find_map(|child| find_node(child, node_type));
        nested.or_else(|| match &node.item_template {
            Some(template) => find_node(template, node_type),
            None => None,
        })
    }

    #[test]
    fn cpp_import_falls_back_to_project_root() {
        // Regression for docs/dev/bugs#3: `import { f } from 'cpp/x.cpp'`
        // resolves project-root-relative when the module-anchored candidate
        // does not exist (same two-anchor rule as CSS/TS imports).
        let root = scratch("cpp-root");
        write_file(
            &root,
            "src/App.mx",
            "import { Clock } from './components/Clock.mx'\nexport default function App() { return (<body><Clock /></body>) }",
        );
        write_file(
            &root,
            "src/components/Clock.mx",
            "import { osTime } from 'cpp/clock/clock.cpp'\nexport function Clock() { return (<div><text>{osTime()}</text></div>) }",
        );
        write_file(&root, "cpp/clock/clock.cpp", "JsString osTime() { return \"t\"; }\n");
        let graph = morph_parser::resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        let plain = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("build");
        let plain_path = plain[0].cpp_imports[0].get("path").cloned().unwrap_or_default();
        assert!(!Path::new(&plain_path).is_file(), "module-anchored miss: {plain_path}");
        let rooted = IRBuilder::new()
            .with_project_root(root.clone())
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect("build");
        let rooted_path = rooted[0].cpp_imports[0].get("path").cloned().unwrap_or_default();
        assert!(Path::new(&rooted_path).is_file(), "project-root hit: {rooted_path}");
        assert!(rooted_path.ends_with("cpp/clock/clock.cpp"), "{rooted_path}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn route_entry(id: &str) -> morph_parser::routes::RouteEntry {
        morph_parser::routes::RouteEntry {
            id: id.to_string(),
            rid: 0,
            file: PathBuf::from(format!("/src{id}/route.mx")),
            const_name: "kTest".to_string(),
            title: None,
            width: None,
            height: None,
            parent: String::new(),
            modal: false,
            role: String::new(),
            has_default_export: true,
            layouts: Vec::new(),
        }
    }

    const ROUTE: &str = r#"
export default function SettingsPage(props: { userId: number }) {
  const [tab, setTab] = morphState("general")
  return (
    <body>
      <div>{props.userId}</div>
      <div>{tab}</div>
      <button onClick={() => setTab("advanced")}>adv</button>
    </body>
  )
}
"#;

    #[test]
    fn route_build_allows_props_and_seeds_prop_locals() {
        let root = scratch("route_props");
        write_file(&root, "settings/route.mx", ROUTE);
        let graph = morph_parser::resolve_graph(&root.join("settings/route.mx"), &root).unwrap();
        let win = IRBuilder::new()
            .build_route(&graph, &route_entry("/settings"), &[], &HashMap::new())
            .expect("build_route");
        assert_eq!(win.window_id, "route:/settings");
        assert_eq!(win.route_props.len(), 1);
        assert_eq!(win.route_props[0]["name"], "userId");
        assert_eq!(win.route_props[0]["class"], "double");
        // State records identically (codegen interprets as context members).
        assert_eq!(getters(&win), vec!["tab"]);
        // Prop reads lower to the mount-prologue local, not a global.
        fn texts(node: &IRNode, out: &mut Vec<String>) {
            if !node.reactive_text.is_empty() {
                out.push(node.reactive_text.clone());
            }
            for ev in &node.events {
                out.push(ev.action.clone());
                out.push(ev.target.clone());
            }
            for child in node.children.iter().chain(node.then_nodes.iter()) {
                texts(child, out);
            }
        }
        let mut found = Vec::new();
        for node in &win.nodes {
            texts(node, &mut found);
        }
        for ed in &win.effect_decls {
            if let Some(lambda) = ed.get("lambda") {
                found.push(lambda.clone());
            }
        }
        for sub in &win.channel_subs {
            if let Some(body) = sub.get("body") {
                found.push(body.clone());
            }
        }
        found.extend(win.premain_functions.iter().cloned());
        assert!(found.iter().any(|t| t.contains("ctx->userId")), "{found:?}");
        // Root state reads stay bare in node IR (like entry IR keeps
        // `total`); the mount emission's state_map rewrites them to
        // `ctx->` — only build-time translations (premain, effects)
        // carry baked signal expressions.
        assert!(found.iter().any(|t| t == "tab"), "{found:?}");
        assert!(
            !found.iter().any(|t| t.contains("__st_")),
            "no entry globals in route IR: {found:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_build_rejects_missing_default_export() {
        let root = scratch("route_noexport");
        write_file(&root, "settings/route.mx", "export const x = 1;\n");
        let graph = morph_parser::resolve_graph(&root.join("settings/route.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_route(&graph, &route_entry("/settings"), &[], &HashMap::new())
            .unwrap_err();
        assert!(err.to_string().contains("mx-route-no-export"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn usewindow_const_stays_lazy_in_routes_and_entry() {
        let root = scratch("usewindow_lazy");
        write_file(
            &root,
            "add/route.mx",
            "import Nav from '../components/Nav.mx'\nexport default function Add() { return (<body><Nav /></body>) }",
        );
        write_file(
            &root,
            "components/Nav.mx",
            r#"
import { useWindow } from 'morph'
export default function Nav() {
  const win = useWindow();
  return (<div><button onClick={() => { win.navigate("/ledger"); win.title = "Ledger" }}>go</button></div>)
}
"#,
        );
        write_file(
            &root,
            "App.mx",
            "import Nav from './components/Nav.mx'\nexport default function App() { return (<body><Nav /></body>) }",
        );
        let mut graph = morph_parser::resolve_graph(&root.join("add/route.mx"), &root).unwrap();
        graph.set_ns_base(root.clone());
        let win = IRBuilder::new()
            .build_route(&graph, &route_entry("/add"), &[], &HashMap::new())
            .expect("build_route");
        assert!(
            win.premain_functions.iter().all(|p| !p.contains("__morph_current_window")),
            "no eager current-window in route premain: {:?}",
            win.premain_functions
        );
        let egraph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let ewin =
            &IRBuilder::new().build_with_graph(&egraph, &[], &HashMap::new()).expect("entry")[0];
        assert!(
            ewin.premain_functions.iter().all(|p| !p.contains("__morph_current_window")),
            "no eager current-window in entry premain: {:?}",
            ewin.premain_functions
        );
        let dumped = format!("{:?}", win.nodes);
        assert!(
            dumped.contains("__morph_current_window()")
                && dumped.contains("title")
                && dumped.contains("navigate(")
                && dumped.contains("ledger"),
            "handle call and title write keep the lazy placeholder for codegen: {dumped}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    const LINK_APP: &str = r#"
export default function App() {
  return (
    <body>
      <a href="/settings">plain</a>
      <a href="/settings" target="_blank" width={500}>popup</a>
      <a href="/settings" target="_blank" data={{ theme: "dark" }}>with data</a>
      <a href="/settings" target="_blank" parent="auto" modal role="popup">owned</a>
      <a href="https://example.com/help">help</a>
      <a>no href</a>
    </body>
  )
}
"#;

    #[test]
    fn link_href_desugars_to_placeholders() {
        let root = scratch("link_desugar");
        write_file(&root, "App.mx", LINK_APP);
        let win = &build_root(&root)[0];
        let mut targets = Vec::new();
        for node in &win.nodes {
            event_targets(node, &mut targets);
        }
        assert_eq!(targets.len(), 5, "{targets:?}");
        assert!(targets[0].contains("__w.navigate(\"/settings\")"), "{targets:?}");
        assert!(targets[1].contains("new Window(\"/settings\", {width: 500})"), "{targets:?}");
        assert!(targets[2].contains("data: { theme: \"dark\" }"), "{targets:?}");
        assert!(targets[3].contains("parent: \"auto\""), "{targets:?}");
        assert!(targets[3].contains("modal: true"), "{targets:?}");
        assert!(targets[3].contains("role: \"popup\""), "{targets:?}");
        assert!(
            targets[4].contains("__morph_open_browser(\"https://example.com/help\")"),
            "{targets:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn link_dynamic_href_is_hard_error() {
        let root = scratch("link_dyn");
        write_file(&root, "App.mx", "export default function App() { const u = \"/x\"; return (<body><a href={u}>x</a></body>) }\n");
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("must be a string literal"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn getters(win: &IRWindow) -> Vec<String> {
        win.state_vars.iter().map(|m| m.get("getter").cloned().unwrap_or_default()).collect()
    }

    fn reactive_texts(node: &IRNode, out: &mut Vec<String>) {
        if !node.reactive_text.is_empty() {
            out.push(node.reactive_text.clone());
        }
        for child in
            node.children.iter().chain(node.then_nodes.iter()).chain(node.else_nodes.iter())
        {
            reactive_texts(child, out);
        }
        if let Some(tmpl) = node.item_template.as_deref() {
            reactive_texts(tmpl, out);
        }
    }

    fn event_targets(node: &IRNode, out: &mut Vec<String>) {
        for ev in &node.events {
            out.push(ev.target.clone());
        }
        for child in
            node.children.iter().chain(node.then_nodes.iter()).chain(node.else_nodes.iter())
        {
            event_targets(child, out);
        }
        if let Some(tmpl) = node.item_template.as_deref() {
            event_targets(tmpl, out);
        }
    }

    #[test]
    fn instances_get_independent_state() {
        let root = fixture_root("basic_state");
        let windows = build_root(&root);
        assert_eq!(windows.len(), 1);
        let win = &windows[0];
        assert_eq!(win.title, "Comp");
        // Root state keeps its legacy name; each stateful instance is mangled.
        // (Badge is stateless — props don't create signals.)
        let mut g = getters(win);
        g.sort();
        assert_eq!(g, vec!["inst0_count", "inst1_count", "total"]);
        // Same init everywhere, distinct signals.
        for name in ["inst0_count", "inst1_count"] {
            let sv = win.state_vars.iter().find(|m| m["getter"] == name).unwrap();
            assert_eq!(sv["init"], "0");
        }
        // Per-instance helpers are mangled in premain; root helper is flat.
        let premain = win.premain_functions.join("\n");
        assert!(premain.contains("inst0_bump"), "{premain}");
        assert!(premain.contains("inst1_bump"), "{premain}");
        assert!(premain.contains("void handleReset()"), "{premain}");
        assert!(!premain.contains("void bump()"), "no unmangled bump: {premain}");
        // Instance bodies read their own (renamed) signals, not each other's
        // and never the bare name (the emitter maps `instN_count` to the
        // `__st_instN_count` signal from `window.state_vars`).
        let mut texts = Vec::new();
        for n in &win.nodes {
            reactive_texts(n, &mut texts);
        }
        assert!(texts.contains(&"inst0_count".to_string()), "{texts:?}");
        assert!(texts.contains(&"inst1_count".to_string()), "{texts:?}");
        assert!(!texts.contains(&"count".to_string()), "no bare count: {texts:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_item_components_own_state_and_helpers() {
        let root = scratch("list_item_state");
        write_file(
            &root,
            "Row.mx",
            r#"
import { morphState } from 'morph'

export function Row(props: { label: string }) {
  const [count, setCount] = morphState(0)
  function advance() { setCount(count + 1) }
  return (
    <div>
      <text>{props.label}: {count}</text>
      <button onClick={() => advance()}>+</button>
    </div>
  )
}
"#,
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { Row } from './Row.mx'

export default function App() {
  const items = [{ id: 1, label: "A" }, { id: 2, label: "B" }]
  return (<body>{items.map(item => <Row key={item.id} label={item.label} />)}</body>)
}
"#,
        );
        let win = &build_root(&root)[0];

        fn find_list(node: &IRNode) -> Option<&IRNode> {
            if node.node_type == "__list__" {
                return Some(node);
            }
            node.children
                .iter()
                .chain(node.then_nodes.iter())
                .chain(node.else_nodes.iter())
                .find_map(find_list)
        }
        let list = win.nodes.iter().find_map(find_list).expect("list node");

        // Component state lives on the row, not on a file-scope slot.
        assert!(win.state_vars.is_empty(), "{:?}", win.state_vars);
        assert_eq!(list.list_state_vars.len(), 1, "{:?}", list.list_state_vars);
        assert_eq!(list.list_state_vars[0].get("getter").map(String::as_str), Some("inst0_count"));
        assert_eq!(list.list_state_vars[0].get("init").map(String::as_str), Some("0"));

        // Helpers follow the same scope instead of leaking to `premain`.
        assert_eq!(list.list_helper_fns.len(), 1, "{:?}", list.list_helper_fns);
        assert!(list.list_helper_fns[0].contains("inst0_advance"), "{:?}", list.list_helper_fns);
        assert!(!win.premain_functions.iter().any(|f| f.contains("inst0_advance")));

        let mut texts = Vec::new();
        let mut targets = Vec::new();
        reactive_texts(list, &mut texts);
        event_targets(list, &mut targets);
        assert!(texts.iter().any(|t| t.contains("inst0_count")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("__it[\"label\"]")), "{texts:?}");
        assert!(targets.iter().any(|t| t.contains("inst0_advance")), "{targets:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn state_and_fn_props_bind_reactively() {
        let root = fixture_root("basic_props");
        let win = &build_root(&root)[0];
        let mut texts = Vec::new();
        let mut targets = Vec::new();
        for n in &win.nodes {
            reactive_texts(n, &mut texts);
            event_targets(n, &mut targets);
        }
        // `text={total}` inlines the parent signal read into the child.
        assert!(
            texts.iter().any(|t| t.contains("__st_total.get()")),
            "parent signal read inlined: {texts:?}"
        );
        // `onStep={setTotal}` inlines the parent setter into the child handler.
        assert!(
            targets.iter().any(|t| t.contains("__st_total.set")),
            "parent setter inlined: {targets:?}"
        );
        // String literal props inline quoted.
        assert!(texts.iter().any(|t| t.contains("\"A\"") || t.contains("\"B\"")), "{texts:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_component_expands_without_import() {
        let root = scratch("local");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  return (
    <body>
      <Helper msg="hi" />
    </body>
  )
}

function Helper(props: { msg: string }) {
  return <span>{props.msg}</span>
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        // One window, one root; Helper is not a second root.
        assert_eq!(win.nodes.len(), 1);
        let mut texts = Vec::new();
        reactive_texts(&win.nodes[0], &mut texts);
        assert!(texts.iter().any(|t| t.contains("\"hi\"")), "{texts:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn body_flow_lowers_to_setup_effect_with_mutable_locals() {
        let root = scratch("bodyflow");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  let label = "zero"
  if (label === "zero") {
    label = "one"
  }
  let total = 0
  for (const n of [1, 2, 3]) {
    total += n
  }
  return (
    <body>
      <text>label {label} total {total}</text>
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let names: Vec<&str> =
            win.mutable_locals.iter().filter_map(|m| m.get("name").map(String::as_str)).collect();
        assert_eq!(names, vec!["label", "total"], "{:?}", win.mutable_locals);
        assert_eq!(win.body_effects.len(), 1, "{:?}", win.body_effects);
        let eff = &win.body_effects[0];
        assert!(eff.contains("__st_label.set(\"zero\")"), "{eff}");
        assert!(eff.contains("__st_label.set(\"one\")"), "{eff}");
        assert!(eff.contains("__st_total.set(0)"), "{eff}");
        assert!(eff.contains("__st_total.set((__st_total.peek()) + (n))"), "{eff}");
        // JSX reads the locals; codegen maps them onto the seeded signals.
        let mut texts = Vec::new();
        reactive_texts(&win.nodes[0], &mut texts);
        assert!(texts.iter().any(|t| t.contains("label")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("total")), "{texts:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn late_window_handle_body_local_uses_js_window_signal() {
        let root = scratch("latewindow");
        write_file(
            &root,
            "App.mx",
            r#"
import { Window, useWindow } from 'morph'

export default function App() {
  let win
  console.log(win)
  win = new Window("/settings")
  return (
    <body>
      <button onClick={() => { win.title = "ready" }}>retitle</button>
      <text>{win.title}</text>
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let local = win
            .mutable_locals
            .iter()
            .find(|m| m.get("name").map(String::as_str) == Some("win"))
            .expect("late window local");
        assert_eq!(local.get("type").map(String::as_str), Some("JsWindowHandle"), "{local:?}");
        let eff = win.body_effects.first().expect("body effect");
        assert!(eff.contains("__st_win.set(JsUndefined{})"), "{eff}");
        assert!(eff.contains("__st_win.set(__morph_new_window(\"/settings\""), "{eff}");
        assert!(eff.contains("std::println(\"{}\", __st_win.peek())"), "{eff}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn late_value_body_local_uses_js_late_signal() {
        let root = scratch("latevalue");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  let count
  console.log(count)
  count = 5
  let label = null
  label = "hi"
  let data
  data = { name: "Ada" }
  return (
    <body>
      <button onClick={() => { count = count + 1 }}>inc</button>
      <text>{count} {label.toUpperCase()} {data.name}</text>
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let local = |name: &str| {
            win.mutable_locals
                .iter()
                .find(|m| m.get("name").map(String::as_str) == Some(name))
                .unwrap_or_else(|| panic!("late value local `{name}`: {:?}", win.mutable_locals))
        };
        for name in ["count", "label", "data"] {
            assert_eq!(
                local(name).get("type").map(String::as_str),
                Some("JsLateValue"),
                "{name}: {:?}",
                local(name)
            );
        }
        assert_eq!(local("label").get("init").map(String::as_str), Some("null"));
        let eff = win.body_effects.first().expect("body effect");
        assert!(eff.contains("__st_count.set(JsUndefined{})"), "{eff}");
        assert!(eff.contains("__st_count.set(5)"), "{eff}");
        assert!(eff.contains("__st_label.set(\"hi\")"), "{eff}");
        assert!(eff.contains("__st_data.set("), "{eff}");
        assert!(!eff.contains("std::get<JsNumber>"), "{eff}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn optional_prop_omitted_gets_zero_default() {
        let root = scratch("optional");
        write_file(
            &root,
            "App.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  const [total, setTotal] = morphState(0)
  return (
    <body>
      <Counter label="C" onStep={setTotal} />
    </body>
  )
}
"#,
        );
        write_file(&root, "Counter.mx", COUNTER);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        // bump() body references the defaulted step.
        let premain = win.premain_functions.join("\n");
        assert!(premain.contains("0.0"), "defaulted step inlined: {premain}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_required_prop_is_an_error() {
        let root = scratch("missingreq");
        write_file(
            &root,
            "App.mx",
            "import Counter from './Counter.mx'\nexport default function App() { return (<body><Counter label=\"A\" /></body>) }",
        );
        write_file(&root, "Counter.mx", COUNTER);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("onStep"), "{err}");
        assert!(err.to_string().contains("required"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inner_function_colliding_with_prop_is_an_error() {
        let root = scratch("membercollision");
        write_file(
            &root,
            "App.mx",
            "import Counter from './Counter.mx'\nexport default function App() { return (<body><Counter label=\"A\" step={1} onStep={() => 1} /></body>) }",
        );
        write_file(
            &root,
            "Counter.mx",
            "export default function Counter(props: { label: string, step: number, onStep: () => void }) { function step() { return 1 } return (<span>{props.label}</span>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("collides"), "{err}");
        assert!(err.to_string().contains("step"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_prop_is_an_error() {
        let root = scratch("unknownprop");
        write_file(
            &root,
            "App.mx",
            "import { Badge } from './Badge.mx'\nexport default function App() { return (<body><Badge text={1} bogus={2} /></body>) }",
        );
        write_file(&root, "Badge.mx", BADGE);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("bogus"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_component_is_an_error() {
        let root = scratch("unknowncomp");
        write_file(
            &root,
            "App.mx",
            "export default function App() { return (<body><Nope /></body>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("Nope"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn component_cycles_are_rejected() {
        let root = scratch("cycle");
        write_file(
            &root,
            "A.mx",
            "import { B } from './B.mx'\nexport default function A() { return (<div><B /></div>) }",
        );
        write_file(
            &root,
            "B.mx",
            "import A from './A.mx'\nexport function B() { return (<span><A /></span>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("A.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("cyclic"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mid_tags_collect_assignments_with_constants() {
        let root = scratch("midtags");
        write_file(&root, "Counter.mx", COUNTER);
        write_file(
            &root,
            "App.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  return (
    <body>
      <Counter label="A" step={1} onStep={(v: number) => {}} mid="hero" />
      <Counter label="B" step={2} onStep={(v: number) => {}} />
      <Counter label="C" step={3} onStep={(v: number) => {}} mid="Fives" />
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let wins =
            IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("mid build");
        assert_eq!(wins.len(), 1);
        let assigns = &wins[0].mid_assignments;
        // One entry per (tagged instance × state slot); Counter has 1 state.
        assert_eq!(assigns.len(), 2, "{assigns:?}");
        assert_eq!(assigns[0].get("mid").map(String::as_str), Some("hero"));
        assert_eq!(assigns[0].get("const").map(String::as_str), Some("MID_HERO"));
        assert_eq!(assigns[0].get("index").map(String::as_str), Some("0"));
        assert_eq!(assigns[1].get("mid").map(String::as_str), Some("fives"));
        assert_eq!(assigns[1].get("const").map(String::as_str), Some("MID_FIVES"));
        assert_eq!(assigns[1].get("index").map(String::as_str), Some("1"));
        // Untagged middle instance never shifts ordinals.
        assert!(assigns[0].get("signal").unwrap().ends_with("_count"), "{assigns:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mid_use_site_rule() {
        // `mid` inside a component definition (declared prop) is rejected
        // even when the use-site is valid: identity lives only at reuse.
        let root = scratch("middef");
        write_file(
            &root,
            "Counter.mx",
            r"
import { morphState } from 'morph'
export default function Counter(props: { label: string, mid: string }) {
  const [count, setCount] = morphState(0)
  return (<div><span>{props.label}: {count}</span></div>)
}
",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  return (<body><Counter label="A" mid="hero" /></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("reserved"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mid_rejects_duplicates_digits_dynamic_lists_and_native_tags() {
        // Duplicate mid on the same component type.
        let root = scratch("middup");
        write_file(&root, "Counter.mx", COUNTER);
        write_file(
            &root,
            "App.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  return (
    <body>
      <Counter label="A" step={1} onStep={(v: number) => {}} mid="hero" />
      <Counter label="B" step={2} onStep={(v: number) => {}} mid="Hero" />
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("duplicate `mid=\"hero\"`"), "{err}");

        // Digits and symbols are banned (letters only).
        write_file(
            &root,
            "App2.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  return (<body><Counter label="A" step={1} onStep={(v: number) => {}} mid="item1" /></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App2.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("letters only"), "{err}");

        // Dynamic values rejected.
        write_file(
            &root,
            "App3.mx",
            r#"
import Counter from './Counter.mx'
const tag = "hero"
export default function App() {
  return (<body><Counter label="A" step={1} onStep={(v: number) => {}} mid={tag} /></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App3.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("must be a string literal"), "{err}");

        // mid inside .map() item templates.
        write_file(
            &root,
            "App4.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  const items = [1, 2, 3]
  return (<body>{items.map((it) => <Counter label="A" step={1} onStep={(v: number) => {}} mid="hero" />)}</body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App4.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("share one state slot"), "{err}");

        // mid on native elements is rejected: frontend identity is `id`,
        // `mid` is C++-side component-instance identity only.
        write_file(
            &root,
            "App5.mx",
            r#"export default function App() { return (<body><div mid="hero">x</div></body>) }"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App5.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("only for component use-sites"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cross_file_functions_resolve_to_defining_namespace() {
        let root = scratch("xfunc");
        write_file(&root, "network.ts", "export function fetchUserData(): int { return 2 }\n");
        write_file(
            &root,
            "utility.ts",
            "import { fetchUserData } from './network.ts'\nexport function loadData(): int { return fetchUserData() }\n",
        );
        write_file(
            &root,
            "Navbar.mx",
            r#"
import { loadData } from './utility.ts'
export function fetchUserData(): int { return 3 }
export function Navbar() {
  function refresh() { loadData() }
  function sync() { fetchUserData() }
  return (<div><button onClick={() => refresh()}>go</button><button onClick={() => sync()}>sync</button></div>)
}
"#,
        );
        write_file(
            &root,
            "App.mx",
            "import { Navbar } from './Navbar.mx'\nexport default function App() { return (<body><Navbar /></body>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let wins =
            IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("xfunc build");
        assert_eq!(wins.len(), 1);
        let win = &wins[0];
        // Same-name fetchUserData in network.ts and Navbar.mx coexist, and
        // utility.ts re-uses network's through its import.
        let keys: Vec<&str> = win
            .module_bindings
            .iter()
            .map(|m| m.get("key").map(String::as_str).unwrap_or(""))
            .collect();
        assert!(keys.iter().any(|k| k.ends_with("network.ts::fetchUserData")), "{keys:?}");
        assert!(keys.iter().any(|k| k.ends_with("Navbar.mx::fetchUserData")), "{keys:?}");
        assert!(keys.iter().any(|k| k.ends_with("utility.ts::loadData")), "{keys:?}");
        // Calls rewrite to the defining namespace, never the importer's.
        let premain = win.premain_functions.join("\n");
        assert!(premain.contains("::app::utility::loadData()"), "{premain}");
        assert!(!premain.contains("::app::navbar::loadData"), "{premain}");
        assert!(premain.contains("::app::network::fetchUserData()"), "{premain}");
        assert!(premain.contains("::app::navbar::fetchUserData()"), "{premain}");
        // Definitions live namespaced in premain.
        assert!(premain.contains("namespace utility"), "{premain}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_and_ambiguous_imports_are_hard_errors() {
        let root = scratch("ximporterr");
        write_file(&root, "utility.ts", "export function loadData(): int { return 1 }\n");
        write_file(&root, "other.ts", "export function loadData(): int { return 2 }\n");
        write_file(
            &root,
            "App.mx",
            r#"
import { loadData } from './utility.ts'
import { missing } from './utility.ts'
export default function App() {
  function refresh() { loadData() }
  return (<body><button onClick={() => refresh()}>go</button></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("unknown import `missing`"), "{err}");

        write_file(
            &root,
            "App2.mx",
            r#"
import { loadData } from './utility.ts'
import { loadData as loadData2 } from './other.ts'
export default function App() {
  function refresh() { loadData() }
  function refresh2() { loadData2() }
  return (<body><button onClick={() => refresh()}>go</button><button onClick={() => refresh2()}>go2</button></body>)
}
"#,
        );
        // Distinct locals: both resolve to their defining namespaces.
        let graph = morph_parser::resolve_graph(&root.join("App2.mx"), &root).unwrap();
        let wins =
            IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("aliased");
        let premain = wins[0].premain_functions.join("\n");
        assert!(premain.contains("::app::utility::loadData()"), "{premain}");
        assert!(premain.contains("::app::other::loadData()"), "{premain}");

        write_file(
            &root,
            "App3.mx",
            r#"
import { loadData } from './utility.ts'
import { loadData } from './other.ts'
export default function App() {
  return (<body><div>hi</div></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App3.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("ambiguous import of `loadData`"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reexports_resolve_to_ultimate_and_record_aliases() {
        let root = scratch("reexport");
        write_file(&root, "utility.ts", "export function loadData(): int { return 1 }\n");
        write_file(&root, "mid.ts", "export { loadData } from './utility.ts'\n");
        write_file(
            &root,
            "App.mx",
            r#"
import { loadData } from './mid.ts'
export default function App() {
  function refresh() { loadData() }
  return (<body><button onClick={() => refresh()}>go</button></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let wins =
            IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).expect("reexport");
        let win = &wins[0];
        // Import through the re-exporter lands on the defining namespace.
        let premain = win.premain_functions.join("\n");
        assert!(premain.contains("::app::utility::loadData()"), "{premain}");
        assert!(!premain.contains("::app::mid::loadData"), "{premain}");
        // The re-export itself is recorded as an alias entry for C++.
        let aliases: Vec<&HashMap<String, String>> = win
            .module_bindings
            .iter()
            .filter(|m| m.get("kind").map(String::as_str) == Some("alias"))
            .collect();
        assert_eq!(aliases.len(), 1, "{:?}", win.module_bindings);
        assert_eq!(aliases[0].get("ns").map(String::as_str), Some("mid"));
        assert_eq!(aliases[0].get("target_ns").map(String::as_str), Some("utility"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mx_naming_collision_is_a_hard_error() {
        let root = scratch("namingcollide");
        write_file(
            &root,
            "App.mx",
            r#"
import { Store } from './sub/Store.mx'
import { Store2 } from './Sub/Store.mx'
export default function App() { return (<body><Store /><Store2 /></body>) }
"#,
        );
        write_file(&root, "sub/Store.mx", "export function Store() { return (<div/>) }");
        // Same normalized namespace `sub::store` with different casing.
        write_file(&root, "Sub/Store.mx", "export function Store2() { return (<div/>) }");
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let lints = morph_parser::linter::lint_graph(&graph);
        assert!(
            lints.iter().any(|l| l.code == "mx-naming" && l.message.contains("both normalize to")),
            "{lints:?}"
        );
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("both normalize to"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn entry_props_and_children_are_rejected() {
        let root = scratch("entryprops");
        write_file(
            &root,
            "App.mx",
            "export default function App(props: { x: string }) { return (<div/>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("must not declare props"), "{err}");

        write_file(
            &root,
            "App2.mx",
            "import { Badge } from './Badge.mx'\nexport default function App() { return (<body><Badge text={1}>hi</Badge></body>) }",
        );
        write_file(&root, "Badge.mx", BADGE);
        let graph = morph_parser::resolve_graph(&root.join("App2.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("children"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn children_slot_renders_caller_jsx_with_caller_state() {
        let root = scratch("childslot");
        write_file(
            &root,
            "Wrap.mx",
            r#"
export default function Wrap({ children }: { children: MorphChildren }) {
  return (<div className="wrap">{children}</div>)
}
"#,
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { morphState } from 'morph'
import Wrap from './Wrap.mx'
export default function App() {
  const [label, setLabel] = morphState("hello")
  return (
    <body>
      <Wrap><button onClick={() => setLabel("bye")}>{label}</button></Wrap>
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let css = vec![(
            ".wrap".to_string(),
            morph_parser::CssRule {
                selector: ".wrap".to_string(),
                properties: vec![("color".to_string(), "#ff0000".to_string())],
                media: None,
            },
        )];
        let win = &IRBuilder::new().build_with_graph(&graph, &css, &HashMap::new()).unwrap()[0];
        let wrap = find_node(&win.nodes[0], "div").expect("wrap div");
        assert_eq!(wrap.style.color, [1.0, 0.0, 0.0, 1.0]);
        // The slot is transparent: the caller's button is a direct
        // child of the wrapper, built against the caller's state.
        let button = wrap.children.iter().find(|n| n.node_type == "button").expect("button");
        let expr = button.children.iter().find(|n| n.node_type == "__expr__").expect("label");
        assert!(expr.reactive_text.contains("label"), "{}", expr.reactive_text);
        assert!(!button.events.is_empty(), "caller handler stays wired");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn children_forward_through_wrapper_components() {
        let root = scratch("childforward");
        write_file(
            &root,
            "Inner.mx",
            r"
export default function Inner({ children }: { children: MorphChildren }) {
  return (<section>{children}</section>)
}
",
        );
        write_file(
            &root,
            "Outer.mx",
            r"
import Inner from './Inner.mx'
export default function Outer(props: { children: MorphChildren }) {
  return (<div><Inner>{props.children}</Inner></div>)
}
",
        );
        write_file(
            &root,
            "App.mx",
            r"
import Outer from './Outer.mx'
export default function App() {
  return (<body><Outer><text>deep</text></Outer></body>)
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let section = find_node(&win.nodes[0], "section").expect("section");
        assert_eq!(section.children.len(), 1, "{section:?}");
        assert_eq!(section.children[0].text_content, "deep");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn children_gating_forms_become_conditionals() {
        let root = scratch("childgate");
        write_file(
            &root,
            "Gate.mx",
            r"
import { morphState } from 'morph'
export default function Gate({ children }: { children: MorphChildren }) {
  const [signedIn, setSignedIn] = morphState(true)
  return (
    <div>
      {signedIn ? children : <span>login</span>}
      {signedIn && children}
    </div>
  )
}
",
        );
        write_file(
            &root,
            "App.mx",
            r"
import Gate from './Gate.mx'
export default function App() {
  return (<body><Gate><text>secret</text></Gate></body>)
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let gate_div = find_node(&win.nodes[0], "div").expect("gate div");
        let conditionals: Vec<&IRNode> =
            gate_div.children.iter().filter(|n| n.node_type == "__conditional__").collect();
        assert_eq!(conditionals.len(), 2, "{gate_div:?}");
        let ternary = conditionals[0];
        assert_eq!(ternary.then_nodes[0].node_type, "__fragment__");
        assert_eq!(ternary.then_nodes[0].children[0].text_content, "secret");
        assert_eq!(ternary.else_nodes[0].node_type, "span");
        let and_form = conditionals[1];
        assert_eq!(and_form.then_nodes[0].children[0].text_content, "secret");
        assert!(and_form.else_nodes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn children_rejected_without_slot_and_as_values() {
        let root = scratch("childreject");
        write_file(&root, "Badge.mx", BADGE);
        write_file(
            &root,
            "App.mx",
            "import { Badge } from './Badge.mx'\nexport default function App() { return (<body><Badge text={1}>hi</Badge></body>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("mx-component-children"), "{err}");
        assert!(err.to_string().contains("does not accept children"), "{err}");

        // Reading the slot as a runtime value is rejected wherever it
        // would otherwise become a dangling identifier.
        write_file(
            &root,
            "Wrap.mx",
            r"
export default function Wrap({ children }: { children: MorphChildren }) {
  return (<div>{children.length}</div>)
}
",
        );
        write_file(
            &root,
            "App.mx",
            r"
import Wrap from './Wrap.mx'
export default function App() {
  return (<body><Wrap><text>hi</text></Wrap></body>)
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("compile-time children slot"), "{err}");

        // The attribute spelling is not the slot.
        write_file(
            &root,
            "Wrap.mx",
            r"
export default function Wrap({ children }: { children: MorphChildren }) {
  return (<div>{children}</div>)
}
",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import Wrap from './Wrap.mx'
export default function App() {
  return (<body><Wrap children="hi"></Wrap></body>)
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("children=` attribute"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layouts_wrap_a_route_page_outer_to_inner() {
        let root = scratch("layoutwrap");
        write_file(
            &root,
            "layout.mx",
            r#"
export default function RootLayout({ children }: { children: MorphChildren }) {
  return (<div className="root">{children}</div>)
}
"#,
        );
        write_file(
            &root,
            "(public)/layout.mx",
            r#"
export default function PublicLayout(props: { children: MorphChildren }) {
  return (<main className="public">{props.children}</main>)
}
"#,
        );
        write_file(
            &root,
            "(public)/dashboard/route.mx",
            r#"
import { morphState } from 'morph'
export default function Page(props: { userId: number }) {
  const [tab, setTab] = morphState("general")
  return (<div className="page">{props.userId}:{tab}</div>)
}
"#,
        );
        let base = root.canonicalize().unwrap_or_else(|_| root.clone());
        let mut graph =
            morph_parser::resolve_graph(&root.join("(public)/dashboard/route.mx"), &root).unwrap();
        graph.set_ns_base(base.clone());
        for layout in ["layout.mx", "(public)/layout.mx"] {
            let mut layout_graph = morph_parser::resolve_graph(&root.join(layout), &root).unwrap();
            layout_graph.set_ns_base(base.clone());
            graph.merge(layout_graph);
        }
        let layouts = vec![root.join("layout.mx"), root.join("(public)/layout.mx")];
        let rule = |selector: &str, value: &str| {
            (
                selector.to_string(),
                morph_parser::CssRule {
                    selector: selector.to_string(),
                    properties: vec![("color".to_string(), value.to_string())],
                    media: None,
                },
            )
        };
        let css =
            vec![rule(".root", "#ff0000"), rule(".public", "#00ff00"), rule(".page", "#0000ff")];
        let win = IRBuilder::new()
            .build_route_with_layouts(
                &graph,
                &route_entry("/dashboard"),
                &layouts,
                &css,
                &HashMap::new(),
            )
            .expect("wrapped route");
        // Route props still belong to the page alone.
        assert_eq!(win.route_props.len(), 1);
        assert_eq!(win.route_props[0]["name"], "userId");
        let root_node = &win.nodes[0];
        assert_eq!(root_node.node_type, "div");
        assert_eq!(root_node.style.color, [1.0, 0.0, 0.0, 1.0]);
        let main = &root_node.children[0];
        assert_eq!(main.node_type, "main");
        assert_eq!(main.style.color, [0.0, 1.0, 0.0, 1.0]);
        let page = &main.children[0];
        assert_eq!(page.node_type, "div");
        assert_eq!(page.style.color, [0.0, 0.0, 1.0, 1.0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_segments_split_page_and_scope_css() {
        let root = scratch("layoutsegments");
        write_file(
            &root,
            "layout.mx",
            r#"
export default function L({ children }: { children: MorphChildren }) {
  return (<div className="shell"><span className="page">chrome</span>{children}</div>)
}
"#,
        );
        write_file(
            &root,
            "route.mx",
            r#"
export default function Page() {
  return (<div className="page">body</div>)
}
"#,
        );
        let base = root.canonicalize().unwrap_or_else(|_| root.clone());
        let mut graph = morph_parser::resolve_graph(&root.join("route.mx"), &root).unwrap();
        graph.set_ns_base(base.clone());
        let mut layout_graph = morph_parser::resolve_graph(&root.join("layout.mx"), &root).unwrap();
        layout_graph.set_ns_base(base.clone());
        graph.merge(layout_graph);
        let rule = |selector: &str, value: &str| {
            (
                selector.to_string(),
                morph_parser::CssRule {
                    selector: selector.to_string(),
                    properties: vec![("color".to_string(), value.to_string())],
                    media: None,
                },
            )
        };
        let layers = vec![vec![rule(".page", "#00ff00")], vec![rule(".page", "#0000ff")]];
        let built = IRBuilder::new()
            .build_route_with_layout_segments(
                &graph,
                &route_entry("/"),
                &[root.join("layout.mx")],
                &layers,
                &HashMap::new(),
            )
            .expect("segments");
        assert_eq!(built.layouts.len(), 1);
        assert_eq!(built.layouts[0].id, "layout");
        let layout_root = &built.layouts[0].window.nodes[0];
        assert_eq!(layout_root.node_type, "div");
        let chrome = &layout_root.children[0];
        assert_eq!(chrome.node_type, "span");
        // Page-layer blue must not reach into the layout segment.
        assert_eq!(chrome.style.color, [0.0, 1.0, 0.0, 1.0]);
        let slot = &layout_root.children[1];
        assert_eq!(slot.node_type, "__layout_slot__");
        // The page segment sees every layer; its own layer wins the tie.
        let page = &built.page.nodes[0];
        assert_eq!(page.node_type, "div");
        assert_eq!(page.style.color, [0.0, 0.0, 1.0, 1.0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_contract_is_validated() {
        let root = scratch("layoutcontract");
        write_file(
            &root,
            "route.mx",
            "export default function Page() { return (<div>page</div>) }",
        );
        let cases: [(&str, &str, &str); 7] = [
            (
                "windowconfig",
                "export const windowConfig = { title: \"x\" }\nexport default function L({ children }: { children: MorphChildren }) { return (<div>{children}</div>) }",
                "must not export `windowConfig`",
            ),
            (
                "extraprop",
                "export default function L(props: { children: MorphChildren, title: string }) { return (<div>{props.children}</div>) }",
                "declares prop `title`",
            ),
            (
                "noslot",
                "export default function L() { return (<div>chrome</div>) }",
                "never renders its `children` slot",
            ),
            (
                "nodefault",
                "export function L({ children }: { children: MorphChildren }) { return (<div>{children}</div>) }",
                "no default-export component",
            ),
            (
                "untypedidextra",
                "export default function L(props) { return (<div>{props.title}{props.children}</div>) }",
                "reads `props.title`",
            ),
            (
                "typedidextra",
                "export default function L(props: { children: MorphChildren }) { return (<div>{props.title}{props.children}</div>) }",
                "reads `props.title`",
            ),
            (
                "restprop",
                "export default function L({ children, ...rest }: { children: MorphChildren }) { return (<div>{children}</div>) }",
                "declares rest props `...rest`",
            ),
        ];
        for (name, layout_src, expect) in cases {
            let dir = root.join(name);
            write_file(&dir, "layout.mx", layout_src);
            write_file(
                &dir,
                "route.mx",
                "export default function Page() { return (<div>page</div>) }",
            );
            let mut graph = morph_parser::resolve_graph(&dir.join("route.mx"), &dir).unwrap();
            let base = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            graph.set_ns_base(base.clone());
            let mut layout_graph =
                morph_parser::resolve_graph(&dir.join("layout.mx"), &dir).unwrap();
            layout_graph.set_ns_base(base);
            graph.merge(layout_graph);
            let err = IRBuilder::new()
                .build_route_with_layouts(
                    &graph,
                    &route_entry("/x"),
                    &[dir.join("layout.mx")],
                    &[],
                    &HashMap::new(),
                )
                .unwrap_err();
            assert!(err.to_string().contains(expect), "{name}: {err}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_renamed_children_slot() {
        let root = scratch("layoutrenamed");
        // Typed and untyped renamed destructures both spell the slot.
        for (name, layout_src) in [
            (
                "typed",
                "export default function L({ children: kids }: { children: MorphChildren }) { return (<div className=\"shell\">{kids}</div>) }",
            ),
            (
                "untyped",
                "export default function L({ children: kids }) { return (<div className=\"shell\">{kids}</div>) }",
            ),
        ] {
            let dir = root.join(name);
            write_file(&dir, "layout.mx", layout_src);
            write_file(
                &dir,
                "route.mx",
                "export default function Page() { return (<div>pagebody</div>) }",
            );
            let mut graph = morph_parser::resolve_graph(&dir.join("route.mx"), &dir).unwrap();
            let base = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            graph.set_ns_base(base.clone());
            let mut layout_graph =
                morph_parser::resolve_graph(&dir.join("layout.mx"), &dir).unwrap();
            layout_graph.set_ns_base(base);
            graph.merge(layout_graph);
            let win = IRBuilder::new()
                .build_route_with_layouts(
                    &graph,
                    &route_entry("/x"),
                    &[dir.join("layout.mx")],
                    &[],
                    &HashMap::new(),
                )
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let shell = &win.nodes[0];
            assert_eq!(shell.node_type, "div", "{name}");
            let page = &shell.children[0];
            assert_eq!(page.node_type, "div", "{name}");
            assert_eq!(page.children[0].text_content, "pagebody", "{name}");
        }
        // Materializing the renamed slot as a value is rejected as a
        // slot misuse (not as a missing slot or a phantom prop).
        let dir = root.join("misuse");
        write_file(
            &dir,
            "layout.mx",
            "export default function L({ children: kids }: { children: MorphChildren }) { return (<div>{kids.length}</div>) }",
        );
        write_file(
            &dir,
            "route.mx",
            "export default function Page() { return (<div>pagebody</div>) }",
        );
        let mut graph = morph_parser::resolve_graph(&dir.join("route.mx"), &dir).unwrap();
        let base = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        graph.set_ns_base(base.clone());
        let mut layout_graph = morph_parser::resolve_graph(&dir.join("layout.mx"), &dir).unwrap();
        layout_graph.set_ns_base(base);
        graph.merge(layout_graph);
        let err = IRBuilder::new()
            .build_route_with_layouts(
                &graph,
                &route_entry("/x"),
                &[dir.join("layout.mx")],
                &[],
                &HashMap::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("compile-time"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn renamed_destructured_prop_binds_by_local_name() {
        let root = scratch("renamedprop");
        write_file(
            &root,
            "Card.mx",
            "export default function Card({ title: t }: { title: string }) { return (<span>{t}</span>) }",
        );
        write_file(
            &root,
            "App.mx",
            "import Card from './Card.mx'\nexport default function App() { return (<body><Card title=\"hi\" /></body>) }",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let span = find_node(&win.nodes[0], "span").expect("span");
        let text = &span.children[0];
        assert!(text.text_content == "hi" || text.reactive_text.contains("hi"), "{text:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_page_must_not_declare_children() {
        let root = scratch("pagechildren");
        write_file(
            &root,
            "route.mx",
            r"
export default function Page(props: { children: MorphChildren }) {
  return (<div>{props.children}</div>)
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("route.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_route(&graph, &route_entry("/"), &[], &HashMap::new())
            .unwrap_err();
        assert!(err.to_string().contains("must not declare a `children` prop"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_arrow_props_become_typed_adapters() {
        let root = scratch("adapter");
        write_file(
            &root,
            "App.mx",
            r#"
import Counter from './Counter.mx'
export default function App() {
  const [total, setTotal] = morphState(0)
  return (
    <body>
      <Counter label="D" step={1} onStep={(v) => setTotal(v + 1)} />
    </body>
  )
}
"#,
        );
        write_file(&root, "Counter.mx", COUNTER);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let premain = win.premain_functions.join("\n");
        // Typed adapter in premain, parent state correctly referenced.
        assert!(premain.contains("inst0_prop_onStep"), "{premain}");
        assert!(premain.contains("__st_total.set"), "{premain}");
        assert!(!premain.contains("=>"), "no raw JS arrows: {premain}");
        // Child calls the adapter with its own (renamed) signal — the
        // emitter maps `inst0_count` to `__st_inst0_count` from state_vars.
        let mut targets = Vec::new();
        for n in &win.nodes {
            event_targets(n, &mut targets);
        }
        assert!(
            targets.iter().any(|t| t.contains("inst0_prop_onStep") && t.contains("inst0_count")),
            "{targets:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn jsx_handlers_normalize_params_and_shadow_outer_state() {
        fn collect_events<'a>(node: &'a IRNode, out: &mut Vec<&'a IREvent>) {
            out.extend(&node.events);
            for child in &node.children {
                collect_events(child, out);
            }
        }

        let root = scratch("jsxhandlers");
        write_file(
            &root,
            "App.mx",
            r"
import { morphState } from 'morph'
export default function App() {
  const [x, setX] = morphState(0)
  return <body>
    <button onClick={({ x }) => console.log(x)}>destructured</button>
    <button onClick={(evt) => console.log(evt.type)}>plain</button>
    <text>{x}</text>
  </body>
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let mut events = Vec::new();
        collect_events(&win.nodes[0], &mut events);
        let destructured = events[0];
        assert!(destructured.target.contains("const { x } = e;"), "{}", destructured.target);
        assert!(!destructured.target.contains("__st_x"), "{}", destructured.target);
        assert!(destructured.shadowed.iter().any(|s| s == "x"));

        let plain = events[1];
        assert!(plain.target.contains("const evt = e;"), "{}", plain.target);
        assert!(plain.target.contains("evt[\"type\"]"), "{}", plain.target);
        assert!(!plain.target.contains("__st_evt"));
        assert!(plain.shadowed.iter().any(|s| s == "evt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_param_normalization_preserves_unicode() {
        let src = "console.log('café', evt.type, \"évt.type\", `evt.type`)";
        let out = normalize_event_param_members(src, "evt");
        assert_eq!(out, "console.log('café', evt[\"type\"], \"évt.type\", `evt.type`)");
    }

    #[test]
    fn module_level_const_helpers_are_namespaced_at_call_sites() {
        let root = scratch("modconst");
        write_file(
            &root,
            "App.mx",
            r"
const sum2 = ({ a, b }: { a: number, b: number }) => a + b
const label = 'total'
export default function App() {
  const [x, setX] = morphState(0)
  return <body><text>{label}: {x + sum2({ a: 1, b: 2 })}</text></body>
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let premain = win.premain_functions.join("\n");
        assert!(premain.contains("auto sum2 ="), "{premain}");
        for name in ["sum2", "label"] {
            assert!(
                win.module_bindings.iter().any(|b| {
                    b.get("kind").map(String::as_str) == Some("var")
                        && b.get("ns").map(String::as_str) == Some("app")
                        && b.get("name").map(String::as_str) == Some(name)
                }),
                "missing var binding for {name}: {:?}",
                win.module_bindings
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn destructured_adapter_params_bind_payload_fields() {
        let root = scratch("adapterdestructure");
        write_file(
            &root,
            "App.mx",
            r"
function Child(props: { onHit: (p: { x: number, y: number }) => void }) {
  return <button onClick={() => props.onHit({ x: 1, y: 2 })}>hit</button>
}
export default function App() {
  const [x, setX] = morphState(0)
  return <body><Child onHit={({ x, y }) => console.log(x + y)} /><text>{x}</text></body>
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let premain = win.premain_functions.join("\n");
        let adapter = premain
            .split("\n\n")
            .find(|p| p.contains("inst0_prop_onHit"))
            .expect("adapter emitted");
        assert!(adapter.contains("JsObject __arg0"), "{adapter}");
        assert!(adapter.contains("auto x = __arg0[\"x\"];"), "{adapter}");
        assert!(adapter.contains("auto y = __arg0[\"y\"];"), "{adapter}");
        assert!(!adapter.contains("__st_x"), "payload shadows state: {adapter}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn block_body_arrow_adapter() {
        let root = scratch("adapterblock");
        write_file(
            &root,
            "App.mx",
            r"
import { Badge } from './Badge.mx'
export default function App() {
  const [total, setTotal] = morphState(0)
  return (
    <body>
      <Badge text={total} />
    </body>
  )
}
",
        );
        write_file(&root, "Badge.mx", BADGE);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        // Badge takes no function props — sanity: no adapters, still builds.
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        assert!(win.premain_functions.iter().all(|p| !p.contains("_prop_")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arrow_default_export_and_named_alias_resolve() {
        let root = scratch("arrow_default");
        write_file(
            &root,
            "App.mx",
            "import { B } from './Card.mx'\nimport Screen from './Screen.mx'\nimport { default as P } from './Panel.mx'\nconst App = () => { return (<body><B /><Screen /><P /></body>) }\nexport default App",
        );
        write_file(
            &root,
            "Card.mx",
            "const Card = () => { return (<text>card</text>) }\nexport { Card as B }",
        );
        write_file(
            &root,
            "Screen.mx",
            "const Screen = () => { return (<text>screen</text>) }\nexport default Screen",
        );
        write_file(
            &root,
            "Panel.mx",
            "const Panel = () => { return (<text>panel</text>) }\nexport default Panel",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let windows = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap();
        assert_eq!(windows.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_function_props_are_clear_errors() {
        // Arity mismatch: callback declares 2 params, type takes 1.
        let root = scratch("adapterarity");
        write_file(
            &root,
            "App.mx",
            "import Counter from './Counter.mx'\nexport default function App() { return (<body><Counter label=\"A\" step={1} onStep={(a, b) => a} /></body>) }",
        );
        write_file(&root, "Counter.mx", COUNTER);
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("parameter"), "{err}");
        // Arrow on a non-function prop.
        write_file(
            &root,
            "App2.mx",
            "import { Badge } from './Badge.mx'\nexport default function App() { return (<body><Badge text={() => 1} /></body>) }",
        );
        write_file(&root, "Badge.mx", BADGE);
        let graph = morph_parser::resolve_graph(&root.join("App2.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("non-function prop"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fn_type_and_callable_parsers() {
        let (params, ret) =
            parse_fn_type("(v: number, cb: (x: string) => void) => boolean").unwrap();
        assert_eq!(params.len(), 2);
        assert_eq!(params[0], ("v".to_string(), "number".to_string(), false));
        assert_eq!(params[1].0, "cb");
        assert!(params[1].1.contains("=>"));
        assert_eq!(ret, "boolean");
        assert!(parse_fn_type("<T>(x: T) => T").is_err());
        assert!(parse_fn_type("(a?: number) => void").is_err());
        assert!(parse_fn_type("string").is_err());
        let (names, body, block) = parse_callable_source("(a, b) => a + b").unwrap();
        assert_eq!(names, vec!["a", "b"]);
        assert_eq!(body, "a + b");
        assert!(!block);
        let (names, body, block) = parse_callable_source("x => { foo(x); }").unwrap();
        assert_eq!(names, vec!["x"]);
        assert!(block);
        assert!(body.contains("foo(x)"));
        let (names, _, _) = parse_callable_source("() => 1").unwrap();
        assert!(names.is_empty());
        assert!(parse_callable_source("async (x) => x").is_err());
        assert!(parse_callable_source("(a, {b}) => a").is_err());
        // Handler refs still need an arity for async functions.
        assert_eq!(callable_arity("async function load() { await q(); }"), Some(0));
        assert_eq!(callable_arity("async (e) => e"), Some(1));
    }

    #[test]
    fn shared_store_is_namespaced_per_file() {
        let root = scratch("shared");
        write_file(
            &root,
            "store.mx",
            r"
export const [count, setCount] = morphShared<number>(0)
",
        );
        write_file(
            &root,
            "Panel.mx",
            r"
import { count, setCount } from './store.mx'
import { morphState } from 'morph'
export default function Panel() {
  const [open, setOpen] = morphState(true)
  return (
    <div>
      <span>{count}</span>
      {open && <button onClick={() => setCount(0)}>clear</button>}
    </div>
  )
}
",
        );
        write_file(
            &root,
            "App.mx",
            r"
import Panel from './Panel.mx'
import { count, setCount } from './store.mx'
export default function App() {
  return (
    <body>
      <div>{count}</div>
      <button onClick={() => setCount(count + 1)}>+</button>
      <Panel />
    </body>
  )
}
",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        // Both files import the same store binding; they dedupe to one entry
        // keyed by the canonical store module path + getter name.
        assert_eq!(win.shared_vars.len(), 1);
        let e = &win.shared_vars[0];
        assert_eq!(e["accessor"], "shared_count");
        assert_eq!(e["type"], "int");
        assert_eq!(e["init"], "0");
        assert_eq!(e["getter"], "count");
        // The fully qualified accessor uses a human-computable namespace
        // derived from the store module path (entry-relative, lowercased),
        // not a global name: store.mx next to App.mx → `store`.
        assert_eq!(e["ns"], "store");
        // Panel's local state is mangled alongside.
        assert!(getters(win).contains(&"inst0_open".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shared_import_ambiguous_is_error() {
        let root = scratch("ambig");
        write_file(
            &root,
            "a.mx",
            "export const [count, setCount] = morphShared<number>(1)\nexport default function A() { return (<div>{count}</div>) }\n",
        );
        write_file(
            &root,
            "b.mx",
            "export const [count, setCount] = morphShared<number>(2)\nexport default function B() { return (<div>{count}</div>) }\n",
        );
        // App imports `count` from both a and b — ambiguous.
        write_file(
            &root,
            "App.mx",
            "import { count } from './a.mx'\nimport { count } from './b.mx'\nexport default function App() { return (<div>{count}</div>) }\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("ambiguous import"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn helpers_rename_is_member_and_string_safe() {
        // `item.count` (member) and "count" (string) must survive; bare
        // `count` renames.
        let mut renames = HashMap::new();
        renames.insert("count".to_string(), "inst0_count".to_string());
        let frame = InstanceFrame {
            module: PathBuf::new(),
            vars: HashMap::new(),
            types: HashMap::new(),
            classes: morpher::ClassMetadata::default(),
            events: HashMap::new(),
            fn_arity: HashMap::new(),
            props_param: String::new(),
            renames,
            prop_binds: HashMap::new(),
            namespace_aliases: HashMap::new(),
            children_payload: None,
            children_accessors: Vec::new(),
        };
        let out = capture_raw(r#"item.count + count + "count" + f(count)"#, &frame);
        assert_eq!(out, r#"item.count + inst0_count + "count" + f(inst0_count)"#);
        // props.x rewriting.
        let frame2 = InstanceFrame {
            module: PathBuf::new(),
            vars: HashMap::new(),
            types: HashMap::new(),
            classes: morpher::ClassMetadata::default(),
            events: HashMap::new(),
            fn_arity: HashMap::new(),
            props_param: "props".to_string(),
            renames: HashMap::new(),
            prop_binds: HashMap::new(),
            namespace_aliases: HashMap::new(),
            children_payload: None,
            children_accessors: Vec::new(),
        };
        assert_eq!(subst_props_refs("props.title + y.props.z", &frame2), "title + y.props.z");
    }

    #[test]
    fn color_inherit_clears_explicit_color() {
        let mut s = IRStyle::default();
        s.color = [0.0039, 0.0039, 0.0039, 1.0]; // UA button sentinel
        assert_eq!(apply_css_prop(&mut s, "color", "inherit"), Some("color"));
        assert_eq!(s.color, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(apply_css_prop(&mut s, "color", "#ff0000"), Some("color"));
        assert_eq!(s.color, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn outline_letter_spacing_and_text_shadow_parse() {
        let mut s = IRStyle::default();
        assert_eq!(apply_css_prop(&mut s, "outline", "2px solid #ff0000"), Some("outline"));
        assert_eq!(s.outline_style.as_deref(), Some("solid"));
        assert_eq!(s.outline_width, Some(Length::Px(2.0)));
        assert_eq!(s.outline_color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(apply_css_prop(&mut s, "outline-offset", "3px"), Some("outline_offset"));
        assert_eq!(s.outline_offset, Some(Length::Px(3.0)));
        assert_eq!(apply_css_prop(&mut s, "outline-style", "none"), Some("outline_style"));
        assert_eq!(s.outline_style.as_deref(), Some("none"));
        // Shorthand resets unspecified parts to their initials.
        assert_eq!(apply_css_prop(&mut s, "outline", "dotted"), Some("outline"));
        assert_eq!(s.outline_width, Some(Length::Px(3.0)));
        assert_eq!(s.outline_color, None);
        assert!(s.outline_color_current);
        assert_eq!(apply_css_prop(&mut s, "outline-color", "#00ff00"), Some("outline_color"));
        assert_eq!(s.outline_color, Some([0.0, 1.0, 0.0, 1.0]));
        assert!(!s.outline_color_current);
        assert_eq!(apply_css_prop(&mut s, "outline", "none"), Some("outline"));
        assert_eq!(s.outline_style.as_deref(), Some("none"));
        assert_eq!(s.outline_width, Some(Length::Px(3.0)));
        assert_eq!(s.outline_color, None);
        assert!(s.outline_color_current);
        assert_eq!(apply_css_prop(&mut s, "letter-spacing", "0.12em"), Some("letter_spacing"));
        assert_eq!(s.letter_spacing, Some(Length::Em(0.12)));
        assert_eq!(apply_css_prop(&mut s, "letter-spacing", "normal"), Some("letter_spacing"));
        assert_eq!(s.letter_spacing, Some(Length::Px(0.0)));
        assert_eq!(apply_css_prop(&mut s, "text-shadow", "1px 2px 4px red"), Some("text_shadows"));
        assert_eq!(s.text_shadows.as_ref().map(Vec::len), Some(1));
        assert_eq!(apply_css_prop(&mut s, "text-shadow", "none"), Some("text_shadows"));
        assert_eq!(s.text_shadows.as_deref(), Some(&[][..]));
    }

    #[test]
    fn media_rules_build_full_breakpoint_variants() {
        use morph_parser::CssMedia;
        let builder = IRBuilder::new();
        let mut props = HashMap::new();
        props.insert(
            "className".to_string(),
            morph_parser::JsxPropValue::String("card".to_string()),
        );
        let rule = |props: &[(&str, &str)], media: Option<CssMedia>| {
            (
                ".card".to_string(),
                morph_parser::CssRule {
                    selector: ".card".to_string(),
                    properties: props
                        .iter()
                        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                        .collect(),
                    media,
                },
            )
        };
        let rules = vec![
            rule(&[("width", "100px"), ("background-color", "#111111")], None),
            rule(
                &[("width", "200px"), ("background-color", "#222222")],
                Some(CssMedia { min_width: None, max_width: Some(600.0), supported: true }),
            ),
            rule(
                &[("width", "300px")],
                Some(CssMedia { min_width: Some(601.0), max_width: None, supported: true }),
            ),
            // Unsupported conditions never contribute a variant.
            rule(
                &[("width", "999px")],
                Some(CssMedia { min_width: None, max_width: None, supported: false }),
            ),
        ];
        let node = builder.build_node(
            &morph_parser::JsxNode::Element {
                tag: "div".to_string(),
                props,
                children: Vec::new(),
                self_closing: true,
                line: 0,
                col: 0,
            },
            &rules,
            0,
            &[],
            &HashMap::new(),
            &HashMap::new(),
            &morpher::ClassMetadata::default(),
            &mut Vec::new(),
            &HashMap::new(),
        );
        assert_eq!(node.style.width, Some(Length::Px(100.0)));
        assert_eq!(node.media_styles.len(), 2);
        let narrow = &node.media_styles[0];
        assert_eq!((narrow.min_width, narrow.max_width), (0, Some(600)));
        assert_eq!(narrow.style.width, Some(Length::Px(200.0)));
        assert_eq!(narrow.style.bg_color, [0.133_333_34, 0.133_333_34, 0.133_333_34, 1.0]);
        let wide = &node.media_styles[1];
        assert_eq!((wide.min_width, wide.max_width), (601, None));
        assert_eq!(wide.style.width, Some(Length::Px(300.0)));
        assert_eq!(wide.style.bg_color, [0.066_666_67, 0.066_666_67, 0.066_666_67, 1.0]);
    }

    #[test]
    fn event_subscription_scanner_ignores_strings_comments_and_other_methods() {
        let events = HashMap::from([("prefs".to_string(), "evt:prefs".to_string())]);
        assert_eq!(
            find_event_subscription("morphEffect(() => { prefs.on((p) => {}) })", &events),
            Some("prefs")
        );
        assert_eq!(find_event_subscription("prefs . on (handler)", &events), Some("prefs"));
        assert_eq!(find_event_subscription("obj.prefs.on(handler)", &events), None);
        assert_eq!(find_event_subscription("prefs.online(handler)", &events), None);
        assert_eq!(find_event_subscription("console.log('prefs.on(x)')", &events), None);
        assert_eq!(find_event_subscription("// prefs.on(x)\nprefs.emit(1)", &events), None);
        // Non-ASCII source must advance by whole chars; a byte-wise scan
        // would stall on the continuation byte of `é`.
        assert_eq!(find_event_subscription("const café = 1; prefs.on(x)", &events), Some("prefs"));
        assert_eq!(find_event_subscription("const caféprefs.on(x)", &events), None);
    }

    #[test]
    fn event_subscription_supports_destructured_object_param() {
        let root = scratch("event-destructure-object");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<{ a: string, b: string }>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { prefs } from './store.mx'

export default function App() {
  prefs.on(({ a, b }) => {
    console.log(a, b)
  })
  return <body />
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let body = win.channel_subs[0].get("body").expect("channel body");
        assert!(body.contains(r#"auto a = __ch_0["a"];"#), "{body}");
        assert!(body.contains(r#"auto b = __ch_0["b"];"#), "{body}");
        assert!(body.contains("std::println"), "{body}");
        assert!(!body.contains("static auto"), "locals must not be static: {body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_subscription_supports_destructured_array_param() {
        let root = scratch("event-destructure-array");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const pair = morphEvent<[string, string]>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { pair } from './store.mx'

export default function App() {
  pair.on(([a, b]) => console.log(a, b))
  return <body />
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let body = win.channel_subs[0].get("body").expect("channel body");
        assert!(body.contains("auto a = __ch_0[0];"), "{body}");
        assert!(body.contains("auto b = __ch_0[1];"), "{body}");
        assert!(!body.contains("static auto"), "locals must not be static: {body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_subscription_locals_are_not_static() {
        let root = scratch("event-locals");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<{ a: string }>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { prefs } from './store.mx'

export default function App() {
  prefs.on((p) => {
    const label = p.a
    console.log(label)
  })
  return <body />
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let body = win.channel_subs[0].get("body").expect("channel body");
        assert!(body.contains("auto label"), "{body}");
        assert!(!body.contains("static auto"), "locals must not be static: {body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_subscription_destructured_bindings_shadow_state() {
        let root = scratch("event-destructure-shadow");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<{ a: string, b: string }>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { morphState } from 'morph'
import { prefs } from './store.mx'

export default function App() {
  const [a, setA] = morphState("state")
  prefs.on(({ a, b }) => console.log(a, b))
  return <body><text>{a}</text></body>
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let body = win.channel_subs[0].get("body").expect("channel body");
        assert!(body.contains(r#"std::println("{} {}", a, b)"#), "{body}");
        assert!(!body.contains("__st_a"), "payload binding must shadow state: {body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_subscription_lowers_destructuring_defaults() {
        let root = scratch("event-destructure-default");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<{ a: string }>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { prefs } from './store.mx'

export default function App() {
  prefs.on(({ a = "fallback" }) => console.log(a))
  return <body />
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new().build_with_graph(&graph, &[], &HashMap::new()).unwrap()[0];
        let body = win.channel_subs[0].get("body").expect("channel body");
        assert!(body.contains("is_undefined()"), "{body}");
        assert!(body.contains(r#"JsValue("fallback")"#), "{body}");
        assert!(!morpher::contains_unsupported_marker(&body), "{body}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_channel_subscription_in_effect_is_rejected() {
        let root = scratch("nested-sub");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<string>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { morphEffect } from 'morph'
import { prefs } from './store.mx'

export default function App() {
  morphEffect(() => {
    prefs.on((p) => {})
  }, [])
  return <body />
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("nested channel subscription must fail");
        let msg = err.to_string();
        assert!(msg.contains("mx-event-scope"), "{msg}");
        assert!(msg.contains("morphEffect"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_channel_subscription_in_handler_is_rejected() {
        let root = scratch("nested-handler-sub");
        write_file(
            &root,
            "store.mx",
            "import { morphEvent } from 'morph'\nexport const prefs = morphEvent<string>()\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { prefs } from './store.mx'

export default function App() {
  return <button onClick={() => { prefs.on((p) => {}) }}>subscribe</button>
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("nested channel subscription must fail");
        let msg = err.to_string();
        assert!(msg.contains("mx-event-scope"), "{msg}");
        assert!(msg.contains("onClick"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_lowers_to_scene_and_applies_browser_sizing() {
        let root = scratch("inline_svg");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  return (
    <body>
      <svg viewBox="0 0 24 24" fill="currentColor">
        <path d="M0 0 L10 0 L10 10 Z" />
      </svg>
      <svg width="48" viewBox="0 0 24 12">
        <rect width="4" height="4" />
      </svg>
      <svg>
        <circle cx="5" cy="5" r="2" />
      </svg>
    </body>
  )
}
"#,
        );
        let win = &build_root(&root)[0];
        let svgs: Vec<&IRNode> = win
            .nodes
            .iter()
            .flat_map(|n| std::iter::once(n).chain(n.children.iter()))
            .filter(|n| n.node_type == "svg")
            .collect();
        assert_eq!(svgs.len(), 3, "expected 3 inline svg nodes");
        let first = svgs[0].svg_scene.as_ref().expect("scene");
        assert_eq!(first.view_box, Some([0.0, 0.0, 24.0, 24.0]));
        assert_eq!(first.shapes.len(), 1);
        assert_eq!(first.shapes[0].fill, morph_svg::SvgPaint::CurrentColor);
        assert_eq!(svgs[0].style.width, Some(Length::Px(300.0)));
        assert_eq!(svgs[0].style.height, Some(Length::Px(150.0)));
        assert_eq!(svgs[1].style.width, Some(Length::Px(48.0)));
        assert_eq!(svgs[1].style.height, Some(Length::Px(24.0)));
        assert_eq!(svgs[2].style.width, Some(Length::Px(300.0)));
        assert_eq!(svgs[2].style.height, Some(Length::Px(150.0)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_unsupported_feature_is_hard_diagnostic_with_element_and_line() {
        let root = scratch("inline_svg_diag");
        write_file(
            &root,
            "App.mx",
            "export default function App() {\n  return (\n    <body>\n      <svg viewBox=\"0 0 10 10\">\n        <path d=\"M0 0 L1 1\" filter=\"url(#f)\" />\n      </svg>\n    </body>\n  )\n}\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("filter must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("filter"), "{msg}");
        assert!(msg.contains("path"), "{msg}");
        assert!(msg.contains("line 5"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_text_and_image_lower_scene_and_features() {
        let root = scratch("inline_svg_text_image");
        write_file(
            &root,
            "App.mx",
            r##"
export default function App() {
  return (
    <body>
      <svg viewBox="0 0 60 40">
        <text x="4" y="20" font-family="DejaVu Sans" font-size="14" font-weight="bold" fill="#112233">Hello SVG</text>
        <image x="30" y="4" width="24" height="24" href="data:image/png;base64,AAAA" preserveAspectRatio="xMinYMax slice" />
      </svg>
    </body>
  )
}
"##,
        );
        let win = &build_root(&root)[0];
        let svg = win
            .nodes
            .iter()
            .flat_map(|n| std::iter::once(n).chain(n.children.iter()))
            .find(|n| n.node_type == "svg")
            .expect("svg node");
        let scene = svg.svg_scene.as_ref().expect("scene");
        assert!(scene.has_feature("text"), "{:?}", scene.features);
        assert!(scene.has_feature("image"), "{:?}", scene.features);
        let text_shape = scene.shapes.iter().find(|s| s.text.is_some()).expect("text shape");
        let text = text_shape.text.as_ref().unwrap();
        assert_eq!(text.content, "Hello SVG");
        assert_eq!(text.font_family, "DejaVu Sans");
        assert_eq!(text.font_size, 14.0);
        assert!(text.font_weight_bold);
        assert_eq!(text.matrix, [1.0, 0.0, 0.0, 1.0, 4.0, 20.0]);
        assert_eq!(scene.images.len(), 1);
        let img = &scene.images[0];
        assert_eq!(img.href, "data:image/png;base64,AAAA");
        assert_eq!((img.width, img.height), (24.0, 24.0));
        assert_eq!(img.matrix, [24.0, 0.0, 0.0, 24.0, 30.0, 4.0]);
        assert_eq!(img.preserve_aspect_ratio.align, morph_svg::PreserveAlign::XMinYMax);
        assert!(img.preserve_aspect_ratio.slice);
        let image_shape = scene.shapes.iter().find(|s| s.fill == morph_svg::SvgPaint::image(0));
        assert!(image_shape.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_tspan_is_rejected_with_element_and_line() {
        let root = scratch("inline_svg_tspan");
        write_file(
            &root,
            "App.mx",
            "export default function App() {\n  return (\n    <body>\n      <svg viewBox=\"0 0 10 10\">\n        <text x=\"0\" y=\"5\"><tspan>Hi</tspan></text>\n      </svg>\n    </body>\n  )\n}\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("tspan must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("tspan"), "{msg}");
        assert!(msg.contains("line 5"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_external_image_is_hard_diagnostic_with_line() {
        let root = scratch("inline_svg_ext_image");
        write_file(
            &root,
            "App.mx",
            "export default function App() {\n  return (\n    <body>\n      <svg viewBox=\"0 0 10 10\">\n        <image href=\"https://example.com/a.png\" width=\"4\" height=\"4\" />\n      </svg>\n    </body>\n  )\n}\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("external image must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("image"), "{msg}");
        assert!(msg.contains("line 5"), "{msg}");
        assert!(msg.contains("network image references"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_file_img_bakes_image_context_scene_with_intrinsic_size() {
        let root = scratch("svg_file_img");
        write_file(
            &root,
            "icon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\">\n  <path fill=\"currentColor\" stroke=\"#112233\" d=\"M0 0 L24 0 L24 24 Z\" />\n</svg>\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  return (
    <body>
      <img src="./icon.svg" alt="mark" />
      <img src="./icon.svg" width="48" />
      <img src={"./icon.svg"} height="12" />
    </body>
  )
}
"#,
        );
        let win = &build_root(&root)[0];
        let imgs: Vec<&IRNode> =
            win.nodes[0].children.iter().filter(|n| n.node_type == "svg").collect();
        assert_eq!(
            imgs.len(),
            3,
            "all three static .svg sources bake: {:?}",
            win.nodes[0].children.iter().map(|n| n.node_type.as_str()).collect::<Vec<_>>()
        );
        let scene = imgs[0].svg_scene.as_ref().expect("baked scene");
        assert!(scene.image_context);
        assert_eq!(scene.width, Some(24.0));
        assert_eq!(scene.intrinsic_size(), Some([24.0, 24.0]));
        assert_eq!(imgs[0].style.width, Some(Length::Px(24.0)));
        assert_eq!(imgs[0].style.height, Some(Length::Px(24.0)));
        assert_eq!(imgs[0].attrs.get("src").map(String::as_str), Some("./icon.svg"));
        assert!(imgs[0].attrs.contains_key("__svg_src"));
        assert!(imgs[0].reactive_attrs.is_empty(), "{:?}", imgs[0].reactive_attrs);
        // One declared dimension derives the other from the intrinsic ratio.
        assert_eq!(imgs[1].style.width, Some(Length::Px(48.0)));
        assert_eq!(imgs[1].style.height, Some(Length::Px(48.0)));
        assert_eq!(imgs[2].style.height, Some(Length::Px(12.0)));
        assert_eq!(imgs[2].style.width, Some(Length::Px(12.0)));
        // currentColor stays symbolic in the baked scene (sealed at runtime).
        assert!(scene.shapes.iter().any(|s| s.fill == morph_svg::SvgPaint::CurrentColor));
        assert!(scene.shapes.iter().any(|s| matches!(s.stroke, morph_svg::SvgPaint::Color { r, g, b, a } if (r - 17.0 / 255.0).abs() < 1e-4 && (g - 34.0 / 255.0).abs() < 1e-4 && (b - 51.0 / 255.0).abs() < 1e-4 && (a - 1.0).abs() < 1e-4)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_file_img_dynamic_src_stays_raster() {
        let root = scratch("svg_file_img_dynamic");
        write_file(
            &root,
            "icon.svg",
            "<svg viewBox=\"0 0 24 24\"><path d=\"M0 0 L24 24\" /></svg>\n",
        );
        write_file(
            &root,
            "App.mx",
            r#"
import { morphState } from 'morph'
export default function App() {
  const [src, setSrc] = morphState("./icon.svg")
  return (<body><img src={src} reloadKey={src} /></body>)
}
"#,
        );
        let win = &build_root(&root)[0];
        let img = win.nodes[0]
            .children
            .iter()
            .find(|n| n.node_type == "img")
            .expect("dynamic source stays a raster img");
        assert!(img.svg_scene.is_none());
        assert!(img.reactive_attrs.contains_key("src"), "{:?}", img.reactive_attrs);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_file_img_missing_file_is_hard_error() {
        let root = scratch("svg_file_img_missing");
        write_file(
            &root,
            "App.mx",
            "export default function App() { return (<body><img src=\"./missing.svg\" /></body>) }\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("missing .svg must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("missing.svg"), "{msg}");
        assert!(msg.contains("not found"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_file_img_unsupported_is_hard_error_with_element_and_line() {
        let root = scratch("svg_file_img_bad");
        write_file(
            &root,
            "icon.svg",
            "<svg viewBox=\"0 0 10 10\">\n  <path d=\"M0 0 L1 1\" filter=\"url(#f)\" />\n</svg>\n",
        );
        write_file(
            &root,
            "App.mx",
            "export default function App() { return (<body><img src=\"./icon.svg\" /></body>) }\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("unsupported attribute must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("icon.svg"), "{msg}");
        assert!(msg.contains("<path>"), "{msg}");
        assert!(msg.contains("line 2"), "{msg}");
        assert!(msg.contains("filter"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn svg_file_img_external_subresource_is_hard_error() {
        let root = scratch("svg_file_img_ext");
        write_file(
            &root,
            "icon.svg",
            "<svg viewBox=\"0 0 10 10\">\n  <image href=\"photo.png\" width=\"4\" height=\"4\" />\n</svg>\n",
        );
        write_file(
            &root,
            "App.mx",
            "export default function App() { return (<body><img src=\"./icon.svg\" /></body>) }\n",
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("external subresource must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("icon.svg"), "{msg}");
        assert!(msg.contains("<image>"), "{msg}");
        assert!(msg.contains("line 2"), "{msg}");
        assert!(msg.contains("external subresources"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_css_animation_lowers_scene_metadata() {
        let root = scratch("inline_svg_css_anim");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  return (
    <body>
      <svg viewBox="0 0 100 100">
        <g class="spin"><rect x="10" y="10" width="20" height="10" /></g>
        <path id="fade" d="M0 50 L10 50 L10 60 L0 60 Z" />
      </svg>
    </body>
  )
}
"#,
        );
        let css = morph_parser::parse_css(
            "@keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(180deg); } } \
             @keyframes fade { from { opacity: 0; fill: #f00; } to { opacity: 1; fill: #00f; } } \
             .spin { animation: spin 2s linear infinite; transform-box: fill-box; transform-origin: 50% 50%; } \
             #fade { animation: fade 1s; fill: #00f; }",
        )
        .unwrap();
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let win = &IRBuilder::new()
            .build_with_graph(&graph, &css.rules, &css.keyframes)
            .expect("build with svg css animation")[0];
        let svg = win
            .nodes
            .iter()
            .flat_map(|n| std::iter::once(n).chain(n.children.iter()))
            .find(|n| n.node_type == "svg")
            .expect("svg node");
        let scene = svg.svg_scene.as_ref().expect("scene");
        assert!(scene.has_feature("animate_css"), "{:?}", scene.features);
        // Elements are pre-order: svg(0), g.spin(1), rect(2), path#fade(3).
        assert_eq!(scene.elements.len(), 4);
        assert_eq!(scene.elements[1].tag, "g");
        assert_eq!(scene.elements[1].animations.len(), 1);
        assert_eq!(scene.elements[1].animations[0].name, "spin");
        assert!(scene.elements[1].animations[0].iterations < 0.0);
        assert_eq!(scene.elements[3].animations[0].name, "fade");
        // CSS fill on #fade overrides the inherited default black.
        let fade_shape = scene
            .shapes
            .iter()
            .find(|s| s.chain.last().is_some_and(|e| e.element == 3))
            .expect("fade shape");
        assert_eq!(fade_shape.fill, morph_svg::SvgPaint::color([0.0, 0.0, 1.0, 1.0]));
        // The group shape carries the full chain with origin-box metadata.
        let rect_shape = scene
            .shapes
            .iter()
            .find(|s| s.chain.last().is_some_and(|e| e.element == 2))
            .expect("rect shape");
        assert_eq!(rect_shape.chain.len(), 3);
        assert!(rect_shape.chain[0].is_root);
        // Keyframes converted with SVG paint props in raw form.
        let spin = win.keyframes.get("spin").expect("spin keyframes");
        assert!(spin[0].raw.contains_key("transform"), "{:?}", spin[0].raw);
        let fade = win.keyframes.get("fade").expect("fade keyframes");
        assert!(fade[0].declared.iter().any(|f| f == "opacity"));
        assert_eq!(fade[0].raw.get("fill").map(String::as_str), Some("red")); // lightningcss canonicalizes #f00
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_animated_d_is_hard_diagnostic() {
        let root = scratch("inline_svg_anim_d");
        write_file(
            &root,
            "App.mx",
            "export default function App() {\n  return (\n    <body>\n      <svg viewBox=\"0 0 10 10\">\n        <rect class=\"morph\" x=\"0\" y=\"0\" width=\"4\" height=\"4\" />\n      </svg>\n    </body>\n  )\n}\n",
        );
        let css = morph_parser::parse_css(
            "@keyframes morph { from { d: path('M0 0 L1 1'); } to { d: path('M0 0 L2 2'); } } \
             .morph { animation: morph 1s; }",
        )
        .unwrap();
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &css.rules, &css.keyframes)
            .expect_err("animated d must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("animating `d`"), "{msg}");
        assert!(msg.contains("<rect>"), "{msg}");
        assert!(msg.contains("line 5"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_svg_dynamic_attribute_is_rejected() {
        let root = scratch("inline_svg_dyn");
        write_file(
            &root,
            "App.mx",
            r#"
export default function App() {
  const w = "4";
  return (
    <body>
      <svg><rect width={w} height="4" /></svg>
    </body>
  )
}
"#,
        );
        let graph = morph_parser::resolve_graph(&root.join("App.mx"), &root).unwrap();
        let err = IRBuilder::new()
            .build_with_graph(&graph, &[], &HashMap::new())
            .expect_err("dynamic SVG attribute must fail the build");
        let msg = err.to_string();
        assert!(msg.contains("static literal"), "{msg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn static_class_literals_resolve_after_prop_binding() {
        assert_eq!(static_class_literal(r#"("spin-slow")"#).as_deref(), Some("spin-slow"));
        assert_eq!(static_class_literal(r#"(('a b'))"#).as_deref(), Some("a b"));
        assert_eq!(static_class_literal(r#"(`a b`)"#).as_deref(), Some("a b"));
        assert_eq!(static_class_literal(r#"(theme == "dark" ? "a" : "b")"#), None);
        assert_eq!(static_class_literal(r#"("a" + "b")"#), None);
        assert_eq!(static_class_literal(r#"(`a ${name}`)"#), None);
    }
}
