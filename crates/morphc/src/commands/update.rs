use anyhow::{Context, Result};
use colored::Colorize;
use morph_config::{MorphConfig, VersionFile};
use std::path::PathBuf;

pub(crate) fn run(runtime: bool, self_update: bool) -> Result<()> {
    if runtime && self_update {
        anyhow::bail!("choose either --runtime or --self, not both");
    }
    if !runtime && !self_update {
        return run_status();
    }
    if runtime {
        return run_runtime_update();
    }
    run_self_update()
}

#[derive(Debug, PartialEq, Eq)]
enum VersionStatus {
    UpToDate { current: String, latest: String },
    UpdateAvailable { current: String, latest: String },
    CheckFailed { current: String, error: String },
}

fn classify_version(current: &str, latest: Result<String, String>) -> VersionStatus {
    match latest {
        Ok(latest) if latest == current => {
            VersionStatus::UpToDate { current: current.to_string(), latest }
        }
        Ok(latest) => VersionStatus::UpdateAvailable { current: current.to_string(), latest },
        Err(error) => VersionStatus::CheckFailed { current: current.to_string(), error },
    }
}

fn manual_install_command(version: &str) -> String {
    format!("MORPH_VERSION={version} sh -c 'curl -fsSL https://morph.levizr.com/install.sh | sh'")
}

fn print_version_status(label: &str, status: &VersionStatus, update_command: &str) -> bool {
    match status {
        VersionStatus::UpToDate { current, latest } => {
            crate::logger::log_version(label, current, latest);
            true
        }
        VersionStatus::UpdateAvailable { current, latest } => {
            crate::logger::log_version(label, current, latest);
            println!();
            crate::logger::log_info(&format!(
                "New {} available: {}",
                label.to_lowercase(),
                format!("v{latest}").green().bold()
            ));
            crate::logger::log_bullet(&format!(
                "Run {} to update.",
                update_command.yellow().bold()
            ));
            true
        }
        VersionStatus::CheckFailed { current, error } => {
            crate::logger::log_version_check_failed(label, current, error);
            false
        }
    }
}

fn run_status() -> Result<()> {
    let morphc_version = env!("CARGO_PKG_VERSION");

    crate::logger::log_banner("Morph Update — Status");

    let cwd = std::env::current_dir()?;
    let config_path = cwd.join("morph.config.json");
    let config = if config_path.exists() {
        Some(MorphConfig::from_file(&config_path).with_context(|| {
            format!("failed to read project configuration {}", config_path.display())
        })?)
    } else {
        None
    };

    crate::logger::log_step("Versions");

    let morphc_status =
        classify_version(morphc_version, get_latest_morphc_version().map_err(|e| format!("{e:#}")));
    let mut checks_ok = print_version_status("morphc", &morphc_status, "morph update --self");

    let mut runtime_check_failed = false;
    if let Some(config) = &config {
        let runtime_status = classify_version(
            &config.runtime.version,
            get_latest_runtime_version(&config.runtime.runtime_type).map_err(|e| format!("{e:#}")),
        );
        checks_ok &= print_version_status("Runtime", &runtime_status, "morph update --runtime");
        runtime_check_failed = matches!(&runtime_status, VersionStatus::CheckFailed { .. });
    } else {
        crate::logger::log_version_not_configured(
            "Runtime",
            "no morph.config.json in this directory",
        );
    }

    if matches!(&morphc_status, VersionStatus::CheckFailed { .. }) {
        println!();
        crate::logger::log_info("Could not check the latest morphc version.");
        crate::logger::log_bullet(
            "Check your network connection and retry, or install a known version manually:",
        );
        crate::logger::log_muted(&manual_install_command("<version>"));
        crate::logger::log_dim("https://github.com/Levizr/morph/releases");
    }

    if runtime_check_failed {
        println!();
        crate::logger::log_info(
            "Could not check the latest runtime version. The project's pinned runtime is unchanged.",
        );
        crate::logger::log_bullet(
            "Check your network connection and retry `morph update --runtime`.",
        );
        crate::logger::log_bullet(
            "Or pick a published runtime from https://github.com/Levizr/morph/releases, update `runtime.version` in morph.config.json, and run `morph install`.",
        );
    }

    if config.is_none() {
        println!();
        crate::logger::log_info("No morph.config.json in the current directory.");
        crate::logger::log_bullet(
            "Run `morph new` to create a project, or run `morph update --runtime` inside an existing project.",
        );
    }

    if !checks_ok {
        println!();
        anyhow::bail!("could not check the latest versions; see guidance above");
    }

    println!();
    Ok(())
}

