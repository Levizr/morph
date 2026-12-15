use anyhow::{Context, Result};
use morph_config::{MorphLock, VersionFile};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Global cache root: ~/.morph/
pub fn global_cache_root() -> Result<PathBuf> {
    let home = dirs::home_dir().context("could not find home directory")?;
    Ok(home.join(".morph"))
}

pub fn global_runtimes_dir() -> Result<PathBuf> {
    Ok(global_cache_root()?.join("cache").join("runtimes"))
}

pub fn global_runtime_version_dir(runtime_type: &str, version: &str) -> Result<PathBuf> {
    Ok(global_runtimes_dir()?.join(runtime_type).join(format!("v{version}")))
}

/// Check if a runtime version is cached globally. The cached runtime is only
/// considered usable when its manifest records exactly the requested type and
/// version (an unknown/unmarked directory is never trusted for a pinned version).
pub fn is_runtime_cached(runtime_type: &str, version: &str) -> bool {
    match global_runtime_version_dir(runtime_type, version) {
        Ok(dir) => read_runtime_manifest(&dir, runtime_type).is_some_and(|v| v == version),
        Err(_) => false,
    }
}

/// Write a manifest inside cached runtime for verification
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RuntimeManifest {
    pub version: String,
    pub runtime_type: String,
    pub sha256: String,
    pub size: u64,
    pub cached_at: String,
}

/// Compute sha256 of a file
pub fn sha256_file(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Ok(hex::encode(h.finalize()))
}

/// Compute sha256 of bytes
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

/// Find the SHA-256 entry for `filename` in a `sha256sum`-style checksum list.
///
/// Accepts the usual `<hash>  <name>` format, optional `*` binary markers, and
/// paths that contain the file name.
pub fn find_checksum(list: &str, filename: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.rsplit('/').next().unwrap_or(name);
        let valid_hash = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit());
        (name == filename && valid_hash).then(|| hash.to_ascii_lowercase())
    })
}

/// Download runtime from GitHub Releases, resolving in order:
///   1. a *matching-version* nearby local `runtime/{type}/` (dev)
///   2. global cache `~/.morph/cache/runtimes/{type}/v{version}/` (version-verified)
///   3. GitHub Release tarball for the exact version
///
/// Local wins over cache on purpose: inside the Morph repo (or any checkout
/// shipping `runtime/cpp/`) the working tree is newer than the last release
/// tarball, and a stale cache must never shadow it (see docs/dev/bugs#1).
pub fn download_runtime(runtime_type: &str, version: &str) -> Result<PathBuf> {
    let cached_dir = global_runtime_version_dir(runtime_type, version)?;

    // Nearby local runtime — only when its version marker matches exactly.
    // Synced first so a stale cache never shadows the working tree.
    if let Some((local, local_version)) = find_local_runtime(runtime_type) {
        if local_version == version {
            if sync_cache_from_local(&local, &cached_dir, runtime_type, version)? {
                println!("  ℹ Using local runtime {} (v{})", local.display(), local_version);
            } else {
                println!("  ✓ Found in cache: {}", cached_dir.display());
            }
            return Ok(cached_dir);
        }
        println!(
            "  ℹ Found local runtime {} (v{}) but project needs v{} — skipping",
            local.display(),
            local_version,
            version
        );
    }

    if is_runtime_cached(runtime_type, version) {
        println!("  ✓ Found in cache: {}", cached_dir.display());
        return Ok(cached_dir);
    }

    // Download from GitHub
    let url = format!(
        "https://github.com/Levizr/morph/releases/download/runtime-{runtime_type}-v{version}/morph-runtime-{runtime_type}-v{version}.tar.gz"
    );

    println!("  Downloading {runtime_type} v{version} from GitHub...");
    println!("  URL: {url}");

    let bytes = download_bytes(&url).with_context(|| {
        format!(
            "failed to download runtime {runtime_type} v{version} — check that release exists or use a local runtime/"
        )
    })?;

    // Verify not HTML error page
    if bytes.starts_with(b"<!DOCTYPE") || bytes.starts_with(b"<html") {
        anyhow::bail!("download returned HTML (release not found): {url}");
    }

    // Verify against the published checksum list when available. Releases
    // published before checksums.txt existed fall back to a warning.
    let asset = format!("morph-runtime-{runtime_type}-v{version}.tar.gz");
    let checksum_url = format!(
        "https://github.com/Levizr/morph/releases/download/runtime-{runtime_type}-v{version}/checksums.txt"
    );
    match download_bytes(&checksum_url) {
        Ok(list) => {
            let list = String::from_utf8_lossy(&list);
            let expected = find_checksum(&list, &asset)
                .ok_or_else(|| anyhow::anyhow!("checksums.txt has no entry for {asset}"))?;
            let got = sha256_bytes(&bytes);
            if got != expected {
                anyhow::bail!("checksum mismatch for {asset}: expected {expected}, got {got}");
            }
            println!("  ✓ Checksum verified");
        }
        Err(_) => {
            println!("  ℹ checksum file not available — skipping verification");
        }
    }

    std::fs::create_dir_all(&cached_dir)?;
    extract_tar_gz(&bytes, &cached_dir)?;

    // Write manifest
    let manifest = RuntimeManifest {
        version: version.to_string(),
        runtime_type: runtime_type.to_string(),
        sha256: sha256_bytes(&bytes),
        size: bytes.len() as u64,
        cached_at: chrono_string(),
    };
    std::fs::write(cached_dir.join("manifest.json"), serde_json::to_string_pretty(&manifest)?)?;

    println!("  ✓ Cached to {}", cached_dir.display());
    Ok(cached_dir)
}

