use anyhow::{Context, Result};
use morph_config::{LockPackage, MorphLock, VersionFile};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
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

/// Default Morph package registry (`morph.levizr.com/registry`).
pub const DEFAULT_REGISTRY_URL: &str = "https://morph.levizr.com/registry";

const PACKAGE_ARCHIVE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const PACKAGE_EXTRACTED_MAX_BYTES: u64 = 256 * 1024 * 1024;
const PACKAGE_MAX_ENTRIES: usize = 10_000;

#[derive(Debug, serde::Deserialize)]
struct RegistryVersion {
    version: String,
    sha256: String,
    #[serde(rename = "tarballUrl")]
    tarball_url: String,
    #[serde(rename = "sizeBytes", default)]
    size_bytes: u64,
}

#[derive(Debug, serde::Deserialize)]
struct RegistryPackageResponse {
    #[serde(default)]
    versions: Vec<RegistryVersion>,
}

fn registry_base_url() -> String {
    std::env::var("MORPH_REGISTRY_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_string())
        .trim()
        .trim_end_matches('/')
        .to_string()
}

fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_' || b == b'-'
        })
}

fn http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(format!("morphc/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .context("failed to build HTTP client")
}

fn read_response_limited(
    mut resp: reqwest::blocking::Response,
    max_bytes: u64,
    url: &str,
) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes {
            anyhow::bail!("response from {url} is too large ({len} bytes; limit {max_bytes})");
        }
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = resp.read(&mut buf).with_context(|| format!("failed to read {url}"))?;
        if n == 0 {
            break;
        }
        if out.len() as u64 + n as u64 > max_bytes {
            anyhow::bail!("response from {url} exceeds {max_bytes} bytes");
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn fetch_registry_package(
    client: &reqwest::blocking::Client,
    registry_url: &str,
    name: &str,
) -> Result<RegistryPackageResponse> {
    let url = format!("{registry_url}/api/packages/{name}");
    let resp = client
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .with_context(|| format!("failed to contact package registry at {url}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("package registry returned HTTP {} for {name}", resp.status());
    }
    let bytes = read_response_limited(resp, 4 * 1024 * 1024, &url)?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid registry response for {name}"))
}

fn package_manifest(root: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(root.join("morph.pkg.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn package_manifest_entry_exists(root: &Path, manifest: &serde_json::Value) -> bool {
    for key in ["js_entry", "entry", "main"] {
        if let Some(entry) = manifest.get(key).and_then(|v| v.as_str()) {
            let rel = Path::new(entry);
            if rel.is_absolute()
                || rel.components().any(|c| !matches!(c, Component::Normal(_)))
                || !root.join(rel).is_file()
            {
                return false;
            }
        }
    }
    true
}

fn installed_package_matches(root: &Path, name: &str, version: &str) -> bool {
    let Some(manifest) = package_manifest(root) else {
        return false;
    };
    manifest.get("name").and_then(|v| v.as_str()) == Some(name)
        && manifest.get("version").and_then(|v| v.as_str()) == Some(version)
        && package_manifest_entry_exists(root, &manifest)
}

/// Extract a GitHub-style tarball, stripping its single top-level directory,
/// rejecting unsafe paths and links, with size limits.
fn extract_package_tar_gz(bytes: &[u8], dest: &Path) -> Result<()> {
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(gz);
    let mut entries = 0usize;
    let mut total_bytes = 0u64;
    for entry in archive.entries().context("invalid package archive")? {
        let mut entry = entry.context("invalid package archive entry")?;
        let entry_type = entry.header().entry_type();
        // GitHub archive tarballs start with a PAX global header
        // (`pax_global_header` carrying the commit SHA). It has no payload
        // file to extract; the tar crate surfaces it as an entry.
        if entry_type.is_pax_global_extensions() {
            continue;
        }
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            anyhow::bail!("package archive contains a link; links are not allowed");
        }
        if !entry_type.is_file() && !entry_type.is_dir() {
            anyhow::bail!("package archive contains an unsupported entry type");
        }
        entries += 1;
        if entries > PACKAGE_MAX_ENTRIES {
            anyhow::bail!("package archive contains too many entries");
        }
        let size = entry.header().size().context("invalid package archive entry size")?;
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > PACKAGE_EXTRACTED_MAX_BYTES {
            anyhow::bail!("package archive expands beyond the allowed size");
        }
        let path = entry.path().context("invalid package archive path")?.into_owned();
        if path.to_string_lossy().contains('\\') {
            anyhow::bail!("package archive contains an unsafe path");
        }
        if path.components().any(|c| !matches!(c, Component::Normal(_))) {
            anyhow::bail!("package archive contains an unsafe path: {}", path.display());
        }
        let mut comps = path.components();
        let Some(Component::Normal(_top)) = comps.next() else {
            continue;
        };
        let rel: PathBuf = comps.as_path().to_path_buf();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(&rel);
        if entry_type.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&out).with_context(|| format!("failed to extract {}", rel.display()))?;
        }
    }
    Ok(())
}

fn verify_package_tree(root: &Path, name: &str, version: &str) -> Result<()> {
    let manifest = package_manifest(root).with_context(|| {
        format!("downloaded package {name}@{version} has no valid morph.pkg.json at its root")
    })?;
    let manifest_name = manifest.get("name").and_then(|v| v.as_str());
    let manifest_version = manifest.get("version").and_then(|v| v.as_str());
    if manifest_name != Some(name) {
        anyhow::bail!(
            "package manifest name {:?} does not match requested package {name:?}",
            manifest_name.unwrap_or("")
        );
    }
    if manifest_version != Some(version) {
        anyhow::bail!(
            "package {name} manifest version {:?} does not match requested version {version:?}",
            manifest_version.unwrap_or("")
        );
    }
    if !package_manifest_entry_exists(root, &manifest) {
        anyhow::bail!("package {name}@{version} manifest points at a missing entry file");
    }
    Ok(())
}

fn install_one_package(
    client: &reqwest::blocking::Client,
    registry_url: &str,
    project_dir: &Path,
    name: &str,
    spec: &str,
) -> Result<LockPackage> {
    if !valid_package_name(name) {
        anyhow::bail!("invalid registry package name {name:?}");
    }
    let raw_req = spec.trim();
    let req = if raw_req.eq_ignore_ascii_case("latest") {
        semver::VersionReq::STAR
    } else {
        semver::VersionReq::parse(raw_req)
            .with_context(|| format!("invalid version requirement {raw_req:?} for {name}"))?
    };
    let pkg = fetch_registry_package(client, registry_url, name)
        .with_context(|| format!("failed to resolve {name}@{raw_req}"))?;
    let mut candidates: Vec<(semver::Version, RegistryVersion)> = pkg
        .versions
        .into_iter()
        .filter_map(|v| semver::Version::parse(&v.version).ok().map(|ver| (ver, v)))
        .collect();
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((version, meta)) = candidates.into_iter().find(|(v, _)| req.matches(v)) else {
        anyhow::bail!("no version of {name} matches {raw_req:?} in the registry");
    };
    let version_str = version.to_string();
    let expected_sha = meta.sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        anyhow::bail!("registry returned an invalid sha256 for {name}@{version_str}");
    }
    let dest = project_dir.join(".morph").join("packages").join(format!("{name}@{version_str}"));
    if installed_package_matches(&dest, name, &version_str) {
        return Ok(LockPackage {
            name: name.to_string(),
            version: version_str,
            sha256: expected_sha,
            tarball_url: meta.tarball_url,
        });
    }
    if meta.tarball_url.trim().is_empty() {
        anyhow::bail!("registry returned no tarball URL for {name}@{version_str}");
    }
    let resp = client
        .get(meta.tarball_url.trim())
        .send()
        .with_context(|| format!("failed to download {name}@{version_str}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("failed to download {name}@{version_str}: HTTP {}", resp.status());
    }
    let max_bytes = if meta.size_bytes == 0 {
        PACKAGE_ARCHIVE_MAX_BYTES
    } else {
        PACKAGE_ARCHIVE_MAX_BYTES.min(meta.size_bytes.saturating_add(1024 * 1024))
    };
    let bytes = read_response_limited(resp, max_bytes, meta.tarball_url.trim())?;
    let actual_sha = sha256_bytes(&bytes);
    if actual_sha != expected_sha {
        anyhow::bail!(
            "checksum mismatch for {name}@{version_str}: expected {expected_sha}, got {actual_sha}"
        );
    }

    let packages_dir = project_dir.join(".morph").join("packages");
    std::fs::create_dir_all(&packages_dir)?;
    let staging =
        packages_dir.join(format!(".staging-{name}-{version_str}-{}", std::process::id()));
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    std::fs::create_dir_all(&staging)?;
    let staged = (|| -> Result<()> {
        extract_package_tar_gz(&bytes, &staging)?;
        verify_package_tree(&staging, name, &version_str)
    })();
    if let Err(err) = staged {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest)
            .with_context(|| format!("failed to replace {}", dest.display()))?;
    }
    std::fs::rename(&staging, &dest).with_context(|| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("failed to move package into {}", dest.display())
    })?;
    Ok(LockPackage {
        name: name.to_string(),
        version: version_str,
        sha256: expected_sha,
        tarball_url: meta.tarball_url,
    })
}

