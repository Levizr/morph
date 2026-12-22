use anyhow::{Context, Result};
use colored::Colorize;
use morph_config::MorphConfig;
use std::path::{Path, PathBuf};

pub(crate) fn run(packages: Vec<String>) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let requests = packages
        .iter()
        .map(|arg| morph_cache::parse_package_install_request(arg))
        .collect::<Result<Vec<_>>>()?;
    run_with_dir_and_packages(&cwd, &requests)
}

pub(crate) fn run_with_dir(project_dir: &Path) -> Result<()> {
    run_with_dir_and_packages(project_dir, &[])
}

fn run_with_dir_and_packages(
    project_dir: &Path,
    requests: &[morph_cache::PackageInstallRequest],
) -> Result<()> {
    let config_path = project_dir.join("morph.config.json");
    let morph_dir = project_dir.join(".morph");

    if !config_path.exists() {
        anyhow::bail!(
            "morph.config.json not found in {}. Run `morph new` first.",
            project_dir.display()
        );
    }

    let mut config = MorphConfig::from_file(&config_path)?;
    config.validate()?;

    let runtime_type = config.runtime.runtime_type.clone();
    let version = config.runtime.version.clone();

    crate::logger::log_banner("Morph Install — Runtime Setup");

    crate::logger::log_step("Reading configuration");
    crate::logger::log_key("Runtime", &format!("{} v{}", runtime_type.cyan(), version.dimmed()));

    crate::logger::log_step("Checking global cache");
    let cached_dir = morph_cache::global_runtime_version_dir(&runtime_type, &version)?;

    // A matching nearby local runtime (the repo's own `runtime/cpp/`) wins
    // over the release cache: the working tree is newer than the last
    // tarball, and a stale cache must never shadow it (docs/dev/bugs#1).
    // `download_runtime` re-syncs the cache from local when they differ.
    let local_match = morph_cache::find_local_runtime(&runtime_type)
        .is_some_and(|(_, local_version)| local_version == version);

    if !local_match && morph_cache::is_runtime_cached(&runtime_type, &version) {
        crate::logger::log_success(&format!(
            "Found in cache: {}",
            cached_dir.display().to_string().dimmed()
        ));
    } else {
        if local_match {
            crate::logger::log_info(&format!(
                "Using local runtime for {} v{} (refreshing cache)...",
                runtime_type.cyan(),
                version.dimmed()
            ));
        } else {
            crate::logger::log_info(&format!(
                "Not cached, downloading {} v{}...",
                runtime_type.cyan(),
                version.dimmed()
            ));
        }
        let pb = crate::logger::spinner("Downloading runtime...");
        morph_cache::download_runtime(&runtime_type, &version).with_context(|| {
            pb.finish_and_clear();
            format!("failed to install runtime {runtime_type} v{version}")
        })?;
        pb.finish_and_clear();
        crate::logger::log_success("Download complete");
    }

    // Link to project .morph/runtime
    crate::logger::log_step("Linking runtime to project");
    std::fs::create_dir_all(&morph_dir)?;
    let project_runtime =
        morph_cache::link_runtime_to_project(&runtime_type, &version, &morph_dir)?;

    crate::logger::log_success(&format!(
        "Linked to {}",
        project_runtime.display().to_string().dimmed()
    ));

    // Install registry packages declared in morph.config.json, plus any
    // packages explicitly requested on the command line.
    let mut dependencies = config.dependencies.clone();
    for request in requests {
        let spec = request.spec.as_deref().unwrap_or("latest");
        dependencies.insert(request.name.clone(), spec.to_string());
    }

    crate::logger::log_step("Installing packages");
    let packages = morph_cache::install_package_dependencies(project_dir, &dependencies)
        .context("failed to install package dependencies")?;
    if packages.is_empty() {
        crate::logger::log_muted("No registry packages to install");
    } else {
        for pkg in &packages {
            crate::logger::log_success(&format!("{}@{}", pkg.name.cyan(), pkg.version.green()));
        }
    }

    if !requests.is_empty() {
        crate::logger::log_step("Updating configuration");
        let mut changed = false;
        for request in requests {
            let value = match request.spec.as_deref() {
                Some(spec) if !spec.eq_ignore_ascii_case("latest") => spec.to_string(),
                _ => {
                    let resolved =
                        packages.iter().find(|pkg| pkg.name == request.name).with_context(
                            || format!("failed to resolve installed version for {}", request.name),
                        )?;
                    format!("^{}", resolved.version)
                }
            };
            if config.dependencies.get(&request.name) != Some(&value) {
                config.dependencies.insert(request.name.clone(), value);
                changed = true;
            }
        }
        if changed {
            config
                .save(&config_path)
                .with_context(|| format!("failed to update {}", config_path.display()))?;
            crate::logger::log_success("Updated morph.config.json");
        } else {
            crate::logger::log_muted("Dependencies already up to date");
        }
    }

    // Write lock file
    crate::logger::log_step("Writing lock file");
    let sha = if cached_dir.join("manifest.json").exists() {
        let m: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(cached_dir.join("manifest.json"))?)?;
        m.get("sha256").and_then(|v| v.as_str()).unwrap_or("unknown").to_string()
    } else {
        "unknown".to_string()
    };

    morph_cache::write_lock_file(project_dir, &runtime_type, &version, &sha, &packages)?;
    crate::logger::log_success(&format!("Wrote {}", "morph.lock".cyan()));

    // Editor support is generated locally and stays in sync with this morphc
    // release (tsconfig.json, src/env.d.ts, node_modules/morph/index.d.ts).
    crate::logger::log_step("Writing editor support");
    let typings = crate::typings::write_project_files(project_dir)?;
    if typings.tsconfig_written {
        crate::logger::log_success(&format!("Created {}", "tsconfig.json".cyan()));
    }
    if typings.env_dts_written {
        crate::logger::log_success(&format!("Created {}", "src/env.d.ts".cyan()));
    }
    if typings.morph_dts_written || typings.morph_package_written {
        crate::logger::log_success(&format!("Updated {}", "node_modules/morph/index.d.ts".cyan()));
    }

    println!();
    crate::logger::log_success(&format!(
        "Runtime {} v{} installed!",
        runtime_type.cyan(),
        version.green().bold()
    ));
    println!("\n    {} {}", "→".dimmed(), "morph dev".cyan().bold());
    println!();

    // Check compatibility warning
    check_version_compatibility(&version);

    Ok(())
}

