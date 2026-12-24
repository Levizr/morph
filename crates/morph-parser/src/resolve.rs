//! Transitive `.mx`/`.ts`/`.tsx` module graph resolution for component imports.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::ast_types::MxSource;

/// One parsed module in the graph.
#[derive(Debug, Clone)]
pub struct ResolvedModule {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub source: MxSource,
    /// Resolved morph-module imports (`./x.mx`/`./x.ts`/`./x.tsx`):
    /// (raw path as written, canonical target).
    pub module_imports: Vec<(String, PathBuf)>,
}

/// Transitively-closed module graph rooted at the entry file, in
/// breadth-first discovery order (entry first).
#[derive(Debug, Clone)]
pub struct ModuleGraph {
    pub entry: PathBuf,
    /// Base directory C++ namespaces are computed relative to.
    ///
    /// Defaults to the entry file's parent directory (`src/` for
    /// `src/App.mx`). Route graphs rebase this to the source root so a
    /// route like `src/add/route.mx` can import shared siblings such as
    /// `src/components/NavBar.mx` via `../components/…` — without the
    /// rebase every shared import looks "outside the entry tree".
    pub ns_base: PathBuf,
    pub modules: HashMap<PathBuf, ResolvedModule>,
    pub order: Vec<PathBuf>,
    /// Bare-package bases registered during resolution:
    /// (canonical package root, namespace prefix e.g. `morph_icons` or
    /// `scope::pkg`). Modules under a base take their namespace from the
    /// prefix + the `src/`-relative path instead of `ns_base`.
    pub package_bases: Vec<(PathBuf, String)>,
}

/// Show a path relative to the source root (`src/…`) instead of an
/// absolute path. Falls back to the `src/…` suffix when the module is
/// outside the base, and to the file name when there is no `src`.
fn short_path(base: &Path, module: &Path) -> String {
    if let Ok(rel) = module.strip_prefix(base) {
        let root = base.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if root.is_empty() {
            return rel.display().to_string();
        }
        return format!("{root}/{}", rel.display());
    }
    let comps: Vec<String> =
        module.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if let Some(i) = comps.iter().rposition(|c| c == "src") {
        return comps[i..].join("/");
    }
    module
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| module.display().to_string())
}

/// Short display name for the namespace base itself (`src`, not `/abs/…/src`).
fn short_base(base: &Path) -> String {
    base.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| base.display().to_string())
}

/// One namespace segment, made a legal C++ identifier: digit-leading
/// segments and C++ keywords (a `(public)` route group would
/// otherwise emit the invalid `namespace public`) get the `_` prefix.
fn ns_segment(s: String) -> String {
    if s.starts_with(|c: char| c.is_ascii_digit())
        || crate::linter::CPP_KEYWORDS.contains(&s.as_str())
    {
        format!("_{s}")
    } else {
        s
    }
}

/// C++ namespace segments for a module, relative to a base directory
/// (`src/components/shop/ShopStore.mx` with base `src/` →
/// `["components", "shop", "shopstore"]`).
///
/// Hard `mx-naming` gates: every segment is lowercased and must match
/// `[a-z0-9_]`. Pinpoint errors name the offending `src/…` path and its
/// fix, plus the docs URL.
pub fn module_ns_segments_from_base(base: &Path, module: &Path) -> Result<Vec<String>, String> {
    let rel = module.strip_prefix(base).map_err(|_| {
        format!(
            "mx-naming: `{}` is outside the source tree `{}` — move it under `{}/`. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
            short_path(base, module),
            short_base(base),
            short_base(base)
        )
    })?;
    let mut segs: Vec<String> = Vec::new();
    for comp in rel.components().take(rel.components().count().saturating_sub(1)) {
        let raw = comp.as_os_str().to_string_lossy().to_string();
        // Route groups keep their name in the namespace with only the
        // parentheses stripped: `src/(public)/route.mx` →
        // `public::route`. Parentheses are the only special characters
        // allowed, and only in exactly this `(inner)` shape.
        let raw = if raw.contains('(') || raw.contains(')') {
            match crate::routes::route_group_inner(&raw) {
                Some(inner) => inner.to_string(),
                None => {
                    let fixed = crate::routes::fixed_group_name(&raw);
                    let fixed = if fixed.is_empty() { "group".to_string() } else { fixed };
                    return Err(format!(
                        "mx-naming: directory `{}` in `{}` is not a valid route group — route groups look like `(security)` (lowercase `[a-z0-9_]` inside parentheses; parentheses are the only special characters allowed). Rename it to `{}`. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
                        raw,
                        short_path(base, module),
                        fixed
                    ));
                }
            }
        } else {
            raw
        };
        let s = raw.to_lowercase();
        if s.is_empty()
            || !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            let fixed: String = s
                .chars()
                .map(|c| {
                    if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                        c
                    } else if c == '-' || c == ' ' || c == '.' {
                        '_'
                    } else {
                        '_'
                    }
                })
                .collect();
            return Err(format!(
                "mx-naming: directory `{}` in `{}` should be `{}` (lowercase `[a-z0-9_]` only). Rename it. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
                raw,
                short_path(base, module),
                fixed
            ));
        }
        segs.push(ns_segment(s));
    }
    let raw_stem = module
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "m".to_string());
    let stem = raw_stem.to_lowercase();
    // Strip a leftover compound suffix (`foo.test` from `foo.test.mx` can
    // never be a clean segment).
    if stem.is_empty()
        || !stem.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        let fixed: String = stem
            .chars()
            .map(|c| {
                if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                    c
                } else if c == '-' || c == ' ' || c == '.' {
                    '_'
                } else {
                    '_'
                }
            })
            .collect();
        return Err(format!(
            "mx-naming: file `{}` in `{}` should be `{}{}` (lowercase `[a-z0-9_]` only). Rename it. Learn more: https://morph.levizr.com/docs/errors/mx-naming",
            raw_stem,
            short_path(base, module),
            fixed,
            module.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
        ));
    }
    segs.push(ns_segment(stem));
    Ok(segs)
}