fn run_runtime_update() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let config_path = cwd.join("morph.config.json");

    if !config_path.exists() {
        anyhow::bail!(
            "morph.config.json not found in {}. Run `morph new` first, or run this command inside a Morph project.",
            cwd.display()
        );
    }

    let mut config = MorphConfig::from_file(&config_path).with_context(|| {
        format!("failed to read project configuration {}", config_path.display())
    })?;
    let current = config.runtime.version.clone();
    let runtime_type = config.runtime.runtime_type.clone();

    crate::logger::log_banner(&format!(
        "Morph Update — Runtime {} → {}",
        current.dimmed(),
        "latest".cyan()
    ));

    let latest = get_latest_runtime_version(&runtime_type).with_context(|| {
        format!(
            "could not check for a runtime update; the project remains pinned to runtime v{current}. Check your network connection and retry, or pick a published runtime from https://github.com/Levizr/morph/releases, update `runtime.version` in morph.config.json, and run `morph install`"
        )
    })?;

    if current == latest {
        crate::logger::log_success(&format!(
            "Runtime already at latest version {}",
            format!("v{current}").cyan().bold()
        ));
        println!();
        return Ok(());
    }

    crate::logger::log_step("Downloading");
    crate::logger::log_key("From", &format!("v{current}"));
    crate::logger::log_key("To", &format!("v{latest}"));

    let pb = crate::logger::spinner(&format!("Downloading runtime v{latest}..."));
    morph_cache::download_runtime(&runtime_type, &latest)?;
    pb.finish_and_clear();

    crate::logger::log_success("Download complete");

    // Update config
    crate::logger::log_step("Updating configuration");
    config.runtime.version = latest.clone();
    config.save(&config_path)?;
    crate::logger::log_success(&format!(
        "Updated {} from {} to {}",
        "morph.config.json".dimmed(),
        format!("v{current}").dimmed(),
        format!("v{latest}").green().bold()
    ));

    // Update morph.lock (keep previously installed package pins).
    let sha = "updated".to_string();
    let existing_packages = morph_config::MorphLock::from_file(&cwd.join("morph.lock"))
        .map(|lock| lock.packages)
        .unwrap_or_default();
    morph_cache::write_lock_file(&cwd, &runtime_type, &latest, &sha, &existing_packages)?;

    // Link to project
    crate::logger::log_step("Linking runtime");
    let morph_dir = cwd.join(".morph");
    std::fs::create_dir_all(&morph_dir)?;
    morph_cache::link_runtime_to_project(&runtime_type, &latest, &morph_dir)?;
    crate::logger::log_success("Runtime linked");

    // Show migration notes
    let version_file = PathBuf::from(format!("versions/runtime/{runtime_type}.json"));
    if version_file.exists() {
        if let Ok(vf) = VersionFile::from_file(&version_file) {
            crate::logger::log_step(&format!("Migration Notes (v{current} → v{latest})"));
            crate::logger::divider_thick();
            if vf.breaking {
                crate::logger::log_warn("Breaking changes!");
            } else {
                crate::logger::log_success("No breaking changes");
            }
            crate::logger::log_bullet(&vf.changelog.dimmed().to_string());
            println!();
            crate::logger::log_bullet(&format!(
                "Run {} to auto-fix deprecated patterns.",
                "morph check --migrate".yellow().bold()
            ));
            crate::logger::divider_thick();
        }
    }

    println!();
    crate::logger::log_success(&format!(
        "Restart {} to use new runtime.",
        "morph dev".cyan().bold()
    ));
    println!();

    Ok(())
}

