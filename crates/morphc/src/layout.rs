//! Project-local `.morph/` layout.
//!
//! One place owns the paths so build, dev, run, and init cannot drift:
//!
//! ```text
//! .morph/
//! ├── runtime -> ~/.morph/cache/runtimes/cpp/vX.Y.Z
//! ├── devtools.json
//! ├── cache/        fingerprints + CSS cache
//! ├── gen/          morphc-generated C++ (entry.cpp, src/app.cpp, include/morph/*)
//! ├── build/        per-profile build intermediates
//! └── bin/          per-profile runnable binaries
//! ```

use std::path::{Path, PathBuf};

pub(crate) const PROFILE_RELEASE: &str = "release";
/// Debug profile: `morph build` without `--release` lands here. Debug
/// binaries carry the agent inspection bridge (dev-only); release
/// binaries (`--release`) never do — the profile IS the gate.
pub(crate) const PROFILE_DEBUG: &str = "debug";
pub(crate) const LEGACY_OUTPUT: &str = ".morph/output";

pub(crate) struct ProjectLayout {
    root: PathBuf,
}

impl ProjectLayout {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub(crate) fn morph_dir(&self) -> PathBuf {
        self.root.join(".morph")
    }

    pub(crate) fn devtools_json(&self) -> PathBuf {
        self.morph_dir().join("devtools.json")
    }

    pub(crate) fn cache_dir(&self) -> PathBuf {
        self.morph_dir().join("cache")
    }

    pub(crate) fn css_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("css")
    }

    pub(crate) fn gen_dir(&self) -> PathBuf {
        self.morph_dir().join("gen")
    }

    pub(crate) fn gen_include_dir(&self) -> PathBuf {
        self.gen_dir().join("include")
    }

    pub(crate) fn gen_src_dir(&self) -> PathBuf {
        self.gen_dir().join("src")
    }

    pub(crate) fn build_dir(&self, profile: &str) -> PathBuf {
        self.morph_dir().join("build").join(profile)
    }

    pub(crate) fn bin_dir(&self, profile: &str) -> PathBuf {
        self.morph_dir().join("bin").join(profile)
    }

    /// Create the full skeleton. Empty `build/<profile>` and `bin/<profile>`
    /// directories are part of the contract even before a profile is used.
    pub(crate) fn ensure_skeleton(&self) -> std::io::Result<()> {
        for dir in [
            self.cache_dir(),
            self.css_cache_dir(),
            self.gen_include_dir().join("morph"),
            self.gen_src_dir(),
            self.build_dir("debug"),
            self.build_dir(PROFILE_RELEASE),
            self.bin_dir("debug"),
            self.bin_dir(PROFILE_RELEASE),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Resolve the final binary directory for a build profile (`"debug"` or
/// `"release"` — see [`PROFILE_DEBUG`]/[`PROFILE_RELEASE`]).
///
/// `--output` and an explicitly custom `output` config still win; the old
/// defaults (`.morph/output`, and the historical default config value
/// `.morph/bin/release`) mean "unspecified" and migrate to the selected
/// profile's `bin/<profile>` dir so existing projects get the new layout
/// without editing their config.
pub(crate) fn resolve_bin_dir(
    root: &Path,
    cli_output: Option<&str>,
    config_output: &str,
    profile: &str,
) -> PathBuf {
    let raw = match cli_output.map(str::trim).filter(|s| !s.is_empty()) {
        Some(output) => Some(output),
        None => {
            let configured = config_output.trim();
            if configured.is_empty()
                || configured == LEGACY_OUTPUT
                || configured == ".morph/bin/release"
                || configured == ".morph/bin/debug"
            {
                None
            } else {
                Some(configured)
            }
        }
    };
    match raw {
        Some(output) => normalize_output_dir(root.join(output)),
        None => ProjectLayout::new(root).bin_dir(profile),
    }
}

fn normalize_output_dir(path: PathBuf) -> PathBuf {
    if path.extension().is_none() {
        path
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("morph_layout_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_and_legacy_outputs_use_selected_profile_bin() {
        let root = scratch("default");
        let release = root.join(".morph/bin/release");
        let debug = root.join(".morph/bin/debug");
        // Historical default/legacy config values mean "unspecified":
        // the selected profile decides the directory.
        assert_eq!(
            resolve_bin_dir(&root, None, ".morph/bin/release", PROFILE_RELEASE),
            release
        );
        assert_eq!(
            resolve_bin_dir(&root, None, ".morph/output", PROFILE_RELEASE),
            release
        );
        assert_eq!(
            resolve_bin_dir(&root, None, ".morph/bin/release", PROFILE_DEBUG),
            debug
        );
        assert_eq!(
            resolve_bin_dir(&root, None, ".morph/bin/debug", PROFILE_DEBUG),
            debug
        );
        assert_eq!(resolve_bin_dir(&root, None, "", PROFILE_DEBUG), debug);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_output_wins() {
        let root = scratch("custom");
        assert_eq!(
            resolve_bin_dir(&root, Some("dist"), ".morph/output", PROFILE_DEBUG),
            root.join("dist")
        );
        assert_eq!(
            resolve_bin_dir(&root, None, "dist", PROFILE_RELEASE),
            root.join("dist")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skeleton_creates_profiles_and_generated_dirs() {
        let root = scratch("skeleton");
        let layout = ProjectLayout::new(root.clone());
        layout.ensure_skeleton().unwrap();
        for dir in [
            layout.cache_dir(),
            layout.css_cache_dir(),
            layout.gen_include_dir().join("morph"),
            layout.gen_src_dir(),
            layout.build_dir("debug"),
            layout.build_dir(PROFILE_RELEASE),
            layout.bin_dir("debug"),
            layout.bin_dir(PROFILE_RELEASE),
        ] {
            assert!(dir.is_dir(), "missing {}", dir.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