/// C++ namespace segments for a module, relative to the entry file's
/// directory. Kept for single-entry builds; route builds use
/// [`module_ns_segments_from_base`] with the source root so shared
/// `src/components/…` imports are inside the tree.
pub fn module_ns_segments(entry: &Path, module: &Path) -> Result<Vec<String>, String> {
    let base = entry.parent().unwrap_or_else(|| Path::new("."));
    module_ns_segments_from_base(base, module)
}

/// C++ namespace path (`a::b::c`) for a module, or an `mx-naming` error.
pub fn module_ns_path(entry: &Path, module: &Path) -> Result<String, String> {
    module_ns_segments(entry, module).map(|s| s.join("::"))
}

/// C++ namespace path relative to an explicit source root, or an
/// `mx-naming` error. Route builds use this with `src/` as the base.
pub fn module_ns_path_from_base(base: &Path, module: &Path) -> Result<String, String> {
    module_ns_segments_from_base(base, module).map(|s| s.join("::"))
}

impl ModuleGraph {
    /// Base directory namespaces resolve against. Defaults to the entry
    /// file's parent; route graphs rebase it to `src/`.
    pub fn ns_base(&self) -> &Path {
        &self.ns_base
    }

    /// Rebase namespaces to the source root (route builds call this with
    /// `src/` so shared `src/components/…` imports stay in-tree).
    pub fn set_ns_base(&mut self, base: PathBuf) {
        self.ns_base = base;
    }

    /// Namespace path for a module: package-registered modules resolve
    /// against their package prefix; everything else against `ns_base`.
    pub fn ns_path(&self, module: &Path) -> Result<String, String> {
        let mut best: Option<&(PathBuf, String)> = None;
        for cand in &self.package_bases {
            if module.strip_prefix(&cand.0).is_ok()
                && best.is_none_or(|b| cand.0.components().count() > b.0.components().count())
            {
                best = Some(cand);
            }
        }
        if let Some((base, prefix)) = best {
            let src_base = base.join("src");
            let seg_base =
                if module.strip_prefix(&src_base).is_ok() { src_base } else { base.clone() };
            let segs = module_ns_segments_from_base(&seg_base, module)?;
            return Ok(std::iter::once(prefix.clone()).chain(segs).collect::<Vec<_>>().join("::"));
        }
        module_ns_path_from_base(&self.ns_base, module)
    }

    /// Merge another graph's modules into this one (same canonical
    /// path wins once, primary modules keep their order and come
    /// first). Used to fold layout graphs into the route/entry graph
    /// that renders them: layouts resolve imports from their own
    /// file, then build against the route's lexical world for the
    /// page tree they wrap.
    pub fn merge(&mut self, other: ModuleGraph) {
        for path in &other.order {
            if !self.modules.contains_key(path) {
                self.order.push(path.clone());
            }
        }
        for (path, module) in other.modules {
            self.modules.entry(path).or_insert(module);
        }
        for base in other.package_bases {
            if !self.package_bases.contains(&base) {
                self.package_bases.push(base);
            }
        }
    }

    pub fn entry_module(&self) -> Option<&ResolvedModule> {
        self.modules.get(&self.entry)
    }

    pub fn get(&self, path: &Path) -> Option<&ResolvedModule> {
        self.modules.get(path)
    }

    pub fn all_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.order.iter()
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
}

/// Resolve an import path against the importing file's directory, then the
/// project root.
pub fn resolve_import_path(from_dir: &Path, cwd: &Path, import_path: &str) -> Option<PathBuf> {
    for base in [from_dir, cwd] {
        let candidate = base.join(import_path);
        if candidate.is_file() {
            if let Ok(canon) = candidate.canonicalize() {
                return Some(canon);
            }
            return Some(candidate);
        }
    }
    None
}