fn run_self_update() -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");

    crate::logger::log_banner("Morph Update — Self");

    let latest = get_latest_morphc_version().with_context(|| {
        format!(
            "could not determine the latest morphc version; check your network connection or update manually with:\n      {}",
            manual_install_command("<version>")
        )
    })?;

    if current == latest {
        crate::logger::log_success(&format!(
            "morphc already at latest version {}",
            format!("v{current}").cyan().bold()
        ));
        println!();
        return Ok(());
    }

    crate::logger::log_step("Downloading");
    crate::logger::log_key("From", &format!("v{current}"));
    crate::logger::log_key("To", &format!("v{latest}"));

    let platform = detect_platform();
    let url = format!(
        "https://github.com/Levizr/morph/releases/download/v{}/morph-{}-{}.tar.gz",
        latest, platform.0, platform.1
    );

    crate::logger::log_key("Platform", &format!("{}-{}", platform.0, platform.1));
    crate::logger::log_dim(&url);

    let pb = crate::logger::spinner(&format!("Downloading morphc v{latest}..."));
    let result = download_and_install(&url);
    pb.finish_and_clear();
    if let Err(error) = result {
        println!();
        crate::logger::log_info("Self-update did not complete. Update manually:");
        crate::logger::log_muted(&manual_install_command(&latest));
        crate::logger::log_dim(&format!("https://github.com/Levizr/morph/releases/tag/v{latest}"));
        println!();
        return Err(error).context("self-update failed");
    }
    crate::logger::log_success("Updated! Run `morph --version` to verify.");

    println!();
    Ok(())
}

const fn detect_platform() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "windows"
    };
    let arch = if cfg!(target_arch = "x86_64") { "x64" } else { "arm64" };
    (os, arch)
}

fn download_and_install(url: &str) -> Result<()> {
    // Allow slow connections to finish the full release tarball; the 60s total
    // timeout this used to have aborted bodies mid-download ("error decoding
    // response body: operation timed out"). Still fail fast when connecting.
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .user_agent(format!("morphc/{}", env!("CARGO_PKG_VERSION")))
        .build()?;

    let bytes = download_verified(&client, url)?;

    let tmp =
        std::env::temp_dir().join(format!("morph-{}-update.tar.gz", env!("CARGO_PKG_VERSION")));
    std::fs::write(&tmp, &bytes)?;

    crate::logger::log_success(&format!("Downloaded to {}", tmp.display()));

    let gz = flate2::read::GzDecoder::new(bytes.as_slice());
    let mut archive = tar::Archive::new(gz);

    let tmp_dir = std::env::temp_dir().join("morph-update-extract");
    if tmp_dir.exists() {
        std::fs::remove_dir_all(&tmp_dir)?;
    }
    std::fs::create_dir_all(&tmp_dir)?;
    archive.unpack(&tmp_dir)?;

    let morph_bin = walkdir::WalkDir::new(&tmp_dir)
        .into_iter()
        .filter_map(std::result::Result::ok)
        .find(|e| {
            let name = e.file_name();
            ["morph", "morphc", "morph.exe", "morphc.exe"].iter().any(|n| name == *n)
        })
        .map(|e| e.path().to_path_buf());

    let Some(bin) = morph_bin else {
        anyhow::bail!("could not find a morph binary in the downloaded archive");
    };

    let dest = std::env::current_exe()?;
    replace_binary(&dest, &bin)?;

    crate::logger::log_success(&format!("Installed to {}", dest.display().to_string().dimmed()));

    Ok(())
}

/// Swap a freshly downloaded binary into `dest`.
///
/// The replacement is staged next to `dest` and moved into place with a
/// rename. Copying directly over `dest` fails with `ETXTBSY` on Unix (and a
/// sharing violation on Windows) because the current process is executing it.
fn replace_binary(dest: &std::path::Path, new_bin: &std::path::Path) -> Result<()> {
    let backup = dest.with_extension("backup");
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("morph");
    let staged = dest.with_file_name(format!(".{name}.new.{}", std::process::id()));

    let _ = std::fs::remove_file(&staged);
    std::fs::copy(new_bin, &staged)
        .with_context(|| format!("could not stage update at {}", staged.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&staged)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&staged, perms)?;
        let _ = std::fs::copy(dest, &backup);
        if let Err(error) = std::fs::rename(&staged, dest) {
            let _ = std::fs::remove_file(&staged);
            return Err(error).with_context(|| {
                format!("could not replace {} with the downloaded binary", dest.display())
            });
        }
    }

    #[cfg(windows)]
    {
        let _ = std::fs::remove_file(&backup);
        if let Err(error) = std::fs::rename(dest, &backup) {
            let _ = std::fs::remove_file(&staged);
            return Err(error)
                .with_context(|| format!("could not move current binary to {}", backup.display()));
        }
        if let Err(error) = std::fs::rename(&staged, dest) {
            let _ = std::fs::rename(&backup, dest);
            let _ = std::fs::remove_file(&staged);
            return Err(error).with_context(|| {
                format!("could not replace {} with the downloaded binary", dest.display())
            });
        }
    }

    Ok(())
}

