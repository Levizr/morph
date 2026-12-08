use anyhow::Result;
use morph_ir::IRWindow;
use morph_parser::routes::RouteEntry;
use std::path::Path;

use crate::feature_set::FeatureSet;
use crate::logic_emitter;
use crate::node_emitter;

/// Type-correct default for a signal decl whose real value arrives from a
/// body effect (`mutable_locals`).
fn zero_value_for_type(ty: &str) -> &'static str {
    match ty {
        "int" | "int32_t" | "int64_t" => "0",
        "double" | "float" => "0.0",
        "bool" => "false",
        "std::string" => "\"\"",
        "JsArray" => "JsArray{}",
        _ => "{}",
    }
}

const TEMPLATE: &str = include_str!("../../templates/app_main.cpp.tera");

/// Defense in depth: no generated translation unit may contain an internal
/// unsupported-construct marker. `morph check` rejects these shapes before
/// the build; this scan catches codegen-only paths that bypass the IR.
pub fn reject_generated_markers(label: &str, text: &str) -> Result<()> {
    if let Some(kind) = morpher::first_unsupported_marker(text) {
        anyhow::bail!(
            "mx-js-syntax: generated {label} contains an unsupported `{kind}` marker; this construct has no C++ lowering"
        );
    }
    Ok(())
}

pub struct CppEmitter<'a> {
    windows: &'a [IRWindow],
    routes: &'a [RouteEntry],
    /// Route IR, positionally paired with `routes` by rid (built per
    /// route graph in the build command; empty when routes aren't built).
    routes_ir: &'a [(RouteEntry, IRWindow)],
    /// App-wide window defaults for routes without `windowConfig`.
    app_window: Option<(String, u32, u32)>,
    /// Page-cache capacity from `navigation.cache` (`0` = destroy on
    /// leave, N = LRU cap, -1 = `"all"`). Emitted as `kMorphPageCache`.
    page_cache: i64,
    /// App-wide ownership defaults (`parent`/`modal`/`role` from
    /// `[window]` in morph.config.json) for routes without their own.
    /// Parent is the raw string (`""` none, `"auto"` focused, id, route).
    app_ownership: (String, bool, i64),
    /// Compile in the headless self-test (`--morph-self-test`).
    self_test: bool,
    /// Build-time `import.meta.env` constants for JSX/handler snippets.
    env: std::collections::HashMap<String, String>,
    /// Cleaned app name for file-backed platform APIs (`morphStorage`).
    app_id: String,
}

impl<'a> CppEmitter<'a> {
    pub fn new(windows: &'a [IRWindow]) -> Self {
        Self {
            windows,
            routes: &[],
            routes_ir: &[],
            app_window: None,
            page_cache: 0,
            app_ownership: (String::new(), false, 0),
            self_test: false,
            env: std::collections::HashMap::new(),
            app_id: "app".to_string(),
        }
    }

    /// Build-time `import.meta.env` constants for JSX/handler snippets.
    /// Chained before `emit`.
    pub fn with_env(mut self, env: std::collections::HashMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// Per-app identity for file-backed platform APIs (`morphStorage`).
    /// Chained before `emit`.
    pub fn with_app_id(mut self, app_id: String) -> Self {
        self.app_id = app_id;
        self
    }

    /// Attach the route manifest (RID table). Chained before `emit`.
    pub fn with_routes(mut self, routes: &'a [RouteEntry]) -> Self {
        self.routes = routes;
        self
    }

    /// Attach built route IR for mount emission. Chained before `emit`.
    pub fn with_routes_ir(mut self, routes_ir: &'a [(RouteEntry, IRWindow)]) -> Self {
        self.routes_ir = routes_ir;
        self
    }

    /// App-wide window defaults (`[window]` in morph.config.json) for
    /// routes without their own `windowConfig`. Chained before `emit`.
    pub fn with_app_window(mut self, title: String, width: u32, height: u32) -> Self {
        self.app_window = Some((title, width, height));
        self
    }

    /// Page-cache capacity (`navigation.cache` resolved to 0 / N / -1).
    /// Chained before `emit`.
    pub fn with_page_cache(mut self, cap: i64) -> Self {
        self.page_cache = cap;
        self
    }

    /// App-wide ownership defaults (`parent` raw string, `modal`, `role`
    /// int from `[window]`). Chained before `emit`.
    pub fn with_window_ownership(mut self, parent: String, modal: bool, role: i64) -> Self {
        self.app_ownership = (parent, modal, role);
        self
    }

    /// Compile in the headless self-test body (`--morph-self-test`).
    /// Off by default — the checks never run in shipped apps.
    /// Chained before `emit`.
    pub fn with_self_test(mut self, on: bool) -> Self {
        self.self_test = on;
        self
    }

    pub fn emit(&self, output_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(output_dir)?;
        // JSX expressions and handlers translate during emission; collect
        // the runtime headers their snippets need for the include block.
        node_emitter::reset_snippet_includes();
        node_emitter::set_snippet_env(&self.env);
        node_emitter::set_snippet_app_id(&self.app_id);
        // Consts lowered to module-scope reactive lambdas whose bodies read
        // mount state become ctx-taking helpers during the route pass below.
        let mut ctx_const_names: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        let mut fs = FeatureSet::new();
        fs.scan(self.windows);
        // Route trees can enable features the entry never touches
        // (input, scroll, …) — scan their nodes too.
        fs.scan(self.routes_ir.iter().map(|(_, w)| w));
        let mut headers = fs.required_headers();
        if !self.routes_ir.is_empty() {
            // Route mount Contexts always declare EffectNode*/Channel*
            // vectors, so the declarations must be visible even when no
            // route uses effects or channels (link cost stays zero —
            // unused inline/header-only code never emits).
            for h in ["reactivity/signal.h", "reactivity/channel.h"] {
                if !headers.contains(&h.to_string()) {
                    headers.push(h.to_string());
                }
            }
        }
        let defines = fs.required_defines();

        // Collect state decls
        let mut state_decls = Vec::new();
        let mut seen_signals = std::collections::HashSet::new();
        for w in self.windows {
            for sv in &w.state_vars {
                let init = sv.get("init").cloned().unwrap_or_else(|| "0".into());
                let name = sv.get("getter").cloned().unwrap_or_else(|| "unknown".into());
                let ty = infer_cpp_type(&init);
                let init = if ty == "JsArray" && is_array_literal(&init) {
                    "JsArray{}".to_string()
                } else {
                    init.clone()
                };
                state_decls.push(serde_json::json!({
                    "signal_name": format!("__st_{}", name),
                    "type": ty,
                    "init": init
                }));
            }
            // Mutable body locals get a signal each. The body effect seeds
            // the real value before node construction, so the declared
            // initializer only has to be type-correct.
            for ml in &w.mutable_locals {
                let name = ml.get("name").map_or("", String::as_str);
                if name.is_empty() || !seen_signals.insert(name.to_string()) {
                    continue;
                }
                let ty = ml.get("type").map_or("JsValue", String::as_str);
                state_decls.push(serde_json::json!({
                    "signal_name": format!("__st_{}", name),
                    "type": ty,
                    "init": zero_value_for_type(ty),
                    "body_local": true,
                }));
            }
        }

        // Event declarations for static channel emission + morph_api.h.
        // Deduped by identity key (module path + event name). Route
        // events join: channels are app-global, one static each.
        let mut event_decls: Vec<std::collections::HashMap<String, String>> = Vec::new();
        {
            let mut seen_keys = std::collections::HashSet::new();
            for w in self.windows.iter().chain(self.routes_ir.iter().map(|(_, w)| w)) {
                for ev in &w.event_decls {
                    let key = ev.get("key").cloned().unwrap_or_default();
                    if key.is_empty() || !seen_keys.insert(key.clone()) {
                        continue;
                    }
                    if ev.get("accessor").map_or(true, |a| a.is_empty()) {
                        continue;
                    }
                    event_decls.push(ev.clone());
                }
            }
        }
        // Legacy string channel id → namespace accessor expression. The
        // builder still emits `morph::channel("<id>")` placeholders (shared
        // with the dev TU); the build TU lowers every occurrence to the
        // static accessor so no string lookup survives in app.cpp.
        // Entries are (raw id, `morph::channel("<escaped>")` needle, expr).
        let channel_lower: Vec<(String, String, String)> = event_decls
            .iter()
            .map(|ev| {
                let raw = ev.get("channel").cloned().unwrap_or_default();
                let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
                let expr = event_expr(
                    ev.get("ns").map_or("", String::as_str),
                    ev.get("accessor").map_or("", String::as_str),
                );
                (raw, format!("morph::channel(\"{escaped}\")"), expr)
            })
            .collect();
        let lower_channels = |src: String| -> String {
            let mut out = src;
            for (_, needle, expr) in &channel_lower {
                if out.contains(needle.as_str()) {
                    out = out.replace(needle.as_str(), expr);
                }
            }
            out
        };

        // Window code via node_emitter (with state map for generic transpilation)
        let mut window_code_parts = Vec::new();
        // WID assignment: declaration order. The route manifest owns this
        // table once route.mx lands; until then the codegen order is the
        // table (stable within a build, like MID numbering).
        for (wid, win) in self.windows.iter().enumerate() {
            let mut state_map = std::collections::HashMap::new();
            for sv in &win.state_vars {
                if let (Some(getter), Some(_setter)) = (sv.get("getter"), sv.get("setter")) {
                    state_map.insert(getter.clone(), format!("__st_{getter}.get()"));
                    // setter name is like setUser for getter user, but we have setter field
                    if let Some(setter) = sv.get("setter") {
                        state_map.insert(setter.clone(), format!("__st_{getter}.set"));
                    }
                }
            }
            // Mutable body locals: signal reads like state, written by the
            // body effect through the setter lowering.
            for ml in &win.mutable_locals {
                let name = ml.get("name").map_or("", String::as_str);
                if !name.is_empty() {
                    state_map.insert(name.to_string(), format!("__st_{name}.get()"));
                }
            }
            for rv in &win.ref_vars {
                if let (Some(source), Some(expr)) = (rv.get("source"), rv.get("expr")) {
                    if !source.is_empty() && !expr.is_empty() {
                        state_map.insert(source.clone(), expr.clone());
                    }
                }
            }
            for sv in &win.shared_vars {
                if let (Some(getter), Some(accessor)) = (sv.get("getter"), sv.get("accessor")) {
                    let ns = sv.get("ns").map_or("", String::as_str);
                    let read = shared_expr(ns, accessor);
                    state_map.insert(getter.clone(), format!("{read}.get()"));
                    if let Some(setter) = sv.get("setter") {
                        state_map.insert(setter.clone(), format!("{read}.set"));
                    }
                }
            }
            // Universal module bindings (functions/vars/classes): calls
            // and reads rewrite to the defining namespace (aliases are
            // never local bindings, so they contribute nothing here).
            for b in &win.module_bindings {
                let kind = b.get("kind").map_or("", String::as_str);
                if kind == "import" {
                    if let (Some(local), Some(expr)) = (b.get("local"), b.get("expr")) {
                        if !local.is_empty() && !expr.is_empty() {
                            state_map.insert(local.clone(), expr.clone());
                        }
                    }
                    continue;
                }
                if kind != "function" && kind != "var" && kind != "class" {
                    continue;
                }
                if let (Some(ns), Some(name)) = (b.get("ns"), b.get("name")) {
                    if !ns.is_empty() && !name.is_empty() {
                        state_map.insert(name.clone(), morph_ir::qualified_binding_ref(ns, name));
                    }
                }
            }
            // Reactive const lambdas re-evaluate on every reference. Consts
            // whose body reads mount state became ctx-taking helpers during the
            // route pass — their reads must forward the mount context.
            for name in &win.reactive_consts {
                let read = if ctx_const_names.contains(name) {
                    format!("{name}(ctx)")
                } else {
                    format!("{name}()")
                };
                state_map.insert(name.clone(), read);
            }
            let state_types = ambient_state_types(win);
            let mut code = String::new();
            let var = format!("win_{}", win.window_id);
            code.push_str(&format!(
                "auto {var} = std::make_shared<MorphWindow>(\"{}\", {}, {}, {});\n",
                win.title,
                win.width,
                win.height,
                if win.visible { "true" } else { "false" }
            ));
            // WID-keyed registry (shared ownership) + one-time string alias
            // for dynamic id resolution. The main loop pumps the registry,
            // so the {var} local below is setup-only — it is reset() at
            // the end of this window's block.
            code.push_str(&format!("wm.registerWindow({wid}, {var});\n"));
            code.push_str(&format!(
                "wm.registerAlias(\"{}\", {wid});\n",
                win.window_id.replace('\\', "\\\\").replace('"', "\\\"")
            ));
            if win.min_width.is_some()
                || win.max_width.is_some()
                || win.min_height.is_some()
                || win.max_height.is_some()
            {
                let min_w = win.min_width.map_or_else(|| "-1".into(), |v| v.to_string());
                let min_h = win.min_height.map_or_else(|| "-1".into(), |v| v.to_string());
                let max_w = win.max_width.map_or_else(|| "-1".into(), |v| v.to_string());
                let max_h = win.max_height.map_or_else(|| "-1".into(), |v| v.to_string());
                code.push_str(&format!(
                    "{var}->setConstraints({min_w}, {min_h}, {max_w}, {max_h});\n"
                ));
            }
            // Body-level flow (`if` / `for` / ... outside functions) runs
            // before node construction so JSX reads seeded values on the
            // first frame; the effect re-runs on whatever state it reads.
            for eff in &win.body_effects {
                code.extend(["morph::create_effect(", eff, ");\n"]);
            }
            for node in &win.nodes {
                let c = node_emitter::emit_node_with_state(
                    node,
                    Some(&var),
                    &fs.features,
                    &state_map,
                    &state_types,
                    None,
                );
                if !c.is_empty() {
                    code.push_str(&c);
                    code.push('\n');
                }
            }
            for log in &win.startup_logs {
                code.push_str(&format!(
                    "    fprintf(stderr, \"{}\\n\");\n",
                    log.replace('\\', "\\\\").replace('"', "\\\"")
                ));
            }
            // morphEffect declarations: empty deps run once, otherwise the
            // effect auto-subscribes to whatever signals the body reads.
            for ed in &win.effect_decls {
                let lambda = ed.get("lambda").map_or("", String::as_str);
                if lambda.is_empty() {
                    continue;
                }
                let deps = ed.get("deps").map_or("", |d| d.trim());
                if deps == "[]" {
                    code.push_str("    { // morphEffect (run once)\n");
                    code.push_str(&format!("        auto __ef_fn = {lambda};\n"));
                    code.push_str("        __ef_fn();\n");
                    code.push_str("    }\n");
                } else {
                    code.push_str(&format!("    morph::create_effect({lambda});\n"));
                }
            }
            for sub in &win.channel_subs {
                let channel = sub.get("channel").map_or("", String::as_str);
                let body = sub.get("body").map_or("", String::as_str);
                if channel.is_empty() || body.is_empty() {
                    continue;
                }
                // Prefer the static namespace accessor; hand-built IR
                // without event decls falls back to the string registry.
                let target = channel_lower
                    .iter()
                    .find(|(raw, _, _)| raw == channel)
                    .map(|(_, _, expr)| expr.clone())
                    .unwrap_or_else(|| {
                        let escaped = channel.replace('\\', "\\\\").replace('"', "\\\"");
                        format!("morph::channel(\"{escaped}\")")
                    });
                code.push_str(&format!("    {target}.on({body});\n"));
            }
            // `useWindow()` with no argument resolves to this window's WID
            // (arg-free marker — plain substitution is exact and safe).
            let code = code.replace("__morph_current_window()", &wid.to_string());
            let mut code = resolve_window_placeholders(&code, self.routes)?;
            // Release the setup-only local: the registry owns the window
            // from here on. A lingering shared_ptr would keep a closed
            // entry window on screen — destroyLocked erases the registry
            // entry, but the X window dies only when the last owner
            // releases (the app would then exit only once every window
            // is gone, looking like "main died with the popup").
            code.push_str(&format!("{var}.reset();\n"));
            window_code_parts.push(lower_channels(code));
        }
        let window_code = window_code_parts.join("\n");

        // List factories
        let mut factories = Vec::new();
        for w in self.windows {
            let mut state_map = std::collections::HashMap::new();
            for sv in &w.state_vars {
                if let Some(getter) = sv.get("getter") {
                    state_map.insert(getter.clone(), format!("__st_{getter}.get()"));
                    if let Some(setter) = sv.get("setter") {
                        state_map.insert(setter.clone(), format!("__st_{getter}.set"));
                    }
                }
            }
            for sv in &w.shared_vars {
                if let (Some(getter), Some(accessor)) = (sv.get("getter"), sv.get("accessor")) {
                    let ns = sv.get("ns").map_or("", String::as_str);
                    let read = shared_expr(ns, accessor);
                    state_map.insert(getter.clone(), format!("{read}.get()"));
                    if let Some(setter) = sv.get("setter") {
                        state_map.insert(setter.clone(), format!("{read}.set"));
                    }
                }
            }
            for b in &w.module_bindings {
                let kind = b.get("kind").map_or("", String::as_str);
                if kind == "import" {
                    if let (Some(local), Some(expr)) = (b.get("local"), b.get("expr")) {
                        if !local.is_empty() && !expr.is_empty() {
                            state_map.insert(local.clone(), expr.clone());
                        }
                    }
                    continue;
                }
                if kind != "function" && kind != "var" && kind != "class" {
                    continue;
                }
                if let (Some(ns), Some(name)) = (b.get("ns"), b.get("name")) {
                    if !ns.is_empty() && !name.is_empty() {
                        state_map.insert(name.clone(), morph_ir::qualified_binding_ref(ns, name));
                    }
                }
            }
            for name in &w.reactive_consts {
                let read = if ctx_const_names.contains(name) {
                    format!("{name}(ctx)")
                } else {
                    format!("{name}()")
                };
                state_map.insert(name.clone(), read);
            }
            for rv in &w.ref_vars {
                if let (Some(source), Some(expr)) = (rv.get("source"), rv.get("expr")) {
                    if !source.is_empty() && !expr.is_empty() {
                        state_map.insert(source.clone(), expr.clone());
                    }
                }
            }
            let state_types = ambient_state_types(w);
            for n in logic_emitter::collect_list_nodes(&w.nodes) {
                if let Some(fac) = list_factory_for(n, &state_map, &state_types, &fs.features) {
                    factories.push(fac);
                }
            }
        }
        // Route list factories ride the same emission with the mount
        // state map. A factory body touching `ctx->` cannot compile at
        // namespace scope — that stays a clear `mx-route-state` error.
        for (route, win) in self.routes_ir {
            let state_map = route_state_map(win, &ctx_const_names);
            let state_types = ambient_state_types(win);
            for n in logic_emitter::collect_list_nodes(&win.nodes) {
                match list_factory_for(n, &state_map, &state_types, &fs.features) {
                    Some(fac) if fac.contains("ctx->") => anyhow::bail!(
                        "mx-route-state: route {} reads mount state inside keyed-list item `{}`; move the read out of the template or into shared state. Learn more: https://morph.levizr.com/docs/errors/mx-route-state",
                        route.id,
                        n.node_id
                    ),
                    Some(fac) => factories.push(fac),
                    None => {}
                }
            }
        }
        let list_factory_code = factories.join("\n\n");

        // Keyframe registration (per-window keyframes are app-global) — port of
        // Python emitter.py which registers them once before any window.
        // Route keyframes join; identical registrations dedupe (shared
        // components animate the same way in every tree).
        let mut keyframe_parts = Vec::new();
        for w in self.windows.iter().chain(self.routes_ir.iter().map(|(_, w)| w)) {
            let kf = node_emitter::keyframe_registration_code(&w.keyframes, &fs.features);
            if !kf.is_empty() && !keyframe_parts.contains(&kf) {
                keyframe_parts.push(kf);
            }
        }
        let keyframe_code = keyframe_parts.join("\n");

        // Extra headers (dedup)
        let mut extra_headers: Vec<String> = self
            .windows
            .iter()
            .chain(self.routes_ir.iter().map(|(_, w)| w))
            .flat_map(|w| w.extra_headers.clone())
            .collect();
        extra_headers.sort();
        extra_headers.dedup();

        // Premain entries, raw (pre-join) for definition lookup.
        let mut premain_entries: Vec<String> =
            self.windows.iter().flat_map(|w| w.premain_functions.clone()).collect();
        // Route module globals join the app-global premain (route
        // functions are app-global by design). Exact duplicates
        // (helpers shared with the entry) emit once. Helpers touching
        // mount state (`ctx->`) become context-taking templates (one
        // definition serves every mount); anything else untranslatable
        // keeps the `mx-route-state` error.
        let mut ctx_helpers: Vec<String> = Vec::new();
        for (route, win) in self.routes_ir {
            let mut entries: Vec<(String, String)> = Vec::new();
            for entry in &win.premain_functions {
                let (prelude, rest) = morpher::codegen::js_comparison::split_js_cmp_preludes(entry);
                if !prelude.trim().is_empty() && !premain_entries.contains(&prelude) {
                    premain_entries.push(prelude);
                }
                let rest = rest.trim().to_string();
                if rest.is_empty() {
                    continue;
                }
                if !entries.iter().any(|(_, original)| original == &rest) {
                    entries.push((entry.clone(), rest));
                }
            }
            let mut done: Vec<(String, String, String)> = Vec::new();
            loop {
                let mut made = false;
                for (_, rest) in &entries {
                    if done.iter().any(|(_, original, _)| original == rest) {
                        continue;
                    }
                    let needs = {
                        let refs: Vec<&str> = done.iter().map(|(n, _, _)| n.as_str()).collect();
                        rest.contains("ctx->")
                            || rest.contains("__morph_current_window()")
                            || calls_helper(rest, &refs)
                    };
                    if !needs {
                        continue;
                    }
                    if let Some((name, body)) = const_lambda_ctx_helper(&rest) {
                        done.push((name.clone(), rest.clone(), body.clone()));
                        ctx_const_names.insert(name.clone());
                        made = true;
                        // The const lambda is replaced by the context-taking
                        // helper: drop module-scope const-lambda entries with
                        // the same name so the helper is the only definition.
                        let marker = format!("auto {} = []()", name);
                        premain_entries.retain(|e| !e.contains(&marker));
                    } else {
                        match route_ctx_helper(&rest) {
                            Some((name, body)) => {
                                done.push((name, rest.clone(), body));
                                made = true;
                            }
                            None => anyhow::bail!(
                                "mx-route-state: route {} references route state/props from module scope ({}); move it into the component body or pass explicit parameters. Learn more: https://morph.levizr.com/docs/errors/mx-route-state",
                                route.id,
                                rest.lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("?")
                                    .trim()
                            ),
                        }
                    }
                }
                if !made {
                    break;
                }
            }
            let names: Vec<String> = done.iter().map(|(n, _, _)| n.clone()).collect();
            for (name, _, body) in &done {
                if !ctx_helpers.contains(name) {
                    ctx_helpers.push(name.clone());
                }
                let body = rewrite_helper_calls(body, &names);
                if !premain_entries.contains(&body) {
                    premain_entries.push(body);
                }
            }
            for (_, rest) in &entries {
                if done.iter().any(|(_, original, _)| original == rest) {
                    continue;
                }
                if !premain_entries.contains(rest) {
                    premain_entries.push(rest.clone());
                }
            }
        }
        // Universal module bindings across windows, deduped by identity.
        // Route bindings join (definitions live once at their namespace).
        let mut module_bindings_all: Vec<std::collections::HashMap<String, String>> = Vec::new();
        {
            let mut seen_keys = std::collections::HashSet::new();
            for w in self.windows.iter().chain(self.routes_ir.iter().map(|(_, w)| w)) {
                for b in &w.module_bindings {
                    let key = b.get("key").cloned().unwrap_or_default();
                    if key.is_empty() || !seen_keys.insert(key.clone()) {
                        continue;
                    }
                    module_bindings_all.push(b.clone());
                }
            }
        }
        // Class definitions move to the header (full definition needed
        // for `new`; a second copy in premain would redefine). Everything
        // else stays; event placeholders lower everywhere including moved
        // class bodies.
        let mut moved_classes: Vec<(String, String)> = Vec::new();
        let mut kept_entries: Vec<String> = Vec::new();
        for entry in premain_entries {
            match move_class_entry(&entry, &module_bindings_all) {
                Some((ns, inner)) => {
                    moved_classes.push((ns, lower_channels(inner)));
                }
                None => kept_entries.push(entry),
            }
        }
        // Premain code (functions like doLogin, logout). Event emit
        // placeholders lower to static accessors like window code.
        // Window placeholders resolve too — except bare useWindow(),
        // which has no window at module scope (hard error).
        // Defaults stay in `morph_api.h` (included at the top of app.cpp);
        // repeating them on the definition is a C++ error.
        let premain_defs: Vec<String> =
            kept_entries.iter().map(|e| logic_emitter::strip_param_defaults(e)).collect();
        let premain_code = lower_channels(premain_defs.join("\n\n"));
        let mut premain_code = resolve_window_placeholders(&premain_code, self.routes)?;

        // Native mode: user C++ imports via `import "./file.cpp"`
        // Native mode: user C++ imports via `import "./file.cpp"`
        let mut cpp_includes: Vec<serde_json::Value> = Vec::new();
        let mut seen_paths = std::collections::HashSet::new();
        for w in self.windows.iter().chain(self.routes_ir.iter().map(|(_, w)| w)) {
            for import in &w.cpp_imports {
                if let Some(path) = import.get("path") {
                    if !path.is_empty() && seen_paths.insert(path.clone()) {
                        let import_path = import.get("import_path").map_or("", String::as_str);
                        cpp_includes.push(serde_json::json!({
                            "import_path": import_path,
                            "path": path,
                        }));
                    }
                }
            }
        }
        let native_mode = !cpp_includes.is_empty();

        // Const-derived ctx helpers (`auto NAME = []() { … ctx->… };`) are
        // invoked through the reactive-const read path as `NAME()`; the
        // ctx-taking helper must receive the mount context, so rewrite those
        // call sites too.
        let mut window_code = window_code;
        for n in &ctx_const_names {
            window_code = window_code.replacen(&format!("{n}()"), &format!("{n}(ctx)"), 0);
        }

        // Render via Tera one_off
        let mut ctx = tera::Context::new();
        // (main loop pumps the WindowManager registry — no per-window
        // template vars needed)
        ctx.insert("window_code", &window_code);
        // Route mounts (Context + mount/unmount + per-route mid dispatch
        // per route.mx) + dynamic-window helpers. `useWindow()` inside a
        // mount resolves to the mounting window (`__wid`); every other
        // window placeholder resolves against the manifest. Channel
        // placeholders lower like window code.
        let mut route_mounts = generate_route_mounts(self.routes_ir, &fs.features, &channel_lower);
        route_mounts = rewrite_helper_calls(&route_mounts, &ctx_helpers);
        let route_mounts = route_mounts.replace("__morph_current_window()", "__wid");
        let route_mounts = resolve_window_placeholders(&route_mounts, self.routes)?;
        let mut route_mounts = lower_channels(route_mounts);
        {
            let (app_title, app_width, app_height) = self.app_window.as_ref().map_or_else(
                || ("Morph App".to_string(), 800, 600),
                |(t, w, h)| (t.clone(), *w, *h),
            );
            let helpers = generate_window_helpers(
                self.routes_ir,
                &app_title,
                app_width,
                app_height,
                self.page_cache,
                self.app_ownership.clone(),
            )?;
            if !helpers.is_empty() {
                // Module-level helpers (premain) can create or navigate
                // windows too; their definitions live in the route-mount
                // section below, so declare the entry points up front.
                premain_code = format!(
                    "WID __morph_create_window(int rid, const JsObject& opts);\n\
                     bool __morph_navigate_window(WID wid, int rid, const JsObject& props);\n\
                     {premain_code}"
                );
                // Helpers precede the mounts: navigate/create are called
                // from mount bodies, so they must be declared first. The
                // reverse order is safe too — mount_into calls mount_* via
                // the morph_routes.h declarations.
                route_mounts.insert_str(0, &(helpers + "\n\n"));
            }
        }
        ctx.insert("route_mounts", &route_mounts);
        // Module initializers: top-level side effects run exactly once,
        // dependency-first, before the event loop (and before the
        // self-test branch, so headless runs execute them too). Every
        // module records its init in emission order; windows/routes
        // overlap, so dedupe here (each init is also guarded).
        let mut module_init_calls: Vec<String> = Vec::new();
        for w in self.windows.iter().chain(self.routes_ir.iter().map(|(_, w)| w)) {
            for call in &w.module_init_calls {
                if !module_init_calls.contains(call) {
                    module_init_calls.push(call.clone());
                }
            }
        }
        let mut module_init_code =
            String::from("// ── Module initializers (top-level side effects) ──\nstatic void __morph_run_module_inits()\n{\n");
        for call in &module_init_calls {
            module_init_code.push_str(&format!("    {call}();\n"));
        }
        module_init_code.push_str("}\n");
        ctx.insert("module_init_code", &module_init_code);
        ctx.insert("keyframe_code", &keyframe_code);
        ctx.insert("list_factory_code", &list_factory_code);
        // Entry-window `morphRef()` handles are app-global statics: node
        // handlers and keyed-list factories can name them without captures,
        // and node attachment/detachment manages the slot lifetime.
        let mut ref_decls: Vec<String> = Vec::new();
        for w in self.windows {
            for rv in &w.ref_vars {
                if rv.get("scope").map(String::as_str) != Some("window") {
                    continue;
                }
                if let Some(name) = rv.get("name").filter(|name| !name.is_empty()) {
                    if !ref_decls.contains(name) {
                        ref_decls.push(name.clone());
                    }
                }
            }
        }
        ctx.insert("ref_decls", &ref_decls);
        ctx.insert("headers", &headers);
        ctx.insert("extra_headers", &extra_headers);
        ctx.insert("defines", &defines);
        ctx.insert("dev_mode", &false);
        // Lean-binary template branches (derived scan, never user-set).
        ctx.insert("reactive", &fs.features.contains("reactivity"));
        ctx.insert("tasks", &fs.features.contains("tasks"));
        ctx.insert("animation_frame", &fs.features.contains("animation_frame"));
        ctx.insert("microtasks", &fs.features.contains("microtasks"));
        ctx.insert("channels", &fs.features.contains("channels"));
        ctx.insert("reactive_color", &fs.features.contains("reactive_color"));
        ctx.insert("premain_code", &premain_code);
        ctx.insert("state_decls", &state_decls);
        ctx.insert("native_mode", &native_mode);
        ctx.insert("cpp_includes", &cpp_includes);

        // `mid` indexed-accessor definitions (after the state signals) +
        // headless self-test body for `--morph-self-test` (opt-in via
        // `morph build --self-test`; shipped binaries carry a stub so the
        // test body — dead weight at runtime — never ships by default).
        let mid_code = generate_mid_code(self.windows, &premain_code);
        ctx.insert("mid_code", &mid_code);
        let self_test_code = if self.self_test {
            let full = generate_self_test(self.windows, self.routes);
            resolve_window_placeholders(&full, self.routes)?
        } else {
            "int morph_self_test() {\n    printf(\"[morph-self-test] not compiled in (rebuild with --self-test)\\n\");\n    return 0;\n}".to_string()
        };
        ctx.insert("self_test_code", &self_test_code);

        // Snippet includes surface only when JSX expressions/handlers are
        // translated, so merge them after every emitter has run.
        extra_headers.extend(node_emitter::take_snippet_includes());
        extra_headers.sort();
        extra_headers.dedup();
        ctx.insert("extra_headers", &extra_headers);

        let rendered = tera::Tera::one_off(TEMPLATE, &ctx, false)
            .unwrap_or_else(|e| format!("// Tera error: {e}\n{TEMPLATE}"));
        // Same hazard as the dev TU: snippet bodies spliced into lambdas
        // must not carry namespace-scope `morph::js_cmp` helpers.
        let rendered = morpher::codegen::js_comparison::hoist_js_cmp_preludes(&rendered);

        reject_generated_markers("app.cpp", &rendered)?;
        std::fs::write(output_dir.join("app.cpp"), rendered)?;

        // Per-project native contract: signal/channel definitions +
        // wrappers for user C++. Always generated (not just native mode)
        // so `#include "morph_api.h"` in app.cpp never dangles.
        let wrapped: Vec<(String, String)> =
            kept_entries.iter().filter_map(|e| logic_emitter::split_module_ns(e)).collect();
        let api_header = generate_morph_api_header(
            self.windows,
            self.routes_ir.iter().map(|(_, w)| w),
            &premain_code,
            &event_decls,
            &module_bindings_all,
            &moved_classes,
            &wrapped,
        );
        let api_header = morpher::codegen::js_comparison::hoist_js_cmp_preludes(&api_header);
        reject_generated_markers("morph_api.h", &api_header)?;
        std::fs::write(output_dir.join("morph_api.h"), api_header)?;

        // Route manifest: RID consts for every route.mx (`app::routes::`).
        // Always generated so `#include "morph_routes.h"` never dangles —
        // an empty manifest is just kRouteCount = 0.
        let mount_ns: Vec<String> =
            self.routes_ir.iter().map(|(route, _)| route_ns_name(&route.id)).collect();
        let mount_decls: Vec<(&str, &str)> = self
            .routes_ir
            .iter()
            .zip(mount_ns.iter())
            .map(|((route, _), ns)| (ns.as_str(), route.const_name.as_str()))
            .collect();
        let routes_header = generate_morph_routes_header(self.routes, &mount_decls);
        reject_generated_markers("morph_routes.h", &routes_header)?;
        std::fs::write(output_dir.join("morph_routes.h"), routes_header)?;

        // Generate _morph_state.h for native mode (signals + JSX wrappers;
        // module function decls live namespaced via split parsing now).
        if native_mode {
            let state_header = logic_emitter::generate_state_header(self.windows, &kept_entries);
            reject_generated_markers("_morph_state.h", &state_header)?;
            std::fs::write(output_dir.join("_morph_state.h"), state_header)?;
        }
        Ok(())
    }
}

fn infer_cpp_type(init: &str) -> String {
    let s = init.trim();
    if s == "true" || s == "false" {
        return "bool".into();
    }
    if s.starts_with('"') || s.starts_with('\'') {
        return "std::string".into();
    }
    if s.contains('.') {
        return "double".into();
    }
    if s.parse::<i64>().is_ok() {
        return "int".into();
    }
    if is_array_literal(s) {
        return "JsArray".into();
    }
    "auto".into()
}

fn is_array_literal(s: &str) -> bool {
    let t = s.trim();
    t.starts_with('[') && t.ends_with(']')
}

fn clean_shared_init(init: &str, ty: &str) -> String {
    let t = init.trim();
    if ty == "JsArray" && is_array_literal(t) {
        return "JsArray{}".to_string();
    }
    if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        return format!("\"{}\"", t[1..t.len() - 1].replace('"', "\\\""));
    }
    t.to_string()
}