fn check_version_compatibility(runtime_version: &str) {
    let morphc_version = env!("CARGO_PKG_VERSION");
    let compat = crate::versions::check_compatibility(morphc_version, runtime_version);
    match compat {
        crate::versions::Compatibility::Deprecated => {
            crate::logger::log_warn(&format!(
                "Runtime v{runtime_version} is deprecated for morphc v{morphc_version}"
            ));
            crate::logger::log_bullet(&format!(
                "Run {} to update.",
                "morph update --runtime".yellow().bold()
            ));
            println!();
        }
        crate::versions::Compatibility::Incompatible => {
            crate::logger::log_error(&format!(
                "Runtime v{runtime_version} is incompatible with morphc v{morphc_version}"
            ));
            crate::logger::log_bullet(&format!(
                "Run {} or {}.",
                "morph update --runtime".yellow(),
                "morph update --self".yellow()
            ));
            println!();
        }
        _ => {}
    }
}

/// Helper: ensure runtime is installed for dev/build commands. Verifies the
/// project-linked runtime version matches morph.config.json, relinking from the
/// global cache when stale, and installing only if it is already cached.
pub(crate) fn ensure_runtime(project_dir: &Path) -> Result<PathBuf> {
    let config_path = project_dir.join("morph.config.json");
    if !config_path.exists() {
        anyhow::bail!("morph.config.json not found. Run `morph new` first.");
    }
    let config = MorphConfig::from_file(&config_path)?;
    let morph_dir = project_dir.join(".morph");
    let project_runtime = morph_dir.join("runtime");
    let (runtime_type, version) = (&config.runtime.runtime_type, &config.runtime.version);

    // Already linked with the exact version the config pins?
    if let Some(linked_version) = morph_cache::project_runtime_version(&morph_dir) {
        if &linked_version == version {
            // The link may point at a stale cache while the working tree
            // moved on — refresh and relink when they differ. Older projects
            // may also carry a copied `runtime/` directory; convert that to
            // the canonical symlink so future cache refreshes propagate.
            #[cfg(unix)]
            let stale_copy = !project_runtime.is_symlink();
            #[cfg(not(unix))]
            let stale_copy = false;
            if stale_copy || morph_cache::sync_cached_runtime_from_local(runtime_type, version)? {
                morph_cache::link_runtime_to_project(runtime_type, version, &morph_dir)?;
            }
            check_version_compatibility(version);
            return Ok(project_runtime);
        }
        crate::logger::log_info(&format!(
            "Linked runtime v{linked_version} does not match config v{version} — relinking..."
        ));
    } else {
        crate::logger::log_info("Runtime not linked, linking from cache...");
    }

    // A matching local runtime installs itself: sync the cache first so the
    // link below never points at a stale release tarball.
    let _ = morph_cache::sync_cached_runtime_from_local(runtime_type, version)?;

    if morph_cache::is_runtime_cached(runtime_type, version) {
        morph_cache::link_runtime_to_project(runtime_type, version, &morph_dir)?;
        check_version_compatibility(version);
        return Ok(project_runtime);
    }

    anyhow::bail!("Runtime {runtime_type} v{version} not installed. Run `morph install` first.");
}