/// A package requested explicitly on the CLI (`morph install morph-icons`
/// or `morph install morph-icons@^0.1.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageInstallRequest {
    pub name: String,
    /// Version requirement supplied after `@`; `None` means latest.
    pub spec: Option<String>,
}

/// Parse and validate a CLI package argument (`name` or `name@<requirement>`).
pub fn parse_package_install_request(input: &str) -> Result<PackageInstallRequest> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        anyhow::bail!("package name cannot be empty");
    }
    let (name, spec) = match trimmed.split_once('@') {
        Some((name, spec)) => {
            let spec = spec.trim();
            if spec.is_empty() {
                anyhow::bail!("missing version requirement after '@' in {input:?}");
            }
            (name.trim(), Some(spec.to_string()))
        }
        None => (trimmed, None),
    };
    if !valid_package_name(name) {
        anyhow::bail!(
            "invalid package name {name:?} (use lowercase letters, digits, '.', '_' or '-')"
        );
    }
    if let Some(spec) = &spec {
        if !spec.eq_ignore_ascii_case("latest") && semver::VersionReq::parse(spec).is_err() {
            anyhow::bail!("invalid version requirement {spec:?} for package {name:?}");
        }
    }
    Ok(PackageInstallRequest { name: name.to_string(), spec })
}