fn chrono_string() -> String {
    // Simple timestamp without chrono dependency
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("{}", d.as_secs()))
        .unwrap_or_default()
}

/// Find a nearby local `runtime/{type}/` directory that carries a version marker
/// (manifest.json). Returns the runtime path together with its declared version.
/// Only marked runtimes are eligible so a mismatched local copy is never used.
///
/// Public so `morph install` / `ensure_runtime` can prefer the working tree
/// over a stale release cache (see docs/dev/bugs#1).
pub fn find_local_runtime(runtime_type: &str) -> Option<(PathBuf, String)> {
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from(format!("runtime/{runtime_type}")),
        PathBuf::from(format!("../runtime/{runtime_type}")),
        PathBuf::from(format!("../../runtime/{runtime_type}")),
        PathBuf::from(format!("morph/runtime/{runtime_type}")),
    ];

    // Check executable-relative path (for installed binary)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join(format!("../runtime/{runtime_type}")));
            candidates.push(exe_dir.join(format!("../../runtime/{runtime_type}")));
            candidates.push(exe_dir.join(format!("../../../runtime/{runtime_type}")));
        }
    }

    // Check ancestors of current dir (up to 4 levels)
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur = cwd;
        for _ in 0..4 {
            candidates.push(cur.join(format!("runtime/{runtime_type}")));
            if let Some(parent) = cur.parent() {
                cur = parent.to_path_buf();
            } else {
                break;
            }
        }
    }

    for p in candidates {
        if p.is_dir() {
            if let Some(version) = read_runtime_manifest(&p, runtime_type) {
                return Some((p, version));
            }
        }
    }
    None
}

/// Read `manifest.json` from a runtime dir and return its version when the
/// recorded type matches `runtime_type`.
fn read_runtime_manifest(dir: &Path, runtime_type: &str) -> Option<String> {
    let content = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&content).ok()?;
    let ty = json.get("runtime_type").and_then(|v| v.as_str())?;
    let version = json.get("version").and_then(|v| v.as_str())?;
    if ty == runtime_type && !version.is_empty() {
        Some(version.to_string())
    } else {
        None
    }
}

/// Copy a matching local runtime into the global cache, replacing any stale
/// contents. The destination is cleared first so files removed from the
/// working tree (e.g. an old `core/node/style.h` layout) do not linger next
/// to the new tree.
fn cache_local_runtime(src: &Path, dest: &Path, runtime_type: &str, version: &str) -> Result<()> {
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    std::fs::create_dir_all(dest)?;

    // If src is a directory, copy contents
    if src.is_dir() {
        copy_dir_recursive(src, dest)?;
    }

    // Check if we actually copied something
    if !dest.exists() || std::fs::read_dir(dest)?.next().is_none() {
        // Create stub if local runtime is empty/missing
        std::fs::write(dest.join("README.md"), format!("# Morph Runtime {runtime_type} v{version} (stub)\n\nLocal runtime not yet populated. This is a placeholder.\n"))?;
    }

    let manifest = RuntimeManifest {
        version: version.to_string(),
        runtime_type: runtime_type.to_string(),
        sha256: "local".to_string(),
        size: 0,
        cached_at: chrono_string(),
    };
    std::fs::write(dest.join("manifest.json"), serde_json::to_string_pretty(&manifest)?)?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<()> {
    let walker = WalkDir::new(src).min_depth(1).into_iter().filter_entry(|entry| {
        !is_runtime_build_artifact(entry.path().strip_prefix(src).unwrap_or(Path::new("")))
    });
    for entry in walker {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        let dest_path = dest.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dest_path)?;
        } else {
            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &dest_path)?;
        }
    }
    Ok(())
}

