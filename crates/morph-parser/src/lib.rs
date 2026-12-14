use anyhow::{bail, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub(crate) mod ast_types;
pub mod css_lint;
mod css_parser;
pub mod css_registry;
pub mod enums;
pub(crate) mod js_walker;
pub mod linter;
pub mod regexp;
pub mod resolve;
pub mod routes;

pub use ast_types::*;
pub use enums::{EnumError, EnumMember, EnumValue, MxEnum};
pub use linter::{check as lint_check, docs_url, lint};
pub use resolve::{
    module_ns_path, module_ns_path_from_base, module_ns_segments, module_ns_segments_from_base,
    resolve_graph, resolve_import_path, ModuleGraph, ResolvedModule,
};

/// Resolve a module's component export by name.
///
/// `"default"` is the default-export component, a plain name matches a
/// component directly, and `export { Card as Button }` aliases map through
/// `named_exports`. Single source of truth for import/use-site resolution
/// in the IR builder and the linter.
pub fn exported_component<'a>(source: &'a MxSource, exported: &str) -> Option<&'a MxComponent> {
    if exported == "default" {
        return source.components.iter().find(|c| c.is_default);
    }
    if let Some(c) = source.components.iter().find(|c| c.name == exported && c.exported) {
        return Some(c);
    }
    let original = source.named_exports.iter().find(|(_, e)| e == exported).map(|(l, _)| l)?;
    source.components.iter().find(|c| c.name == *original && c.exported)
}

/// Resolve an enum export by name, including `export { Color as Shade }`
/// aliases and an enum named behind `export default Color`.
pub fn exported_enum<'a>(source: &'a MxSource, exported: &str) -> Option<&'a MxEnum> {
    if exported == "default" {
        let local = source.default_export.as_deref()?;
        return source.enum_declarations.iter().find(|e| e.name == local);
    }
    let alias = source.named_exports.iter().find(|(_, e)| e == exported);
    let local = alias.map_or(exported, |(l, _)| l.as_str());
    if alias.is_none() && !source.enum_declarations.iter().any(|e| e.name == local && e.exported) {
        return None;
    }
    source.enum_declarations.iter().find(|e| e.name == local)
}

/// Resolve an enum export through re-export chains (barrel modules), like
/// [`resolve_component_export`].
pub fn resolve_enum_export(graph: &ModuleGraph, module: &Path, exported: &str) -> Option<MxEnum> {
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut current_path = module.to_path_buf();
    let mut current_name = exported.to_string();
    loop {
        if !visited.insert(current_path.clone()) {
            return None;
        }
        let resolved = graph.modules.get(&current_path)?;
        if let Some(e) = exported_enum(&resolved.source, &current_name) {
            return Some(e.clone());
        }
        let mut next: Option<(String, String)> = None;
        for re in &resolved.source.re_exports {
            if re.star {
                if current_name != "default" {
                    next = Some((re.path.clone(), current_name.clone()));
                    break;
                }
                continue;
            }
            if let Some((original, _)) = re.names.iter().find(|(_, e)| e == &current_name) {
                next = Some((re.path.clone(), original.clone()));
                break;
            }
        }
        let (raw_path, next_name) = next?;
        let target =
            resolved.module_imports.iter().find(|(p, _)| p == &raw_path).map(|(_, t)| t.clone())?;
        current_path = target;
        current_name = next_name;
    }
}

/// Resolve a class export by name. `"default"` is the default-export
/// class, a plain name matches an exported class (or one listed in
/// `export { ... }`). Mirrors [`exported_enum`].
pub fn exported_class<'a>(source: &'a MxSource, exported: &str) -> Option<&'a ClassDecl> {
    if exported == "default" {
        let local = source.default_export.as_deref()?;
        return source.class_declarations.iter().find(|c| c.name == local);
    }
    let alias = source.named_exports.iter().find(|(_, e)| e == exported);
    let local = alias.map_or(exported, |(l, _)| l.as_str());
    if alias.is_none() && !source.class_declarations.iter().any(|c| c.name == local && c.exported) {
        return None;
    }
    source.class_declarations.iter().find(|c| c.name == local)
}

