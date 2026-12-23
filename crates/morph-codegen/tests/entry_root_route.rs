//! Entry-root route emission: the synthesized `/` route reuses the entry
//! file, so its context-free module definitions must not collide with the
//! entry window's own premain. State-bound reactive consts keep a no-arg
//! function in the entry window and a context-taking overload in the mount.

use std::collections::HashMap;
use std::path::PathBuf;

fn emit_project(name: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/runtime/conformance")
        .join(name);
    let entry = root.join("src/App.mx");
    let graph = morph_parser::resolve_graph(&entry, &root).expect("resolve graph");
    let css_rules: Vec<(String, morph_parser::CssRule)> = Vec::new();
    let css_keyframes: HashMap<String, Vec<morph_parser::CssKeyframe>> = HashMap::new();
    let windows = morph_ir::IRBuilder::new()
        .build_with_graph(&graph, &css_rules, &css_keyframes)
        .expect("build entry IR");

    let mut routes = morph_parser::routes::scan_routes(root.join("src").as_path());
    assert!(
        morph_parser::routes::ensure_entry_root(&mut routes, &entry),
        "{name}: entry root route missing"
    );
    let route = routes.iter().find(|r| r.id == "/").expect("root route");
    let route_win = morph_ir::IRBuilder::new()
        .build_route(&graph, route, &css_rules, &css_keyframes)
        .expect("build root route IR");
    let routes_ir = vec![morph_codegen::cpp::RouteMountIR {
        route: route.clone(),
        page: route_win,
        layouts: Vec::new(),
    }];

    let out = std::env::temp_dir().join(format!("morph_entry_root_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    morph_codegen::CppEmitter::new(&windows)
        .with_routes(&routes)
        .with_routes_ir(&routes_ir)
        .with_entry_root_route(true)
        .emit(&out)
        .expect("emit C++");
    let app = std::fs::read_to_string(out.join(morph_codegen::cpp::paths::APP_CPP))
        .expect("read generated app.cpp");
    let _ = std::fs::remove_dir_all(&out);
    app
}

#[test]
fn entry_root_route_does_not_redefine_entry_helpers() {
    let app = emit_project("pass-js-6a");
    assert_eq!(app.matches("void run()").count(), 1, "duplicate run():\n{app}");
    assert!(app.contains("void save()"), "entry save() missing");
    assert!(app.contains("void save(std::shared_ptr<__MorphCtx> ctx)"), "route save(ctx) missing");
}

#[test]
fn entry_root_route_overloads_state_bound_consts() {
    let app = emit_project("pass-js-types");
    assert!(app.contains("auto plain()"), "entry const function missing:\n{app}");
    assert!(
        app.contains("auto plain(std::shared_ptr<__MorphCtx> ctx)"),
        "route const overload missing:\n{app}"
    );
    assert!(app.contains("plain(ctx)"), "route const call missing");
}
