//! End-to-end JSX spread pipeline over
//! `tests/runtime/conformance/pass-jsx-spread`: resolve the graph, lint,
//! build IR, and emit C++ without invoking the C++ compiler.
//!
//! Pins the two halves of Part 6F: statically known spreads become
//! explicit props, and module `const` prop bindings round-trip through
//! component text without double namespace qualification.

use std::collections::HashMap;
use std::path::PathBuf;

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/runtime/conformance/pass-jsx-spread")
}

#[test]
fn jsx_spread_project_builds_ir_and_emits_member_reads() {
    // See component_project.rs: libtest's small default thread stack
    // overflows in the parser/IR/codegen recursion over this fixture.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(run_jsx_spread_project)
        .expect("spawn jsx_spread_project thread")
        .join()
        .expect("jsx_spread_project thread panicked");
}

fn run_jsx_spread_project() {
    let root = project_root();
    let entry = root.join("src/App.mx");
    assert!(entry.is_file(), "missing {}", entry.display());

    let graph = morph_parser::resolve_graph(&entry, &root).expect("resolve jsx-spread graph");
    let lints = morph_parser::linter::lint_graph(&graph);
    assert!(lints.is_empty(), "{lints:?}");

    let css_rules: Vec<(String, morph_parser::CssRule)> = Vec::new();
    let css_keyframes: HashMap<String, Vec<morph_parser::CssKeyframe>> = HashMap::new();
    let windows = morph_ir::IRBuilder::new()
        .build_with_graph(&graph, &css_rules, &css_keyframes)
        .expect("build jsx-spread IR");
    assert_eq!(windows.len(), 1);

    let out_dir = std::env::temp_dir().join(format!("morph_jsx_spread_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    morph_codegen::CppEmitter::new(&windows).emit(&out_dir).expect("emit jsx-spread C++");
    let app_cpp = std::fs::read_to_string(out_dir.join(morph_codegen::cpp::paths::APP_CPP))
        .expect("read src/app.cpp");

    // Module const spreads read through namespace-qualified members.
    assert!(
        app_cpp.contains(r#"::app::app::defaults["title"]"#),
        "missing module spread read: {app_cpp}"
    );
    // The binding must be qualified exactly once (the prop text is
    // translated again when the component body is emitted).
    assert!(!app_cpp.contains("::::"), "double-qualified prop binding in src/app.cpp");
    // Component-local const spreads stay local and state-backed reads keep
    // their signal getter.
    assert!(app_cpp.contains(r#"local()["title"]"#), "missing local spread read: {app_cpp}");
    assert!(app_cpp.contains("__st_label"), "missing state signal: {app_cpp}");
    // Inline object spreads keep literal values.
    assert!(app_cpp.contains(r#"("inline")"#), "missing inline spread value: {app_cpp}");
    // Optional spread keys forward too.
    assert!(
        app_cpp.contains(r#"::app::app::extra["subtitle"]"#),
        "missing optional spread value: {app_cpp}"
    );
    // Later explicit attributes override earlier spread keys.
    assert!(app_cpp.contains("morph::str((9))"), "missing override value: {app_cpp}");
    // Forwarding `{...props}` reaches each child with no dropped props.
    assert_eq!(app_cpp.matches(r#"::app::app::defaults["count"]"#).count(), 3, "{app_cpp}");

    let _ = std::fs::remove_dir_all(&out_dir);
}