/// Resolve a class export through re-export chains (barrel modules), like
/// [`resolve_enum_export`]. Returns `true` when the final module declares
/// the requested name as a class.
pub fn resolve_class_export(graph: &ModuleGraph, module: &Path, exported: &str) -> bool {
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut current_path = module.to_path_buf();
    let mut current_name = exported.to_string();
    loop {
        if !visited.insert(current_path.clone()) {
            return false;
        }
        let Some(resolved) = graph.modules.get(&current_path) else {
            return false;
        };
        if exported_class(&resolved.source, &current_name).is_some() {
            return true;
        }
        let mut next: Option<(String, String)> = None;
        for re in &resolved.source.re_exports {
            if re.star {
                if current_name != "default" {
                    next = Some((re.path.clone(), current_name.clone()));
                    break;
                }
                continue;
            }
            if let Some((original, _)) = re.names.iter().find(|(_, e)| e == &current_name) {
                next = Some((re.path.clone(), original.clone()));
                break;
            }
        }
        let Some((raw_path, next_name)) = next else {
            return false;
        };
        let Some(target) =
            resolved.module_imports.iter().find(|(p, _)| p == &raw_path).map(|(_, t)| t.clone())
        else {
            return false;
        };
        current_path = target;
        current_name = next_name;
    }
}

/// Resolve a component export through re-export chains (barrel modules).
///
/// Starts at `module` looking for `exported` (`"default"` for the default
/// export), follows `export { x } from './m'`, `export { default as X }
/// from './m'`, and `export * from './m'`, and returns the module that
/// actually declares the component plus the component itself. Cycles and
/// dead ends resolve to `None`.
pub fn resolve_component_export(
    graph: &ModuleGraph,
    module: &Path,
    exported: &str,
) -> Option<(PathBuf, MxComponent)> {
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut current_path = module.to_path_buf();
    let mut current_name = exported.to_string();
    loop {
        if !visited.insert(current_path.clone()) {
            return None;
        }
        let resolved = graph.modules.get(&current_path)?;
        if let Some(c) = exported_component(&resolved.source, &current_name) {
            return Some((current_path.clone(), c.clone()));
        }
        let mut next: Option<(String, String)> = None;
        for re in &resolved.source.re_exports {
            if re.star {
                // `export *` covers named exports only, never `default`.
                if current_name != "default" {
                    next = Some((re.path.clone(), current_name.clone()));
                    break;
                }
                continue;
            }
            if let Some((original, _)) = re.names.iter().find(|(_, e)| e == &current_name) {
                next = Some((re.path.clone(), original.clone()));
                break;
            }
        }
        let (raw_path, next_name) = next?;
        let target =
            resolved.module_imports.iter().find(|(p, _)| p == &raw_path).map(|(_, t)| t.clone())?;
        current_path = target;
        current_name = next_name;
    }
}

/// Parse an .mx file (which is TSX) and return a structured representation.
pub fn parse_mx_file(path: &Path) -> Result<MxSource> {
    let source = std::fs::read_to_string(path)?;
    let filename = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    parse_mx_str(&source, &filename)
}

/// Parse .mx source text into structured representation.
pub fn parse_mx_str(source: &str, filename: &str) -> Result<MxSource> {
    let allocator = oxc_allocator::Allocator::default();
    let source_type = oxc_span::SourceType::from_path("file.tsx").unwrap();

    let ret = oxc_parser::Parser::new(&allocator, source, source_type).parse();

    if !ret.diagnostics.is_empty() {
        let msgs: Vec<String> =
            ret.diagnostics.iter().map(|diag| diag.message.to_string()).collect();
        bail!("Parse errors in {filename}: {}", msgs.join("; "));
    }
    if ret.panicked {
        bail!("Unexpected end of file in {filename} (unclosed delimiter or truncated source)");
    }

    let mut walker = js_walker::MxWalker::new(source);
    {
        use oxc_ast_visit::Visit;
        walker.visit_program(&ret.program);
    }

    Ok(MxSource {
        filename: filename.to_string(),
        imports: walker.imports,
        window_config: walker.window_config,
        components: walker.components,
        jsx_spread_issues: walker.jsx_spread_issues.into_inner(),
        shared_bindings: walker.shared_bindings,
        event_bindings: walker.event_bindings,
        state_vars: walker.state_vars,
        effects: walker.effects,
        inner_functions: walker.inner_functions,
        function_declarations: walker.function_declarations,
        class_declarations: walker.class_declarations,
        enum_declarations: walker.enum_declarations,
        exported_vars: walker.exported_vars,
        named_exports: walker.named_exports,
        default_export: walker.default_export,
        re_exports: walker.re_exports,
        global_vars: walker.global_vars,
        global_var_names: walker.global_var_names,
        module_statements: walker.module_statements,
        global_var_types: walker.global_var_types,
        console_logs: walker.console_logs,
        extra_headers: walker.extra_headers,
        cpp_imports: walker.cpp_imports,
    })
}

/// Parse external CSS text into style rules + `@keyframes`.
pub fn parse_css(source: &str) -> Result<CssData> {
    css_parser::parse_css(source)
}
