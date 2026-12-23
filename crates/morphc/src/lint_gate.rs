//! Shared project lint gate for `morph build` and `morph dev`.
//!
//! Both commands must reject the same source. Build used to inline these
//! checks, which let dev compile a broken tree until the C++ compiler
//! produced a confusing error far from the source line. Keeping the gate in
//! one place means a rule added for build is automatically enforced by dev.

use std::path::Path;

use anyhow::{Context, Result};
use morph_parser::{LintError, ModuleGraph};

/// Every blocking lint error in the module graph: per-module semantic
/// checks plus stylesheet import resolution, with project severity overrides
/// applied. Only `error` severities are returned.
pub(crate) fn project_errors(
    graph: &ModuleGraph,
    cwd: &Path,
    config: &morph_config::LintConfig,
) -> Result<Vec<LintError>> {
    let mut errors = Vec::new();
    for mod_path in graph.all_paths() {
        let content = std::fs::read_to_string(mod_path)
            .with_context(|| format!("reading {}", mod_path.display()))?;
        let mut module_errors = morph_parser::linter::check_with_imports_and_enums(
            &content,
            &mod_path.display().to_string(),
            &morph_parser::linter::imported_rest_signatures(graph, mod_path),
            &morph_parser::linter::imported_enum_exports(graph, mod_path),
            &morph_parser::linter::imported_class_exports(graph, mod_path),
        );
        crate::lint_config::apply(&mut module_errors, config);
        errors.extend(module_errors);
        // Imported stylesheets must resolve too — a missing file ships the
        // app unstyled, so it blocks here exactly like in check.
        let mut css_errors = morph_parser::css_lint::check_css_imports(mod_path, &content, cwd);
        crate::lint_config::apply(&mut css_errors, config);
        errors.extend(css_errors);
    }
    // Children-slot acceptance needs the target declaration, which a
    // per-module pass only has for same-file components. The graph
    // pass resolves imports; fold its children errors in (deduped
    // against the per-module pass) so build/dev block exactly where
    // `morph check` does.
    for graph_error in morph_parser::linter::lint_graph(graph) {
        if graph_error.code != "mx-component-children" {
            continue;
        }
        let mut one = vec![graph_error];
        crate::lint_config::apply(&mut one, config);
        for error in one {
            let duplicate = errors.iter().any(|e| {
                e.code == error.code
                    && e.file_path == error.file_path
                    && e.line == error.line
                    && e.col == error.col
                    && e.message == error.message
            });
            if !duplicate {
                errors.push(error);
            }
        }
    }
    errors.retain(|error| error.severity == "error");
    Ok(errors)
}

/// Print blocking lint errors in the canonical format with code frames.
/// Shared by `morph build`, `morph dev`, and hot-reload failures so every
/// surface points at the same exact line.
pub(crate) fn report(errors: &[LintError]) {
    if errors.is_empty() {
        return;
    }
    crate::logger::log_lint_errors(errors, &std::collections::HashMap::new());
}