/// Fully-qualified shared accessor call in the generated program. Empty
/// namespace (hand-built IR) falls back to global scope. Absolute
/// (`::app::...`): premain bodies sit inside their own namespace blocks,
/// where a leading `app::` would resolve through `app::app`.
fn shared_expr(ns: &str, accessor: &str) -> String {
    if ns.is_empty() {
        format!("{accessor}()")
    } else {
        format!("::{}::{ns}::{accessor}()", morph_ir::MODULE_NS_ROOT)
    }
}

/// Fully-qualified event channel accessor call. Mirrors `shared_expr`.
fn event_expr(ns: &str, accessor: &str) -> String {
    if ns.is_empty() {
        format!("{accessor}()")
    } else {
        format!("::{}::{ns}::{accessor}()", morph_ir::MODULE_NS_ROOT)
    }
}

/// Accessor names for a `mid`-indexed state: the exact JSX suffix
/// names (`setCount`/`count`), falling back to `set_<getter>` only when
/// the suffix setter is absent (never in practice — `morphState`
/// always declares one).
fn mid_fn_names(getter: &str, setter: &str) -> (String, String) {
    let set_fn = if setter.is_empty() { format!("set_{getter}") } else { setter.to_string() };
    (set_fn, getter.to_string())
}

/// Definitions for the `mid` declarations in `morph_api.h`: switch
/// dispatch over per-instance `__st_` statics, emitted in `app.cpp`
/// after the state signals. Bounds-safe by construction (unknown index
/// → no-op; the getter returns `T{}`). Instance statics are build-time
/// constants with no dynamic lifetime, so no liveness mask is needed:
/// a write to a detached (conditionally unmounted) instance updates
/// its own static harmlessly and never touches another instance.
pub(crate) fn generate_mid_code(windows: &[IRWindow], premain_code: &str) -> String {
    let taken = premain_names(premain_code);
    let mut by_ns: std::collections::HashMap<
        String,
        Vec<&std::collections::HashMap<String, String>>,
    > = std::collections::HashMap::new();
    let mut ns_order: Vec<String> = Vec::new();
    for w in windows {
        for a in &w.mid_assignments {
            let ns = a.get("ns").map_or("", String::as_str);
            if ns.is_empty() {
                continue;
            }
            if !by_ns.contains_key(ns) {
                ns_order.push(ns.to_string());
            }
            by_ns.entry(ns.to_string()).or_default().push(a);
        }
    }
    let mut out = Vec::new();
    for ns in ns_order {
        let assigns = &by_ns[&ns];
        // Distinct states: getter → (setter, type, [(index, signal)]).
        let mut states: Vec<(&str, &str, String, Vec<(usize, String)>)> = Vec::new();
        let mut state_idx: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for a in assigns {
            let getter = a.get("getter").map_or("", String::as_str);
            if getter.is_empty() {
                continue;
            }
            let setter = a.get("setter").map_or("", String::as_str);
            let ty = infer_cpp_type(a.get("init").map_or("0", String::as_str));
            if ty == "auto" {
                continue;
            }
            let index = a.get("index").map_or("0", String::as_str).parse::<usize>().unwrap_or(0);
            let signal = a.get("signal").map_or("", String::as_str).to_string();
            match state_idx.get(getter) {
                Some(&i) => states[i].3.push((index, signal)),
                None => {
                    state_idx.insert(getter.to_string(), states.len());
                    states.push((getter, setter, ty, vec![(index, signal)]));
                }
            }
        }
        if states.is_empty() {
            continue;
        }
        out.push(format!("namespace {} {{", morph_ir::MODULE_NS_ROOT));
        out.push(format!("namespace {ns} {{"));
        for (getter, setter, ty, mut cases) in states {
            cases.sort_by_key(|(index, _)| *index);
            let (set_fn, get_fn) = mid_fn_names(getter, setter);
            if !taken.contains(set_fn.as_str()) {
                out.push(format!("void {set_fn}(uint32_t mid, {ty} v) {{"));
                out.push("    switch (mid) {".to_string());
                for (index, signal) in &cases {
                    out.push(format!("        case {index}: {signal}.set(v); break;"));
                }
                out.push("        default: break;".to_string());
                out.push("    }".to_string());
                out.push("}".to_string());
            }
            if !taken.contains(get_fn.as_str()) {
                out.push(format!("{ty} {get_fn}(uint32_t mid) {{"));
                out.push("    switch (mid) {".to_string());
                for (index, signal) in &cases {
                    out.push(format!("        case {index}: return {signal}.get();"));
                }
                out.push(format!("        default: return {ty}{{}};"));
                out.push("    }".to_string());
                out.push("}".to_string());
            }
        }
        out.push("}".to_string());
        out.push("}".to_string());
    }
    out.join("\n")
}

/// Split a placeholder call's argument list (string-aware, depth
/// counted). `start` is the index just past the opening `(`. Returns
/// (args, index-past-`)`) or None on unbalanced input.
fn split_call_args(src: &str, start: usize) -> Option<(Vec<String>, usize)> {
    let bytes = src.as_bytes();
    let mut args = Vec::new();
    let mut depth = 0;
    let mut current = String::new();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b {
                    j += 1;
                    break;
                }
                j += 1;
            }
            current.push_str(&src[i..j.min(bytes.len())]);
            i = j.min(bytes.len());
            continue;
        }
        match b {
            b'(' | b'{' | b'[' => {
                depth += 1;
                current.push(b as char);
            }
            b')' | b'}' | b']' => {
                if depth == 0 {
                    if b != b')' {
                        return None;
                    }
                    args.push(current.trim().to_string());
                    return Some((args, i + 1));
                }
                depth -= 1;
                current.push(b as char);
            }
            b',' if depth == 0 => {
                args.push(current.trim().to_string());
                current = String::new();
            }
            _ => current.push(b as char),
        }
        i += 1;
    }
    None
}

