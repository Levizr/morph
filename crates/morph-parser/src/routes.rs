//! File-based routing manifest: index every `route.mx` file.
//!
//! A route id is the file's folder path relative to the source root
//! (`src/auth/login/route.mx` → `/auth/login`), not the filename.
//! Parenthesized route-group folders (`src/(security)/auth/route.mx`)
//! are omitted from the id entirely, Next.js-style, while remaining
//! real folders for layout discovery, imports, and C++ namespaces.
//! Entries are sorted by id so RID assignment is deterministic across
//! builds. Files that fail to parse are skipped here — imported modules
//! error in their own pass; the manifest is a best-effort index.
use std::path::{Path, PathBuf};

/// One indexed route file.
#[derive(Debug, Clone)]
pub struct RouteEntry {
    /// Route id: `/auth/login` (folder path, always leading `/`).
    pub id: String,
    /// Interned route id: index in sorted-id order (the RID).
    pub rid: usize,
    /// Absolute path to the `route.mx` file.
    pub file: PathBuf,
    /// C++ const name for `app::routes::` (e.g. `kAuthLogin`).
    pub const_name: String,
    /// The route file's `windowConfig` export, when present.
    pub title: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Owner id/route from `windowConfig.parent` (`""` = none).
    pub parent: String,
    /// `windowConfig.modal`.
    pub modal: bool,
    /// `windowConfig.role` literal (`""` = default; validated at lowering).
    pub role: String,
    /// Whether the file has a default-export component (`mx-route-no-export`).
    pub has_default_export: bool,
    /// `layout.mx` files wrapping this route, outermost first (root
    /// layout down to the route's own folder). Empty when the route's
    /// subtree declares no layouts.
    pub layouts: Vec<PathBuf>,
}