/// Locate the installed root of a registry package under
/// `.morph/packages/<name>@<version>/`. The lockfile pins the version;
/// without one, the highest installed semver wins.
fn installed_package_root(cwd: &Path, name: &str) -> Option<PathBuf> {
    let packages_dir = cwd.join(".morph").join("packages");
    if !packages_dir.is_dir() {
        return None;
    }
    let from_lock = std::fs::read_to_string(cwd.join("morph.lock"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|lock| {
            lock.get("packages")?.as_array()?.iter().find_map(|pkg| {
                (pkg.get("name")?.as_str()? == name)
                    .then(|| pkg.get("version")?.as_str().map(str::to_string))
                    .flatten()
            })
        });
    if let Some(version) = from_lock {
        let dir = packages_dir.join(format!("{name}@{version}"));
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let prefix = format!("{name}@");
    let mut best: Option<(semver::Version, PathBuf)> = None;
    for entry in std::fs::read_dir(&packages_dir).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        let Some(raw_version) = file_name.strip_prefix(&prefix) else {
            continue;
        };
        let Ok(version) = semver::Version::parse(raw_version) else {
            continue;
        };
        if best.as_ref().is_none_or(|(current, _)| version > *current) {
            best = Some((version, entry.path()));
        }
    }
    best.map(|(_, path)| path)
}

/// Dependency roots from `morph.config.json`:
/// - local paths (`../morph-icons`, `file:vendor/icons`, `vendor/icons`)
///   resolve directly against the project root;
/// - semver ranges (`^0.1.0`) resolve to `.morph/packages/<name>@<version>/`
///   installed by `morph install`.
/// Missing/malformed config yields no overrides.
fn package_roots(cwd: &Path) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(cwd.join("morph.config.json")) else {
        return out;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return out;
    };
    let Some(deps) = value.get("dependencies").and_then(|d| d.as_object()) else {
        return out;
    };
    for (name, target) in deps {
        let Some(target) = target.as_str() else { continue };
        if morph_config::is_registry_dependency_spec(target) {
            if let Some(dir) = installed_package_root(cwd, name) {
                out.insert(name.clone(), dir);
            }
            continue;
        }
        let Some(target) = morph_config::local_dependency_path(target) else { continue };
        let path = PathBuf::from(target);
        out.insert(name.clone(), if path.is_absolute() { path } else { cwd.join(path) });
    }
    out
}

fn split_package_specifier(spec: &str) -> (&str, &str) {
    let spec = spec.trim_matches('/');
    if let Some(rest) = spec.strip_prefix('@') {
        // Scoped package: @scope/name[/sub...]
        let mut parts = rest.splitn(3, '/');
        let scope = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        let sub = parts.next().unwrap_or("");
        // Reconstruct with the leading '@' on the package segment by
        // slicing the original string instead.
        let pkg_len = 1 + scope.len() + 1 + name.len();
        let pkg = &spec[..pkg_len.min(spec.len())];
        let sub = if spec.len() > pkg_len { spec[pkg_len..].trim_start_matches('/') } else { sub };
        (pkg, sub)
    } else {
        match spec.find('/') {
            Some(i) => (&spec[..i], spec[i + 1..].trim_start_matches('/')),
            None => (spec, ""),
        }
    }
}

fn package_manifest_entry(base: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(base.join("morph.pkg.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    for key in ["js_entry", "entry", "main"] {
        if let Some(entry) = value.get(key).and_then(|v| v.as_str()) {
            let candidate = base.join(entry);
            if candidate.is_file() {
                return Some(candidate.canonicalize().unwrap_or(candidate));
            }
        }
    }
    None
}

fn sanitize_ns_segment(raw: &str) -> String {
    let lowered: String = raw
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if lowered.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{lowered}")
    } else if lowered.is_empty() {
        "pkg".to_string()
    } else {
        lowered
    }
}

fn package_ns_prefix(pkg: &str) -> String {
    // `@scope/name` -> `scope::name`; `morph-icons` -> `morph_icons`.
    pkg.trim_start_matches('@').split('/').map(sanitize_ns_segment).collect::<Vec<_>>().join("::")
}

/// Resolve a bare package specifier (`morph-icons`, `morph-icons/search`)
/// against dependency roots, then `node_modules/<name>`. Returns the entry
/// file plus its `(package root, namespace prefix)` registration.
fn resolve_package_import(
    cwd: &Path,
    roots: &HashMap<String, PathBuf>,
    spec: &str,
) -> Option<(PathBuf, (PathBuf, String))> {
    let (pkg, sub) = split_package_specifier(spec);
    let base = roots.get(pkg).cloned().or_else(|| {
        let candidate = cwd.join("node_modules").join(pkg);
        candidate.is_dir().then_some(candidate)
    })?;
    let base = base.canonicalize().unwrap_or(base);
    let with_exts = |base: PathBuf, rel: &str| -> Vec<PathBuf> {
        let direct = base.join(rel);
        let mut out = vec![direct.clone()];
        if Path::new(rel).extension().is_none() {
            for ext in ["mx", "tsx", "ts"] {
                out.push(base.join(format!("{rel}.{ext}")));
            }
            out.push(direct.join("index.mx"));
            out.push(direct.join("index.tsx"));
            out.push(direct.join("index.ts"));
        }
        out
    };
    let registration = (base.clone(), package_ns_prefix(pkg));
    let candidates: Vec<PathBuf> = if sub.is_empty() {
        match package_manifest_entry(&base) {
            Some(entry) => return Some((entry, registration)),
            None => [
                "src/index.mx",
                "index.mx",
                "src/index.tsx",
                "index.tsx",
                "src/index.ts",
                "index.ts",
            ]
            .iter()
            .map(|rel| base.join(rel))
            .collect(),
        }
    } else {
        let mut v = with_exts(base.clone(), sub);
        v.extend(with_exts(base.join("src"), sub));
        v
    };
    for candidate in candidates {
        if candidate.is_file() {
            let resolved = candidate.canonicalize().unwrap_or(candidate);
            let registration =
                (registration.0.canonicalize().unwrap_or(registration.0), registration.1);
            return Some((resolved, registration));
        }
    }
    None
}