/// Unquote a C++ string literal (handles standard escapes).
fn unquote_cpp(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() < 2 || !t.starts_with('"') || !t.ends_with('"') {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('0') => out.push('\0'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Resolve a route id to its manifest entry, with a typo suggestion.
fn lookup_route<'r>(routes: &'r [RouteEntry], id: &str) -> anyhow::Result<&'r RouteEntry> {
    if let Some(route) = routes.iter().find(|r| r.id == id) {
        return Ok(route);
    }
    let mut best: Option<(&str, f64)> = None;
    for route in routes {
        let score = strsim::jaro_winkler(id, &route.id);
        if score > best.map_or(0.0, |(_, s)| s) {
            best = Some((route.id.as_str(), score));
        }
    }
    let known: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
    let known_list = if known.is_empty() {
        "(none — no route.mx files)".to_string()
    } else {
        known.join(", ")
    };
    match best {
        Some((suggestion, score)) if score > 0.7 => anyhow::bail!(
            "mx-route-unknown: unknown route `{id}` — did you mean `{suggestion}`? Known routes: {known_list}\nLearn more: https://morph.levizr.com/docs/errors/mx-route-unknown"
        ),
        _ => anyhow::bail!("mx-route-unknown: unknown route `{id}`. Known routes: {known_list}\nLearn more: https://morph.levizr.com/docs/errors/mx-route-unknown"),
    }
}

/// Resolve window placeholders in generated code to registry calls.
/// Route-carrying placeholders (`new_window`, `win_navigate`,
/// route-form `use_window`) intern the route string to its RID const;
/// unknown or non-literal routes are hard errors (`mx-route-unknown`).
/// `current_window` must already be substituted (per-window WID or
/// `__wid`) — leftovers here mean module scope, which has no window.
/// Placeholder calls the resolver understands. Kept in one list so the
/// scan and nested-resolution check stay in sync.
const WINDOW_PLACEHOLDERS: &[&str] = &[
    "__morph_new_window(",
    "__morph_win_navigate(",
    "__morph_use_window(",
    "__morph_route_wid(",
    "__morph_win_closed(",
    "__morph_win_title(",
    "__morph_win_set_title(",
    "__morph_open_browser(",
    "__morph_current_window(",
];

/// Dev-mode placeholder resolution for the hot-reload logic TU.
///
/// The dev runtime hosts a single window outside `WindowManager` and has
/// no route manifest, so every window operation lowers to a harmless
/// literal: creation/navigation resolve to an invalid WID or `false`,
/// reads to empty values, writes to a no-op. The dev TU then compiles
/// unchanged without the build TU's route table or window registry.
pub fn resolve_window_placeholders_dev(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let found = WINDOW_PLACEHOLDERS
            .iter()
            .filter_map(|marker| rest.find(marker).map(|pos| (*marker, pos)))
            .min_by_key(|(_, pos)| *pos);
        let Some((marker, pos)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let arg_start = i + pos + marker.len();
        let Some((_, end)) = split_call_args(src, arg_start) else {
            // Malformed generated call: leave it intact so the compiler
            // reports the real location instead of a resolver guess.
            out.push_str(&rest[pos..]);
            break;
        };
        out.push_str(match marker {
            "__morph_new_window("
            | "__morph_route_wid("
            | "__morph_use_window("
            | "__morph_current_window(" => "-1",
            "__morph_win_navigate(" | "__morph_win_closed(" => "false",
            "__morph_win_title(" => "std::string{}",
            _ => "((void)0)",
        });
        i = end;
    }
    out
}

pub fn resolve_window_placeholders(src: &str, routes: &[RouteEntry]) -> anyhow::Result<String> {
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let found = WINDOW_PLACEHOLDERS
            .iter()
            .filter_map(|marker| rest.find(marker).map(|pos| (*marker, pos)))
            .min_by_key(|(_, pos)| *pos);
        let Some((marker, pos)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let arg_start = i + pos + marker.len();
        let Some((args, end)) = split_call_args(src, arg_start) else {
            anyhow::bail!("unbalanced placeholder call near `{marker}`");
        };
        let replacement = match marker {
            "__morph_new_window(" => {
                let route = args.first().map_or("", String::as_str);
                let entry = lookup_route(routes, &unquote_cpp(route).unwrap_or_default())?;
                let opts = args.get(1).map_or("JsObject{}", String::as_str);
                format!("__morph_create_window(::app::routes::{}, {opts})", entry.const_name)
            }
            "__morph_win_navigate(" => {
                let wid = args.first().map_or("", String::as_str);
                let route = args.get(1).map_or("", String::as_str);
                let entry = lookup_route(routes, &unquote_cpp(route).unwrap_or_default())?;
                let props = args.get(2).map_or("JsObject{}", String::as_str);
                format!(
                    "__morph_navigate_window({wid}, ::app::routes::{}, {props})",
                    entry.const_name
                )
            }
            "__morph_use_window(" => {
                let arg = args.first().map_or("", String::as_str);
                match unquote_cpp(arg) {
                    Some(id) if id.starts_with('/') => {
                        let entry = lookup_route(routes, &id)?;
                        format!(
                            "WindowManager::get().widForRoute(::app::routes::{})",
                            entry.const_name
                        )
                    }
                    _ => format!("WindowManager::get().widForAlias({arg})"),
                }
            }
            "__morph_route_wid(" => {
                // `parent: "/route"` inside `new Window` opts (lowered by
                // morpher): route string → RID const, resolved at build.
                let arg = args.first().map_or("", String::as_str);
                match unquote_cpp(arg) {
                    Some(id) => {
                        let entry = lookup_route(routes, &id)?;
                        format!(
                            "WindowManager::get().widForRoute(::app::routes::{})",
                            entry.const_name
                        )
                    }
                    None => {
                        anyhow::bail!(
                            "mx-route-unknown: window parent route must be a string literal"
                        )
                    }
                }
            }
            "__morph_win_closed(" => {
                format!("WindowManager::get().closed({})", args.first().map_or("", String::as_str))
            }
            "__morph_win_title(" => {
                format!("WindowManager::get().title({})", args.first().map_or("", String::as_str))
            }
            "__morph_win_set_title(" => {
                let wid = args.first().map_or("", String::as_str);
                let title = args.get(1).map_or("\"\"", String::as_str);
                format!("WindowManager::get().setTitle({wid}, {title})")
            }
            "__morph_open_browser(" => {
                let url = args.first().map_or("", String::as_str);
                format!("WindowManager::get().openUrl({url})")
            }
            _ => {
                anyhow::bail!(
                    "useWindow() with no argument needs a component or event context (module scope has no window); pass the handle in instead"
                );
            }
        };
        // Nested placeholders are legal: `new Window(...).title = "x"`
        // lowers to a title setter wrapping a creation call. Resolve the
        // replacement's own arguments before splicing it in, or the inner
        // creation call reaches the C++ compiler unexpanded.
        let replacement = if WINDOW_PLACEHOLDERS.iter().any(|marker| replacement.contains(marker)) {
            resolve_window_placeholders(&replacement, routes)?
        } else {
            replacement
        };
        out.push_str(&replacement);
        i = end;
    }
    Ok(out)
}

/// Route namespace ident: `/auth/login` → `auth_login`, `/` → `root`.
/// Lowercase alphanumeric + `_` only (joins the `app::routes::` scope).
pub fn route_ns_name(route_id: &str) -> String {
    let mut parts = Vec::new();
    for segment in route_id.split('/') {
        if segment.is_empty() {
            continue;
        }
        let clean: String = segment
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
            .collect();
        let clean = clean.trim_matches('_').to_string();
        if !clean.is_empty() {
            parts.push(clean);
        }
    }
    if parts.is_empty() {
        return "root".to_string();
    }
    parts.join("_")
}

/// Retarget lambda captures for route mount bodies. Every capture list
/// gains explicit `ctx, __wid, win` copies (effects/handlers outlive the
/// mount call — bare `[&]` would dangle; explicit captures keep the
/// context alive). `[=]` already copies everything and passes through;
/// string literals are skipped so user text like `"[]"` survives; lists
/// already naming `ctx` (the teardown closure) pass through.
///
/// A `[` opens a capture only in expression position (after `= ( , ;`
/// `{`, `return`, or at the start); after an identifier, digit, `)`,
/// `]`, or quote it is an array subscript (`padding[0]`) and passes
/// through untouched.
pub(crate) fn retarget_captures(code: &str) -> String {
    let mut res = String::with_capacity(code.len());
    let bytes = code.as_bytes();
    let mut i = 0;
    // Last significant (non-whitespace) byte before position i.
    let mut prev_sig: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b {
                    j += 1;
                    break;
                }
                j += 1;
            }
            res.push_str(&code[i..j.min(bytes.len())]);
            i = j.min(bytes.len());
            prev_sig = Some(b'"');
            continue;
        }
        if b == b'[' {
            let capture_position = match prev_sig {
                None => true,
                Some(p) => {
                    !(p.is_ascii_alphanumeric()
                        || p == b'_'
                        || p == b'$'
                        || p == b')'
                        || p == b']'
                        || p == b'"'
                        || p == b'\'')
                }
            };
            if capture_position {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b']' {
                    j += 1;
                }
                if j < bytes.len() {
                    let inner = code[i + 1..j].trim();
                    let has_ctx = inner
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .any(|w| w == "ctx");
                    if !has_ctx && !inner.contains('=') {
                        if inner.is_empty() || inner == "&" {
                            res.push_str("[&, ctx, __wid, win]");
                        } else {
                            res.push_str(&format!("[{inner}, ctx, __wid, win]"));
                        }
                        i = j + 1;
                        prev_sig = Some(b']');
                        continue;
                    }
                }
            }
        }
        if !b.is_ascii_whitespace() {
            prev_sig = Some(b);
        }
        let ch_len = code[i..].chars().next().map_or(1, char::len_utf8);
        res.push_str(&code[i..i + ch_len]);
        i += ch_len;
    }
    res
}

/// Template parameter for context-taking route helpers (see
/// [`route_ctx_helper`]).
const ROUTE_CTX_TPARAM: &str = "__MorphCtx";

