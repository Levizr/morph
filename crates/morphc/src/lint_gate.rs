//! Shared project lint gate for `morph build` and `morph dev`.
//!
//! Both commands must reject the same source. Build used to inline these
//! checks, which let dev compile a broken tree until the C++ compiler
//! produced a confusing error far from the source line. Keeping the gate in
//! one place means a rule added for build is automatically enforced by dev.

use std::path::Path;

use anyhow::{Context, Result};
use colored::Colorize;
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
    errors.retain(|error| error.severity == "error");
    Ok(errors)
}

/// Print blocking lint errors in the canonical build format.
pub(crate) fn report(errors: &[LintError]) {
    for err in errors {
        crate::logger::log_error(&format!(
            "{}: {}: {} ({}:{})",
            err.code, err.message, err.file_path, err.line, err.col
        ));
        if let Some(hint) = &err.suggestion {
            crate::logger::log_dim(&format!("  hint: {hint}"));
        }
        if err.code.starts_with("mx-") && !err.message.contains("Learn more:") {
            println!("  {}  {}", "Learn more:".dimmed(), morph_parser::docs_url(&err.code));
        }
    }
}