/// Parse the entry file and every transitively imported `.mx`/`.ts`/`.tsx`
/// module.
///
/// Missing imports are hard errors; import cycles terminate without
/// re-parsing (render-time cycles are rejected by the IR builder).
pub fn resolve_graph(entry: &Path, cwd: &Path) -> anyhow::Result<ModuleGraph> {
    let entry_canon = entry
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("cannot resolve entry {}: {}", entry.display(), e))?;
    let ns_base = entry_canon.parent().map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
    let mut graph = ModuleGraph {
        entry: entry_canon.clone(),
        ns_base,
        modules: HashMap::new(),
        order: Vec::new(),
        package_bases: Vec::new(),
    };
    let pkg_roots = package_roots(cwd);
    let resolve_any = |dir: &Path,
                       spec: &str,
                       bare_first: bool|
     -> Option<(PathBuf, Option<(PathBuf, String)>)> {
        let bare =
            bare_first && !spec.starts_with('.') && !spec.starts_with('/') && spec != "morph";
        if bare {
            if let Some((resolved, registration)) = resolve_package_import(cwd, &pkg_roots, spec) {
                return Some((resolved, Some(registration)));
            }
        }
        resolve_import_path(dir, cwd, spec).map(|resolved| (resolved, None))
    };
    macro_rules! register_package {
        ($graph:expr, $registration:expr) => {
            if let Some(reg) = $registration {
                if !$graph.package_bases.iter().any(|(b, _)| *b == reg.0) {
                    $graph.package_bases.push(reg);
                }
            }
        };
    }
    let mut queue = VecDeque::from([entry_canon]);
    while let Some(path) = queue.pop_front() {
        if graph.modules.contains_key(&path) {
            continue;
        }
        let source = crate::parse_mx_file(&path)
            .map_err(|e| anyhow::anyhow!("parsing {}: {}", path.display(), e))?;
        let dir = path.parent().map_or_else(|| cwd.to_path_buf(), Path::to_path_buf);
        let mut module_imports = Vec::new();
        for imp in &source.imports {
            if !imp.kind.is_module_source() {
                continue;
            }
            let Some(import_path) = imp.kind.path() else {
                continue;
            };
            match resolve_any(&dir, import_path, imp.kind.is_bare_package()) {
                Some((resolved, registration)) => {
                    register_package!(graph, registration);
                    module_imports.push((import_path.to_string(), resolved.clone()));
                    if !graph.modules.contains_key(&resolved) {
                        queue.push_back(resolved);
                    }
                }
                None => {
                    anyhow::bail!(
                        "Component import not found: {} (imported from {})",
                        import_path,
                        path.display()
                    );
                }
            }
        }
        // Re-export targets join the graph too (missing targets are as
        // fatal as missing imports).
        for re in &source.re_exports {
            match resolve_any(&dir, &re.path, true) {
                Some((resolved, registration)) => {
                    register_package!(graph, registration);
                    module_imports.push((re.path.clone(), resolved.clone()));
                    if !graph.modules.contains_key(&resolved) {
                        queue.push_back(resolved);
                    }
                }
                None => {
                    anyhow::bail!(
                        "Re-export target not found: {} (re-exported from {})",
                        re.path,
                        path.display()
                    );
                }
            }
        }
        graph.order.push(path.clone());
        graph.modules.insert(path.clone(), ResolvedModule { path, dir, source, module_imports });
    }
    prune_unused_reexports(&mut graph);
    Ok(graph)
}