/// Byte is an identifier character for call-site matching.
fn is_call_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Match any of `names` as a `name (` call at byte `i` (word boundary,
/// not member access). Returns `(name_idx, paren_idx)`.
fn helper_call_at(code: &str, i: usize, names: &[&str]) -> Option<(usize, usize)> {
    let bytes = code.as_bytes();
    for (idx, name) in names.iter().enumerate() {
        if !code.get(i..).is_some_and(|s| s.starts_with(*name)) {
            continue;
        }
        if i > 0 && is_call_ident(bytes[i - 1]) {
            continue;
        }
        let mut j = i + name.len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if bytes.get(j) != Some(&b'(') {
            continue;
        }
        let mut k = i;
        while k > 0 && bytes[k - 1].is_ascii_whitespace() {
            k -= 1;
        }
        let member = (k >= 1 && bytes[k - 1] == b'.')
            || (k >= 2 && bytes[k - 2] == b'-' && bytes[k - 1] == b'>');
        if member {
            continue;
        }
        return Some((idx, j));
    }
    None
}

/// Walk word-boundary `name (` occurrences outside string literals and
/// comments. `on_call(name_idx, name_start, paren_idx)` returns true to
/// stop early. Member accesses (`x.name(`, `p->name(`) are never our free
/// helpers; qualified calls (`ns::name(`) are.
fn scan_helper_calls(
    code: &str,
    names: &[&str],
    mut on_call: impl FnMut(usize, usize, usize) -> bool,
) {
    let bytes = code.as_bytes();
    let mut i = 0;
    // 0 normal, 1 `"`, 2 `'`, 3 `//`, 4 `/* */`.
    let mut state: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        match state {
            1 => {
                if b == b'\\' {
                    i += 2;
                } else {
                    if b == b'"' {
                        state = 0;
                    }
                    i += 1;
                }
                continue;
            }
            2 => {
                if b == b'\\' {
                    i += 2;
                } else {
                    if b == b'\'' {
                        state = 0;
                    }
                    i += 1;
                }
                continue;
            }
            3 => {
                if b == b'\n' {
                    state = 0;
                }
                i += 1;
                continue;
            }
            4 => {
                if b == b'*' && next == Some(b'/') {
                    state = 0;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        if b == b'"' {
            state = 1;
        } else if b == b'\'' {
            state = 2;
        } else if b == b'/' && next == Some(b'/') {
            state = 3;
            i += 1;
        } else if b == b'/' && next == Some(b'*') {
            state = 4;
            i += 1;
        } else if let Some((idx, paren)) = helper_call_at(code, i, names) {
            if on_call(idx, i, paren) {
                return;
            }
        }
        i += 1;
    }
}

/// Index of the `)` matching the `(` at `paren`, string/comment aware.
fn match_paren(code: &str, paren: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    if bytes.get(paren) != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut i = paren;
    let mut state: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        match state {
            1 => {
                if b == b'\\' {
                    i += 2;
                } else {
                    if b == b'"' {
                        state = 0;
                    }
                    i += 1;
                }
                continue;
            }
            2 => {
                if b == b'\\' {
                    i += 2;
                } else {
                    if b == b'\'' {
                        state = 0;
                    }
                    i += 1;
                }
                continue;
            }
            3 => {
                if b == b'\n' {
                    state = 0;
                }
                i += 1;
                continue;
            }
            4 => {
                if b == b'*' && next == Some(b'/') {
                    state = 0;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        if b == b'"' {
            state = 1;
        } else if b == b'\'' {
            state = 2;
        } else if b == b'/' && next == Some(b'/') {
            state = 3;
            i += 1;
        } else if b == b'/' && next == Some(b'*') {
            state = 4;
            i += 1;
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// True when `code` calls any of `names` outside literals/comments.
fn calls_helper(code: &str, names: &[&str]) -> bool {
    if names.is_empty() {
        return false;
    }
    let mut found = false;
    scan_helper_calls(code, names, |_, _, _| {
        found = true;
        true
    });
    found
}

/// Rewrite one route helper that touches mount state (`ctx->`) or
/// transitively calls a ctx helper into a context-taking function
/// template, so a single definition serves every mount that shares it
/// (each route has its own `Context` type — the template deduces it per
/// call):
///
///   `Ret name(Args)` → `template <typename __MorphCtx>`
///                       `Ret name(std::shared_ptr<__MorphCtx> ctx[, Args])`
///
/// `shared_ptr` by value keeps the mount alive across `co_await`
/// suspension (navigate-away mid-fetch cannot dangle). Call sites are
/// rewritten separately by [`rewrite_helper_calls`]. Returns
/// `(name, transformed_entry)`, or None when the entry is not a plain
/// free-function definition (classes, lambdas, globals keep the
/// `mx-route-state` error).
fn route_ctx_helper(entry: &str) -> Option<(String, String)> {
    let decl = logic_emitter::extract_function_decl(entry)?;
    let name = logic_emitter::fn_name(&decl)?;
    // Definition = first `name(` whose parens are followed by `{`.
    let names = [name.as_str()];
    let mut def: Option<(usize, usize)> = None;
    scan_helper_calls(entry, &names, |_, start, paren| {
        if let Some(close) = match_paren(entry, paren) {
            let mut k = close + 1;
            while k < entry.len() && entry.as_bytes()[k].is_ascii_whitespace() {
                k += 1;
            }
            if entry.as_bytes().get(k) == Some(&b'{') {
                def = Some((start, paren));
                return true;
            }
        }
        false
    });
    let (_, def_paren) = def?;
    let def_close = match_paren(entry, def_paren)?;
    let params = entry[def_paren + 1..def_close].trim();
    let ctx_param = if params.is_empty() {
        format!("std::shared_ptr<{ROUTE_CTX_TPARAM}> ctx")
    } else {
        format!("std::shared_ptr<{ROUTE_CTX_TPARAM}> ctx, {params}")
    };
    let mut body = String::with_capacity(entry.len() + 80);
    body.push_str(&entry[..def_paren + 1]);
    body.push_str(&ctx_param);
    body.push_str(&entry[def_close..]);
    // Template line precedes the definition, inside a leading namespace
    // block when the entry has one.
    let first_nl = body.find('\n');
    let insert_at = match first_nl {
        Some(nl) if body[..nl].trim_start().starts_with("namespace") => nl + 1,
        _ => 0,
    };
    body.insert_str(insert_at, &format!("template <typename {ROUTE_CTX_TPARAM}>\n"));
    let body = body.replace("__morph_current_window()", "ctx->__wid");
    Some((name, body))
}

/// Rewrite `name(` → `name(ctx[, ...])` for context-taking helpers —
/// word-boundary, literal/comment safe, member accesses skipped, calls
/// already passing `ctx` (or the fresh `std::shared_ptr<…>` definition
/// site) left alone.
fn rewrite_helper_calls(code: &str, names: &[String]) -> String {
    if names.is_empty() {
        return code.to_string();
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut out = String::with_capacity(code.len() + 64);
    let mut last = 0;
    scan_helper_calls(code, &refs, |_, start, paren| {
        if start < last {
            return false;
        }
        out.push_str(&code[last..start]);
        let mut k = paren + 1;
        while k < code.len() && code.as_bytes()[k].is_ascii_whitespace() {
            k += 1;
        }
        if code.as_bytes().get(k) == Some(&b')') {
            out.push_str(&code[start..paren + 1]);
            out.push_str("ctx)");
            last = k + 1;
            return false;
        }
        let mut w = k;
        while w < code.len() && is_call_ident(code.as_bytes()[w]) {
            w += 1;
        }
        let word = code.get(k..w).unwrap_or("");
        let mut q = w;
        while q < code.len() && code.as_bytes()[q].is_ascii_whitespace() {
            q += 1;
        }
        // Already passing `ctx`, or the transformed definition site
        // (`name(std::shared_ptr<…> ctx …)`) — copy through.
        if (word == "ctx" || word == "std")
            && matches!(code.as_bytes().get(q), Some(b',') | Some(b')') | Some(b':'))
        {
            out.push_str(&code[start..paren + 1]);
            last = paren + 1;
            return false;
        }
        out.push_str(&code[start..paren + 1]);
        out.push_str("ctx, ");
        last = paren + 1;
        false
    });
    out.push_str(&code[last..]);
    out
}

/// Context-taking helper synthesis for reactive consts lowered to module
/// scope (`auto NAME = []() { return …; };`) whose body reads mount state.
/// The plain-function path above cannot parse the const-lambda shape, so
/// normalize it to `auto NAME() { … }` first and reuse the conversion.
fn const_lambda_ctx_helper(entry: &str) -> Option<(String, String)> {
    let marker = "= []()";
    let idx = entry.find(marker)?;
    let head = entry[..idx].trim_end(); // e.g. "auto remainingPercent"
    let sig = head.strip_prefix("auto ")?.trim().to_string(); // "remainingPercent"
    let name = sig.clone();
    let open_rel = entry[idx + marker.len()..].find('{')? + idx + marker.len();
    let mut depth = 0usize;
    let mut close = open_rel;
    for (i, c) in entry[open_rel..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = open_rel + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let body = entry[open_rel + 1..close].trim();
    let normalized = format!("auto {sig}() {{ {body} }}");
    route_ctx_helper(&normalized)
}

/// Mount-prologue extraction for one declared prop: plain C++ out of the
/// runtime `props` object (the only JsValue touchpoint — see
/// route-mounts.md). Returns (member declaration, assignment statement).
fn route_prop_extract(name: &str, class: &str, optional: bool) -> (String, String) {
    let decl = match class {
        "int" => format!("int {name};"),
        "double" => format!("double {name};"),
        "bool" => format!("bool {name};"),
        "std::string" => format!("std::string {name};"),
        "JsArray" => format!("JsArray {name};"),
        "JsObject" => format!("JsObject {name};"),
        _ => format!("JsValue {name};"),
    };
    let read = match class {
        "int" => format!("static_cast<int>(props.get(\"{name}\").as_int())"),
        "double" => format!("props.get(\"{name}\").as_double()"),
        "bool" => format!("props.get(\"{name}\").as_bool()"),
        "std::string" => format!("props.get(\"{name}\").as_string()"),
        "JsArray" => format!("props.get(\"{name}\").as_array()"),
        "JsObject" => format!("props.get(\"{name}\").as_object()"),
        _ => format!("props.get(\"{name}\")"),
    };
    let mut assign = String::new();
    if !optional {
        assign.push_str(&format!(
            "    if (!props.has(\"{name}\")) fprintf(stderr, \"[morph] route missing required prop `{name}`\\n\");\n"
        ));
    }
    assign.push_str(&format!("    ctx->{name} = {read};"));
    (decl, assign)
}

/// Zero value expression for a Context member class.
fn route_zero_value(class: &str) -> &'static str {
    match class {
        "int" => "0",
        "double" => "0.0",
        "bool" => "false",
        _ => "{}",
    }
}

/// Ambient C++ types for node expressions: reactive consts (`new C()` →
/// `shared_ptr<C>`), function return types, state getters, and mutable
/// locals. Without these the node emitter falls back to JS-object dot
/// access for every name.
fn ambient_state_types(win: &IRWindow) -> std::collections::HashMap<String, String> {
    let mut types = win.reactive_const_types.clone();
    types.extend(win.fn_return_types.iter().map(|(k, v)| (k.clone(), v.clone())));
    for sv in &win.state_vars {
        if let (Some(getter), Some(init)) = (sv.get("getter"), sv.get("init")) {
            if let Some(ty) = logic_emitter::infer_state_type(init) {
                types.insert(getter.clone(), ty);
            }
        }
    }
    for ml in &win.mutable_locals {
        if let (Some(name), Some(ty)) = (ml.get("name"), ml.get("type")) {
            if !name.is_empty() && !ty.is_empty() {
                types.insert(name.clone(), ty.clone());
            }
        }
    }
    // Module-level values with a recorded native type (URL/URLSearchParams,
    // JS objects, collections) keep that type in node expressions.
    for b in &win.module_bindings {
        let key = if b.get("kind").map(String::as_str) == Some("import") {
            b.get("local")
        } else {
            b.get("name")
        };
        if let (Some(key), Some(ty)) = (key, b.get("type")) {
            if !key.is_empty() && !ty.is_empty() && ty != "auto" {
                types.insert(key.clone(), ty.clone());
            }
        }
    }
    for rv in &win.ref_vars {
        if let Some(source) = rv.get("source") {
            if !source.is_empty() {
                types.insert(source.clone(), "NodeHandle".to_string());
            }
        }
    }
    types
}

/// State map for one route mount: bare reads rewrite to context members
/// (baked `ctx->` refs survive via the member-access guard in
/// translate_js). Single source for mount bodies and route list
/// factories.
fn route_state_map(
    win: &IRWindow,
    ctx_const_names: &std::collections::HashSet<String>,
) -> std::collections::HashMap<String, String> {
    let mut state_map = std::collections::HashMap::new();
    for sv in &win.state_vars {
        if let (Some(getter), Some(_)) = (sv.get("getter"), sv.get("setter")) {
            state_map.insert(getter.clone(), format!("ctx->{getter}.get()"));
            if let Some(setter) = sv.get("setter") {
                state_map.insert(setter.clone(), format!("ctx->{getter}.set"));
            }
        }
    }
    for ml in &win.mutable_locals {
        let name = ml.get("name").map_or("", String::as_str);
        if !name.is_empty() {
            state_map.insert(name.to_string(), format!("ctx->{name}.get()"));
        }
    }
    for sv in &win.shared_vars {
        if let (Some(getter), Some(accessor)) = (sv.get("getter"), sv.get("accessor")) {
            let ns = sv.get("ns").map_or("", String::as_str);
            let read = shared_expr(ns, accessor);
            state_map.insert(getter.clone(), format!("{read}.get()"));
            if let Some(setter) = sv.get("setter") {
                state_map.insert(setter.clone(), format!("{read}.set"));
            }
        }
    }
    for b in &win.module_bindings {
        let kind = b.get("kind").map_or("", String::as_str);
        if kind == "import" {
            if let (Some(local), Some(expr)) = (b.get("local"), b.get("expr")) {
                if !local.is_empty() && !expr.is_empty() {
                    state_map.insert(local.clone(), expr.clone());
                }
            }
            continue;
        }
        if kind != "function" && kind != "var" && kind != "class" {
            continue;
        }
        if let (Some(ns), Some(name)) = (b.get("ns"), b.get("name")) {
            if !ns.is_empty() && !name.is_empty() {
                state_map.insert(name.clone(), morph_ir::qualified_binding_ref(ns, name));
            }
        }
    }
    for name in &win.reactive_consts {
        let read = if ctx_const_names.contains(name) {
            format!("{name}(ctx)")
        } else {
            format!("{name}()")
        };
        state_map.insert(name.clone(), read);
    }
    for rv in &win.ref_vars {
        if let (Some(source), Some(expr)) = (rv.get("source"), rv.get("expr")) {
            if !source.is_empty() && !expr.is_empty() {
                state_map.insert(source.clone(), expr.clone());
            }
        }
    }
    state_map
}

/// One keyed-list item factory (`static`, namespace scope). Item
/// templates resolve the map callback's parameters (`item`/`index`,
/// whatever the user named them) to the factory's `__it` / `__index`.
/// Returns None when the node carries no item template.
fn list_factory_for(
    n: &morph_ir::IRNode,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
    features: &std::collections::HashSet<String>,
) -> Option<String> {
    let tmpl = n.item_template.as_ref()?;
    let mut tmpl_map = state_map.clone();
    if n.list_item_param.is_empty() {
        tmpl_map.insert("item".to_string(), "__it".to_string());
    } else {
        tmpl_map.insert(n.list_item_param.clone(), "__it".to_string());
    }
    if !n.list_index_param.is_empty() {
        tmpl_map.insert(n.list_index_param.clone(), "__index".to_string());
    }
    let body =
        node_emitter::emit_node_with_state(tmpl, None, features, &tmpl_map, state_types, None);
    let mut caps = String::new();
    if body.contains("__it") {
        caps.push_str(", &__it");
    }
    if body.contains("__index") {
        caps.push_str(", &__index");
    }
    let body = body.replace("__LCAPS__", &caps);
    let mut fac =
        format!("static MorphNode* __list_factory_{}(morph::ListItemBinding& __b) {{\n", n.node_id);
    if body.contains("__it") {
        fac.push_str("    JsValue& __it = __b.item;\n");
    }
    if body.contains("__index") {
        fac.push_str("    int& __index = __b.index;\n");
    }
    fac.push_str(&body);
    fac.push_str(&format!("\n    return {};\n}}", tmpl.node_id));
    Some(fac)
}

/// Per-route mount functions: `Context` (props as plain C++ members,
/// state as signals, owned effects + channel subs), `mount_*` factory,
/// `unmount_*` teardown, and per-route `mid` dispatch over context
/// members. Lambda captures retarget to `[&, ctx, __wid, win]` so
/// handlers/effects outlive the mount call.
pub fn generate_route_mounts(
    routes_ir: &[(RouteEntry, IRWindow)],
    features: &std::collections::HashSet<String>,
    channel_table: &[(String, String, String)],
) -> String {
    let mut out = Vec::new();
    for (route, win) in routes_ir {
        let ns = route_ns_name(&route.id);
        let mut code = vec![format!("namespace app::routes::{ns} {{")];
        // ── Context ──
        code.push("struct Context {".to_string());
        for prop in &win.route_props {
            let name = prop.get("name").map_or("", String::as_str);
            let class = prop.get("class").map_or("", String::as_str);
            if name.is_empty() {
                continue;
            }
            let (decl, _) = route_prop_extract(name, class, true);
            code.push(format!("    {decl}"));
        }
        for sv in &win.state_vars {
            let getter = sv.get("getter").map_or("", String::as_str);
            if getter.is_empty() {
                continue;
            }
            let mut ty = infer_cpp_type(sv.get("init").map_or("0", String::as_str));
            if ty == "auto" {
                ty = "JsValue".to_string();
            }
            code.push(format!("    morph::Signal<{ty}> {getter}{{{}}};", route_zero_value(&ty)));
        }
        for rv in &win.ref_vars {
            if rv.get("scope").map(String::as_str) != Some("ctx") {
                continue;
            }
            if let Some(name) = rv.get("name").filter(|name| !name.is_empty()) {
                code.push(format!("    morph::NodeHandle {name};"));
            }
        }
        // Mutable body locals: signals seeded by the body effect on every
        // mount (the effect writes through the setter lowering).
        for ml in &win.mutable_locals {
            let name = ml.get("name").map_or("", String::as_str);
            if name.is_empty() {
                continue;
            }
            let ty = ml.get("type").map_or("JsValue", String::as_str);
            code.push(format!(
                "    morph::Signal<{ty}> {name}{{{zero}, true}};",
                zero = zero_value_for_type(ty)
            ));
        }
        code.push("    std::vector<morph::EffectNode*> effects;".to_string());
        code.push("    std::vector<std::pair<morph::Channel*, size_t>> subs;".to_string());
        code.push("    WID __wid = 0;".to_string());
        code.push("}; // struct Context".to_string());
        // ── mount ──
        code.push(format!(
            "std::shared_ptr<Context> mount_{}(MorphWindow* win, WID wid, const JsObject& props) {{",
            route.const_name
        ));
        code.push("    auto ctx = std::make_shared<Context>();".to_string());
        code.push("    ctx->__wid = wid;".to_string());
        code.push("    const WID __wid = wid;".to_string());
        code.push("    (void)__wid;".to_string());
        if win.route_props.is_empty() {
            code.push("    (void)props;".to_string());
        }
        for prop in &win.route_props {
            let name = prop.get("name").map_or("", String::as_str);
            let class = prop.get("class").map_or("", String::as_str);
            let optional = prop.get("optional").is_some_and(|v| v == "true");
            if name.is_empty() {
                continue;
            }
            let (_, assign) = route_prop_extract(name, class, optional);
            code.push(assign);
        }
        for sv in &win.state_vars {
            let getter = sv.get("getter").map_or("", String::as_str);
            if getter.is_empty() {
                continue;
            }
            let init = sv.get("init").cloned().unwrap_or_else(|| "0".into());
            let init = if infer_cpp_type(&init) == "JsArray" && is_array_literal(&init) {
                "JsArray{}".to_string()
            } else {
                init
            };
            code.push(format!("    ctx->{getter}.set({init});"));
        }
        // Effect scope links create_effect/destroy_effect (effect.cpp):
        // emit only when this mount can own effects (a scoped, non-
        // run-once effect), so effect-free routes never pull the TU.
        let needs_scope = !win.body_effects.is_empty()
            || win.effect_decls.iter().any(|ed| {
                let lambda = ed.get("lambda").map_or("", String::as_str);
                if lambda.is_empty() {
                    return false;
                }
                ed.get("deps").map_or("", |d| d.trim()) != "[]"
            });
        if needs_scope {
            code.push("    morph::MountScope __scope(&ctx->effects);".to_string());
        }
        // Body-level flow runs before node construction so JSX reads
        // seeded values on the first frame.
        for eff in &win.body_effects {
            code.push(format!("    morph::create_effect_scoped({eff});"));
        }
        // Route state map: bare reads rewrite to context members (baked
        // `ctx->` refs survive via the member-access guard in translate_js).
        let state_map = route_state_map(win, &std::collections::HashSet::new());
        let state_types = ambient_state_types(win);
        for node in &win.nodes {
            let c = node_emitter::emit_node_with_state(
                node,
                Some("win"),
                features,
                &state_map,
                &state_types,
                None,
            );
            if !c.is_empty() {
                code.push(c);
            }
        }
        for ed in &win.effect_decls {
            let lambda = ed.get("lambda").map_or("", String::as_str);
            if lambda.is_empty() {
                continue;
            }
            let deps = ed.get("deps").map_or("", |d| d.trim());
            if deps == "[]" {
                code.push("    { // morphEffect (run once)".to_string());
                code.push(format!("        auto __ef_fn = {lambda};"));
                code.push("        __ef_fn();".to_string());
                code.push("    }".to_string());
            } else {
                code.push(format!("    morph::create_effect_scoped({lambda});"));
            }
        }
        for sub in &win.channel_subs {
            let channel = sub.get("channel").map_or("", String::as_str);
            let body = sub.get("body").map_or("", String::as_str);
            if channel.is_empty() || body.is_empty() {
                continue;
            }
            let target = channel_table
                .iter()
                .find(|(raw, _, _)| raw == channel)
                .map(|(_, _, expr)| expr.clone())
                .unwrap_or_else(|| {
                    let escaped = channel.replace('\\', "\\\\").replace('"', "\\\"");
                    format!("morph::channel(\"{escaped}\")")
                });
            code.push("    {".to_string());
            code.push(format!("        morph::Channel& __ch = {target};"));
            code.push(format!("        ctx->subs.emplace_back(&__ch, __ch.on({body}));"));
            code.push("    }".to_string());
        }
        for log in &win.startup_logs {
            code.push(format!(
                "    fprintf(stderr, \"{}\\n\");",
                log.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
        code.push(format!("    auto __teardown_{} = [ctx] {{", route.const_name));
        if needs_scope {
            code.push(
                "        for (morph::EffectNode* e : ctx->effects) morph::destroy_effect(e);"
                    .to_string(),
            );
        }
        code.push("        ctx->effects.clear();".to_string());
        code.push(
            "        for (auto& sub : ctx->subs) { if (sub.first) sub.first->off(sub.second); }"
                .to_string(),
        );
        code.push("        ctx->subs.clear();".to_string());
        code.push("    };".to_string());
        code.push(format!(
            "    WindowManager::get().setMount(wid, MountHandle{{{rid}, ctx, __teardown_{}, props}});",
            route.const_name,
            rid = route.rid
        ));
        code.push("    return ctx;".to_string());
        code.push("}".to_string());
        // ── unmount ──
        code.push(format!("void unmount_{}(WID wid) {{", route.const_name));
        code.push("    auto& wm = WindowManager::get();".to_string());
        code.push("    auto win = wm.get(wid);".to_string());
        code.push("    wm.clearMount(wid);".to_string());
        code.push("    if (win) win->clearRoot();".to_string());
        code.push("}".to_string());
        // ── per-route mid dispatch (context members; same grouping as
        // the global fns, one namespace per route so indices never clash
        // across routes sharing a component) ──
        {
            let mut by_ns: std::collections::HashMap<
                String,
                Vec<&std::collections::HashMap<String, String>>,
            > = std::collections::HashMap::new();
            let mut ns_order: Vec<String> = Vec::new();
            for a in &win.mid_assignments {
                let ns = a.get("ns").map_or("", String::as_str);
                if ns.is_empty() {
                    continue;
                }
                if !by_ns.contains_key(ns) {
                    ns_order.push(ns.to_string());
                }
                by_ns.entry(ns.to_string()).or_default().push(a);
            }
            for ns in ns_order {
                let assigns = &by_ns[&ns];
                let mut states: Vec<(&str, &str, String, Vec<(usize, String)>)> = Vec::new();
                let mut state_idx: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                for a in assigns {
                    let getter = a.get("getter").map_or("", String::as_str);
                    if getter.is_empty() {
                        continue;
                    }
                    let setter = a.get("setter").map_or("", String::as_str);
                    let ty = infer_cpp_type(a.get("init").map_or("0", String::as_str));
                    if ty == "auto" {
                        continue;
                    }
                    let index =
                        a.get("index").map_or("0", String::as_str).parse::<usize>().unwrap_or(0);
                    // Mid dispatch takes `Context&`, while route-body
                    // signatures hold a shared_ptr and spell members `ctx->`.
                    // Normalize to the reference form for these helpers.
                    let signal =
                        a.get("signal").map_or("", String::as_str).replace("ctx->", "ctx.");
                    match state_idx.get(getter) {
                        Some(&i) => states[i].3.push((index, signal)),
                        None => {
                            state_idx.insert(getter.to_string(), states.len());
                            states.push((getter, setter, ty, vec![(index, signal)]));
                        }
                    }
                }
                if states.is_empty() {
                    continue;
                }
                code.push(format!("namespace {ns} {{"));
                for (getter, setter, ty, mut cases) in states {
                    cases.sort_by_key(|(index, _)| *index);
                    let (set_fn, get_fn) = mid_fn_names(getter, setter);
                    code.push(format!("void {set_fn}(Context& ctx, uint32_t mid, {ty} v) {{"));
                    code.push("    switch (mid) {".to_string());
                    for (index, signal) in &cases {
                        code.push(format!("        case {index}: {signal}.set(v); break;"));
                    }
                    code.push("        default: break;".to_string());
                    code.push("    }".to_string());
                    code.push("}".to_string());
                    code.push(format!("{ty} {get_fn}(Context& ctx, uint32_t mid) {{"));
                    code.push("    switch (mid) {".to_string());
                    for (index, signal) in &cases {
                        code.push(format!("        case {index}: return {signal}.get();"));
                    }
                    code.push(format!("        default: return {ty}{{}};"));
                    code.push("    }".to_string());
                    code.push("}".to_string());
                }
                code.push("}".to_string());
            }
        }
        code.push(format!("}} // namespace app::routes::{ns}"));
        // Captures retargeted last (string-literal safe).
        out.push(retarget_captures(&code.join("\n")));
    }
    out.join("\n\n")
}

/// Lower a `parent` string (route `windowConfig`, `[window]` default) to
/// a WID-yielding C++ expression: route → manifest const, `"auto"` →
/// focused window, `""` → invalid, anything else → alias lookup.
/// Unknown routes fail the build (same `mx-route-unknown` as every
/// other route reference).
fn parent_wid_expr(parent: &str, routes: &[RouteEntry]) -> anyhow::Result<String> {
    if parent.is_empty() {
        return Ok("kInvalidWid".to_string());
    }
    if parent == "auto" {
        return Ok("WindowManager::get().focusedWid()".to_string());
    }
    if parent.starts_with('/') {
        let entry = lookup_route(routes, parent)?;
        return Ok(format!(
            "WindowManager::get().widForRoute(::app::routes::{})",
            entry.const_name
        ));
    }
    let escaped = parent.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("WindowManager::get().widForAlias(\"{escaped}\")"))
}

/// Dynamic window helpers (`new Window` / `navigate` lowering):
/// mount dispatch switch, window creation (opts → route windowConfig →
/// app defaults), and navigate (cache-aware: detach into the page cache
/// + restore on hit, else unmount + clear + remount). Emitted only
/// when route IR exists; unknown RIDs fail closed (kInvalidWid/false).
/// `page_cache` is the resolved `navigation.cache` (0 / N / -1) baked in
/// as `kMorphPageCache` — the navigate branch on it is predictable, so
/// the default-0 path costs nothing extra on the hot path.
/// `app_ownership` is the `[window]` parent/modal/role fallback seeding
/// every route (route `windowConfig` overrides, call-site opts win).
pub fn generate_window_helpers(
    routes_ir: &[(RouteEntry, IRWindow)],
    app_title: &str,
    app_width: u32,
    app_height: u32,
    page_cache: i64,
    app_ownership: (String, bool, i64),
) -> anyhow::Result<String> {
    if routes_ir.is_empty() {
        return Ok(String::new());
    }
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = vec![
        "// ── Dynamic windows (lowered `new Window` / `navigate`) ──".to_string(),
        format!("constexpr int kMorphPageCache = {page_cache};"),
        "bool __morph_mount_into(MorphWindow* win, WID wid, int rid, const JsObject& props) {"
            .to_string(),
        "    switch (rid) {".to_string(),
    ];
    for (route, _) in routes_ir {
        let ns = route_ns_name(&route.id);
        out.push(format!(
            "    case {}: app::routes::{ns}::mount_{}(win, wid, props); return true;",
            route.rid, route.const_name
        ));
    }
    out.push("    default: return false;".to_string());
    out.push("    }".to_string());
    out.push("}".to_string());
    out.push("WID __morph_create_window(int rid, const JsObject& opts) {".to_string());
    out.push("    auto& wm = WindowManager::get();".to_string());
    out.push("    std::string title;".to_string());
    out.push("    int w = 0, h = 0;".to_string());
    // Ownership fallback seeds: app defaults first, route switch
    // overwrites, call-site opts win (same chain as geometry).
    let route_entries: Vec<RouteEntry> = routes_ir.iter().map(|(r, _)| r.clone()).collect();
    let app_parent = parent_wid_expr(&app_ownership.0, &route_entries)?;
    out.push(format!("    WID parent = {};", app_parent));
    out.push(format!("    bool modal = {};", if app_ownership.1 { "true" } else { "false" }));
    out.push(format!("    int role = {};", app_ownership.2));
    out.push("    switch (rid) {".to_string());
    for (route, _) in routes_ir {
        let title = route.title.as_deref().filter(|t| !t.is_empty()).unwrap_or(app_title);
        let w = route.width.filter(|v| *v > 0).unwrap_or(app_width);
        let h = route.height.filter(|v| *v > 0).unwrap_or(app_height);
        let rparent = parent_wid_expr(&route.parent, &route_entries)?;
        let rrole = morph_config::WindowRole::parse(&route.role)
            .map(|r| r.as_int())
            .map_err(|e| anyhow::anyhow!("route {}: {e}", route.id))?;
        out.push(format!(
            "    case {}: title = \"{}\"; w = {}; h = {}; parent = {}; modal = {}; role = {}; break;",
            route.rid,
            esc(title),
            w,
            h,
            rparent,
            if route.modal { "true" } else { "false" },
            rrole,
        ));
    }
    out.push("    default: return kInvalidWid;".to_string());
    out.push("    }".to_string());
    out.push("    if (opts.has(\"title\")) title = opts.get(\"title\").as_string();".to_string());
    out.push(
        "    if (opts.has(\"width\")) w = static_cast<int>(opts.get(\"width\").as_int());"
            .to_string(),
    );
    out.push(
        "    if (opts.has(\"height\")) h = static_cast<int>(opts.get(\"height\").as_int());"
            .to_string(),
    );
    out.push("    if (w <= 0 || h <= 0) return kInvalidWid;".to_string());
    out.push(
        "    if (opts.has(\"parent\")) parent = static_cast<WID>(opts.get(\"parent\").as_int());"
            .to_string(),
    );
    out.push("    if (opts.has(\"modal\")) modal = opts.get(\"modal\").as_bool();".to_string());
    out.push(
        "    if (opts.has(\"role\")) role = static_cast<int>(opts.get(\"role\").as_int());"
            .to_string(),
    );
    out.push("    if (modal && parent == kInvalidWid) {".to_string());
    out.push(
        "        fprintf(stderr, \"[morph] modal window needs a valid parent\\n\");".to_string(),
    );
    out.push("        return kInvalidWid;".to_string());
    out.push("    }".to_string());
    out.push("    WID wid = wm.mintWid();".to_string());
    out.push("    auto win = std::make_shared<MorphWindow>(title, w, h, false);".to_string());
    out.push("    wm.registerWindow(wid, win);".to_string());
    out.push("    wm.setWindowParent(wid, parent);".to_string());
    out.push("    wm.setWindowModal(wid, modal);".to_string());
    out.push("    wm.setWindowRole(wid, role);".to_string());
    out.push("    if (parent != kInvalidWid) win->setFloating(true);".to_string());
    out.push("    if (modal) wm.centerOnParent(wid);".to_string());
    out.push(
        "    if (opts.has(\"id\")) { auto alias = opts.get(\"id\").as_string(); if (!alias.empty()) wm.registerAlias(alias, wid); }"
            .to_string(),
    );
    out.push(
        "    JsObject data = opts.has(\"data\") ? opts.get(\"data\").as_object() : JsObject{};"
            .to_string(),
    );
    out.push("    win->startCompositor(true);".to_string());
    out.push("    if (!__morph_mount_into(win.get(), wid, rid, data)) {".to_string());
    out.push("        wm.close(wid);".to_string());
    out.push("        return kInvalidWid;".to_string());
    out.push("    }".to_string());
    out.push("    wm.open(wid);".to_string());
    out.push("    return wid;".to_string());
    out.push("}".to_string());
    out.push("bool __morph_navigate_window(WID wid, int rid, const JsObject& props) {".to_string());
    out.push("    auto& wm = WindowManager::get();".to_string());
    out.push("    auto win = wm.get(wid);".to_string());
    out.push("    if (!win) return false;".to_string());
    out.push("    if (kMorphPageCache != 0) {".to_string());
    out.push("        wm.cacheCurrentPage(wid, kMorphPageCache);".to_string());
    out.push("        if (wm.restorePage(wid, rid, props)) return true;".to_string());
    out.push("    } else {".to_string());
    out.push("        wm.clearMount(wid);".to_string());
    out.push("        win->clearRoot();".to_string());
    out.push("    }".to_string());
    out.push("    return __morph_mount_into(win.get(), wid, rid, props);".to_string());
    out.push("}".to_string());
    // Native `app::windows::open/navigate` (declared in window_api.h,
    // defined here — they need the route table + mount switch).
    out.push("namespace app::windows {".to_string());
    out.push("WID open(int rid) {".to_string());
    out.push("    return __morph_create_window(rid, JsObject{});".to_string());
    out.push("}".to_string());
    out.push("WID open(int rid, const OpenConfig& cfg) {".to_string());
    out.push("    JsObject opts;".to_string());
    out.push("    if (cfg.width > 0) opts.set(\"width\", JsValue(cfg.width));".to_string());
    out.push("    if (cfg.height > 0) opts.set(\"height\", JsValue(cfg.height));".to_string());
    out.push("    if (!cfg.title.empty()) opts.set(\"title\", JsValue(cfg.title));".to_string());
    out.push("    if (!cfg.id.empty()) opts.set(\"id\", JsValue(cfg.id));".to_string());
    out.push("    opts.set(\"data\", JsValue(cfg.data));".to_string());
    out.push(
        "    if (cfg.parent != kInvalidWid) opts.set(\"parent\", JsValue(cfg.parent));".to_string(),
    );
    out.push("    if (cfg.modal) opts.set(\"modal\", JsValue(true));".to_string());
    out.push("    if (cfg.role != 0) opts.set(\"role\", JsValue(cfg.role));".to_string());
    out.push("    return __morph_create_window(rid, opts);".to_string());
    out.push("}".to_string());
    out.push("bool navigate(WID wid, int rid) {".to_string());
    out.push("    return __morph_navigate_window(wid, rid, JsObject{});".to_string());
    out.push("}".to_string());
    out.push("bool navigate(WID wid, int rid, const JsObject& props) {".to_string());
    out.push("    return __morph_navigate_window(wid, rid, props);".to_string());
    out.push("}".to_string());
    out.push("} // namespace app::windows".to_string());
    Ok(out.join("\n"))
}

/// Route manifest header (`morph_routes.h`): one `app::routes::` int
/// const per `route.mx` (the RID — what the JSX strings lower to), plus
/// the route count. Constexpr only: zero binary cost, and the C++
/// compiler independently rejects typos (`app::routes::kSetings`
/// doesn't exist) even if the linter is skipped.
///
/// `mounts` carries (namespace, const-name) per route with built IR;
/// mount/unmount factories are forward-declared here (defined in
/// app.cpp) so user C++ (`native.cpp`, included mid-TU) can drive
/// mounts before their definitions.
pub fn generate_morph_routes_header(routes: &[RouteEntry], mounts: &[(&str, &str)]) -> String {
    let mut out = vec![
        "// Generated by Morph — route manifest (RID interning). Do not edit.".to_string(),
        "#pragma once".to_string(),
        String::new(),
        "#include \"core/window_manager.h\"".to_string(),
        "struct JsObject;".to_string(),
        String::new(),
        "namespace app::routes {".to_string(),
    ];
    for route in routes {
        out.push(format!(
            "inline constexpr int {} = {}; // {}",
            route.const_name, route.rid, route.id
        ));
    }
    out.push(format!("inline constexpr int kRouteCount = {}; // indexed routes", routes.len()));
    out.push("} // namespace app::routes".to_string());
    for (ns, const_name) in mounts {
        out.push(format!("namespace app::routes::{ns} {{"));
        out.push("struct Context;".to_string());
        out.push(format!(
            "std::shared_ptr<Context> mount_{const_name}(MorphWindow* win, WID wid, const JsObject& props);"
        ));
        out.push(format!("void unmount_{const_name}(WID wid);"));
        out.push("}".to_string());
    }
    out.join("\n") + "\n"
}

/// Headless runtime self-test (`binary --morph-self-test`): assertions
/// over shared stores, event delivery, `mid`-indexed state, Js value
/// semantics, and the WindowManager registry. Runs before GLFW init, so
/// it needs no display (windows are created with null handles; every
/// exercised path is null-safe). Returns process exit code.
fn generate_self_test(windows: &[IRWindow], routes: &[RouteEntry]) -> String {
    let mut lines = vec![
        "int morph_self_test() {".to_string(),
        "    int failures = 0;".to_string(),
        "    int checks = 0;".to_string(),
        "    auto check = [&](bool ok, const char* name) {".to_string(),
        "        ++checks;".to_string(),
        "        if (!ok) { ++failures; printf(\"[morph-self-test] FAIL %s\\n\", name); }"
            .to_string(),
        "    };".to_string(),
    ];
    // Shared roundtrips through the header wrappers.
    {
        let mut seen = std::collections::HashSet::new();
        for w in windows {
            for sv in &w.shared_vars {
                let key = sv.get("key").map_or("", String::as_str);
                let getter = sv.get("getter").map_or("", String::as_str);
                let setter = sv.get("setter").map_or("", String::as_str);
                if key.is_empty()
                    || getter.is_empty()
                    || setter.is_empty()
                    || !seen.insert(key.to_string())
                {
                    continue;
                }
                let init = sv.get("init").map_or("0", String::as_str);
                let ty = match sv.get("type").filter(|t| *t != "auto") {
                    Some(t) => t.to_string(),
                    None => infer_cpp_type(init),
                };
                let (probe, back, cmp) = match ty.as_str() {
                    "int" => ("41".to_string(), "42".to_string(), "==".to_string()),
                    "double" => ("3.25".to_string(), "3.5".to_string(), "==".to_string()),
                    "bool" => ("false".to_string(), "true".to_string(), "==".to_string()),
                    "std::string" => (
                        "\"__probe__\"".to_string(),
                        "\"__selftest__\"".to_string(),
                        "==".to_string(),
                    ),
                    _ => continue,
                };
                let ns = sv.get("ns").map_or("", String::as_str);
                let q = |name: &str| {
                    if ns.is_empty() {
                        name.to_string()
                    } else {
                        format!("{}::{ns}::{name}", morph_ir::MODULE_NS_ROOT)
                    }
                };
                lines.push(format!("    {}({});", q(setter), probe));
                lines.push(format!(
                    "    check({}() {cmp} {}, \"shared:{key}\");",
                    q(getter),
                    probe
                ));
                lines.push(format!("    {}({});", q(setter), back));
            }
        }
    }
    // Event delivery: subscribe, emit, expect the listener to run.
    {
        let mut seen = std::collections::HashSet::new();
        for w in windows {
            for ev in &w.event_decls {
                let key = ev.get("key").map_or("", String::as_str);
                if key.is_empty() || !seen.insert(key.to_string()) {
                    continue;
                }
                let expr = event_expr(
                    ev.get("ns").map_or("", String::as_str),
                    ev.get("accessor").map_or("", String::as_str),
                );
                let flag = format!("__selftest_hit_{}", seen.len());
                lines.push(format!("    static bool {flag} = false;"));
                lines.push(format!("    {flag} = false;"));
                lines.push(format!("    {expr}.on([&](const JsValue&) {{ {flag} = true; }});"));
                lines.push(format!("    {expr}.emit(JsObject{{}});"));
                lines.push(format!("    check({flag}, \"event:{key}\");"));
            }
        }
    }
    // mid-indexed writes read back through the indexed getters.
    {
        let mut seen_consts = std::collections::HashSet::new();
        for w in windows {
            for a in &w.mid_assignments {
                let c = a.get("const").map_or("", String::as_str);
                let getter = a.get("getter").map_or("", String::as_str);
                if c.is_empty()
                    || getter.is_empty()
                    || !seen_consts.insert(format!("{c}::{getter}"))
                {
                    continue;
                }
                let ty = infer_cpp_type(a.get("init").map_or("0", String::as_str));
                let probe = match ty.as_str() {
                    "int" => "7".to_string(),
                    "double" => "2.5".to_string(),
                    "bool" => "true".to_string(),
                    "std::string" => "\"__mid__\"".to_string(),
                    _ => continue,
                };
                let ns = a.get("ns").map_or("", String::as_str);
                let root = morph_ir::MODULE_NS_ROOT;
                let (set_fn, get_fn) =
                    mid_fn_names(getter, a.get("setter").map_or("", String::as_str));
                lines.push(format!("    {root}::{ns}::{set_fn}({root}::{ns}::{c}, {probe});"));
                lines.push(format!(
                    "    check({root}::{ns}::{get_fn}({root}::{ns}::{c}) == {probe}, \"mid:{c}\");"
                ));
            }
        }
    }
    // JsObject/JsArray value semantics: hashed lookups, sorted
    // enumeration, no-insert-on-read, no-throw string indexing.
    {
        lines.push("    JsObject __st_obj;".to_string());
        lines.push("    __st_obj.set(\"b\", JsValue(2));".to_string());
        lines.push("    __st_obj.set(\"a\", JsValue(1));".to_string());
        lines.push(
            "    check(__st_obj.get(\"missing\").is_undefined(), \"obj:missing-undefined\");"
                .to_string(),
        );
        lines.push("    check(!__st_obj.has(\"missing\"), \"obj:no-insert-on-read\");".to_string());
        lines.push("    check(__st_obj.sorted_keys() == std::vector<std::string>{\"a\", \"b\"}, \"obj:sorted-keys\");".to_string());
        lines.push("    JsArray __st_arr{JsValue(10), JsValue(20), JsValue(30)};".to_string());
        lines.push("    check(__st_arr[\"length\"] == JsValue(3), \"arr:length\");".to_string());
        lines.push("    check(__st_arr[\"1\"] == JsValue(20), \"arr:digit-index\");".to_string());
        lines.push(
            "    check(__st_arr[\"01\"].is_undefined(), \"arr:leading-zero-named\");".to_string(),
        );
        lines.push("    check(__st_arr[\"9\"].is_undefined(), \"arr:oob-undefined\");".to_string());
        lines.push(
            "    check(__st_arr[\"zzz\"].is_undefined(), \"arr:garbage-undefined\");".to_string(),
        );
        lines.push("    check(JsValue().as_int() == 0, \"coerce:undef-int\");".to_string());
        lines.push("    check(JsValue(7).as_int() == 7, \"coerce:num-int\");".to_string());
        lines.push("    check(JsValue(true).as_int() == 1, \"coerce:bool-int\");".to_string());
        lines.push(
            "    check(JsValue(\"42\").as_int() == 0, \"coerce:str-int-strict\");".to_string(),
        );
        lines.push(
            "    check(JsValue(\"hi\").as_string() == \"hi\", \"coerce:str-str\");".to_string(),
        );
        lines.push("    check(JsValue(8).as_string() == \"8\", \"coerce:num-str\");".to_string());
        lines.push("    check(JsValue().as_bool() == false, \"coerce:undef-bool\");".to_string());
        lines.push(
            "    check(JsValue(__st_obj).as_object().has(\"a\"), \"coerce:obj-passthrough\");"
                .to_string(),
        );
        lines.push(
            "    check(JsValue(1).as_array().length() == 0, \"coerce:num-array-empty\");"
                .to_string(),
        );
    }
    // Route manifest: every indexed route's RID const reads back its
    // sorted-order id (empty manifests assert the zero count only).
    {
        for route in routes {
            lines.push(format!(
                "    check(app::routes::{} == {}, \"route:{}\");",
                route.const_name, route.rid, route.id
            ));
        }
        lines.push(format!(
            "    check(app::routes::kRouteCount == {}, \"route:count\");",
            routes.len()
        ));
    }
    // WindowManager registry: WID-keyed ownership, one-time string
    // aliases, close safety. Headless windows (null GL handles) exercise
    // every null-safe path; display behavior (show/focus/sweep) is
    // verified visually, not here.
    {
        // JS-visible handles narrow through `window_wid`: unassigned
        // handles stay `undefined` and must never name WID 0, which is a
        // valid live window.
        lines.push(
            "    check(window_wid(JsValue()) == kInvalidWid, \"win:undefined-invalid\");"
                .to_string(),
        );
        lines.push(
            "    check(window_wid(JsValue(\"901\")) == kInvalidWid, \"win:non-number-invalid\");"
                .to_string(),
        );
        lines.push("    check(window_wid(JsValue(0)) == 0, \"win:wid-zero-valid\");".to_string());
        lines.push(
            "    check(window_wid(JsValue(901)) == 901, \"win:number-passthrough\");".to_string(),
        );
        lines.push("    check(window_wid(WID(902)) == 902, \"win:wid-passthrough\");".to_string());
        lines.push("    glfwSetErrorCallback([](int, const char*){});".to_string());
        lines.push("    auto& __wm = WindowManager::get();".to_string());
        lines.push(
            "    auto __wa = std::make_shared<MorphWindow>(\"wm-a\", 100, 100, false);".to_string(),
        );
        lines.push(
            "    auto __wb = std::make_shared<MorphWindow>(\"wm-b\", 100, 100, false);".to_string(),
        );
        lines.push("    __wm.registerWindow(901, __wa);".to_string());
        lines.push("    __wm.registerWindow(902, __wb);".to_string());
        lines.push("    __wm.registerAlias(\"wm-test-a\", 901);".to_string());
        lines.push("    WID __resolved = -1;".to_string());
        lines.push("    check(__wm.resolveAlias(\"wm-test-a\", __resolved) && __resolved == 901, \"wm:alias-hit\");".to_string());
        lines.push(
            "    check(!__wm.resolveAlias(\"wm-nope\", __resolved), \"wm:alias-miss\");"
                .to_string(),
        );
        lines.push("    check(__wm.get(901) == __wa, \"wm:get-hit\");".to_string());
        lines.push("    check(__wm.get(999) == nullptr, \"wm:get-miss\");".to_string());
        lines.push("    check(__wm.exists(901) && !__wm.exists(999), \"wm:exists\");".to_string());
        lines.push(
            "    check(__wm.closed(999) && !__wm.closed(901), \"wm:closed-unknown reads-closed\");"
                .to_string(),
        );
        lines.push(
            "    check(__wm.focusedWid() == kInvalidWid, \"wm:no-focus-headless\");".to_string(),
        );
        lines.push("    check(!__wm.allClosed(), \"wm:live-windows-not-closed\");".to_string());
        lines.push("    static bool __wm_hit = false;".to_string());
        lines.push("    __wm_hit = false;".to_string());
        lines.push("    __wm.onClose(901, []{ __wm_hit = true; });".to_string());
        lines.push("    __wm.onClose(999, []{ __wm_hit = true; });".to_string());
        lines.push("    check(__wm.close(901), \"wm:close-hit\");".to_string());
        lines.push("    check(__wm_hit, \"wm:on-close-fired\");".to_string());
        lines.push(
            "    check(__wm.get(901) == nullptr && __wm.closed(901), \"wm:closed-gone\");"
                .to_string(),
        );
        lines.push("    check(!__wm.close(901), \"wm:double-close-safe\");".to_string());
        lines.push("    check(!__wm.close(999), \"wm:close-miss\");".to_string());
        lines.push("    __wm.open(999);".to_string());
        lines.push("    check(__wm.closed(999), \"wm:open-miss-noop\");".to_string());
        lines.push("    __wm.open(902);".to_string());
        lines.push(
            "    auto __wa2 = std::make_shared<MorphWindow>(\"wm-a2\", 100, 100, false);"
                .to_string(),
        );
        lines.push("    __wm.registerWindow(901, __wa2);".to_string());
        lines.push("    check(__wm.get(901) == __wa2, \"wm:re-register-replaces\");".to_string());
        lines.push("    check(__wm.close(901) && __wm.close(902), \"wm:close-rest\");".to_string());
        lines.push("    check(__wm.allClosed(), \"wm:empty-all-closed\");".to_string());
    }
    // Page cache: detach + restore through the WindowManager primitives
    // (no route mounts — headless windows carry synthetic handles).
    // Same rid + deep-equal props restores; new props miss; cap 0
    // destroys; overflow evicts LRU with teardown.
    {
        lines.push(
            "    auto __wc = std::make_shared<MorphWindow>(\"wm-c\", 100, 100, false);".to_string(),
        );
        lines.push("    __wm.registerWindow(903, __wc);".to_string());
        lines.push("    JsObject __cp; __cp.set(\"userId\", JsValue(7));".to_string());
        lines.push("    __wm.setMount(903, MountHandle{7, nullptr, []{}, __cp});".to_string());
        lines.push("    __wm.cacheCurrentPage(903, 2);".to_string());
        lines.push("    check(__wm.pageCacheSize() == 1, \"cache:detach-holds\");".to_string());
        lines.push(
            "    check(__wm.mountedRid(903) == -1, \"cache:detach-clears-slot\");".to_string(),
        );
        lines.push("    check(__wm.restorePage(903, 7, __cp), \"cache:restore-hit\");".to_string());
        lines.push(
            "    check(__wm.pageCacheSize() == 0 && __wm.mountedRid(903) == 7, \"cache:restore-reattaches\");"
                .to_string(),
        );
        lines.push("    JsObject __cp2; __cp2.set(\"userId\", JsValue(8));".to_string());
        lines.push("    __wm.cacheCurrentPage(903, 2);".to_string());
        lines.push(
            "    check(!__wm.restorePage(903, 7, __cp2), \"cache:new-props-miss\");".to_string(),
        );
        lines.push(
            "    check(!__wm.restorePage(903, 8, __cp), \"cache:other-rid-miss\");".to_string(),
        );
        lines.push(
            "    check(__wm.restorePage(903, 7, __cp), \"cache:props-still-hit\");".to_string(),
        );
        // Structural (not identical) props must hit: mount-time `data`
        // and navigate-time args are built by separate lowerings.
        lines.push("    __wm.cacheCurrentPage(903, 2);".to_string());
        lines.push("    JsObject __cpB; __cpB.set(\"userId\", JsValue(7));".to_string());
        lines.push(
            "    check(__wm.restorePage(903, 7, __cpB), \"cache:structural-props-hit\");"
                .to_string(),
        );
        lines.push(
            "    JsObject __n1; __n1.set(\"theme\", JsValue(\"dark\")); JsObject __w1; __w1.set(\"ui\", JsValue(__n1));"
                .to_string(),
        );
        lines.push("    __wm.setMount(903, MountHandle{12, nullptr, []{}, __w1});".to_string());
        lines.push("    __wm.cacheCurrentPage(903, 2);".to_string());
        lines.push(
            "    JsObject __n2; __n2.set(\"theme\", JsValue(\"dark\")); JsObject __w2; __w2.set(\"ui\", JsValue(__n2));"
                .to_string(),
        );
        lines.push(
            "    check(__wm.restorePage(903, 12, __w2), \"cache:nested-props-hit\");".to_string(),
        );
        lines.push("    __n2.set(\"theme\", JsValue(\"light\"));".to_string());
        lines.push("    __wm.cacheCurrentPage(903, 2);".to_string());
        lines.push(
            "    check(!__wm.restorePage(903, 12, __w2), \"cache:nested-props-miss\");".to_string(),
        );
        lines.push("    static bool __ev_hit = false; __ev_hit = false;".to_string());
        lines.push(
            "    __wm.setMount(903, MountHandle{9, nullptr, []{ __ev_hit = true; }, JsObject{}});"
                .to_string(),
        );
        lines.push("    __wm.cacheCurrentPage(903, 1);".to_string());
        lines.push(
            "    __wm.setMount(903, MountHandle{10, nullptr, []{}, JsObject{}});".to_string(),
        );
        lines.push("    __wm.cacheCurrentPage(903, 1);".to_string());
        lines.push(
            "    check(__wm.pageCacheSize() == 1 && __ev_hit, \"cache:lru-evicts-with-teardown\");"
                .to_string(),
        );
        lines.push(
            "    check(!__wm.restorePage(903, 9, JsObject{}), \"cache:evicted-misses\");"
                .to_string(),
        );
        lines.push(
            "    __wm.setMount(903, MountHandle{11, nullptr, []{}, JsObject{}});".to_string(),
        );
        lines.push("    __wm.cacheCurrentPage(903, 0);".to_string());
        lines.push(
            "    check(__wm.pageCacheSize() == 1 && __wm.mountedRid(903) == -1, \"cache:cap-zero-destroys\");"
                .to_string(),
        );
        lines.push("    __wm.clearPageCache();".to_string());
        lines.push("    check(__wm.pageCacheSize() == 0, \"cache:clear-empties\");".to_string());
        // Pages are per-window: one window's detached state is invisible
        // to another, and closing a window flushes its pages.
        lines.push(
            "    auto __wd = std::make_shared<MorphWindow>(\"wm-d\", 100, 100, false);".to_string(),
        );
        lines.push("    __wm.registerWindow(904, __wd);".to_string());
        lines.push("    __wm.setMount(904, MountHandle{7, nullptr, []{}, __cp});".to_string());
        lines.push("    __wm.cacheCurrentPage(904, 2);".to_string());
        lines.push(
            "    check(__wm.pageCacheSize() == 1, \"cache:second-window-holds\");".to_string(),
        );
        lines.push(
            "    check(!__wm.restorePage(903, 7, __cp), \"cache:no-cross-window-restore\");"
                .to_string(),
        );
        lines.push(
            "    check(__wm.restorePage(904, 7, __cp), \"cache:own-window-restores\");".to_string(),
        );
        lines.push("    static bool __close_hit = false; __close_hit = false;".to_string());
        lines.push(
            "    __wm.setMount(904, MountHandle{13, nullptr, []{ __close_hit = true; }, JsObject{}});"
                .to_string(),
        );
        lines.push("    __wm.cacheCurrentPage(904, 2);".to_string());
        lines.push(
            "    check(__wm.close(904) && __close_hit, \"cache:close-flushes-with-teardown\");"
                .to_string(),
        );
        lines.push(
            "    check(__wm.pageCacheSize() == 0, \"cache:close-flush-empties\");".to_string(),
        );
        lines.push(
            "    check(!__wm.restorePage(904, 7, __cp), \"cache:closed-window-misses\");"
                .to_string(),
        );
        lines.push("    check(__wm.close(903), \"cache:close-rest\");".to_string());
    }
    // Ownership: cascade kills owned children but spares independents;
    // a live modal refuses other windows' closes but always closes
    // itself; parent/role/modal rows read back; follow math is visual
    // (headless positions never change, so noteFollowMoved is a no-op
    // here — exercised via screenshots).
    {
        lines.push(
            "    auto __we = std::make_shared<MorphWindow>(\"wm-e\", 100, 100, false);".to_string(),
        );
        lines.push(
            "    auto __wc2 = std::make_shared<MorphWindow>(\"wm-c2\", 60, 40, false);".to_string(),
        );
        lines.push(
            "    auto __wi = std::make_shared<MorphWindow>(\"wm-i\", 100, 100, false);".to_string(),
        );
        lines.push("    __wm.registerWindow(905, __we);".to_string());
        lines.push("    __wm.registerWindow(906, __wc2);".to_string());
        lines.push("    __wm.registerWindow(907, __wi);".to_string());
        lines.push("    __wm.setWindowParent(906, 905);".to_string());
        lines.push("    __wm.setWindowModal(906, true);".to_string());
        lines.push("    __wm.setWindowRole(906, 2);".to_string());
        lines.push(
            "    check(__wm.windowParent(906) == 905, \"own:parent-reads-back\");".to_string(),
        );
        lines.push(
            "    check(__wm.windowModal(906) && !__wm.windowModal(905), \"own:modal-reads-back\");"
                .to_string(),
        );
        lines.push("    check(__wm.windowRole(906) == 2, \"own:role-reads-back\");".to_string());
        lines.push("    check(!__wm.close(905), \"own:modal-blocks-owner-close\");".to_string());
        lines.push(
            "    check(!__wm.close(907), \"own:modal-blocks-independent-close\");".to_string(),
        );
        lines.push("    check(__wm.close(906), \"own:modal-itself-closes\");".to_string());
        lines.push("    check(__wm.close(905), \"own:unblocked-owner-closes\");".to_string());
        lines.push(
            "    check(__wm.closed(905) && __wm.exists(907), \"own:cascade-spares-independent\");"
                .to_string(),
        );
        lines.push("    __wm.setWindowParent(907, 905);".to_string());
        lines.push("    __wm.registerWindow(905, __we);".to_string());
        lines
            .push("    check(__wm.windowParent(907) == 905, \"own:reparent-sticks\");".to_string());
        lines.push("    check(__wm.close(905), \"own:owner-close-cascades\");".to_string());
        lines.push("    check(__wm.closed(907), \"own:cascade-kills-owned-child\");".to_string());
        lines.push("    __wm.registerWindow(905, __we);".to_string());
        lines.push("    __wm.registerWindow(906, __wc2);".to_string());
        lines.push("    __wm.setWindowParent(906, 905);".to_string());
        lines.push("    __wm.centerOnParent(906);".to_string());
        lines.push(
            "    check(__wm.windowParent(906) == 905, \"own:center-keeps-parent\");".to_string(),
        );
        lines.push("    __wm.noteFollowMoved(905);".to_string());
        lines.push("    __wm.noteFollowMoved(906);".to_string());
        lines.push(
            "    check(__wm.exists(905) && __wm.exists(906), \"own:follow-noop-headless\");"
                .to_string(),
        );
        lines.push("    check(__wm.close(905), \"own:owner-close-cascades\");".to_string());
    }
    lines.push(
        "    printf(\"[morph-self-test] %d checks, %d failures\\n\", checks, failures);"
            .to_string(),
    );
    lines.push("    return failures == 0 ? 0 : 1;".to_string());
    lines.push("}".to_string());
    lines.join("\n")
}

/// Names of functions defined in premain, so generated wrappers never
/// redefine a user function (same rule as `_morph_state.h`). Only legacy
/// flat entries count: namespaced definitions cannot collide across
/// namespaces, and same-namespace collisions are hard errors at seed
/// time — counting qualified names here would only suppress wrappers
/// that belong to other namespaces.
fn premain_names(premain_code: &str) -> std::collections::HashSet<String> {
    premain_code
        .split("\n\n")
        .filter_map(logic_emitter::extract_function_decl)
        .filter_map(|decl| logic_emitter::fn_name(&decl))
        .collect()
}

/// If a wrapped premain entry defines a module-bound class, return its
/// `(ns, inner)` for relocation to the header (callers need the full
/// definition for `new`; a copy left in premain would redefine it).
///
/// `var` bindings count too: `const C = class {…}` lowers to a class
/// declaration named after the binding, and importers/component consts
/// need that definition before the rest of premain.
fn move_class_entry(
    entry: &str,
    bindings: &[std::collections::HashMap<String, String>],
) -> Option<(String, String)> {
    let (ns, inner) = logic_emitter::split_module_ns(entry)?;
    // Snippets that compare values carry a generated `morph::js_cmp`
    // prelude before the class body; ignore it when locating the
    // declaration. The prelude travels with the class and is hoisted
    // into the final header.
    let probe = morpher::codegen::js_comparison::strip_js_cmp_preludes(&inner);
    let first_line = probe.trim_start().lines().next().unwrap_or("");
    let class_name = first_line
        .strip_prefix("class ")
        .or_else(|| first_line.strip_prefix("struct "))
        .and_then(|rest| rest.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').next())
        .filter(|name| !name.is_empty())?;
    let bound = bindings.iter().any(|b| {
        matches!(b.get("kind").map(String::as_str), Some("class" | "var"))
            && b.get("ns").map_or("", String::as_str) == ns
            && b.get("name").map_or("", String::as_str) == class_name
    });
    if bound {
        Some((ns, inner))
    } else {
        None
    }
}

/// Lines introducing a RENAMED re-export alias (`export {a as b}`) in
/// its namespace. Same-name aliases use plain `using` (handled at the
/// call site); renamed ones need a same-named entity per target kind:
/// forwarding function(s), `auto&` reference, or type alias. Empty when
/// the target's declarations cannot be resolved (safe degradation: the
/// ultimate namespace stays callable).
fn alias_wrapper(
    alias: &str,
    target_expr: &str,
    target_kind: &str,
    target_decls: &[String],
) -> Vec<String> {
    match target_kind {
        "function" => target_decls
            .iter()
            .filter_map(|decl| {
                let paren = decl.find('(')?;
                let ret_and_name = decl[..paren].trim();
                let mut parts = ret_and_name.rsplitn(2, char::is_whitespace);
                let fn_name = parts.next()?;
                let ret = parts.next().unwrap_or("").trim();
                if fn_name.is_empty() || ret.is_empty() {
                    return None;
                }
                let params = decl[paren + 1..].trim_end_matches(')').trim();
                let mut args = Vec::new();
                if !params.is_empty() && params != "void" {
                    for param in split_top_level(params, ',') {
                        let name = param
                            .rsplit(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_start_matches('*')
                            .trim_start_matches('&')
                            .trim();
                        if name.is_empty()
                            || name == "const"
                            || !name
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
                        {
                            return None;
                        }
                        args.push(name.to_string());
                    }
                }
                Some(format!(
                    "inline {ret} {alias}({params}) {{ return {target_expr}({}); }}",
                    args.join(", ")
                ))
            })
            .collect(),
        "var" => vec![format!("inline auto& {alias} = {target_expr};")],
        "class" => vec![format!("using {alias} = {target_expr};")],
        _ => Vec::new(),
    }
}

/// Split on a delimiter at nesting depth 0 (for parameter lists with
/// `std::function<void()>`-style nested brackets).
fn split_top_level(s: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] as char {
            '"' | '\'' => {
                i = crate::node_emitter::js_skip_string(s, i);
                continue;
            }
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            c if c == delim && depth == 0 => {
                out.push(s[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(s[start..].to_string());
    out
}

/// `extern Type name;` for a namespace-scope variable definition, or
/// `None` when the shape is not a plain declarator (const/auto/complex
/// forms stay definition-only in premain).
///
/// An entry can bundle several hoisted `var` declarations (the module
/// init prelude), so scan top-level statements and pick the one that
/// declares `name`; function bodies and namespace blocks are skipped by
/// the depth-0 split.
fn extern_var_decl(inner: &str, name: &str) -> Option<String> {
    split_top_level(inner.trim(), ';')
        .iter()
        .find_map(|segment| extern_var_decl_segment(segment, name))
}

fn extern_var_decl_segment(segment: &str, name: &str) -> Option<String> {
    let t = segment.trim();
    if t.is_empty() {
        return None;
    }
    for prefix in [
        "const ",
        "static ",
        "inline ",
        "auto ",
        "template",
        "typedef ",
        "using ",
        "namespace ",
        "class ",
        "struct ",
        "enum ",
        "#",
    ] {
        if t.starts_with(prefix) {
            return None;
        }
    }
    // First `=` at depth 0 (skipping strings) separates declarator.
    let bytes = t.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    let mut eq = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = crate::node_emitter::js_skip_string(t, i);
            continue;
        }
        if b == b'(' || b == b'[' || b == b'{' {
            depth += 1;
        } else if b == b')' || b == b']' || b == b'}' {
            depth -= 1;
        } else if b == b'=' && depth == 0 {
            // `==`/`!=`/`<=`/`>=` can only appear inside an initializer,
            // which a declarator-first scan never reaches first... except
            // `bool x = (a == b)`: the `(` already raised depth. A bare
            // `=` here starts the initializer.
            eq = Some(i);
            break;
        }
        i += 1;
    }
    let lhs = match eq {
        Some(e) => t[..e].trim(),
        None => t.trim_end_matches(';').trim(),
    };
    // Hoisted `var` preludes declare with value-initialization
    // (`int x{};`); an extern declaration takes the bare declarator.
    let lhs = lhs.strip_suffix("{}").map_or(lhs, str::trim_end);
    if lhs.is_empty() || lhs.contains('(') {
        return None;
    }
    let has_name =
        lhs.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').any(|w| w == name);
    if !has_name {
        return None;
    }
    Some(format!("extern {lhs};"))
}

/// (namespace, lines) groups preserving first-seen order, shared by the
/// build and dev `morph_api.h` generators so both flavors group entries
/// identically. Global-scope entries are spliced inline at the end.
struct NsBlocks {
    blocks: Vec<(String, Vec<String>)>,
    by_ns: std::collections::HashMap<String, usize>,
}

impl NsBlocks {
    fn new() -> Self {
        NsBlocks { blocks: Vec::new(), by_ns: std::collections::HashMap::new() }
    }

    fn push(&mut self, ns: &str, entry_lines: Vec<String>) {
        if let Some(&idx) = self.by_ns.get(ns) {
            self.blocks[idx].1.extend(entry_lines);
        } else {
            self.by_ns.insert(ns.to_string(), self.blocks.len());
            self.blocks.push((ns.to_string(), entry_lines));
        }
    }

    fn flush(self, lines: &mut Vec<String>) {
        for (ns, member_lines) in self.blocks {
            if ns.is_empty() {
                lines.extend(member_lines);
                continue;
            }
            lines.push(format!("namespace {} {{", morph_ir::MODULE_NS_ROOT));
            lines.push(format!("namespace {ns} {{"));
            lines.extend(member_lines);
            lines.push("}".to_string());
            lines.push("}".to_string());
        }
    }
}

/// `mid` constants + accessor declarations for one component namespace,
/// shared by the build and dev headers (definitions live in `app.cpp`
/// and the dev TU respectively).
fn mid_header_entries(
    assigns: &[&std::collections::HashMap<String, String>],
    taken: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut entry = Vec::new();
    // Constants first, in index order.
    let mut consts: Vec<(&str, &str, &str, &str)> = Vec::new(); // (index, const, mid, loc)
    let mut seen_consts = std::collections::HashSet::new();
    for a in assigns {
        let c = a.get("const").map_or("", String::as_str);
        if c.is_empty() || !seen_consts.insert(c.to_string()) {
            continue;
        }
        consts.push((
            a.get("index").map_or("0", String::as_str),
            c,
            a.get("mid").map_or("", String::as_str),
            a.get("loc").map_or("", String::as_str),
        ));
    }
    consts.sort_by_key(|(idx, _, _, _)| idx.parse::<usize>().unwrap_or(0));
    let comp = assigns.first().map_or("", |a| a.get("comp").map_or("", String::as_str));
    let module = assigns.first().map_or("", |a| a.get("module").map_or("", String::as_str));
    for (_, c, mid, loc) in &consts {
        entry.push(format!("// <{comp} mid=\"{mid}\"> ({module}:{loc})"));
        entry.push(format!(
            "constexpr uint32_t {c} = {};",
            consts.iter().position(|(_, cc, _, _)| cc == c).unwrap_or(0)
        ));
    }
    // One accessor pair per distinct state (exact JSX suffix names).
    let mut states: Vec<(&str, &str, &str)> = Vec::new(); // (getter, setter, init)
    let mut seen_states = std::collections::HashSet::new();
    for a in assigns {
        let g = a.get("getter").map_or("", String::as_str);
        if g.is_empty() || !seen_states.insert(g.to_string()) {
            continue;
        }
        states.push((
            g,
            a.get("setter").map_or("", String::as_str),
            a.get("init").map_or("0", String::as_str),
        ));
    }
    for (getter, setter, init) in states {
        let ty = infer_cpp_type(init);
        if ty == "auto" {
            continue;
        }
        let (set_fn, get_fn) = mid_fn_names(getter, setter);
        if !taken.contains(set_fn.as_str()) {
            entry.push(format!("void {set_fn}(uint32_t mid, {ty} v);"));
        }
        if !taken.contains(get_fn.as_str()) {
            entry.push(format!("{ty} {get_fn}(uint32_t mid);"));
        }
    }
    entry
}

/// Build the per-project `morph_api.h`: the native developer's contract.
/// Inline signal/channel definitions live here (not in `app.cpp`) so user
/// C++ included at the top of `app.cpp` sees declarations before use, and
/// `inline` keeps them safe across translation units. `app.cpp` complexity
/// is irrelevant; this header's DX is sacred: thin wrappers + mapping
/// comments, zero string plumbing.
/// True when a module-scope binding is typed `morph::RegExp`. Only then does
/// the API header need the regex runtime; every other project skips the
/// `<regex>` include.
fn api_header_needs_regexp(premain_code: &str, wrapped: &[(String, String)]) -> bool {
    premain_code.contains("morph::RegExp")
        || wrapped.iter().any(|(_, inner)| inner.contains("morph::RegExp"))
}

/// True when a module-scope binding is typed `morph::Map`/`morph::Set`.
/// Only then does the API header need the collections runtime.
fn api_header_needs_collections(premain_code: &str, wrapped: &[(String, String)]) -> bool {
    let contains = |text: &str| text.contains("morph::Map") || text.contains("morph::Set");
    contains(premain_code) || wrapped.iter().any(|(_, inner)| contains(inner))
}

/// True when a module-scope binding is typed `morph::URL`/`URLSearchParams`.
fn api_header_needs_url(premain_code: &str, wrapped: &[(String, String)]) -> bool {
    let contains =
        |text: &str| text.contains("morph::URL") || text.contains("morph::URLSearchParams");
    contains(premain_code) || wrapped.iter().any(|(_, inner)| contains(inner))
}

fn generate_morph_api_header<'w>(
    windows: impl IntoIterator<Item = &'w IRWindow>,
    routes_ir: impl IntoIterator<Item = &'w IRWindow>,
    premain_code: &str,
    event_decls: &[std::collections::HashMap<String, String>],
    module_bindings: &[std::collections::HashMap<String, String>],
    moved_classes: &[(String, String)],
    wrapped: &[(String, String)],
) -> String {
    // Collect borrowed refs once (shared + mid groupings both iterate).
    let windows: Vec<&IRWindow> = windows.into_iter().collect();
    let routes_ir: Vec<&IRWindow> = routes_ir.into_iter().collect();
    let mut lines = vec![
        "#pragma once".to_string(),
        "// Generated by Morph — do not edit. This is the native developer's".to_string(),
        "// contract: include it from user C++ (`#include \"morph_api.h\"`) and".to_string(),
        "// call the accessors/wrappers below. Never read app.cpp.".to_string(),
        // Runtime base, spelled explicitly (never `#include "morph_api.h"`:
        // this file SHADOWS the runtime header by include order).
        // Class methods and other module-level bindings live in this header,
        // so `console.log` lowering (`std::println`) must compile here too.
        "#include <print>".to_string(),
        "#include \"types/js_value.h\"".to_string(),
        "#include \"types/js_object.h\"".to_string(),
        "#include \"types/js_date.h\"".to_string(),
    ];
    if api_header_needs_regexp(premain_code, wrapped) {
        lines.push("#include \"types/js_regexp.h\"".to_string());
    }
    if api_header_needs_collections(premain_code, wrapped) {
        lines.push("#include \"types/js_collections.h\"".to_string());
    }
    if api_header_needs_url(premain_code, wrapped) {
        lines.push("#include \"types/js_url.h\"".to_string());
    }
    lines.extend([
        "#include \"reactivity/signal.h\"".to_string(),
        "#include \"reactivity/channel.h\"".to_string(),
        "#include \"reactivity/promise.h\"".to_string(),
        "#include \"reactivity/task.h\"".to_string(),
        "#include \"core/window_api.h\"".to_string(),
        String::new(),
    ]);
    let taken = premain_names(premain_code);
    // (namespace, lines) groups preserving first-seen order.
    let mut blocks = NsBlocks::new();

    // Shared stores: definition + get_/set_ wrappers. Route stores
    // join (app-global by design); entry-first order keeps indices stable.
    {
        let mut seen_keys = std::collections::HashSet::new();
        for w in windows.iter().copied().chain(routes_ir.iter().copied()) {
            for sv in &w.shared_vars {
                let key = sv.get("key").map_or("", String::as_str);
                let accessor = sv.get("accessor").map_or("", String::as_str);
                let getter = sv.get("getter").map_or("", String::as_str);
                let setter = sv.get("setter").map_or("", String::as_str);
                if key.is_empty() || accessor.is_empty() || !seen_keys.insert(key.to_string()) {
                    continue;
                }
                let init_raw = sv.get("init").map_or("0", String::as_str);
                let mut ty = sv.get("type").map_or("auto", String::as_str).to_string();
                if ty == "auto" {
                    ty = infer_cpp_type(init_raw);
                }
                if ty == "auto" || getter.is_empty() {
                    continue;
                }
                let init = clean_shared_init(init_raw, &ty);
                let ns = sv.get("ns").map_or("", String::as_str);
                let module = sv.get("key").map_or("", String::as_str);
                let mut entry = vec![
                    format!("// {getter} ({module})"),
                    format!(
                        "inline morph::Signal<{ty}>& {accessor}() {{ static morph::Signal<{ty}> s({init}); return s; }}"
                    ),
                ];
                if !taken.contains(getter) {
                    entry.push(format!("inline {ty} {getter}() {{ return {accessor}().get(); }}"));
                }
                if !setter.is_empty() && !taken.contains(setter) {
                    entry.push(format!("inline void {setter}({ty} v) {{ {accessor}().set(v); }}"));
                }
                blocks.push(ns, entry);
            }
        }
    }

    // Events: channel definition + emit_/notify_ wrappers.
    {
        for ev in event_decls {
            let accessor = ev.get("accessor").map_or("", String::as_str);
            let name = ev.get("event").map_or("", String::as_str);
            if accessor.is_empty() || name.is_empty() {
                continue;
            }
            let ns = ev.get("ns").map_or("", String::as_str);
            let module = ev.get("module").map_or("", String::as_str);
            let mut entry = vec![
                format!("// {name} ({module})"),
                format!(
                    "inline morph::Channel& {accessor}() {{ static morph::Channel c; return c; }}"
                ),
            ];
            let emit_fn = format!("emit_{name}");
            let notify_fn = format!("notify_{name}");
            if !taken.contains(emit_fn.as_str()) {
                entry.push(format!(
                    "inline void {emit_fn}(const JsValue& payload) {{ {accessor}().emit(payload); }}"
                ));
            }
            if !taken.contains(notify_fn.as_str()) {
                entry.push(format!(
                    "inline void {notify_fn}() {{ {accessor}().emit(JsObject{{}}); }}"
                ));
            }
            blocks.push(ns, entry);
        }
    }

    // `mid` native index: constants + declarations. Definitions live in
    // app.cpp after the state signals (switch dispatch over `__st_`
    // statics); the header declares them so user code compiles.
    {
        let mut by_ns: std::collections::HashMap<
            String,
            Vec<&std::collections::HashMap<String, String>>,
        > = std::collections::HashMap::new();
        let mut ns_order: Vec<String> = Vec::new();
        for w in windows {
            for a in &w.mid_assignments {
                let ns = a.get("ns").map_or("", String::as_str);
                if ns.is_empty() {
                    continue;
                }
                if !by_ns.contains_key(ns) {
                    ns_order.push(ns.to_string());
                }
                by_ns.entry(ns.to_string()).or_default().push(a);
            }
        }
        for ns in ns_order {
            let assigns = &by_ns[&ns];
            blocks.push(ns.as_str(), mid_header_entries(assigns, &taken));
        }
    }

    // Universal module bindings: function declarations, var externs,
    // moved class definitions, and re-export aliases. Definitions live
    // once at their defining namespace (premain, or here for moved
    // classes); this header is the discovery surface for native C++.
    // Order matters: function/var declarations, then classes (method
    // bodies may call module functions), then aliases (every target
    // must be declared above — including moved classes).
    {
        let find_defns = |ns: &str, name: &str| -> Vec<String> {
            wrapped
                .iter()
                .filter(|(w_ns, _)| w_ns == ns)
                .filter_map(|(_, inner)| logic_emitter::extract_function_decl(inner))
                .filter(|decl| logic_emitter::fn_name(decl).as_deref() == Some(name))
                .map(|decl| decl.trim_end_matches(';').trim().to_string())
                .collect()
        };
        let mut emit_alias = |b: &std::collections::HashMap<String, String>,
                              blocks: &mut NsBlocks| {
            let ns = b.get("ns").map_or("", String::as_str);
            let name = b.get("name").map_or("", String::as_str);
            let module = b.get("module").map_or("", String::as_str);
            let target_ns = b.get("target_ns").map_or("", String::as_str);
            let target_name = b.get("target_name").map_or("", String::as_str);
            if ns.is_empty() || name.is_empty() || target_ns.is_empty() || target_name.is_empty() {
                return;
            }
            // Absolute: aliases live inside namespace blocks, where a
            // leading `app::` would resolve through `app::app`.
            let target_expr =
                format!("::{r}::{target_ns}::{target_name}", r = morph_ir::MODULE_NS_ROOT);
            let mut entry = vec![format!("// {name} (re-export of {target_expr})")];
            if name == target_name {
                entry.push(format!("using {target_expr};"));
            } else {
                let target_kind = module_bindings
                    .iter()
                    .find(|t| {
                        t.get("ns").map_or("", String::as_str) == target_ns
                            && t.get("name").map_or("", String::as_str) == target_name
                    })
                    .map_or("", |t| t.get("kind").map_or("", String::as_str));
                let target_decls: Vec<String> = wrapped
                    .iter()
                    .filter(|(w_ns, _)| w_ns == target_ns)
                    .filter_map(|(_, inner)| logic_emitter::extract_function_decl(inner))
                    .filter(|decl| logic_emitter::fn_name(decl).as_deref() == Some(target_name))
                    .map(|decl| decl.trim_end_matches(';').trim().to_string())
                    .collect();
                entry.extend(alias_wrapper(name, &target_expr, target_kind, &target_decls));
            }
            if entry.len() > 1 {
                blocks.push(ns, entry);
            }
        };
        let mut seen_keys = std::collections::HashSet::new();
        let mut aliases: Vec<&std::collections::HashMap<String, String>> = Vec::new();
        for b in module_bindings {
            let key = b.get("key").map_or("", String::as_str);
            if key.is_empty() || !seen_keys.insert(key.to_string()) {
                continue;
            }
            let kind = b.get("kind").map_or("", String::as_str);
            if kind == "alias" {
                aliases.push(b);
                continue;
            }
            let ns = b.get("ns").map_or("", String::as_str);
            let name = b.get("name").map_or("", String::as_str);
            let module = b.get("module").map_or("", String::as_str);
            if ns.is_empty() || name.is_empty() {
                continue;
            }
            match kind {
                "function" => {
                    let mut entry = vec![format!("// {name} ({module})")];
                    for decl in find_defns(ns, name) {
                        entry.push(format!("{decl};"));
                    }
                    if entry.len() > 1 {
                        blocks.push(ns, entry);
                    }
                }
                "var" => {
                    let mut entry = vec![format!("// {name} ({module})")];
                    for (_, inner) in wrapped.iter().filter(|(w_ns, _)| w_ns == ns) {
                        if let Some(decl) = extern_var_decl(inner, name) {
                            entry.push(decl);
                            break;
                        }
                    }
                    if entry.len() > 1 {
                        blocks.push(ns, entry);
                    }
                }
                "alias" => {
                    emit_alias(b, &mut blocks);
                }
                _ => {}
            }
        }
        // Moved class definitions, grouped by namespace.
        for (ns, inner) in moved_classes {
            blocks.push(ns, vec![inner.clone()]);
        }
        // Aliases last: every target (functions, vars, moved classes)
        // is declared above.
        for b in aliases {
            emit_alias(b, &mut blocks);
        }
    }

    blocks.flush(&mut lines);
    lines.push(String::new());
    lines.join("\n")
}

/// Dev-flow `morph_api.h`: the same declaration surface as the build
/// header — same namespaces, same wrapper names — bound to dev-TU
/// definitions instead of static ones.
///
/// The dev TU (`app_logic.cpp`) `#include`s user C++ into itself, so this
/// header is wrappers-only, never definitions:
/// - shared `cart()`/`setCart()` call the TU's namespaced `accessor()`.
/// - `evt_x()` returns `morph::channel("<id>")` — the same string-registry
///   channel the dev TU wires listeners on; `emit_`/`notify_` route through it.
/// - `mid` constants + declarations; the switch-dispatch definitions are
///   emitted into the dev TU by `emit_logic`.
/// - functions: declarations (as in dev `_morph_state.h`; duplicates legal).
/// - vars: `extern` decls (the dev TU defines them with external linkage).
/// - re-export aliases: `using` / inline wrappers (targets are defined in
///   the dev TU premain above the user-C++ include, so they resolve).
/// Classes need no header entry: the TU definitions are visible above the
/// include, and a second copy here would redefine.
pub fn generate_morph_api_header_dev(windows: &[IRWindow], premain_parts: &[String]) -> String {
    let premain_code = premain_parts.join("\n\n");
    let mut lines = vec![
        "#pragma once".to_string(),
        "// Generated by Morph — do not edit. Dev-flow contract: same".to_string(),
        "// namespaces and wrapper names as the build header, bound to the".to_string(),
        "// dev TU (string-registry channels, TU-local signals). Refreshed".to_string(),
        "// on every rebuild; bodies may differ from `morph build`.".to_string(),
        "#include <print>".to_string(),
        "#include \"types/js_value.h\"".to_string(),
        "#include \"types/js_object.h\"".to_string(),
        "#include \"types/js_date.h\"".to_string(),
    ];
    if api_header_needs_regexp(&premain_code, &[]) {
        lines.push("#include \"types/js_regexp.h\"".to_string());
    }
    if api_header_needs_collections(&premain_code, &[]) {
        lines.push("#include \"types/js_collections.h\"".to_string());
    }
    if api_header_needs_url(&premain_code, &[]) {
        lines.push("#include \"types/js_url.h\"".to_string());
    }
    lines.extend([
        "#include \"reactivity/signal.h\"".to_string(),
        "#include \"reactivity/channel.h\"".to_string(),
        "#include \"reactivity/promise.h\"".to_string(),
        "#include \"reactivity/task.h\"".to_string(),
        "#include \"core/window_api.h\"".to_string(),
        String::new(),
    ]);
    let taken = premain_names(&premain_code);
    let mut blocks = NsBlocks::new();

    // Shared stores: wrappers over the dev TU accessors (defined in the
    // TU next to the backing signals; never redefined here).
    {
        let mut seen_keys = std::collections::HashSet::new();
        for w in windows {
            for sv in &w.shared_vars {
                let key = sv.get("key").map_or("", String::as_str);
                let accessor = sv.get("accessor").map_or("", String::as_str);
                let getter = sv.get("getter").map_or("", String::as_str);
                let setter = sv.get("setter").map_or("", String::as_str);
                if key.is_empty() || accessor.is_empty() || !seen_keys.insert(key.to_string()) {
                    continue;
                }
                let init_raw = sv.get("init").map_or("0", String::as_str);
                let mut ty = sv.get("type").map_or("auto", String::as_str).to_string();
                if ty == "auto" {
                    ty = infer_cpp_type(init_raw);
                }
                if ty == "auto" || getter.is_empty() {
                    continue;
                }
                let ns = sv.get("ns").map_or("", String::as_str);
                let module = sv.get("key").map_or("", String::as_str);
                // Absolute `::app::...` reference: the dev TU includes
                // `_morph_state.h` (which declares `app::app`) before this
                // header, so a leading `app::` inside `namespace app::<ns>`
                // would resolve to `app::app::<ns>`. The build header is
                // parsed before `app::app` exists and never hits this.
                let source = if ns.is_empty() {
                    format!("{accessor}()")
                } else {
                    format!("::{r}::{ns}::{accessor}()", r = morph_ir::MODULE_NS_ROOT)
                };
                // The TU defines the accessor *after* the user-C++ include,
                // so forward-declare it (same `static` linkage, same TU —
                // one entity, no ODR issue; the header is included once).
                let mut entry = vec![
                    format!("// {getter} ({module}) [dev]"),
                    format!("static morph::Signal<{ty}>& {accessor}();"),
                ];
                if !taken.contains(getter) {
                    entry.push(format!("inline {ty} {getter}() {{ return {source}.get(); }}"));
                }
                if !setter.is_empty() && !taken.contains(setter) {
                    entry.push(format!("inline void {setter}({ty} v) {{ {source}.set(v); }}"));
                }
                blocks.push(ns, entry);
            }
        }
    }

    // Events: channel functions over the string registry (the id the dev
    // TU wires listeners on) + emit_/notify_ wrappers.
    {
        let mut seen_keys = std::collections::HashSet::new();
        for w in windows {
            for ev in &w.event_decls {
                let key = ev.get("key").map_or("", String::as_str);
                let accessor = ev.get("accessor").map_or("", String::as_str);
                let name = ev.get("event").map_or("", String::as_str);
                let channel = ev.get("channel").map_or("", String::as_str);
                if key.is_empty()
                    || accessor.is_empty()
                    || name.is_empty()
                    || channel.is_empty()
                    || !seen_keys.insert(key.to_string())
                {
                    continue;
                }
                let escaped = channel.replace('\\', "\\\\").replace('"', "\\\"");
                let ns = ev.get("ns").map_or("", String::as_str);
                let module = ev.get("module").map_or("", String::as_str);
                let mut entry = vec![
                    format!("// {name} ({module}) [dev]"),
                    format!(
                        "inline morph::Channel& {accessor}() {{ return morph::channel(\"{escaped}\"); }}"
                    ),
                ];
                let emit_fn = format!("emit_{name}");
                let notify_fn = format!("notify_{name}");
                if !taken.contains(emit_fn.as_str()) {
                    entry.push(format!(
                        "inline void {emit_fn}(const JsValue& payload) {{ {accessor}().emit(payload); }}"
                    ));
                }
                if !taken.contains(notify_fn.as_str()) {
                    entry.push(format!(
                        "inline void {notify_fn}() {{ {accessor}().emit(JsObject{{}}); }}"
                    ));
                }
                blocks.push(ns, entry);
            }
        }
    }

    // `mid` constants + declarations (definitions live in the dev TU).
    {
        let mut by_ns: std::collections::HashMap<
            String,
            Vec<&std::collections::HashMap<String, String>>,
        > = std::collections::HashMap::new();
        let mut ns_order: Vec<String> = Vec::new();
        for w in windows {
            for a in &w.mid_assignments {
                let ns = a.get("ns").map_or("", String::as_str);
                if ns.is_empty() {
                    continue;
                }
                if !by_ns.contains_key(ns) {
                    ns_order.push(ns.to_string());
                }
                by_ns.entry(ns.to_string()).or_default().push(a);
            }
        }
        for ns in ns_order {
            let assigns = &by_ns[&ns];
            blocks.push(ns.as_str(), mid_header_entries(assigns, &taken));
        }
    }

    // Module functions: declarations (the dev `_morph_state.h` carries
    // the same; repeated identical declarations are legal C++).
    // Module vars: `extern` decls (defined in the dev TU premain).
    // Re-export aliases: `using` / inline wrappers — targets are defined
    // in the dev TU premain *above* the user-C++ include, so they resolve.
    // Classes need no header entry: the TU definitions are visible above.
    {
        let wrapped: Vec<(String, String)> =
            premain_parts.iter().filter_map(|e| logic_emitter::split_module_ns(e)).collect();
        let mut bindings_all: Vec<&std::collections::HashMap<String, String>> = Vec::new();
        {
            let mut seen_keys = std::collections::HashSet::new();
            for w in windows {
                for b in &w.module_bindings {
                    let key = b.get("key").map_or("", String::as_str);
                    if key.is_empty() || !seen_keys.insert(key.to_string()) {
                        continue;
                    }
                    bindings_all.push(b);
                }
            }
        }
        for b in &bindings_all {
            let kind = b.get("kind").map_or("", String::as_str);
            let ns = b.get("ns").map_or("", String::as_str);
            let name = b.get("name").map_or("", String::as_str);
            let module = b.get("module").map_or("", String::as_str);
            if ns.is_empty() || name.is_empty() {
                continue;
            }
            match kind {
                "function" => {
                    let mut entry = vec![format!("// {name} ({module}) [dev]")];
                    for (_, inner) in wrapped.iter().filter(|(w_ns, _)| w_ns == ns) {
                        if let Some(decl) = logic_emitter::extract_function_decl(inner) {
                            if logic_emitter::fn_name(&decl).as_deref() == Some(name) {
                                entry.push(format!("{};", decl.trim_end_matches(';').trim()));
                                break;
                            }
                        }
                    }
                    if entry.len() > 1 {
                        blocks.push(ns, entry);
                    }
                }
                "var" => {
                    let mut entry = vec![format!("// {name} ({module}) [dev]")];
                    for (_, inner) in wrapped.iter().filter(|(w_ns, _)| w_ns == ns) {
                        if let Some(decl) = extern_var_decl(inner, name) {
                            entry.push(decl);
                            break;
                        }
                    }
                    if entry.len() > 1 {
                        blocks.push(ns, entry);
                    }
                }
                "alias" => {
                    let target_ns = b.get("target_ns").map_or("", String::as_str);
                    let target_name = b.get("target_name").map_or("", String::as_str);
                    if target_ns.is_empty() || target_name.is_empty() {
                        continue;
                    }
                    // Absolute reference (see the shared section above: a
                    // leading `app::` inside `namespace app::<ns>` would
                    // resolve through `app::app` from `_morph_state.h`).
                    let target_expr =
                        format!("::{r}::{target_ns}::{target_name}", r = morph_ir::MODULE_NS_ROOT);
                    let mut entry = vec![format!("// {name} (re-export of {target_expr})")];
                    if name == target_name {
                        entry.push(format!("using {target_expr};"));
                    } else {
                        let target_kind = bindings_all
                            .iter()
                            .find(|t| {
                                t.get("ns").map_or("", String::as_str) == target_ns
                                    && t.get("name").map_or("", String::as_str) == target_name
                            })
                            .map_or("", |t| t.get("kind").map_or("", String::as_str));
                        let target_decls: Vec<String> = wrapped
                            .iter()
                            .filter(|(w_ns, _)| w_ns == target_ns)
                            .filter_map(|(_, inner)| logic_emitter::extract_function_decl(inner))
                            .filter(|decl| {
                                logic_emitter::fn_name(decl).as_deref() == Some(target_name)
                            })
                            .map(|decl| decl.trim_end_matches(';').trim().to_string())
                            .collect();
                        entry.extend(alias_wrapper(name, &target_expr, target_kind, &target_decls));
                    }
                    if entry.len() > 1 {
                        blocks.push(ns, entry);
                    }
                }
                _ => {}
            }
        }
    }

    blocks.flush(&mut lines);
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use morph_ir::IRNode;

    #[test]
    fn api_header_includes_print_for_module_level_console_log() {
        let header = generate_morph_api_header(&[], &[], "", &[], &[], &[], &[]);
        assert!(
            header.contains("#include <print>"),
            "class methods live in this header and lower console.log to std::println: {header}"
        );
    }

    #[test]
    fn api_header_includes_regexp_only_for_regexp_bindings() {
        let plain = generate_morph_api_header(&[], &[], "", &[], &[], &[], &[]);
        assert!(!plain.contains("js_regexp.h"), "{plain}");
        let dev_plain = generate_morph_api_header_dev(&[], &[]);
        assert!(!dev_plain.contains("js_regexp.h"), "{dev_plain}");

        let premain = "namespace app {\nnamespace app {\nmorph::RegExp re = morph::RegExp(\"a\", false);\n}\n}";
        let header = generate_morph_api_header(&[], &[], premain, &[], &[], &[], &[]);
        assert!(header.contains("#include \"types/js_regexp.h\""), "{header}");
        let dev = generate_morph_api_header_dev(&[], &[premain.to_string()]);
        assert!(dev.contains("#include \"types/js_regexp.h\""), "{dev}");
    }

    #[test]
    fn api_header_includes_collections_only_for_collection_bindings() {
        let plain = generate_morph_api_header(&[], &[], "", &[], &[], &[], &[]);
        assert!(!plain.contains("js_collections.h"), "{plain}");
        let dev_plain = generate_morph_api_header_dev(&[], &[]);
        assert!(!dev_plain.contains("js_collections.h"), "{dev_plain}");

        for (premain, ty) in [
            (
                "namespace app {\nnamespace app {\nmorph::Map registry = morph::Map();\n}\n}",
                "js_collections.h",
            ),
            (
                "namespace app {\nnamespace app {\nmorph::Set seen = morph::Set();\n}\n}",
                "js_collections.h",
            ),
        ] {
            let header = generate_morph_api_header(&[], &[], premain, &[], &[], &[], &[]);
            assert!(header.contains(&format!("#include \"types/{ty}\"")), "{header}");
            let dev = generate_morph_api_header_dev(&[], &[premain.to_string()]);
            assert!(dev.contains(&format!("#include \"types/{ty}\"")), "{dev}");
        }
    }

    fn test_window() -> IRWindow {
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            modal: false,
            renderer: "flash".to_string(),
            nodes: Vec::new(),
            startup_logs: Vec::new(),
            premain_functions: vec!["auto helper()\n{\n    return 1;\n}".to_string()],
            module_init_calls: Vec::new(),
            extra_headers: Vec::new(),
            state_vars: Vec::new(),
            ref_vars: Vec::new(),
            reactive_consts: Vec::new(),
            reactive_const_types: Default::default(),
            fn_return_types: Default::default(),
            route_props: Vec::new(),
            shared_vars: Vec::new(),
            effect_decls: vec![
                [
                    ("lambda".to_string(), "[]() { run_once(); }".to_string()),
                    ("deps".to_string(), "[]".to_string()),
                ]
                .into_iter()
                .collect(),
                [
                    ("lambda".to_string(), "[]() { track(); }".to_string()),
                    ("deps".to_string(), "[count]".to_string()),
                ]
                .into_iter()
                .collect(),
                [
                    ("lambda".to_string(), "[]() { always(); }".to_string()),
                    ("deps".to_string(), String::new()),
                ]
                .into_iter()
                .collect(),
            ],
            channel_subs: Vec::new(),
            event_decls: Vec::new(),
            mid_assignments: Vec::new(),
            module_bindings: Vec::new(),
            cpp_imports: Vec::new(),
            keyframes: std::collections::HashMap::new(),
            mutable_locals: Vec::new(),
            body_effects: Vec::new(),
        }
    }

    fn shared_window() -> IRWindow {
        use std::collections::HashMap;
        let mut sv = HashMap::new();
        sv.insert("key".to_string(), "cart.count".to_string());
        sv.insert("accessor".to_string(), "shared_cart_count".to_string());
        sv.insert("type".to_string(), "int".to_string());
        sv.insert("init".to_string(), "0".to_string());
        sv.insert("getter".to_string(), "count".to_string());
        sv.insert("setter".to_string(), "setCount".to_string());
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            nodes: vec![IRNode {
                node_id: "node_0001".to_string(),
                node_type: "__expr__".to_string(),
                reactive_text: "count".to_string(),
                ..Default::default()
            }],
            shared_vars: vec![sv],
            channel_subs: Vec::new(),
            ..Default::default()
        }
    }

    fn namespaced_shared_window() -> IRWindow {
        let mut window = shared_window();
        window.shared_vars[0].insert("ns".to_string(), "cart_12345678".to_string());
        window
    }

    #[test]
    fn shared_store_emits_accessor_and_maps_reads() {
        let windows = vec![shared_window()];
        let dir = std::env::temp_dir().join(format!("morph_shared_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        let api = std::fs::read_to_string(dir.join("morph_api.h")).unwrap();
        assert!(app.contains("#include \"morph_api.h\""), "api header included: {app}");
        assert!(
            api.contains("inline morph::Signal<int>& shared_cart_count()"),
            "accessor emitted in header: {api}"
        );
        assert!(api.contains("inline int count()"), "getter wrapper: {api}");
        assert!(api.contains("inline void setCount(int v)"), "setter wrapper: {api}");
        assert!(app.contains("shared_cart_count().get()"), "reactive read mapped: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn route_ns_names_sanitize() {
        assert_eq!(route_ns_name("/auth/login"), "auth_login");
        assert_eq!(route_ns_name("/settings"), "settings");
        assert_eq!(route_ns_name("/"), "root");
        assert_eq!(route_ns_name("/a-b/(group)"), "a_b_group");
    }

    #[test]
    fn route_ctx_helper_templates_stateful_helper() {
        let entry = "morph::Result<JsValue> inst0_checkIp()\n{\n    if (r.ok()) {\n        ctx->inst0_ip.set(r.text());\n    }\n}";
        let (name, body) = route_ctx_helper(entry).expect("template");
        assert_eq!(name, "inst0_checkIp");
        assert!(body.starts_with("template <typename __MorphCtx>\n"), "{body}");
        assert!(body.contains("inst0_checkIp(std::shared_ptr<__MorphCtx> ctx)"), "{body}");
        assert!(body.contains("ctx->inst0_ip.set"), "{body}");
    }

    #[test]
    fn route_ctx_helper_keeps_existing_params() {
        let entry =
            "void inst1_refresh(int tries)\n{\n    if (tries > 0) { ctx->x.set(tries); }\n}";
        let (_, body) = route_ctx_helper(entry).expect("template");
        assert!(body.contains("(std::shared_ptr<__MorphCtx> ctx, int tries)"), "{body}");
    }

    #[test]
    fn route_ctx_helper_rejects_non_functions() {
        assert!(route_ctx_helper("int plain = 1;").is_none());
        assert!(route_ctx_helper("auto cb = [](int x) { return x; };").is_none());
        assert!(route_ctx_helper("class Thing {\n void m() { ctx->x.set(1); }\n};").is_none());
    }

    #[test]
    fn route_ctx_helper_templates_ctx_free_helper_for_transitive_calls() {
        // The caller requests a template when a ctx-free helper calls one
        // that needs the mount context, so it must accept plain functions
        // even without a direct `ctx->` reference.
        let (_, body) = route_ctx_helper("void pure() {\n log(\"hi\");\n}").expect("template");
        assert!(body.contains("pure(std::shared_ptr<__MorphCtx> ctx)"), "{body}");
    }

    #[test]
    fn rewrite_helper_calls_passes_ctx() {
        let names = vec!["inst0_checkIp".to_string()];
        assert_eq!(rewrite_helper_calls("inst0_checkIp();", &names), "inst0_checkIp(ctx);");
        assert_eq!(
            rewrite_helper_calls("x = inst0_checkIp(a, b);", &names),
            "x = inst0_checkIp(ctx, a, b);"
        );
        assert_eq!(rewrite_helper_calls("ns::inst0_checkIp();", &names), "ns::inst0_checkIp(ctx);");
        assert_eq!(rewrite_helper_calls("inst0_checkIp(ctx);", &names), "inst0_checkIp(ctx);");
        assert_eq!(rewrite_helper_calls("obj.inst0_checkIp();", &names), "obj.inst0_checkIp();");
        assert_eq!(
            rewrite_helper_calls("log(\"inst0_checkIp()\");", &names),
            "log(\"inst0_checkIp()\");"
        );
        assert_eq!(
            rewrite_helper_calls("// inst0_checkIp()\ninst0_checkIp();", &names),
            "// inst0_checkIp()\ninst0_checkIp(ctx);"
        );
        assert_eq!(rewrite_helper_calls("otherIp();", &names), "otherIp();");
    }

    #[test]
    fn rewrite_helper_calls_rewrites_const_in_effect() {
        let names = vec!["remainingPercent".to_string()];
        assert_eq!(
            rewrite_helper_calls(
                "morph::create_effect([node_0011, ctx, __wid, win]() {\n    node_0011->setText(morph::str(remainingPercent()));\n});",
                &names
            ),
            "morph::create_effect([node_0011, ctx, __wid, win]() {\n    node_0011->setText(morph::str(remainingPercent(ctx)));\n});"
        );
    }

    #[test]
    fn captures_retarget_without_touching_strings() {
        assert_eq!(retarget_captures("[](int x) { f(); }"), "[&, ctx, __wid, win](int x) { f(); }");
        assert_eq!(retarget_captures("[&]() { g(); }"), "[&, ctx, __wid, win]() { g(); }");
        assert_eq!(
            retarget_captures("[node_1]() { h(node_1); }"),
            "[node_1, ctx, __wid, win]() { h(node_1); }"
        );
        assert_eq!(retarget_captures("[=]() { k(); }"), "[=]() { k(); }");
        assert_eq!(retarget_captures("[ctx] { t(); }"), "[ctx] { t(); }");
        assert_eq!(
            retarget_captures("node->style.padding[0] = 8.0f;"),
            "node->style.padding[0] = 8.0f;"
        );
        assert_eq!(
            retarget_captures("auto f = [](int x) { return x; };"),
            "auto f = [&, ctx, __wid, win](int x) { return x; };"
        );
        assert_eq!(
            retarget_captures("TextNode* t = new TextNode(\"[]\");"),
            "TextNode* t = new TextNode(\"[]\");"
        );
    }

    #[test]
    fn nested_window_placeholders_resolve_inside_title_writes() {
        let routes = vec![RouteEntry {
            id: "/settings".to_string(),
            rid: 1,
            file: std::path::PathBuf::from("/src/settings/route.mx"),
            const_name: "kSettings".to_string(),
            title: None,
            width: None,
            height: None,
            parent: String::new(),
            modal: false,
            role: String::new(),
            has_default_export: true,
        }];
        let fresh = resolve_window_placeholders(
            "__morph_win_set_title(__morph_new_window(\"/settings\", JsObject{{\"width\", 400}}), \"fresh\")",
            &routes,
        )
        .unwrap();
        assert!(
            fresh.contains("WindowManager::get().setTitle(__morph_create_window(::app::routes::kSettings, JsObject{{\"width\", 400}}), \"fresh\")"),
            "{fresh}"
        );
        assert!(!fresh.contains("__morph_new_window"), "{fresh}");

        let alias = resolve_window_placeholders(
            "__morph_win_set_title(__morph_use_window(\"main\"), \"hi\")",
            &routes,
        )
        .unwrap();
        assert!(
            alias.contains(
                "WindowManager::get().setTitle(WindowManager::get().widForAlias(\"main\"), \"hi\")"
            ),
            "{alias}"
        );
    }

    #[test]
    fn routes_header_interns_rids_and_empty_manifest() {
        let routes = vec![
            RouteEntry {
                id: "/auth/login".to_string(),
                rid: 0,
                file: std::path::PathBuf::from("/src/auth/login/route.mx"),
                const_name: "kAuthLogin".to_string(),
                title: Some("Login".to_string()),
                width: Some(400),
                height: Some(320),
                parent: String::new(),
                modal: false,
                role: String::new(),
                has_default_export: true,
            },
            RouteEntry {
                id: "/settings".to_string(),
                rid: 1,
                file: std::path::PathBuf::from("/src/settings/route.mx"),
                const_name: "kSettings".to_string(),
                title: None,
                width: None,
                height: None,
                parent: String::new(),
                modal: false,
                role: String::new(),
                has_default_export: true,
            },
        ];
        let header = generate_morph_routes_header(&routes, &[]);
        assert!(header.contains("namespace app::routes {"), "routes ns: {header}");
        assert!(
            header.contains("inline constexpr int kAuthLogin = 0; // /auth/login"),
            "rid const: {header}"
        );
        assert!(header.contains("inline constexpr int kSettings = 1;"), "rid 1: {header}");
        assert!(header.contains("inline constexpr int kRouteCount = 2;"), "count: {header}");

        let empty = generate_morph_routes_header(&[], &[]);
        assert!(empty.contains("inline constexpr int kRouteCount = 0;"), "empty: {empty}");
        assert!(!empty.contains("kAuthLogin"), "no consts: {empty}");

        let mounted = generate_morph_routes_header(
            &routes,
            &[("auth_login", "kAuthLogin"), ("settings", "kSettings")],
        );
        assert!(
            mounted.contains("std::shared_ptr<Context> mount_kAuthLogin(MorphWindow* win, WID wid, const JsObject& props);"),
            "mount decl: {mounted}"
        );
        assert!(mounted.contains("void unmount_kSettings(WID wid);"), "unmount decl: {mounted}");
    }

    #[test]
    fn route_mid_dispatch_uses_context_reference() {
        // Route state lives on `Context`, but body signatures hold a
        // shared_ptr (`ctx->member`). Mid dispatch takes `Context&`, so a
        // raw copy of the signal expression emitted `ctx->` on a reference
        // and failed to compile in any fixture with a stateful instance.
        let mut win = IRWindow::default();
        let mut a = std::collections::HashMap::new();
        a.insert("ns".to_string(), "counter".to_string());
        a.insert("signal".to_string(), "ctx->inst0_count".to_string());
        a.insert("getter".to_string(), "count".to_string());
        a.insert("setter".to_string(), "setCount".to_string());
        a.insert("init".to_string(), "0".to_string());
        a.insert("index".to_string(), "0".to_string());
        win.mid_assignments.push(a);
        let routes_ir = vec![(
            RouteEntry {
                id: "/a".to_string(),
                rid: 0,
                file: std::path::PathBuf::from("/src/a/route.mx"),
                const_name: "kA".to_string(),
                title: None,
                width: None,
                height: None,
                parent: String::new(),
                modal: false,
                role: String::new(),
                has_default_export: true,
            },
            win,
        )];
        let mounts = generate_route_mounts(&routes_ir, &std::collections::HashSet::new(), &[]);
        assert!(
            mounts.contains("void setCount(Context& ctx, uint32_t mid, int v)"),
            "mid setter signature: {mounts}"
        );
        assert!(
            mounts.contains("case 0: ctx.inst0_count.set(v); break;"),
            "mid setter uses reference: {mounts}"
        );
        assert!(
            !mounts.contains("ctx->inst0_count"),
            "no pointer syntax in mid dispatch: {mounts}"
        );
    }

    #[test]
    fn window_helpers_bake_page_cache_and_mount_props() {
        let routes_ir = vec![(
            RouteEntry {
                id: "/a".to_string(),
                rid: 0,
                file: std::path::PathBuf::from("/src/a/route.mx"),
                const_name: "kA".to_string(),
                title: None,
                width: None,
                height: None,
                parent: String::new(),
                modal: false,
                role: String::new(),
                has_default_export: true,
            },
            IRWindow::default(),
        )];
        let off =
            generate_window_helpers(&routes_ir, "App", 800, 600, 0, (String::new(), false, 0))
                .unwrap();
        assert!(off.contains("constexpr int kMorphPageCache = 0;"), "cap: {off}");
        assert!(off.contains("wm.clearMount(wid);"), "destroy path: {off}");
        assert!(off.contains("wm.setWindowParent(wid, parent);"), "ownership: {off}");
        let mounts = generate_route_mounts(&routes_ir, &std::collections::HashSet::new(), &[]);
        assert!(
            mounts.contains("MountHandle{0, ctx, __teardown_kA, props}"),
            "props held: {mounts}"
        );
        let on = generate_window_helpers(&routes_ir, "App", 800, 600, 2, (String::new(), false, 0))
            .unwrap();
        assert!(on.contains("constexpr int kMorphPageCache = 2;"), "cap: {on}");
        assert!(on.contains("wm.cacheCurrentPage(wid, kMorphPageCache);"), "detach: {on}");
        assert!(on.contains("wm.restorePage(wid, rid, props)"), "restore: {on}");
        let owned =
            generate_window_helpers(&routes_ir, "App", 800, 600, 0, ("main".to_string(), true, 2))
                .unwrap();
        assert!(owned.contains("widForAlias(\"main\")"), "app parent: {owned}");
        assert!(owned.contains("bool modal = true;"), "app modal: {owned}");
        assert!(owned.contains("int role = 2;"), "app role: {owned}");
        assert!(owned.contains("if (modal) wm.centerOnParent(wid);"), "center: {owned}");
        let empty =
            generate_window_helpers(&[], "App", 800, 600, 2, (String::new(), false, 0)).unwrap();
        assert!(empty.is_empty(), "no routes: {empty}");
    }

    #[test]
    fn entry_window_local_is_released_after_setup() {
        // The registry owns entry windows: a lingering setup-only
        // shared_ptr would keep an X-closed entry window on screen
        // (destroyLocked erases the registry entry, but the X window
        // dies only when the last owner releases).
        let windows = vec![IRWindow {
            window_id: "main".to_string(),
            title: "T".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            ..Default::default()
        }];
        let dir = std::env::temp_dir().join(format!("morph_win_reset_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        assert!(app.contains("win_main.reset();"), "release: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_namespace_wraps_accessor_and_maps_qualified_reads() {
        let windows = vec![namespaced_shared_window()];
        let dir = std::env::temp_dir().join(format!("morph_shared_ns_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        let api = std::fs::read_to_string(dir.join("morph_api.h")).unwrap();
        assert!(api.contains("namespace app {"), "module namespace: {api}");
        assert!(api.contains("namespace cart_12345678 {"), "store namespace: {api}");
        assert!(
            app.contains("::app::cart_12345678::shared_cart_count().get()"),
            "qualified read: {app}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn event_window() -> IRWindow {
        use std::collections::HashMap;
        let mut ev = HashMap::new();
        ev.insert("key".to_string(), "/proj/src/Store.mx::resetEvent".to_string());
        ev.insert("ns".to_string(), "store_abc123".to_string());
        ev.insert("accessor".to_string(), "evt_resetEvent".to_string());
        ev.insert("event".to_string(), "resetEvent".to_string());
        ev.insert("channel".to_string(), "evt:/proj/src/Store.mx::resetEvent".to_string());
        ev.insert("module".to_string(), "/proj/src/Store.mx".to_string());
        let mut sub = HashMap::new();
        sub.insert("channel".to_string(), "evt:/proj/src/Store.mx::resetEvent".to_string());
        sub.insert(
            "body".to_string(),
            "[](const JsValue& __ch_0) { __st_inst0_count.set(0); }".to_string(),
        );
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            premain_functions: vec![
                "morph::channel(\"evt:/proj/src/Store.mx::resetEvent\").emit(JsObject{});"
                    .to_string(),
            ],
            event_decls: vec![ev],
            channel_subs: vec![sub],
            ..Default::default()
        }
    }

    #[test]
    fn static_event_channels_replace_string_registry() {
        let windows = vec![event_window()];
        let dir = std::env::temp_dir().join(format!("morph_evt_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        let api = std::fs::read_to_string(dir.join("morph_api.h")).unwrap();
        assert!(!app.contains("morph::channel(\"evt:"), "no string lookup in app.cpp: {app}");
        assert!(
            app.contains("::app::store_abc123::evt_resetEvent().emit(JsObject{});"),
            "emit lowered: {app}"
        );
        assert!(
            app.contains("::app::store_abc123::evt_resetEvent().on([](const JsValue& __ch_0)"),
            "subscribe lowered: {app}"
        );
        assert!(
            api.contains("inline morph::Channel& evt_resetEvent()"),
            "channel static in header: {api}"
        );
        assert!(api.contains("inline void emit_resetEvent("), "emit wrapper: {api}");
        assert!(api.contains("inline void notify_resetEvent()"), "notify wrapper: {api}");
        assert!(api.contains("// resetEvent (/proj/src/Store.mx)"), "mapping comment: {api}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mid_window() -> IRWindow {
        use std::collections::HashMap;
        let mut sv = HashMap::new();
        sv.insert("getter".to_string(), "inst1_count".to_string());
        sv.insert("setter".to_string(), "inst1_setCount".to_string());
        sv.insert("init".to_string(), "0".to_string());
        sv.insert("instance".to_string(), "1".to_string());
        let mut a = HashMap::new();
        a.insert("key".to_string(), "/proj/Counter.mx::Counter::hero".to_string());
        a.insert("ns".to_string(), "counter".to_string());
        a.insert("comp".to_string(), "Counter".to_string());
        a.insert("mid".to_string(), "hero".to_string());
        a.insert("const".to_string(), "MID_HERO".to_string());
        a.insert("index".to_string(), "0".to_string());
        a.insert("signal".to_string(), "__st_inst1_count".to_string());
        a.insert("getter".to_string(), "count".to_string());
        a.insert("setter".to_string(), "setCount".to_string());
        a.insert("init".to_string(), "0".to_string());
        a.insert("module".to_string(), "/proj/Counter.mx".to_string());
        a.insert("loc".to_string(), "5:7".to_string());
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            state_vars: vec![sv],
            mid_assignments: vec![a],
            ..Default::default()
        }
    }

    #[test]
    fn mid_constants_decls_defs_and_self_test() {
        let windows = vec![mid_window()];
        let dir = std::env::temp_dir().join(format!("morph_mid_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).with_self_test(true).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        let api = std::fs::read_to_string(dir.join("morph_api.h")).unwrap();
        assert!(api.contains("constexpr uint32_t MID_HERO = 0;"), "const: {api}");
        assert!(api.contains("// <Counter mid=\"hero\"> (/proj/Counter.mx:5:7)"), "comment: {api}");
        assert!(api.contains("void setCount(uint32_t mid, int v);"), "decl: {api}");
        assert!(api.contains("int count(uint32_t mid);"), "decl: {api}");
        assert!(app.contains("case 0: __st_inst1_count.set(v); break;"), "def: {app}");
        assert!(app.contains("case 0: return __st_inst1_count.get();"), "def: {app}");
        assert!(app.contains("--morph-self-test"), "flag: {app}");
        assert!(
            app.contains("app::counter::setCount(app::counter::MID_HERO, 7);"),
            "self-test: {app}"
        );
        assert!(app.contains("[morph-self-test]"), "summary: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lean_default_omits_self_test_and_reactive_calls() {
        // Lean-binary promise: a static window emits no test body and no
        // reactive pump calls (opt back in with with_self_test(true)).
        let windows = vec![IRWindow {
            window_id: "main".to_string(),
            title: "T".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            ..Default::default()
        }];
        let dir = std::env::temp_dir().join(format!("morph_lean_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        assert!(!app.contains("checks, %d failures"), "no test body: {app}");
        assert!(!app.contains("run_pending_effects"), "no effect pump: {app}");
        assert!(!app.contains("process_tasks"), "no task pump: {app}");
        assert!(!app.contains("core/color.h"), "no color parser: {app}");
        assert!(!app.contains("reactivity/channel.h"), "no channel include: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn bindings_window() -> IRWindow {
        use std::collections::HashMap;
        let mut fb = HashMap::new();
        fb.insert("key".to_string(), "/proj/u.ts::loadData".to_string());
        fb.insert("kind".to_string(), "function".to_string());
        fb.insert("ns".to_string(), "u".to_string());
        fb.insert("name".to_string(), "loadData".to_string());
        fb.insert("module".to_string(), "/proj/u.ts".to_string());
        let mut vb = HashMap::new();
        vb.insert("key".to_string(), "/proj/u.ts::token".to_string());
        vb.insert("kind".to_string(), "var".to_string());
        vb.insert("ns".to_string(), "u".to_string());
        vb.insert("name".to_string(), "token".to_string());
        vb.insert("module".to_string(), "/proj/u.ts".to_string());
        let mut cb = HashMap::new();
        cb.insert("key".to_string(), "/proj/u.ts::User".to_string());
        cb.insert("kind".to_string(), "class".to_string());
        cb.insert("ns".to_string(), "u".to_string());
        cb.insert("name".to_string(), "User".to_string());
        cb.insert("module".to_string(), "/proj/u.ts".to_string());
        let mut ab = HashMap::new();
        ab.insert("key".to_string(), "/proj/n.ts::loadData".to_string());
        ab.insert("kind".to_string(), "alias".to_string());
        ab.insert("ns".to_string(), "n".to_string());
        ab.insert("name".to_string(), "loadData".to_string());
        ab.insert("target_ns".to_string(), "u".to_string());
        ab.insert("target_name".to_string(), "loadData".to_string());
        ab.insert("module".to_string(), "/proj/n.ts".to_string());
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            premain_functions: vec![
                "namespace app {\nnamespace u {\nint loadData()\n{\nreturn 1;\n}\n}\n}".to_string(),
                "namespace app {\nnamespace u {\nstd::string token = \"abc\";\n}\n}".to_string(),
                "namespace app {\nnamespace u {\nclass User {\npublic:\nint x;\n};\n}\n}"
                    .to_string(),
            ],
            module_bindings: vec![fb, vb, cb, ab],
            ..Default::default()
        }
    }

    fn list_window() -> IRWindow {
        use morph_ir::IRNode;
        let tmpl = IRNode {
            node_id: "node_0002".to_string(),
            node_type: "__text__".to_string(),
            reactive_text: "item.name".to_string(),
            ..Default::default()
        };
        let list = IRNode {
            node_id: "node_0001".to_string(),
            node_type: "__list__".to_string(),
            list_expr: "items".to_string(),
            list_key_expr: "item.id".to_string(),
            item_template: Some(Box::new(tmpl)),
            list_item_param: "item".to_string(),
            list_index_param: String::new(),
            ..Default::default()
        };
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: "flash".to_string(),
            nodes: vec![list],
            ..Default::default()
        }
    }

    #[test]
    fn list_factory_binds_item_param_and_captures() {
        let windows = vec![list_window()];
        let dir = std::env::temp_dir().join(format!("morph_list_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        // Item member access lowers to subscripting on the factory binding.
        assert!(app.contains("__it[\"name\"]"), "item lowers: {app}");
        assert!(!app.contains("item.name"), "no raw item: {app}");
        // Effects referencing the binding capture it; the factory declares it.
        assert!(app.contains("&__it"), "capture: {app}");
        assert!(app.contains("JsValue& __it = __b.item;"), "binding decl: {app}");
        // Key expression uses the same binding.
        assert!(app.contains("__it[\"id\"]"), "key lowers: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn class_expression_var_binding_moves_to_header() {
        let mut binding = std::collections::HashMap::new();
        binding.insert("kind".to_string(), "var".to_string());
        binding.insert("ns".to_string(), "u".to_string());
        binding.insert("name".to_string(), "Pair".to_string());
        let entry = "namespace app {\nnamespace u {\nclass Pair {\npublic:\nint left;\n};\n}\n}";
        let moved = move_class_entry(entry, &[binding]).expect("class expression var moves");
        assert_eq!(moved.0, "u");
        assert!(moved.1.contains("class Pair"), "{}", moved.1);
    }

    #[test]
    fn extern_var_decl_picks_one_declaration_from_bundled_prelude() {
        let inner = "JsLateValue n{};\nint32_t total{};\n";
        assert_eq!(extern_var_decl(inner, "n").as_deref(), Some("extern JsLateValue n;"));
        assert_eq!(extern_var_decl(inner, "total").as_deref(), Some("extern int32_t total;"));
        // Function bodies are not declarations: a name used inside one
        // must not leak into the header.
        let init = "static bool done = false;\nvoid init()\n{\n    n = 1;\n}";
        assert_eq!(extern_var_decl(init, "n"), None);
    }

    #[test]
    fn module_bindings_emit_decls_aliases_and_move_classes() {
        let windows = vec![bindings_window()];
        let dir = std::env::temp_dir().join(format!("morph_bindings_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        let api = std::fs::read_to_string(dir.join("morph_api.h")).unwrap();
        // Function declaration + mapping comment.
        assert!(api.contains("int loadData();"), "func decl: {api}");
        assert!(api.contains("// loadData (/proj/u.ts)"), "comment: {api}");
        // Var extern, definition stays in premain.
        assert!(api.contains("extern std::string token;"), "var extern: {api}");
        assert!(app.contains("std::string token = \"abc\";"), "var defn stays: {app}");
        // Class moved whole to the header, gone from premain.
        assert!(api.contains("class User {"), "class moved: {api}");
        assert!(!app.contains("class User {"), "class left premain: {app}");
        // Same-name re-export alias via using.
        assert!(api.contains("using ::app::u::loadData;"), "alias: {api}");
        // Aliases come after class definitions (using needs the target).
        let class_pos = api.find("class User {").expect("class in header");
        let alias_pos = api.find("using ::app::u::loadData;").expect("alias in header");
        assert!(class_pos < alias_pos, "classes before aliases");
        // Function definition itself stays namespaced in app.cpp.
        assert!(app.contains("int loadData()"), "func defn stays: {app}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn dev_window() -> IRWindow {
        use std::collections::HashMap;
        let mut w = mid_window();
        let mut sv = HashMap::new();
        sv.insert("key".to_string(), "cart.count".to_string());
        sv.insert("accessor".to_string(), "shared_cart_count".to_string());
        sv.insert("type".to_string(), "int".to_string());
        sv.insert("init".to_string(), "0".to_string());
        sv.insert("getter".to_string(), "count".to_string());
        sv.insert("setter".to_string(), "setCount".to_string());
        sv.insert("ns".to_string(), "cartstore".to_string());
        w.shared_vars.push(sv);
        let mut ev = HashMap::new();
        ev.insert("key".to_string(), "/proj/CartStore.mx::cartChanged".to_string());
        ev.insert("accessor".to_string(), "evt_cartChanged".to_string());
        ev.insert("event".to_string(), "cartChanged".to_string());
        ev.insert("channel".to_string(), "evt:/proj/CartStore.mx::cartChanged".to_string());
        ev.insert("ns".to_string(), "cartstore".to_string());
        ev.insert("module".to_string(), "/proj/CartStore.mx".to_string());
        w.event_decls.push(ev);
        let mut fb = HashMap::new();
        fb.insert("key".to_string(), "/proj/u.ts::loadData".to_string());
        fb.insert("kind".to_string(), "function".to_string());
        fb.insert("ns".to_string(), "u".to_string());
        fb.insert("name".to_string(), "loadData".to_string());
        fb.insert("module".to_string(), "/proj/u.ts".to_string());
        w.module_bindings.push(fb);
        w.premain_functions.push(
            "namespace app {\nnamespace u {\nint loadData()\n{\nreturn 1;\n}\n}\n}".to_string(),
        );
        let mut ab = HashMap::new();
        ab.insert("key".to_string(), "/proj/n.ts::loadData".to_string());
        ab.insert("kind".to_string(), "alias".to_string());
        ab.insert("ns".to_string(), "n".to_string());
        ab.insert("name".to_string(), "loadData".to_string());
        ab.insert("target_ns".to_string(), "u".to_string());
        ab.insert("target_name".to_string(), "loadData".to_string());
        ab.insert("module".to_string(), "/proj/n.ts".to_string());
        w.module_bindings.push(ab);
        w
    }

    #[test]
    fn dev_header_binds_wrappers_to_dev_tu() {
        let windows = vec![dev_window()];
        let premain: Vec<String> =
            windows.iter().flat_map(|w| w.premain_functions.clone()).collect();
        let api = generate_morph_api_header_dev(&windows, &premain);
        // Shared wrappers call the TU accessor; no signal defined here.
        assert!(
            api.contains("static morph::Signal<int>& shared_cart_count();"),
            "accessor fwd-decl: {api}"
        );
        assert!(
            api.contains(
                "inline int count() { return ::app::cartstore::shared_cart_count().get(); }"
            ),
            "shared read: {api}"
        );
        assert!(
            api.contains(
                "inline void setCount(int v) { ::app::cartstore::shared_cart_count().set(v); }"
            ),
            "shared write: {api}"
        );
        assert!(!api.contains("static morph::Signal<int> s("), "no defns: {api}");
        // Events route through the string-registry channel id.
        assert!(
            api.contains(
                "inline morph::Channel& evt_cartChanged() { return morph::channel(\"evt:/proj/CartStore.mx::cartChanged\"); }"
            ),
            "channel fn: {api}"
        );
        assert!(!api.contains("static morph::Channel c;"), "no static channel: {api}");
        assert!(
            api.contains(
                "inline void emit_cartChanged(const JsValue& payload) { evt_cartChanged().emit(payload); }"
            ),
            "emit: {api}"
        );
        // Mid constants + declarations (definitions live in the dev TU).
        assert!(api.contains("constexpr uint32_t MID_HERO = 0;"), "mid const: {api}");
        assert!(api.contains("void setCount(uint32_t mid, int v);"), "mid decl: {api}");
        // Function declaration for native callers.
        assert!(api.contains("int loadData();"), "func decl: {api}");
        // Same-name re-export alias (target defined in the dev TU above).
        assert!(api.contains("using ::app::u::loadData;"), "alias: {api}");
    }

    #[test]
    fn effect_decls_emit_run_once_and_subscribed_forms() {
        let windows = vec![test_window()];
        let dir = std::env::temp_dir().join(format!("morph_fx_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CppEmitter::new(&windows).emit(&dir).unwrap();
        let app = std::fs::read_to_string(dir.join("app.cpp")).unwrap();
        assert!(app.contains("auto helper()"), "premain spliced");
        assert!(app.contains("// morphEffect (run once)"), "run-once block");
        assert!(app.contains("auto __ef_fn = []() { run_once(); };"), "run-once call");
        assert!(app.contains("morph::create_effect([]() { track(); });"), "deps subscribe");
        assert!(app.contains("morph::create_effect([]() { always(); });"), "no-deps subscribe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