/// Build outputs never belong in the shared runtime cache: the dev runtime
/// CMake tree (`dev/build`) and its binaries (`bin/`). `.morph/runtime`
/// symlinks here, so copying these would leak per-machine paths across
/// projects (and bloat every cache sync).
fn is_runtime_build_artifact(rel: &Path) -> bool {
    let mut components = rel.components();
    match components.next().and_then(|c| c.as_os_str().to_str()) {
        Some("bin") => true,
        Some("dev") => {
            components.next().and_then(|c| c.as_os_str().to_str()).is_some_and(|c| c == "build")
        }
        _ => false,
    }
}

/// Hash of a runtime tree excluding its `manifest.json`. Cache bookkeeping
/// differs between a working-tree copy (`sha256: "local"`, fresh timestamps)
/// and a release tarball even when every source file matches, so the marker
/// itself must not count toward staleness.
fn runtime_tree_hash(dir: &Path) -> String {
    if !dir.is_dir() {
        return String::new();
    }
    let mut entries: Vec<String> = Vec::new();
    let walker = WalkDir::new(dir).min_depth(1).into_iter().filter_entry(|entry| {
        let rel = entry.path().strip_prefix(dir).unwrap_or(Path::new(""));
        !is_runtime_build_artifact(rel)
    });
    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.file_type().is_dir() {
            continue;
        }
        let rel = match entry.path().strip_prefix(dir) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if rel == "manifest.json" {
            continue;
        }
        if rel.split('/').any(|c| c == ".git" || c.starts_with('.')) {
            continue;
        }
        let content = std::fs::read(entry.path()).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(&content);
        entries.push(format!("{}:{}", rel, hex::encode(h.finalize())));
    }
    entries.sort();
    sha256_string(&entries.join("\n"))
}

/// Copy `local` into `cached_dir` when the cached copy is missing, unmarked,
/// or content-different from the working tree. Returns true when the cache
/// was (re)written.
fn cache_dir_matches(dir: &Path, runtime_type: &str, version: &str) -> bool {
    read_runtime_manifest(dir, runtime_type).is_some_and(|v| v == version)
}

fn sync_cache_from_local(
    local: &Path,
    cached_dir: &Path,
    runtime_type: &str,
    version: &str,
) -> Result<bool> {
    let fresh = !cache_dir_matches(cached_dir, runtime_type, version)
        || runtime_tree_hash(local) != runtime_tree_hash(cached_dir);
    if fresh {
        cache_local_runtime(local, cached_dir, runtime_type, version)?;
    }
    Ok(fresh)
}

/// Refresh the global cache from a matching nearby local runtime when the
/// cached copy is missing or stale. Returns true when the cache was written.
/// No-op (false) when no local runtime matches `version`.
pub fn sync_cached_runtime_from_local(runtime_type: &str, version: &str) -> Result<bool> {
    let Some((local, local_version)) = find_local_runtime(runtime_type) else {
        return Ok(false);
    };
    if local_version != version {
        return Ok(false);
    }
    let cached_dir = global_runtime_version_dir(runtime_type, version)?;
    sync_cache_from_local(&local, &cached_dir, runtime_type, version)
}

fn download_bytes(url: &str) -> Result<Vec<u8>> {
    // Allow slow connections to finish the full release tarball; the 60s total
    // timeout this used to have aborted bodies mid-download ("error decoding
    // response body: operation timed out"). Still fail fast when connecting.
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .user_agent(format!("morphc/{}", env!("CARGO_PKG_VERSION")))
        .build()?;

    let resp = client.get(url).send()?;

    if !resp.status().is_success() {
        anyhow::bail!("HTTP {} for {}", resp.status(), url);
    }

    Ok(resp.bytes()?.to_vec())
}

fn extract_tar_gz(bytes: &[u8], dest: &Path) -> Result<()> {
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(gz);
    archive.unpack(dest)?;
    Ok(())
}