/// Drop modules that are only reachable through unused barrel re-exports.
/// `import { SearchIcon } from 'morph-icons'` keeps `icons/search.mx` (and
/// the barrel itself) but not the other 78 icon modules, so unused icons
/// never enter the generated binary.
///
/// Requests are the set of export names a module's consumers ask for;
/// `None` means "any name" (`import * as ns`) and follows every re-export.
fn prune_unused_reexports(graph: &mut ModuleGraph) {
    fn request_module(
        requests: &mut HashMap<PathBuf, Option<HashSet<String>>>,
        work: &mut VecDeque<PathBuf>,
        path: PathBuf,
        incoming: Option<HashSet<String>>,
    ) {
        let upgrade = match requests.get_mut(&path) {
            None => {
                requests.insert(path.clone(), incoming);
                work.push_back(path);
                return;
            }
            Some(None) => return,
            Some(Some(cur)) => match incoming {
                None => true,
                Some(new) => {
                    let before = cur.len();
                    cur.extend(new);
                    if cur.len() != before {
                        work.push_back(path.clone());
                    }
                    false
                }
            },
        };
        if upgrade {
            requests.insert(path.clone(), None);
            work.push_back(path);
        }
    }

    let mut requests: HashMap<PathBuf, Option<HashSet<String>>> = HashMap::new();
    let mut work: VecDeque<PathBuf> = VecDeque::new();
    // The entry is loaded for its imports alone; its own re-exports are not
    // consumed by anyone.
    requests.insert(graph.entry.clone(), Some(HashSet::new()));
    work.push_back(graph.entry.clone());

    while let Some(path) = work.pop_front() {
        let Some(module) = &graph.modules.get(&path) else {
            continue;
        };
        let resolve_raw = |raw: &str| -> Option<PathBuf> {
            module.module_imports.iter().find(|(p, _)| p == raw).map(|(_, t)| t.clone())
        };
        // Actual imports always pull their target module in.
        for imp in &module.source.imports {
            let crate::ast_types::MxImportKind::Component {
                path: raw,
                default,
                namespace,
                specifiers,
            } = &imp.kind
            else {
                continue;
            };
            if raw == "morph" {
                continue;
            }
            let Some(target) = resolve_raw(raw) else {
                continue;
            };
            let incoming = if namespace.is_some() {
                None
            } else {
                let mut names: HashSet<String> =
                    specifiers.iter().map(|(_, imported)| imported.clone()).collect();
                if default.is_some() {
                    names.insert("default".to_string());
                }
                Some(names)
            };
            request_module(&mut requests, &mut work, target, incoming);
        }
        // Follow only the re-export edges that supply requested names.
        let Some(asked) = requests.get(&path).cloned() else {
            continue;
        };
        for re in &module.source.re_exports {
            let Some(target) = resolve_raw(&re.path) else {
                continue;
            };
            let incoming: Option<HashSet<String>> = if re.star {
                match &asked {
                    None => None,
                    Some(names) if names.is_empty() => continue,
                    Some(names) => Some(names.clone()),
                }
            } else {
                if let Some(alias) = &re.star_as {
                    let wanted = match &asked {
                        None => true,
                        Some(names) => names.contains(alias),
                    };
                    if wanted {
                        request_module(&mut requests, &mut work, target, None);
                    }
                    continue;
                }
                let originals: HashSet<String> = match &asked {
                    None => re.names.iter().map(|(orig, _)| orig.clone()).collect(),
                    Some(names) => re
                        .names
                        .iter()
                        .filter(|(_, exported)| names.contains(exported))
                        .map(|(orig, _)| orig.clone())
                        .collect(),
                };
                if originals.is_empty() {
                    continue;
                }
                Some(originals)
            };
            request_module(&mut requests, &mut work, target, incoming);
        }
    }

    let kept: HashSet<PathBuf> = requests.keys().cloned().collect();
    graph.order.retain(|p| kept.contains(p));
    graph.modules.retain(|p, _| kept.contains(p));
    for module in graph.modules.values_mut() {
        module.module_imports.retain(|(_, target)| kept.contains(target));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("morph_resolve_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src").join("components")).unwrap();
        root
    }

    fn write(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut f = String::new();
        write!(f, "{content}").unwrap();
        std::fs::write(p, f).unwrap();
    }

    const ENTRY: &str = r#"
import Hero from './components/Hero.mx'
import { Card } from './components/ui.mx'

export default function App() {
  return (
    <body>
      <Hero title="hi" />
      <Card t="x" />
    </body>
  )
}
"#;

    const HERO: &str = r"
import { morphState } from 'morph'

export function Hero(props: { title: string }) {
  const [count, setCount] = morphState(0)
  return <div>{props.title}</div>
}
";

    const UI: &str = r"
import Base from './Base.mx'

export function Card(props: { t: string }) {
  return <div><Base /></div>
}
";

    const BASE: &str = r"