/// Install every registry dependency from `morph.config.json` into
/// `.morph/packages/<name>@<version>/`. Local path dependencies are left
/// alone (the resolver reads them in place). Returns lockfile records in
/// deterministic package-name order.
pub fn install_package_dependencies(
    project_dir: &Path,
    dependencies: &HashMap<String, String>,
) -> Result<Vec<LockPackage>> {
    let registry_url = registry_base_url();
    install_package_dependencies_with_registry(project_dir, dependencies, &registry_url)
}

fn install_package_dependencies_with_registry(
    project_dir: &Path,
    dependencies: &HashMap<String, String>,
    registry_url: &str,
) -> Result<Vec<LockPackage>> {
    let mut names: Vec<&String> = dependencies.keys().collect();
    names.sort();
    let mut client: Option<reqwest::blocking::Client> = None;
    let mut installed = Vec::new();
    for name in names {
        let spec = &dependencies[name];
        if !morph_config::is_registry_dependency_spec(spec) {
            continue;
        }
        if client.is_none() {
            client = Some(http_client()?);
        }
        let client_ref = client.as_ref().expect("client initialized");
        installed.push(install_one_package(client_ref, registry_url, project_dir, name, spec)?);
    }
    Ok(installed)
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
    packages: &[LockPackage],
) -> Result<()> {
    let lock = MorphLock {
        runtime: morph_config::LockRuntime {
            runtime_type: runtime_type.to_string(),
            version: version.to_string(),
            sha256: sha256.to_string(),
            downloaded_at: chrono_string(),
        },
        packages: packages.to_vec(),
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

    fn build_tar_gz(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            for (path, content) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, path, content.as_bytes()).unwrap();
            }
            builder.finish().unwrap();
        }
        gz.finish().unwrap()
    }

    struct TestResponse {
        status: u16,
        content_type: &'static str,
        body: Vec<u8>,
    }

    struct TestServer {
        base: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// Serve fixed paths on a local HTTP port; every response closes the
    /// connection so reqwest opens one per request.
    fn spawn_test_server(
        build_routes: impl FnOnce(&str) -> HashMap<String, TestResponse>,
    ) -> TestServer {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = build_routes(&base);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).ok();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, content_type, body) = match routes.get(path) {
                    Some(resp) => (resp.status, resp.content_type, resp.body.clone()),
                    None => (404, "text/plain", b"not found".to_vec()),
                };
                let reason = if status == 200 { "OK" } else { "Not Found" };
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        TestServer { base, stop, handle: Some(handle) }
    }

    #[test]
    fn parses_package_install_requests() {
        let req = parse_package_install_request("morph-icons").unwrap();
        assert_eq!(req.name, "morph-icons");
        assert_eq!(req.spec, None);

        let req = parse_package_install_request("morph-icons@^0.1.0").unwrap();
        assert_eq!(req.name, "morph-icons");
        assert_eq!(req.spec.as_deref(), Some("^0.1.0"));

        let req = parse_package_install_request("morph-icons@latest").unwrap();
        assert_eq!(req.spec.as_deref(), Some("latest"));

        assert!(parse_package_install_request("").is_err());
        assert!(parse_package_install_request("BadName").is_err());
        assert!(parse_package_install_request("morph-icons@").is_err());
        assert!(parse_package_install_request("morph-icons@not-a-range").is_err());
    }

    #[test]
    fn extract_package_skips_pax_global_header() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let pax = "52 comment=0123456789abcdef0123456789abcdef01234567\n";
            let mut pax_header = tar::Header::new_gnu();
            pax_header.set_entry_type(tar::EntryType::XGlobalHeader);
            pax_header.set_size(pax.len() as u64);
            pax_header.set_mode(0o644);
            pax_header.set_cksum();
            builder.append_data(&mut pax_header, "pax_global_header", pax.as_bytes()).unwrap();
            let files = [
                ("demo-1.0.0/morph.pkg.json", r#"{"name":"demo","version":"1.0.0"}"#),
                ("demo-1.0.0/src/index.mx", "export function A() { return (<span/>) }\n"),
            ];
            for (path, content) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, path, content.as_bytes()).unwrap();
            }
            builder.finish().unwrap();
        }
        let bytes = gz.finish().unwrap();
        let dest = scratch_dir("pax-extract");
        extract_package_tar_gz(&bytes, &dest).unwrap();
        assert!(dest.join("morph.pkg.json").is_file());
        assert!(dest.join("src/index.mx").is_file());
        assert!(!dest.join("pax_global_header").exists());
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn installs_registry_package_strips_top_level_and_verifies_sha() {
        let cwd = scratch_dir("pkg-install");
        let tarball = build_tar_gz(&[
            (
                "demo-1.0.0/morph.pkg.json",
                r#"{"name":"demo","version":"1.0.0","js_entry":"src/index.mx"}"#,
            ),
            ("demo-1.0.0/src/index.mx", "export { Thing } from './thing.mx'\n"),
            ("demo-1.0.0/src/thing.mx", "export function Thing() { return (<span/>) }\n"),
        ]);
        let sha = sha256_bytes(&tarball);
        let expected_sha = sha.clone();
        let tarball_len = tarball.len();
        let server = spawn_test_server(move |base| {
            let mut routes = HashMap::new();
            let metadata = format!(
                r#"{{"versions":[{{"version":"1.0.0","sha256":"{sha}","tarballUrl":"{base}/demo-1.0.0.tar.gz","sizeBytes":{tarball_len}}}]}}"#
            );
            routes.insert(
                "/api/packages/demo".to_string(),
                TestResponse {
                    status: 200,
                    content_type: "application/json",
                    body: metadata.into_bytes(),
                },
            );
            routes.insert(
                "/demo-1.0.0.tar.gz".to_string(),
                TestResponse { status: 200, content_type: "application/gzip", body: tarball },
            );
            routes
        });

        let deps = HashMap::from([("demo".to_string(), "^1.0.0".to_string())]);
        let installed =
            install_package_dependencies_with_registry(&cwd, &deps, &server.base).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].name, "demo");
        assert_eq!(installed[0].version, "1.0.0");
        assert_eq!(installed[0].sha256, expected_sha);
        let root = cwd.join(".morph/packages/demo@1.0.0");
        assert!(root.join("morph.pkg.json").is_file());
        assert!(root.join("src/index.mx").is_file());
        assert!(root.join("src/thing.mx").is_file());
        // Top-level GitHub archive directory was stripped.
        assert!(!cwd.join(".morph/packages/demo@1.0.0/demo-1.0.0").exists());
        // No staging dirs left behind.
        let leftovers: Vec<_> = std::fs::read_dir(cwd.join(".morph/packages"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with(".staging"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        write_lock_file(&cwd, "cpp", "0.5.0", "abc", &installed).unwrap();
        let lock = MorphLock::from_file(&cwd.join("morph.lock")).unwrap();
        assert_eq!(lock.packages, installed);
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[test]
    fn install_resolves_best_matching_semver_and_skips_local_deps() {
        let cwd = scratch_dir("pkg-version-select");
        let make_tarball = |version: &str| {
            build_tar_gz(&[
                (
                    &format!("demo-{version}/morph.pkg.json"),
                    &format!(
                        r#"{{"name":"demo","version":"{version}","js_entry":"src/index.mx"}}"#
                    ),
                ),
                (
                    &format!("demo-{version}/src/index.mx"),
                    "export function Thing() { return (<span/>) }\n",
                ),
            ])
        };
        let v010 = make_tarball("0.1.0");
        let v015 = make_tarball("0.1.5");
        let v020 = make_tarball("0.2.0");
        let entries = [
            ("0.1.0", sha256_bytes(&v010), v010.len()),
            ("0.1.5", sha256_bytes(&v015), v015.len()),
            ("0.2.0", sha256_bytes(&v020), v020.len()),
        ];
        let tarballs = [
            ("/demo-0.1.0.tar.gz", v010),
            ("/demo-0.1.5.tar.gz", v015),
            ("/demo-0.2.0.tar.gz", v020),
        ];
        let server = spawn_test_server(move |base| {
            let mut routes = HashMap::new();
            let versions: Vec<String> = entries
                .iter()
                .map(|(version, sha, len)| {
                    format!(
                        r#"{{"version":"{version}","sha256":"{sha}","tarballUrl":"{base}/demo-{version}.tar.gz","sizeBytes":{len}}}"#
                    )
                })
                .collect();
            routes.insert(
                "/api/packages/demo".to_string(),
                TestResponse {
                    status: 200,
                    content_type: "application/json",
                    body: format!(r#"{{"versions":[{}]}}"#, versions.join(",")).into_bytes(),
                },
            );
            for (path, body) in tarballs {
                routes.insert(
                    path.to_string(),
                    TestResponse { status: 200, content_type: "application/gzip", body },
                );
            }
            routes
        });

        let deps = HashMap::from([
            ("demo".to_string(), "^0.1.0".to_string()),
            ("local-thing".to_string(), "../local-thing".to_string()),
        ]);
        let installed =
            install_package_dependencies_with_registry(&cwd, &deps, &server.base).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].version, "0.1.5");
        assert!(cwd.join(".morph/packages/demo@0.1.5/src/index.mx").is_file());
        assert!(!cwd.join(".morph/packages/demo@0.1.0").exists());
        assert!(!cwd.join(".morph/packages/demo@0.2.0").exists());
        let _ = std::fs::remove_dir_all(&cwd);
    }

    #[test]
    fn install_rejects_checksum_mismatch_without_extracting() {
        let cwd = scratch_dir("pkg-bad-sha");
        let tarball = build_tar_gz(&[
            (
                "demo-1.0.0/morph.pkg.json",
                r#"{"name":"demo","version":"1.0.0","js_entry":"src/index.mx"}"#,
            ),
            ("demo-1.0.0/src/index.mx", "export function Thing() { return (<span/>) }\n"),
        ]);
        let tarball_len = tarball.len();
        let server = spawn_test_server(move |base| {
            let mut routes = HashMap::new();
            let metadata = format!(
                r#"{{"versions":[{{"version":"1.0.0","sha256":"{}","tarballUrl":"{base}/demo-1.0.0.tar.gz","sizeBytes":{tarball_len}}}]}}"#,
                "0".repeat(64)
            );
            routes.insert(
                "/api/packages/demo".to_string(),
                TestResponse {
                    status: 200,
                    content_type: "application/json",
                    body: metadata.into_bytes(),
                },
            );
            routes.insert(
                "/demo-1.0.0.tar.gz".to_string(),
                TestResponse { status: 200, content_type: "application/gzip", body: tarball },
            );
            routes
        });
        let deps = HashMap::from([("demo".to_string(), "1.0.0".to_string())]);
        let err =
            install_package_dependencies_with_registry(&cwd, &deps, &server.base).unwrap_err();
        assert!(format!("{err:#}").contains("checksum mismatch"), "{err:#}");
        assert!(!cwd.join(".morph/packages/demo@1.0.0").exists());
        let _ = std::fs::remove_dir_all(&cwd);
    }
}