/// Link or copy global cache to project .morph/runtime
pub fn link_runtime_to_project(
    runtime_type: &str,
    version: &str,
    project_morph_dir: &Path,
) -> Result<PathBuf> {
    let cached_dir = global_runtime_version_dir(runtime_type, version)?;
    let project_runtime = project_morph_dir.join("runtime");

    // Remove existing
    if project_runtime.exists() {
        if project_runtime.is_symlink() {
            std::fs::remove_file(&project_runtime)?;
        } else {
            std::fs::remove_dir_all(&project_runtime)?;
        }
    }

    // Try symlink, fallback to copy
    #[cfg(unix)]
    {
        if std::os::unix::fs::symlink(&cached_dir, &project_runtime).is_ok() {
            return Ok(project_runtime);
        }
    }

    // Fallback: copy
    copy_dir_recursive(&cached_dir, &project_runtime)?;
    Ok(project_runtime)
}

/// Fetch the latest published `{runtime_type}` runtime version. Reads the local
/// `versions/runtime/{type}.json` when present (repo/dev use), otherwise falls
/// back to the GitHub Releases API filtered by `runtime-{type}-v` tags, picking
/// the highest semver.
pub fn fetch_latest_runtime_version(runtime_type: &str) -> Result<String> {
    let local_version_file = PathBuf::from(format!("versions/runtime/{runtime_type}.json"));
    if local_version_file.exists() {
        let vf = VersionFile::from_file(&local_version_file)?;
        return Ok(vf.version);
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(format!("morphc/{}", env!("CARGO_PKG_VERSION")))
        .build()?;

    let url = "https://api.github.com/repos/Levizr/morph/releases?per_page=100";
    let resp = client
        .get(url)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .context("failed to request GitHub releases")?;

    if !resp.status().is_success() {
        anyhow::bail!("GitHub API returned HTTP {} for {}", resp.status(), url);
    }

    let releases: serde_json::Value =
        resp.json().context("failed to decode GitHub releases response")?;
    let prefix = format!("runtime-{runtime_type}-v");
    let mut versions: Vec<semver::Version> = releases
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rel| rel.get("tag_name").and_then(|t| t.as_str()))
        .filter_map(|tag| {
            let v = tag.strip_prefix(&prefix)?;
            semver::Version::parse(v).ok()
        })
        .collect();

    versions.sort();

    versions
        .pop()
        .map(|v| v.to_string())
        .with_context(|| format!("no published releases for runtime {runtime_type}"))
}

/// Version of the runtime currently linked into a project (`<dir>/runtime`),
/// read from its manifest marker. `None` when unlinked or unmarked.
pub fn project_runtime_version(project_morph_dir: &Path) -> Option<String> {
    let runtime = project_morph_dir.join("runtime");
    if !runtime.is_dir() {
        return None;
    }
    read_runtime_manifest(&runtime, "cpp").or_else(|| read_runtime_manifest(&runtime, "rust"))
}

/// Check if project has runtime installed
pub fn is_project_runtime_installed(project_morph_dir: &Path) -> bool {
    let runtime = project_morph_dir.join("runtime");
    runtime.exists()
        && (runtime.join("manifest.json").exists()
            || runtime.join("include").exists()
            || runtime.join("morph_api.h").exists()
            || std::fs::read_dir(&runtime).is_ok_and(|mut d| d.next().is_some()))
}