/// Inner name of a valid route-group segment (`(security)` → `security`).
///
/// A group is exactly `(inner)` where the inner name is nonempty
/// lowercase `[a-z0-9_]` with at least one alphanumeric. Parentheses are
/// the only special characters allowed; anything else (`()`, `(foo-bar)`,
/// `((foo))`, `(foo`, `foo)`, `(Public)`) is not a group and fails
/// validation.
pub fn route_group_inner(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('(')?.strip_suffix(')')?;
    if inner.is_empty()
        || !inner.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        || !inner.chars().any(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(inner)
}

/// True when `name` is a valid route-group folder segment.
pub fn is_route_group(name: &str) -> bool {
    route_group_inner(name).is_some()
}

/// Best-effort corrected spelling for an invalid group segment
/// (`(foo-bar)` → `(foo_bar)`); empty when nothing salvageable remains.
pub(crate) fn fixed_group_name(name: &str) -> String {
    let inner: String = name
        .trim_matches(|c| c == '(' || c == ')')
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .collect();
    if inner.is_empty() {
        String::new()
    } else {
        format!("({inner})")
    }
}

/// True when a folder segment looks like an attempted route group
/// (contains a parenthesis) but is not a valid one.
fn is_invalid_group_segment(name: &str) -> bool {
    (name.contains('(') || name.contains(')')) && route_group_inner(name).is_none()
}

/// URL segment for a physical folder name: `None` for route groups
/// (omitted from the route id), `Some(name)` otherwise.
fn url_segment(name: &str) -> Option<String> {
    if is_route_group(name) {
        None
    } else {
        Some(name.to_string())
    }
}

fn canon_or(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Short `src/…` display for diagnostics (never an absolute path when a
/// `src` component exists).
fn display_src_rel(path: &Path) -> String {
    let comps: Vec<String> =
        path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if let Some(i) = comps.iter().rposition(|c| c == "src") {
        return comps[i..].join("/");
    }
    path.display().to_string()
}

/// Resolve the project source root namespaces and route ids anchor to.
///
/// The conventional `src/` folder under the project root wins (so an
/// entry living inside a route group, `src/(public)/route.mx`, still
/// anchors at `src/`); otherwise the nearest `src` ancestor of the
/// entry, then the entry's own folder.
pub fn resolve_src_root(cwd: &Path, entry: &Path) -> PathBuf {
    let conventional = cwd.join("src");
    if conventional.is_dir() {
        return conventional;
    }
    for ancestor in entry.ancestors() {
        if ancestor.file_name().is_some_and(|n| n == "src") {
            return ancestor.to_path_buf();
        }
    }
    entry.parent().map_or_else(|| cwd.to_path_buf(), Path::to_path_buf)
}

/// Layout chain for a route/entry file: every `layout.mx` in the
/// physical folders from the source root down to the file's own
/// folder, outermost first. Route-group folders are real folders
/// here (their layouts scope to the group subtree); `_`-prefixed
/// private folders contribute no layout.
pub fn layout_chain(src_root: &Path, file: &Path) -> Vec<PathBuf> {
    let root = canon_or(src_root);
    let dir = file.parent().map(canon_or).unwrap_or_else(|| root.clone());
    let Ok(rel) = dir.strip_prefix(&root) else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let root_layout = root.join("layout.mx");
    if root_layout.is_file() {
        chain.push(root_layout);
    }
    let mut cur = root;
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        if comp.as_os_str().to_string_lossy().starts_with('_') {
            continue;
        }
        let candidate = cur.join("layout.mx");
        if candidate.is_file() {
            chain.push(candidate);
        }
    }
    chain
}

/// Validate the route manifest: no two files may resolve to the same
/// group-free route id, and no route/layout path may sit in an invalid
/// route-group folder. Returns an `mx-naming` diagnostic string.
pub fn validate_routes(routes: &[RouteEntry]) -> Result<(), String> {
    let mut seen: std::collections::HashMap<&str, &Path> = std::collections::HashMap::new();
    for route in routes {
        if let Some(first) = seen.get(route.id.as_str()) {
            return Err(format!(
                "mx-naming: duplicate route `{}` — `{}` and `{}` both resolve to it (route groups are omitted from route ids). Rename or remove one. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
                route.id,
                display_src_rel(first),
                display_src_rel(&route.file)
            ));
        }
        seen.insert(route.id.as_str(), &route.file);
        for path in std::iter::once(&route.file).chain(route.layouts.iter()) {
            for comp in path.components() {
                let name = comp.as_os_str().to_string_lossy();
                if is_invalid_group_segment(&name) {
                    let fixed = fixed_group_name(&name);
                    let suggestion = if fixed.is_empty() {
                        "rename the folder to a plain lowercase name".to_string()
                    } else {
                        format!("rename it to `{fixed}`")
                    };
                    return Err(format!(
                        "mx-naming: invalid route-group directory `{name}` in `{}` — route groups look like `(security)` (lowercase `[a-z0-9_]` inside parentheses; parentheses are the only special characters allowed). {suggestion}. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
                        display_src_rel(path)
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Scan `src_root` for files named exactly `route.mx` and index them.
/// Skips dot-directories, `node_modules`, and `_`-prefixed (private)
/// folders at any depth — those are never routes.
pub fn scan_routes(src_root: &Path) -> Vec<RouteEntry> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    collect_routes(src_root, src_root, &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));

    let mut entries = Vec::with_capacity(found.len());
    let mut used_consts = std::collections::HashSet::new();
    for (rid, (id, file)) in found.into_iter().enumerate() {
        let parsed = crate::parse_mx_file(&file).ok();
        let wc = parsed.as_ref().and_then(|s| s.window_config.clone());
        let has_default_export =
            parsed.as_ref().is_some_and(|s| s.components.iter().any(|c| c.is_default));
        let const_name = unique_const_name(&id, &mut used_consts);
        // Group folders vanish from URLs but stay physical for layouts.
        let layouts = layout_chain(src_root, &file);
        entries.push(RouteEntry {
            id,
            rid,
            file,
            const_name,
            title: wc.as_ref().map(|w| w.title.clone()),
            width: wc.as_ref().map(|w| w.width),
            height: wc.as_ref().map(|w| w.height),
            parent: wc.as_ref().map(|w| w.parent.clone()).unwrap_or_default(),
            modal: wc.as_ref().is_some_and(|w| w.modal),
            role: wc.as_ref().map(|w| w.role.clone()).unwrap_or_default(),
            has_default_export,
            layouts,
        });
    }
    entries
}

fn collect_routes(dir: &Path, src_root: &Path, out: &mut Vec<(String, PathBuf)>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name.starts_with('.') || name == "node_modules" || name == "target" {
                continue;
            }
            collect_routes(&path, src_root, out);
            continue;
        }
        if name != "route.mx" {
            continue;
        }
        let parent = match path.parent().and_then(|p| p.strip_prefix(src_root).ok()) {
            Some(parent) => parent,
            None => continue,
        };
        // `_`-prefixed folders are private (Next.js rule) — never routes,
        // even when they contain a file literally named route.mx.
        if parent.components().any(|c| c.as_os_str().to_string_lossy().starts_with('_')) {
            continue;
        }
        // Route-group folders contribute no URL segment.
        let segments: Vec<String> = parent
            .components()
            .filter_map(|c| url_segment(&c.as_os_str().to_string_lossy()))
            .collect();
        let id =
            if segments.is_empty() { "/".to_string() } else { format!("/{}", segments.join("/")) };
        out.push((id, path));
    }
}

/// `/auth/login` → `kAuthLogin`; `/` (root) → `kRoot`. Anything outside
/// `[A-Za-z0-9]` becomes `_`; collisions get a numeric suffix.
fn unique_const_name(id: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut base = String::from("k");
    let mut any_segment = false;
    for segment in id.split('/') {
        if segment.is_empty() {
            continue;
        }
        any_segment = true;
        let mut chars = segment.chars();
        if let Some(first) = chars.next() {
            base.extend(first.to_uppercase());
            for c in chars {
                base.push(if c.is_ascii_alphanumeric() { c } else { '_' });
            }
        }
    }
    if !any_segment {
        base.push_str("Root");
    }
    if !used.contains(&base) {
        used.insert(base.clone());
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}{n}");
        if !used.contains(&candidate) {
            used.insert(candidate.clone());
            return candidate;
        }
        n += 1;
    }
}

/// Ensure the config entry file is registered as the root `/` route.
///
/// The entry file is always addressable as `/`, regardless of filename,
/// so `navigate("/")`, `new Window("/")`, and `<a href="/">` resolve even
/// when the project has no `src/route.mx`. If a root route already exists
/// for the same file, the manifest is unchanged. If a different root route
/// exists, it is replaced (entry wins) and routes are re-normalized.
pub fn ensure_entry_root(routes: &mut Vec<RouteEntry>, entry_path: &Path) -> bool {
    let src_root =
        entry_path.parent().map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    ensure_entry_root_with_src(routes, entry_path, &src_root)
}

/// [`ensure_entry_root`] with an explicit source root (route builds
/// resolve the project `src/` first, so an entry inside a route group
/// keeps its physical layout chain and group-free `/` id).
pub fn ensure_entry_root_with_src(
    routes: &mut Vec<RouteEntry>,
    entry_path: &Path,
    src_root: &Path,
) -> bool {
    let entry_canon = canon_or(entry_path);
    if let Some(existing) = routes.iter().find(|r| r.id == "/") {
        let existing_canon = canon_or(&existing.file);
        if existing_canon == entry_canon {
            return false;
        }
        routes.retain(|r| r.id != "/");
    }

    let parsed = crate::parse_mx_file(entry_path).ok();
    let wc = parsed.as_ref().and_then(|s| s.window_config.clone());
    let has_default_export =
        parsed.as_ref().is_some_and(|s| s.components.iter().any(|c| c.is_default));
    routes.push(RouteEntry {
        id: "/".to_string(),
        rid: 0,
        file: entry_path.to_path_buf(),
        const_name: "kRoot".to_string(),
        title: wc.as_ref().map(|w| w.title.clone()),
        width: wc.as_ref().map(|w| w.width),
        height: wc.as_ref().map(|w| w.height),
        parent: wc.as_ref().map(|w| w.parent.clone()).unwrap_or_default(),
        modal: wc.as_ref().is_some_and(|w| w.modal),
        role: wc.as_ref().map(|w| w.role.clone()).unwrap_or_default(),
        has_default_export,
        layouts: layout_chain(src_root, entry_path),
    });

    normalize_routes(routes);
    true
}

fn normalize_routes(routes: &mut [RouteEntry]) {
    routes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut used_consts = std::collections::HashSet::new();
    for (rid, route) in routes.iter_mut().enumerate() {
        route.rid = rid;
        route.const_name = unique_const_name(&route.id, &mut used_consts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_tree(name: &str, files: &[&str]) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("morph-routes-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "export default function Page() { return (<div/>); }").unwrap();
        }
        root
    }

    #[test]
    fn indexes_nested_routes_with_sorted_rids() {
        let root = write_tree(
            "nested",
            &["settings/route.mx", "auth/login/route.mx", "auth/register/route.mx"],
        );
        let routes = scan_routes(&root);
        let ids: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["/auth/login", "/auth/register", "/settings"]);
        assert_eq!(routes[0].rid, 0);
        assert_eq!(routes[2].rid, 2);
        assert_eq!(routes[0].const_name, "kAuthLogin");
        assert_eq!(routes[2].const_name, "kSettings");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_non_routes_and_private_folders() {
        let root = write_tree(
            "skips",
            &[
                "components/Button.mx",
                "other/page.mx",
                "blog/_components/route.mx",
                "_hidden/route.mx",
                "shop/route.mx",
            ],
        );
        let routes = scan_routes(&root);
        let ids: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["/shop"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn root_route_and_const_collisions() {
        let root = write_tree("collisions", &["route.mx", "a-b/route.mx", "a_b/route.mx"]);
        let routes = scan_routes(&root);
        let by_id: std::collections::HashMap<&str, &str> =
            routes.iter().map(|r| (r.id.as_str(), r.const_name.as_str())).collect();
        assert_eq!(by_id["/"], "kRoot");
        // `/a-b` and `/a_b` sanitize identically — one wins `kA_b`,
        // the other takes the numeric suffix.
        let mut pair = [by_id["/a-b"], by_id["/a_b"]];
        pair.sort();
        assert_eq!(pair, ["kA_b", "kA_b2"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_entry_root_registers_arbitrary_entry() {
        let root = write_tree("entry-root", &["settings/route.mx"]);
        let entry = root.join("App.mx");
        std::fs::write(&entry, "export default function App() { return (<div/>); }").unwrap();
        let mut routes = scan_routes(&root);
        assert_eq!(routes.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["/settings"]);
        assert!(ensure_entry_root(&mut routes, &entry));
        let ids: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["/", "/settings"]);
        assert_eq!(routes[0].const_name, "kRoot");
        assert_eq!(routes[0].file, entry);
        assert!(!ensure_entry_root(&mut routes, &entry));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_groups_are_omitted_from_ids_at_any_depth() {
        let root = write_tree(
            "groups",
            &[
                "(public)/route.mx",
                "(public)/(dashboard)/dashboard/route.mx",
                "(security)/auth/login/route.mx",
                "shop/route.mx",
            ],
        );
        let routes = scan_routes(&root);
        let ids: Vec<&str> = routes.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["/", "/auth/login", "/dashboard", "/shop"]);
        validate_routes(&routes).expect("valid groups");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_group_free_ids_are_an_error() {
        let root = write_tree("dup-groups", &["(a)/route.mx", "(b)/route.mx"]);
        let routes = scan_routes(&root);
        let err = validate_routes(&routes).unwrap_err();
        assert!(err.contains("duplicate route `/`"), "{err}");
        assert!(err.contains("mx-naming"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_group_names_and_invalid_segments() {
        // Lowercase `[a-z0-9_]`, at least one alphanumeric; one balanced pair.
        for valid in ["(public)", "(security2)", "(a_b)", "(123)"] {
            assert!(route_group_inner(valid).is_some(), "{valid} should be a valid group");
        }
        for invalid in [
            "(Public)",
            "(PublicGroup)",
            "(fooBar)",
            "(_)",
            "()",
            "(foo-bar)",
            "((foo))",
            "(foo)(bar)",
            "(foo",
            "foo)",
        ] {
            assert!(route_group_inner(invalid).is_none(), "{invalid} must be rejected");
        }
    }

    #[test]
    fn invalid_group_segments_are_an_error() {
        for (name, seg) in [
            ("bad-group-dash", "(foo-bar)"),
            ("bad-group-empty", "()"),
            ("bad-group-nested", "((foo))"),
            ("bad-group-dot", "(foo.bar)"),
            ("bad-group-uppercase", "(Public)"),
            ("bad-group-mixed-case", "(dashBoard2)"),
        ] {
            let root = write_tree(name, &[&format!("{seg}/route.mx")]);
            let routes = scan_routes(&root);
            let err = validate_routes(&routes).unwrap_err();
            assert!(err.contains("invalid route-group"), "{err}");
            assert!(err.contains("mx-naming"), "{err}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn layout_chain_is_outer_to_inner_and_physical() {
        let root = write_tree(
            "layouts",
            &[
                "layout.mx",
                "(public)/layout.mx",
                "(public)/(dashboard)/layout.mx",
                "(public)/(dashboard)/dashboard/route.mx",
                "shop/layout.mx",
                "shop/cart/route.mx",
                "plain/route.mx",
            ],
        );
        let routes = scan_routes(&root);
        let by_id: std::collections::HashMap<&str, &RouteEntry> =
            routes.iter().map(|r| (r.id.as_str(), r)).collect();
        let dash: Vec<String> = by_id["/dashboard"]
            .layouts
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
            .collect();
        assert_eq!(
            dash,
            vec![
                "layout.mx".to_string(),
                "(public)/layout.mx".to_string(),
                "(public)/(dashboard)/layout.mx".to_string()
            ]
        );
        let cart: Vec<String> = by_id["/shop/cart"]
            .layouts
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
            .collect();
        assert_eq!(cart, vec!["layout.mx".to_string(), "shop/layout.mx".to_string()]);
        let plain: Vec<String> = by_id["/plain"]
            .layouts
            .iter()
            .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
            .collect();
        assert_eq!(plain, vec!["layout.mx".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn grouped_entry_root_keeps_physical_layouts() {
        let root = write_tree(
            "grouped-entry",
            &["layout.mx", "(public)/layout.mx", "(public)/route.mx", "settings/route.mx"],
        );
        let src = root.clone();
        let entry = src.join("(public)/route.mx");
        let mut routes = scan_routes(&src);
        // The grouped route already owns `/`; ensuring the entry is a no-op.
        assert!(!ensure_entry_root_with_src(&mut routes, &entry, &src));
        let home = routes.iter().find(|r| r.id == "/").expect("home");
        let chain: Vec<String> = home
            .layouts
            .iter()
            .map(|p| p.strip_prefix(canon_or(&src)).unwrap().display().to_string())
            .collect();
        assert_eq!(chain, vec!["layout.mx".to_string(), "(public)/layout.mx".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