/// Download a release asset and verify it against the release `checksums.txt`
/// when that file exists. Older releases predate checksums, so a missing file
/// is a warning rather than a hard failure.
fn download_verified(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let bytes = fetch_bytes(client, url)?;
    let filename = url.rsplit('/').next().unwrap_or_default();

    let Some((base, _)) = url.rsplit_once('/') else {
        return Ok(bytes);
    };
    let checksum_url = format!("{base}/checksums.txt");

    match fetch_bytes(client, &checksum_url) {
        Ok(list) => {
            let list = String::from_utf8_lossy(&list);
            let expected = morph_cache::find_checksum(&list, filename)
                .ok_or_else(|| anyhow::anyhow!("checksums.txt has no entry for {filename}"))?;
            let got = morph_cache::sha256_bytes(&bytes);
            if got != expected {
                anyhow::bail!("checksum mismatch for {filename}: expected {expected}, got {got}");
            }
            crate::logger::log_success("Checksum verified");
        }
        Err(_) => {
            crate::logger::log_warn("checksum file not available — skipping verification");
        }
    }

    Ok(bytes)
}

fn fetch_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client.get(url).send()?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {} for {}", resp.status(), url);
    }
    Ok(resp.bytes()?.to_vec())
}

fn get_latest_runtime_version(runtime_type: &str) -> Result<String> {
    morph_cache::fetch_latest_runtime_version(runtime_type)
        .with_context(|| format!("could not determine the latest {runtime_type} runtime version"))
}

fn get_latest_morphc_version() -> Result<String> {
    let local = PathBuf::from("versions/morphc/version.json");
    if local.exists() {
        let vf = VersionFile::from_file(&local)
            .with_context(|| format!("failed to read {}", local.display()))?;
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

    let json: serde_json::Value =
        resp.json().context("failed to decode GitHub releases response")?;
    let mut versions: Vec<semver::Version> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rel| rel.get("tag_name").and_then(|t| t.as_str()))
        .filter_map(|tag| tag.strip_prefix('v').and_then(|v| semver::Version::parse(v).ok()))
        .collect();
    versions.sort();

    versions.pop().map(|v| v.to_string()).context("no published morphc release found on GitHub")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_version_reports_update_available() {
        assert_eq!(
            classify_version("0.5.0", Ok("0.5.1".to_string())),
            VersionStatus::UpdateAvailable {
                current: "0.5.0".to_string(),
                latest: "0.5.1".to_string(),
            }
        );
    }

    #[test]
    fn classify_version_reports_up_to_date() {
        assert_eq!(
            classify_version("0.5.1", Ok("0.5.1".to_string())),
            VersionStatus::UpToDate { current: "0.5.1".to_string(), latest: "0.5.1".to_string() }
        );
    }

    #[test]
    fn failed_lookup_never_claims_up_to_date_or_update_available() {
        let status = classify_version("0.5.0", Err("offline".to_string()));
        assert_eq!(
            status,
            VersionStatus::CheckFailed {
                current: "0.5.0".to_string(),
                error: "offline".to_string(),
            }
        );
        match status {
            VersionStatus::CheckFailed { current, error } => {
                assert!(!current.contains("unknown"));
                assert!(!error.contains("unknown"));
            }
            other => panic!("expected CheckFailed, got {other:?}"),
        }
    }

    #[test]
    fn manual_fallback_uses_installer_url() {
        assert_eq!(
            manual_install_command("0.5.1"),
            "MORPH_VERSION=0.5.1 sh -c 'curl -fsSL https://morph.levizr.com/install.sh | sh'"
        );
        assert_eq!(
            manual_install_command("<version>"),
            "MORPH_VERSION=<version> sh -c 'curl -fsSL https://morph.levizr.com/install.sh | sh'"
        );
    }

    #[test]
    fn replace_binary_swaps_and_keeps_backup() {
        let dir = std::env::temp_dir().join(format!("morph-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("morph");
        let new_bin = dir.join("morph.new");
        std::fs::write(&dest, b"old").unwrap();
        std::fs::write(&new_bin, b"new").unwrap();

        replace_binary(&dest, &new_bin).unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        assert_eq!(std::fs::read(dest.with_extension("backup")).unwrap(), b"old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