export default function Base() {
  return <span>base</span>
}
";

    #[test]
    fn resolves_transitive_graph_in_order() {
        let root = scratch("basic");
        write(&root, "src/App.mx", ENTRY);
        write(&root, "src/components/Hero.mx", HERO);
        write(&root, "src/components/ui.mx", UI);
        write(&root, "src/components/Base.mx", BASE);
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 4);
        // Entry first, then its direct imports, then nested.
        assert!(graph.order[0].ends_with("src/App.mx"));
        let names: Vec<String> = graph
            .order
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["App.mx", "Hero.mx", "ui.mx", "Base.mx"]);
        let entry = graph.entry_module().unwrap();
        assert_eq!(entry.source.components.len(), 1);
        assert!(entry.source.components[0].is_default);
        let hero = graph.modules.values().find(|m| m.path.ends_with("Hero.mx")).unwrap();
        assert_eq!(hero.source.components[0].props_param, "props");
        assert_eq!(hero.source.components[0].props.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_mx_import_is_hard_error() {
        let root = scratch("missing");
        write(
            &root,
            "src/App.mx",
            "import Nope from './Nope.mx'\nexport default function App() { return <div/> }",
        );
        let err = resolve_graph(&root.join("src/App.mx"), &root).unwrap_err();
        assert!(err.to_string().contains("Nope.mx"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_typescript_import_is_hard_error() {
        let root = scratch("missing-ts");
        write(
            &root,
            "src/App.mx",
            "import { count } from './missing.ts'\nexport default function App() { return <div/> }",
        );
        let err = resolve_graph(&root.join("src/App.mx"), &root).unwrap_err();
        assert!(err.to_string().contains("missing.ts"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_cycles_terminate() {
        let root = scratch("cycle");
        write(
            &root,
            "src/A.mx",
            "import B from './B.mx'\nexport default function A() { return <div><B /></div> }",
        );
        write(
            &root,
            "src/B.mx",
            "import A from './A.mx'\nexport function B() { return <span><A /></span> }",
        );
        let graph = resolve_graph(&root.join("src/A.mx"), &root).unwrap();
        assert_eq!(graph.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn typescript_module_sources_are_followed() {
        let root = scratch("ts");
        write(
            &root,
            "src/App.mx",
            "import { count, setCount } from './stores/cart.ts'\nimport Badge from './widgets/Badge.tsx'\nexport default function App() { return (<div>{count}<Badge /></div>) }",
        );
        write(
            &root,
            "src/stores/cart.ts",
            "export const [count, setCount] = morphShared<number>(0)\n",
        );
        write(
            &root,
            "src/widgets/Badge.tsx",
            "export default function Badge() { return (<span>badge</span>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 3);
        let names: Vec<String> = graph
            .order
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["App.mx", "cart.ts", "Badge.tsx"]);
        let entry = graph.entry_module().unwrap();
        assert_eq!(entry.module_imports.len(), 2);
        let store = graph.modules.values().find(|m| m.path.ends_with("cart.ts")).unwrap();
        assert_eq!(store.source.shared_bindings.len(), 1);
        assert_eq!(store.source.shared_bindings[0].getter, "count");
        let badge = graph.modules.values().find(|m| m.path.ends_with("Badge.tsx")).unwrap();
        assert_eq!(badge.source.components.len(), 1);
        assert!(badge.source.components[0].is_default);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn non_module_imports_are_not_followed() {
        let root = scratch("nonmx");
        write(
            &root,
            "src/App.mx",
            "import { morphState } from 'morph'\nimport './style.css'\nexport default function App() { return <div/> }",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_graph_rebased_to_src_root_allows_shared_components() {
        let root = scratch("rebased");
        write(
            &root,
            "src/add/route.mx",
            "import NavBar from '../components/NavBar.mx'\nexport default function Add() { return (<body><NavBar /></body>) }",
        );
        write(&root, "src/components/NavBar.mx", "export function NavBar() { return (<div/>) }");
        let mut graph = resolve_graph(&root.join("src/add/route.mx"), &root).unwrap();
        // Without the rebase the shared sibling is "outside the tree".
        let err = module_ns_path(&graph.entry, &graph.order[1]).unwrap_err();
        assert!(err.contains("mx-naming"), "{err}");
        assert!(!err.contains(&root.display().to_string()), "{err}");
        // Rebasing to `src/` (what `morph build` does per route) fixes it
        // and keeps namespaces entry-consistent (`components::navbar`).
        graph.set_ns_base(root.join("src").canonicalize().unwrap_or(root.join("src")));
        let shared = graph.order[1].clone();
        assert_eq!(
            module_ns_path_from_base(graph.ns_base(), &shared).unwrap(),
            "components::navbar"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bare_package_resolves_via_node_modules_manifest() {
        let root = scratch("bare_pkg");
        write(
            &root,
            "src/App.mx",
            "import { SearchIcon } from 'morph-icons'\n\
             export default function App() { return (<body><SearchIcon /></body>) }\n",
        );
        write(
            &root,
            "node_modules/morph-icons/morph.pkg.json",
            "{\"name\": \"morph-icons\", \"js_entry\": \"src/index.mx\"}",
        );
        write(
            &root,
            "node_modules/morph-icons/src/index.mx",
            "export { SearchIcon } from './search.mx'\n",
        );
        write(
            &root,
            "node_modules/morph-icons/src/search.mx",
            "export function SearchIcon() { return (<svg viewBox=\"0 0 24 24\"><path d=\"M1 1\" /></svg>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 3, "{:?}", graph.all_paths().collect::<Vec<_>>());
        let entry = graph.entry_module().unwrap();
        assert!(
            entry.module_imports.iter().any(|(raw, target)| raw == "morph-icons"
                && target.ends_with("morph-icons/src/index.mx")),
            "{:?}",
            entry.module_imports
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bare_package_resolves_via_config_dependencies_and_subpath() {
        let root = scratch("bare_pkg_cfg");
        write(
            &root,
            "src/App.mx",
            "import { SearchIcon } from 'morph-icons/search'\n\
             export default function App() { return (<body><SearchIcon /></body>) }\n",
        );
        write(
            &root,
            "morph.config.json",
            "{\"name\": \"app\", \"dependencies\": {\"morph-icons\": \"vendor/morph-icons\"}}",
        );
        write(
            &root,
            "vendor/morph-icons/src/search.mx",
            "export function SearchIcon() { return (<span/>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 2, "{:?}", graph.all_paths().collect::<Vec<_>>());
        assert!(graph.all_paths().any(|p| p.ends_with("vendor/morph-icons/src/search.mx")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bare_package_resolves_from_installed_registry_package() {
        let root = scratch("installed_pkg");
        write(
            &root,
            "src/App.mx",
            "import { SearchIcon } from 'morph-icons'\n\
             export default function App() { return (<body><SearchIcon /></body>) }\n",
        );
        write(
            &root,
            "morph.config.json",
            "{\"name\": \"app\", \"dependencies\": {\"morph-icons\": \"^0.1.0\"}}",
        );
        write(
            &root,
            ".morph/packages/morph-icons@0.1.0/morph.pkg.json",
            "{\"name\": \"morph-icons\", \"version\": \"0.1.0\", \"js_entry\": \"src/index.mx\"}",
        );
        write(
            &root,
            ".morph/packages/morph-icons@0.1.0/src/index.mx",
            "export { SearchIcon } from './icons/search.mx'\n",
        );
        write(
            &root,
            ".morph/packages/morph-icons@0.1.0/src/icons/search.mx",
            "export function SearchIcon() { return (<span/>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        assert_eq!(graph.len(), 3, "{:?}", graph.all_paths().collect::<Vec<_>>());
        assert!(graph
            .all_paths()
            .any(|p| p.ends_with(".morph/packages/morph-icons@0.1.0/src/index.mx")));
        // Package modules take namespaces from the package prefix.
        let entry = graph.entry_module().unwrap();
        let target = &entry.module_imports[0].1;
        assert_eq!(graph.ns_path(target).unwrap(), "morph_icons::index");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bare_package_resolves_from_lock_pinned_version_and_file_dep() {
        let root = scratch("lock_pinned_pkg");
        write(
            &root,
            "src/App.mx",
            "import { SearchIcon } from 'morph-icons'\n\
             import { LocalIcon } from 'local-icons'\n\
             export default function App() { return (<body><SearchIcon /><LocalIcon /></body>) }\n",
        );
        write(
            &root,
            "morph.config.json",
            "{\"name\": \"app\", \"dependencies\": {\"morph-icons\": \"^0.1.0\", \"local-icons\": \"file:vendor/local-icons\"}}",
        );
        write(
            &root,
            "morph.lock",
            "{\"runtime\":{\"type\":\"cpp\",\"version\":\"0.5.0\",\"sha256\":\"x\",\"downloaded_at\":\"0\"},\"packages\":[{\"name\":\"morph-icons\",\"version\":\"0.1.0\",\"sha256\":\"y\"}]}",
        );
        for version in ["0.1.0", "0.2.0"] {
            write(
                &root,
                &format!(".morph/packages/morph-icons@{version}/morph.pkg.json"),
                &format!(
                    "{{\"name\": \"morph-icons\", \"version\": \"{version}\", \"js_entry\": \"src/index.mx\"}}"
                ),
            );
            write(
                &root,
                &format!(".morph/packages/morph-icons@{version}/src/index.mx"),
                "export function SearchIcon() { return (<span/>) }\n",
            );
        }
        write(
            &root,
            "vendor/local-icons/morph.pkg.json",
            "{\"name\": \"local-icons\", \"js_entry\": \"index.mx\"}",
        );
        write(
            &root,
            "vendor/local-icons/index.mx",
            "export function LocalIcon() { return (<span/>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        let paths: Vec<String> =
            graph.all_paths().map(|p| p.to_string_lossy().to_string()).collect();
        assert!(paths.iter().any(|p| p.ends_with("morph-icons@0.1.0/src/index.mx")), "{paths:?}");
        assert!(!paths.iter().any(|p| p.ends_with("morph-icons@0.2.0/src/index.mx")), "{paths:?}");
        assert!(paths.iter().any(|p| p.ends_with("vendor/local-icons/index.mx")), "{paths:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unused_barrel_reexports_are_pruned_from_graph() {
        let root = scratch("prune_barrel");
        write(
            &root,
            "src/App.mx",
            "import { SearchIcon } from 'morph-icons'\n\
             export default function App() { return (<body><SearchIcon /></body>) }\n",
        );
        write(
            &root,
            "node_modules/morph-icons/morph.pkg.json",
            "{\"name\": \"morph-icons\", \"js_entry\": \"src/index.mx\"}",
        );
        write(
            &root,
            "node_modules/morph-icons/src/index.mx",
            "export { SearchIcon } from './icons/search.mx'\n\
             export { CloseIcon } from './icons/close.mx'\n",
        );
        write(
            &root,
            "node_modules/morph-icons/src/icons/search.mx",
            "export function SearchIcon() { return (<span/>) }\n",
        );
        write(
            &root,
            "node_modules/morph-icons/src/icons/close.mx",
            "export function CloseIcon() { return (<span/>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        let paths: Vec<String> =
            graph.all_paths().map(|p| p.to_string_lossy().to_string()).collect();
        assert!(paths.iter().any(|p| p.ends_with("morph-icons/src/icons/search.mx")), "{paths:?}");
        assert!(
            !paths.iter().any(|p| p.ends_with("morph-icons/src/icons/close.mx")),
            "unused icon should be tree-shaken: {paths:?}"
        );
        let barrel = graph
            .order
            .iter()
            .find(|p| p.ends_with("morph-icons/src/index.mx"))
            .expect("barrel module kept");
        let barrel = graph.modules.get(barrel).unwrap();
        assert!(
            barrel.module_imports.iter().all(|(_, t)| !t.ends_with("close.mx")),
            "pruned target must not linger in module_imports: {:?}",
            barrel.module_imports
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn namespace_import_keeps_all_barrel_reexports() {
        let root = scratch("prune_namespace");
        write(
            &root,
            "src/App.mx",
            "import * as Icons from 'morph-icons'\n\
             export default function App() { return (<body><Icons.SearchIcon /></body>) }\n",
        );
        write(
            &root,
            "node_modules/morph-icons/morph.pkg.json",
            "{\"name\": \"morph-icons\", \"js_entry\": \"src/index.mx\"}",
        );
        write(
            &root,
            "node_modules/morph-icons/src/index.mx",
            "export { SearchIcon } from './icons/search.mx'\n\
             export { CloseIcon } from './icons/close.mx'\n",
        );
        write(
            &root,
            "node_modules/morph-icons/src/icons/search.mx",
            "export function SearchIcon() { return (<span/>) }\n",
        );
        write(
            &root,
            "node_modules/morph-icons/src/icons/close.mx",
            "export function CloseIcon() { return (<span/>) }\n",
        );
        let graph = resolve_graph(&root.join("src/App.mx"), &root).unwrap();
        let paths: Vec<String> =
            graph.all_paths().map(|p| p.to_string_lossy().to_string()).collect();
        assert!(paths.iter().any(|p| p.ends_with("search.mx")), "{paths:?}");
        assert!(paths.iter().any(|p| p.ends_with("close.mx")), "{paths:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn naming_errors_pinpoint_src_relative_paths() {
        let root = scratch("pinpoint");
        write(&root, "src/Bad-Dir/list.mx", "export function List() { return (<div/>) }");
        let base = root.join("src").canonicalize().unwrap_or(root.join("src"));
        let module = base.join("Bad-Dir/list.mx");
        let err = module_ns_segments_from_base(&base, &module).unwrap_err();
        assert!(err.contains("src/Bad-Dir/list.mx"), "{err}");
        assert!(err.contains("bad_dir"), "{err}");
        assert!(err.contains("mx-naming"), "{err}");
        assert!(err.contains("https://morph.levizr.com/docs/errors/mx-naming"), "{err}");
        assert!(!err.contains(&root.display().to_string()), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn route_group_namespaces_keep_inner_names() {
        let root = scratch("groupns");
        let base = root.join("src").canonicalize().unwrap_or(root.join("src"));
        // Only the parentheses are stripped; the group name stays.
        // `public` is a C++ keyword, so the segment takes the `_`
        // prefix every non-identifier segment takes.
        let module = base.join("(public)/(dashboard)/dashboard/route.mx");
        assert_eq!(
            module_ns_segments_from_base(&base, &module).unwrap(),
            vec!["_public", "dashboard", "dashboard", "route"]
        );
        assert_eq!(
            module_ns_path_from_base(&base, &base.join("(security)/auth/login/route.mx")).unwrap(),
            "security::auth::login::route"
        );
        // A group therefore collides with the plain folder of the same
        // name — the graph-level duplicate check reports both files.
        assert_eq!(
            module_ns_segments_from_base(&base, &base.join("(public)/x.mx")).unwrap(),
            module_ns_segments_from_base(&base, &base.join("public/x.mx")).unwrap()
        );
        // Parentheses are the only special characters allowed, and
        // only as one balanced pair around a lowercase inner name.
        for seg in [
            "(foo-bar)",
            "()",
            "((foo))",
            "(foo.bar)",
            "(foo",
            "foo)",
            "(foo bar)",
            "(Public)",
            "(fooBar2)",
        ] {
            let err =
                module_ns_segments_from_base(&base, &base.join(seg).join("route.mx")).unwrap_err();
            assert!(err.contains("not a valid route group"), "{seg}: {err}");
            assert!(err.contains("mx-naming"), "{seg}: {err}");
        }
        // Lowercase letters, digits, and underscores are accepted.
        assert_eq!(
            module_ns_segments_from_base(&base, &base.join("(group2)/(a_b)/route.mx")).unwrap(),
            vec!["group2", "a_b", "route"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