/// Hash all files under `dir` (relative path + content). Returns an empty
/// string if the directory does not exist. Hidden/.git contents are skipped so
/// unrelated files (e.g. cached build artifacts) don't force rebuilds.
pub fn hash_tree(dir: &Path) -> String {
    if !dir.is_dir() {
        return String::new();
    }
    let mut entries: Vec<String> = Vec::new();
    for entry in WalkDir::new(dir).follow_links(false).min_depth(1) {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.file_type().is_dir() {
            continue;
        }
        let rel = match entry.path().strip_prefix(dir) {
            Ok(r) => r.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if rel.split('/').any(|c| c == ".git" || c.starts_with('.')) {
            continue;
        }
        let content = std::fs::read(entry.path()).unwrap_or_default();
        let mut h = Sha256::new();
        h.update(&content);
        entries.push(format!("{}:{}", rel, hex::encode(h.finalize())));
    }
    entries.sort();
    sha256_string(&entries.join("\n"))
}

/// Project cache dir: `<cwd>/.morph/cache`. Fingerprints and generated
/// intermediate state live here so `.morph/` has one cache root.
pub fn project_cache_dir(cwd: &Path) -> PathBuf {
    cwd.join(".morph").join("cache")
}

fn project_codegen_fingerprint_path(cwd: &Path) -> PathBuf {
    project_cache_dir(cwd).join("codegen.fingerprint")
}

fn project_build_fingerprint_path(cwd: &Path) -> PathBuf {
    project_cache_dir(cwd).join("build.fingerprint")
}

/// Compute sha256 of a string
pub fn sha256_string(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

/// Compose a fingerprint over a set of (relative_path, content) inputs.
///
/// The hashes are fed through a final digest so file additions/removals and
/// ordering changes are reflected. `inputs` earlier in the slice must map to
/// distinct paths; content may be empty for files that were deleted.
pub fn fingerprint_inputs(inputs: &[(&str, &str)]) -> String {
    let mut entries: Vec<String> =
        inputs.iter().map(|(p, c)| format!("{}:{}\n", p, sha256_string(c))).collect();
    entries.sort();
    sha256_string(&entries.join(""))
}

/// Read the previously stored build fingerprint, if any.
pub fn read_stored_fingerprint(cwd: &Path) -> Option<String> {
    std::fs::read_to_string(project_build_fingerprint_path(cwd)).ok().map(|s| s.trim().to_string())
}

/// Store the build fingerprint under `<cwd>/.morph/cache/build.fingerprint`.
pub fn write_stored_fingerprint(cwd: &Path, fingerprint: &str) -> Result<()> {
    let path = project_build_fingerprint_path(cwd);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, fingerprint)?;
    Ok(())
}

/// Read the previously stored codegen fingerprint, if any.
///
/// Layout is `{hash}\n{emitted rel path}\n...`: the first line is the hash
/// over all codegen inputs, the rest are the generated files (relative to
/// `.morph/gen`) that hash covered. A missing line set means nothing was
/// recorded yet.
pub fn read_stored_codegen(cwd: &Path) -> Option<(String, Vec<String>)> {
    let content = std::fs::read_to_string(project_codegen_fingerprint_path(cwd)).ok()?;
    let mut lines = content.lines();
    let hash = lines.next()?.trim().to_string();
    if hash.is_empty() {
        return None;
    }
    let files: Vec<String> =
        lines.map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    Some((hash, files))
}

/// Store the codegen fingerprint plus the emitted file list (paths relative
/// to `.morph/gen`) under `<cwd>/.morph/cache/codegen.fingerprint`.
pub fn write_stored_codegen(cwd: &Path, fingerprint: &str, emitted: &[String]) -> Result<()> {
    let path = project_codegen_fingerprint_path(cwd);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = String::from(fingerprint.trim());
    out.push('\n');
    for f in emitted {
        let f = f.trim();
        if !f.is_empty() {
            out.push_str(f);
            out.push('\n');
        }
    }
    std::fs::write(path, out)?;
    Ok(())
}

/// Create morph.lock file
pub fn write_lock_file(
    project_dir: &Path,
    runtime_type: &str,
    version: &str,
    sha256: &str,
) -> Result<()> {
    let lock = MorphLock {
        runtime: morph_config::LockRuntime {
            runtime_type: runtime_type.to_string(),
            version: version.to_string(),
            sha256: sha256.to_string(),
            downloaded_at: chrono_string(),
        },
        generated_by: format!("morphc {}", env!("CARGO_PKG_VERSION")),
        generated_at: chrono_string(),
    };
    let path = project_dir.join("morph.lock");
    std::fs::write(&path, serde_json::to_string_pretty(&lock)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("morph-cache-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn codegen_fingerprint_round_trip() {
        let cwd = scratch_dir("codegen");
        assert!(read_stored_codegen(&cwd).is_none());
        write_stored_codegen(
            &cwd,
            "abc123",
            &["entry.cpp".to_string(), "src/extra.ts.cpp".to_string()],
        )
        .expect("write");
        let (hash, files) = read_stored_codegen(&cwd).expect("read");
        assert_eq!(hash, "abc123");
        assert_eq!(files, vec!["entry.cpp".to_string(), "src/extra.ts.cpp".to_string()]);
        assert!(cwd.join(".morph/cache/codegen.fingerprint").exists());
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[test]
    fn codegen_fingerprint_rejects_empty_hash() {
        let cwd = scratch_dir("codegen-empty");
        write_stored_codegen(&cwd, "", &[]).expect("write");
        assert!(read_stored_codegen(&cwd).is_none());
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[test]
    fn build_fingerprint_round_trip() {
        let cwd = scratch_dir("build");
        assert!(read_stored_fingerprint(&cwd).is_none());
        write_stored_fingerprint(&cwd, "deadbeef").expect("write");
        assert_eq!(read_stored_fingerprint(&cwd).as_deref(), Some("deadbeef"));
        assert!(cwd.join(".morph/cache/build.fingerprint").exists());
        let _ = std::fs::remove_dir_all(&cwd);
    }

    fn write_tree(dir: &Path, files: &[(&str, &str)]) {
        for (rel, content) in files {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
    }

    #[test]
    fn local_sync_clears_stale_cached_files() {
        // Regression for docs/dev/bugs#1: a cached release with the old
        // layout (core/node/style.h) must not survive a sync from the new
        // working tree (style/style.h).
        let root = scratch_dir("local-wins");
        let local = root.join("local");
        let cached = root.join("cached");
        write_tree(
            &local,
            &[("style/style.h", "new"), ("manifest.json", r#"{"version":"0.5.0"}"#)],
        );
        write_tree(
            &cached,
            &[
                ("core/node/style.h", "old"),
                ("manifest.json", r#"{"version":"0.5.0","runtime_type":"cpp"}"#),
            ],
        );
        assert!(sync_cache_from_local(&local, &cached, "cpp", "0.5.0").unwrap());
        assert!(!cached.join("core/node/style.h").exists(), "stale file removed");
        assert_eq!(std::fs::read_to_string(cached.join("style/style.h")).unwrap(), "new");
        assert!(is_runtime_cached_for_dir(&cached, "cpp", "0.5.0"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_sync_skips_identical_trees() {
        let root = scratch_dir("local-fresh");
        let local = root.join("local");
        let cached = root.join("cached");
        write_tree(&local, &[("style/style.h", "same")]);
        write_tree(&cached, &[("style/style.h", "same")]);
        std::fs::write(
            cached.join("manifest.json"),
            r#"{"version":"0.5.0","runtime_type":"cpp","sha256":"local","size":0,"cached_at":"1"}"#,
        )
        .unwrap();
        assert!(!sync_cache_from_local(&local, &cached, "cpp", "0.5.0").unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_sync_skips_dev_build_artifacts() {
        let root = scratch_dir("local-build-artifacts");
        let local = root.join("local");
        let cached = root.join("cached");
        write_tree(
            &local,
            &[
                ("dev/main.cpp", "source"),
                ("dev/build/CMakeCache.txt", "machine-specific"),
                ("bin/morph_devrt", "binary"),
            ],
        );
        assert!(sync_cache_from_local(&local, &cached, "cpp", "0.5.0").unwrap());
        assert!(cached.join("dev/main.cpp").exists());
        assert!(!cached.join("dev/build").exists(), "cmake tree must not be cached");
        assert!(!cached.join("bin").exists(), "dev binary must not be cached");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tree_hash_ignores_manifest_bookkeeping() {
        let root = scratch_dir("tree-hash");
        let a = root.join("a");
        let b = root.join("b");
        write_tree(&a, &[("node.h", "x"), ("manifest.json", r#"{"sha256":"local"}"#)]);
        write_tree(
            &b,
            &[("node.h", "x"), ("manifest.json", r#"{"sha256":"abc","cached_at":"9"}"#)],
        );
        assert_eq!(runtime_tree_hash(&a), runtime_tree_hash(&b));
        write_tree(&b, &[("node.h", "y")]);
        assert_ne!(runtime_tree_hash(&a), runtime_tree_hash(&b));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checksum_list_parsing() {
        let list = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  morph-linux-x64.tar.gz
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *morph-windows-x64.tar.gz
cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc  ./dist/morph-macos-arm64.tar.gz
not-a-hash  morph-broken.tar.gz
";
        assert_eq!(find_checksum(list, "morph-linux-x64.tar.gz"), Some("a".repeat(64)));
        assert_eq!(find_checksum(list, "morph-windows-x64.tar.gz"), Some("b".repeat(64)));
        assert_eq!(find_checksum(list, "morph-macos-arm64.tar.gz"), Some("c".repeat(64)));
        assert_eq!(find_checksum(list, "morph-broken.tar.gz"), None);
        assert_eq!(find_checksum(list, "missing.tar.gz"), None);
    }

    /// Manifest check against an explicit dir (the global helper reads the
    /// shared `~/.morph` cache, which tests must not touch).
    fn is_runtime_cached_for_dir(dir: &Path, runtime_type: &str, version: &str) -> bool {
        cache_dir_matches(dir, runtime_type, version)
    }
}
