use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowConfig {
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_title")]
    pub title: String,
    /// Owner window id/route, or `""` for none (independent top-level —
    /// the browser/Electron default; ownership is always explicit).
    /// Resolved to a WID at lowering; `"auto"` means most-recently-focused.
    #[serde(default)]
    pub parent: String,
    /// Modal windows block every other window's close while open.
    /// Requires a resolvable parent (hard error without one).
    #[serde(default)]
    pub modal: bool,
    /// Presentation role (`""`/`"default"`/`"dialog"`/`"popup"`).
    /// Hints only — never gates behavior. Parsed via `WindowRole`.
    #[serde(default)]
    pub role: String,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            title: "Morph App".to_string(),
            parent: String::new(),
            modal: false,
            role: String::new(),
        }
    }
}

/// Window presentation role: interned int at codegen, window-manager
/// hints only. New roles are additive (`3, 4, …`) — behavior comes from
/// `parent` + `modal`, never from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowRole {
    #[default]
    Default = 0,
    Dialog = 1,
    Popup = 2,
}

impl WindowRole {
    /// Parse a role literal. Empty means default. Unknown roles are hard
    /// errors — roles are a closed set, so anything else is a typo.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "" | "default" => Ok(Self::Default),
            "dialog" => Ok(Self::Dialog),
            "popup" => Ok(Self::Popup),
            other => anyhow::bail!(
                "unknown window role {other:?} (expected \"default\", \"dialog\", or \"popup\")"
            ),
        }
    }

    pub const fn as_int(self) -> i32 {
        self as i32
    }
}

const fn default_width() -> u32 {
    800
}
const fn default_height() -> u32 {
    600
}
fn default_title() -> String {
    "Morph App".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildConfig {
    #[serde(default)]
    pub wayland: bool,
    #[serde(default)]
    pub system_freetype: bool,
    #[serde(default = "default_true")]
    pub upx: bool,
    #[serde(default)]
    pub upx_version: String,
    /// Extra UPX flags (e.g. `["--ultra-brute"]`). Empty = built-in
    /// default (`--lzma`). Full control — passed through verbatim.
    #[serde(default)]
    pub upx_flags: Vec<String>,
    #[serde(default)]
    pub cxx: String,
    #[serde(default)]
    pub dev_cxx: String,
    #[serde(default)]
    pub cmake: String,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            wayland: false,
            system_freetype: false,
            upx: true,
            upx_version: String::new(),
            upx_flags: Vec::new(),
            cxx: String::new(),
            dev_cxx: String::new(),
            cmake: String::new(),
        }
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_runtime_type")]
    #[serde(rename = "type")]
    pub runtime_type: String,
    #[serde(default = "default_runtime_version")]
    pub version: String,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self { runtime_type: "cpp".to_string(), version: "0.5.0".to_string() }
    }
}

fn default_runtime_type() -> String {
    "cpp".to_string()
}
fn default_runtime_version() -> String {
    "0.5.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NativeConfig {
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub library_dirs: Vec<String>,
    #[serde(default)]
    pub libraries: Vec<String>,
    #[serde(default)]
    pub cflags: Vec<String>,
    #[serde(default)]
    pub ldflags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LintConfig {
    #[serde(default)]
    pub disable: Vec<String>,
    #[serde(default)]
    pub severities: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NavigationConfig {
    /// Page-cache policy: `0` (default, destroy on leave), `N` (keep N
    /// last pages, LRU), or `"all"` (unbounded). Cached pages hold tree +
    /// state only — window chrome is always freed.
    #[serde(default)]
    pub cache: PageCache,
}

/// `navigation.cache` value: a count or the `"all"` keyword.
///
/// Numbers and strings share one key, so the enum is untagged; unknown
/// strings fail at `capacity()` with the offending value (not silently
/// defaulted).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PageCache {
    Count(u32),
    Keyword(String),
}

impl Default for PageCache {
    fn default() -> Self {
        Self::Count(0)
    }
}

impl PageCache {
    /// Generated-code capacity: `0` = caching off, `N` = LRU cap,
    /// `-1` = unbounded (`"all"`).
    pub fn capacity(&self) -> Result<i64> {
        match self {
            Self::Count(n) => Ok(i64::from(*n)),
            Self::Keyword(s) if s == "all" => Ok(-1),
            Self::Keyword(s) => anyhow::bail!(
                "navigation.cache must be 0, a positive integer, or \"all\" (found {s:?})"
            ),
        }
    }
}

/// Build-target OS for backend support checks: `MORPH_BUILD_TARGET`
/// (cross builds — e.g. "windows" or "x86_64-w64-mingw32" from a Linux
/// host) when set, else the compile-time host OS. Mirrors the
/// normalization in morph-build's `platform::build_target`.
pub fn build_target_os() -> &'static str {
    let raw = std::env::var("MORPH_BUILD_TARGET").unwrap_or_default();
    let raw = raw.trim().to_ascii_lowercase();
    if raw.contains("windows") {
        "windows"
    } else if raw.contains("macos") || raw.contains("darwin") {
        "macos"
    } else if raw.contains("linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// One graphics backend name from `graphics.fallback`.
///
/// `OpenGL` is Morph's own implementation (`GLRenderer`) — it is not sokol.
/// The other variants are provided by sokol_gfx, exactly one of them per
/// binary (sokol backends are compile-time selected and share symbols, so
/// multi-backend fallback lives in Morph's layer: Morph OpenGL can always
/// ride along and win at startup probe time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GfxBackend {
    OpenGL,
    Metal,
    DirectX11,
    WebGPU,
    Vulkan,
    /// sokol's own OpenGL backend (`SOKOL_GLCORE`) — the Phase 2 parity
    /// backend. Internal/dev name (`"glcore"`, alias `"sokol-opengl"`):
    /// proves the sokol present path against Morph's GL renderer on a
    /// shared GLFW GL context before the native backends land.
    GLCore,
}

impl GfxBackend {
    /// Canonical config name (also the build-log spelling).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenGL => "opengl",
            Self::Metal => "metal",
            Self::DirectX11 => "directx11",
            Self::WebGPU => "webgpu",
            Self::Vulkan => "vulkan",
            Self::GLCore => "glcore",
        }
    }

    /// Parse one chain entry (case-insensitive; `d3d11` aliases
    /// `directx11`). `"auto"` is not a backend — it expands per OS in
    /// [`GraphicsConfig::chain`] — so it parses to `None` here, as does any
    /// unknown name.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "opengl" => Some(Self::OpenGL),
            "metal" => Some(Self::Metal),
            "directx11" | "d3d11" => Some(Self::DirectX11),
            "webgpu" => Some(Self::WebGPU),
            "vulkan" => Some(Self::Vulkan),
            "glcore" | "sokol-opengl" => Some(Self::GLCore),
            _ => None,
        }
    }

    /// True when sokol provides this backend natively on the host OS.
    /// WebGPU is web-first (sokol_gfx native WebGPU is deferred), so it is
    /// never the compiled backend for a desktop build. Morph's OpenGL is
    /// supported everywhere but is not a sokol backend. `GLCore` rides a
    /// GLFW GL context, which exists on every desktop OS.
    pub fn sokol_supported_on_host(self) -> bool {
        let target = build_target_os();
        match self {
            Self::OpenGL | Self::WebGPU => false,
            Self::Metal => target == "macos",
            Self::DirectX11 => target == "windows",
            Self::Vulkan => matches!(target, "linux" | "windows"),
            Self::GLCore => matches!(target, "linux" | "macos" | "windows"),
        }
    }

    /// Whether this backend can be selected at all on the host OS (Morph's
    /// OpenGL everywhere; sokol backends per [`Self::sokol_supported_on_host`]).
    pub fn supported_on_host(self) -> bool {
        self == Self::OpenGL || self.sokol_supported_on_host()
    }
}

/// `graphics` config: the ordered backend fallback chain.
///
/// Unset (or an empty `fallback` list) means `["opengl"]` — Morph's own
/// OpenGL exactly as before, with no sokol translation unit compiled or
/// linked. A sokol backend is compiled in only when the chain contains one
/// that is supported on the target OS (the first such entry), so selecting
/// `"opengl"` alone keeps the binary sokol-free.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GraphicsConfig {
    #[serde(default)]
    pub fallback: Vec<String>,
}

impl GraphicsConfig {
    /// Normalized chain in probe order: aliases resolved, `"auto"` expanded
    /// per OS (macOS → `[metal, opengl]`, Windows → `[directx11, opengl]`,
    /// everything else → `[opengl]`), unknown entries dropped, duplicates
    /// removed keeping first occurrence. An unset/empty/unrecognized chain
    /// resolves to `["opengl"]`.
    pub fn chain(&self) -> Vec<GfxBackend> {
        let mut out: Vec<GfxBackend> = Vec::new();
        let push = |b: GfxBackend, out: &mut Vec<GfxBackend>| {
            if !out.contains(&b) {
                out.push(b);
            }
        };
        for entry in &self.fallback {
            let name = entry.trim().to_ascii_lowercase();
            if name == "auto" {
                if build_target_os() == "macos" {
                    push(GfxBackend::Metal, &mut out);
                    push(GfxBackend::OpenGL, &mut out);
                } else if build_target_os() == "windows" {
                    push(GfxBackend::DirectX11, &mut out);
                    push(GfxBackend::OpenGL, &mut out);
                } else {
                    push(GfxBackend::OpenGL, &mut out);
                }
            } else if let Some(b) = GfxBackend::parse(entry) {
                push(b, &mut out);
            }
            // Unknown entries are dropped here; build.rs warns about them.
        }
        if out.is_empty() {
            out.push(GfxBackend::OpenGL);
        }
        out
    }

    /// Raw entries (lowercased) that [`Self::chain`] drops as unknown —
    /// surfaced as build warnings by the build command.
    pub fn unknown_entries(&self) -> Vec<String> {
        self.fallback
            .iter()
            .filter(|e| {
                let n = e.trim().to_ascii_lowercase();
                n != "auto" && GfxBackend::parse(e).is_none()
            })
            .cloned()
            .collect()
    }

    /// The one sokol backend compiled into this binary: the first chain
    /// entry that sokol provides on the target OS. `None` for an
    /// OpenGL-only (or no-supported-sokol) chain — such builds contain no
    /// sokol code at all.
    pub fn sokol_backend(&self) -> Option<GfxBackend> {
        self.chain().into_iter().find(|b| b.sokol_supported_on_host())
    }
}

/// One accessibility engine from `accessibility.engine`.
///
/// `None` (the default) compiles no accessibility code at all — the same
/// selection discipline as the graphics chain. `AccessKit` is the shipped
/// engine (Windows UIA / macOS AX / Linux AT-SPI via the AccessKit
/// bindings). `Morph` is reserved for Morph's own accessibility engine
/// (`morph-accessibility`): the config name exists today so apps can adopt
/// it by changing one string when the in-house engine lands, but until
/// then it resolves to no engine (the build warns).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AccessibilityEngine {
    #[default]
    None,
    AccessKit,
    Morph,
}

impl AccessibilityEngine {
    /// Canonical config name (also the build-log spelling).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AccessKit => "accesskit",
            Self::Morph => "morph",
        }
    }

    /// Parse one engine name (case-insensitive; `-`/`_`/spaces ignored, so
    /// `"access-kit"` and `"AccessKit"` both work). Empty/`"none"` parse to
    /// [`Self::None`]; unknown names parse to `None` of the `Option` kind —
    /// use [`AccessibilityConfig::unknown_engine`] to surface them.
    pub fn parse(s: &str) -> Option<Self> {
        let squashed: String = s
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| !matches!(c, '-' | '_' | ' '))
            .collect();
        match squashed.as_str() {
            "" | "none" => Some(Self::None),
            "accesskit" => Some(Self::AccessKit),
            "morph" => Some(Self::Morph),
            _ => None,
        }
    }

    /// Whether this engine's runtime exists today. `Morph` is reserved:
    /// selecting it compiles nothing until the in-house engine lands.
    pub const fn implemented(self) -> bool {
        matches!(self, Self::None | Self::AccessKit)
    }
}

/// `accessibility` config: the screen-reader engine an app ships with.
///
/// Unset (or `"none"`) means no accessibility engine — zero code compiled.
/// `"accesskit"` defines the AccessKit bridge in any build profile (it is
/// an end-user feature the app opts into, unlike the dev-only agent
/// bridge). `"morph"` is the reserved name for Morph's own engine.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccessibilityConfig {
    #[serde(default)]
    pub engine: String,
}

impl AccessibilityConfig {
    /// The selected engine. Unknown names resolve to [`AccessibilityEngine::None`]
    /// (the build warns via [`Self::unknown_engine`]).
    pub fn engine_enum(&self) -> AccessibilityEngine {
        AccessibilityEngine::parse(&self.engine).unwrap_or(AccessibilityEngine::None)
    }

    /// The engine actually compiled into the binary today: `AccessKit`
    /// when selected, `None` otherwise (including the reserved `Morph`).
    pub fn active_engine(&self) -> AccessibilityEngine {
        let e = self.engine_enum();
        if e.implemented() { e } else { AccessibilityEngine::None }
    }

    /// True when the AccessKit engine is selected.
    pub fn accesskit_enabled(&self) -> bool {
        self.active_engine() == AccessibilityEngine::AccessKit
    }

    /// Raw (trimmed, non-empty) engine name that doesn't parse — surfaced
    /// as a build warning by the build command.
    pub fn unknown_engine(&self) -> Option<String> {
        let raw = self.engine.trim();
        if !raw.is_empty() && AccessibilityEngine::parse(raw).is_none() {
            Some(raw.to_string())
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorphConfig {
    #[serde(default = "default_name")]
    pub name: String,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default = "default_output")]
    pub output: String,
    #[serde(default)]
    pub window: WindowConfig,
    #[serde(default = "default_renderer")]
    pub renderer: String,
    #[serde(rename = "types", default = "default_type_mode")]
    pub type_mode: String,
    #[serde(default)]
    pub dependencies: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub cpp_sources: Vec<String>,
    #[serde(default)]
    pub native: NativeConfig,
    #[serde(default)]
    pub node_bridge: bool,
    #[serde(default)]
    pub build: BuildConfig,
    #[serde(default)]
    pub lint: LintConfig,
    #[serde(default)]
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub navigation: NavigationConfig,
    /// Graphics backend fallback chain (`graphics.fallback`). Unset means
    /// Morph's own OpenGL only — see [`GraphicsConfig`].
    #[serde(default)]
    pub graphics: GraphicsConfig,
    /// Screen-reader engine (`accessibility.engine`): `"accesskit"` today,
    /// `"morph"` reserved for Morph's own engine. Unset means none — see
    /// [`AccessibilityConfig`].
    #[serde(default)]
    pub accessibility: AccessibilityConfig,
    /// Build-time `import.meta.env` constants. Keys are exposed as
    /// `import.meta.env.KEY` strings; unknown keys are `undefined`.
    #[serde(default)]
    pub env: std::collections::HashMap<String, String>,
}

fn default_name() -> String {
    "my-app".to_string()
}
fn default_entry() -> String {
    "src/App.mx".to_string()
}
fn default_output() -> String {
    ".morph/bin/release".to_string()
}
fn default_type_mode() -> String {
    "infer".to_string()
}

pub fn clean_app_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    // Collapse multiple _ and trim
    let mut cleaned = String::new();
    let mut prev_us = false;
    for ch in out.chars() {
        if ch == '_' {
            if !prev_us {
                cleaned.push('_');
            }
            prev_us = true;
        } else {
            cleaned.push(ch);
            prev_us = false;
        }
    }
    let cleaned = cleaned.trim_matches('_').to_string();
    if cleaned.is_empty() {
        "app".to_string()
    } else {
        cleaned
    }
}

/// Source extensions a project entry/scan may use (strict TS/TSX + Morph's .mx).
pub fn is_supported_source_ext(ext: &str) -> bool {
    matches!(ext, "mx" | "ts" | "tsx")
}

/// Detected-but-disallowed JS-family extensions. Morph intentionally only supports
/// strict TypeScript/TSX, so these trigger a hard error instead of being parsed.
pub fn is_disallowed_js_ext(ext: &str) -> bool {
    matches!(ext, "js" | "jsx" | "mjs" | "cjs")
}

/// Validate a file path's extension as a morph source entry. Returns a hard-error
/// message when the extension is disallowed, or `None` when it is supported.
pub fn validate_entry_ext(path: &Path) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if is_supported_source_ext(ext) {
        return Ok(());
    }
    if is_disallowed_js_ext(ext) {
        return Err(format!(
            "`.{}` files are not supported — Morph only supports strict `.ts`, `.tsx`, and `.mx`. Found: {}",
            ext,
            path.display()
        ));
    }
    Err(format!(
        "unsupported source extension `.{}` (expected `.ts`, `.tsx`, or `.mx`): {}",
        ext,
        path.display()
    ))
}

fn default_renderer() -> String {
    "flash".to_string()
}

impl Default for MorphConfig {
    fn default() -> Self {
        Self {
            name: default_name(),
            entry: default_entry(),
            output: default_output(),
            window: WindowConfig::default(),
            renderer: default_renderer(),
            type_mode: default_type_mode(),
            dependencies: HashMap::default(),
            cpp_sources: Vec::default(),
            native: NativeConfig::default(),
            node_bridge: false,
            build: BuildConfig::default(),
            lint: LintConfig::default(),
            runtime: RuntimeConfig::default(),
            navigation: NavigationConfig::default(),
            graphics: GraphicsConfig::default(),
            accessibility: AccessibilityConfig::default(),
            env: HashMap::default(),
        }
    }
}

impl MorphConfig {
    pub fn from_file(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let cfg: Self = serde_json::from_str(&content)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        Ok(cfg)
    }

    pub fn parse_str(s: &str) -> Result<Self> {
        Ok(serde_json::from_str(s)?)
    }

    pub fn to_json_pretty(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = self.to_json_pretty()?;
        std::fs::write(path, json)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        // Validate runtime version is semver
        semver::Version::parse(&self.runtime.version)
            .with_context(|| format!("invalid runtime version: {}", self.runtime.version))?;
        if self.runtime.runtime_type != "cpp" && self.runtime.runtime_type != "rust" {
            anyhow::bail!(
                "runtime.type must be 'cpp' or 'rust', got '{}'",
                self.runtime.runtime_type
            );
        }
        Ok(())
    }
}

/// Version file format for releases
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionFile {
    pub version: String,
    pub changelog: String,
    #[serde(default)]
    pub breaking: bool,
}

impl VersionFile {
    pub fn from_file(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }

    pub fn parse_str(s: &str) -> Result<Self> {
        Ok(serde_json::from_str(s)?)
    }
}

/// Lock file (morph.lock)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MorphLock {
    pub runtime: LockRuntime,
    #[serde(default)]
    pub packages: Vec<LockPackage>,
    #[serde(default)]
    pub generated_by: String,
    #[serde(default)]
    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockRuntime {
    #[serde(rename = "type")]
    pub runtime_type: String,
    pub version: String,
    pub sha256: String,
    pub downloaded_at: String,
}

/// A registry package pinned by `morph install`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockPackage {
    pub name: String,
    pub version: String,
    pub sha256: String,
    /// Archive URL the version was downloaded from (informational).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tarball_url: String,
}

/// Whether a `dependencies` value is a semver range resolved through the
/// registry (`^0.1.0`, `1.2.3`, `*`, `latest`) rather than a local path
/// (`../morph-icons`, `file:vendor/icons`, `vendor/icons`).
pub fn is_registry_dependency_spec(spec: &str) -> bool {
    let spec = spec.trim();
    if spec.eq_ignore_ascii_case("latest") {
        return true;
    }
    if spec.starts_with("file:") {
        return false;
    }
    semver::VersionReq::parse(spec).is_ok()
}

/// Local filesystem target of a dependency spec, if it is a local path.
pub fn local_dependency_path(spec: &str) -> Option<&str> {
    let spec = spec.trim();
    if spec.is_empty() || is_registry_dependency_spec(spec) {
        return None;
    }
    let path = spec.strip_prefix("file:").unwrap_or(spec);
    (!path.is_empty()).then_some(path)
}

impl MorphLock {
    pub fn from_file(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_config() {
        let json = r#"{"name":"test-app"}"#;
        let cfg = MorphConfig::parse_str(json).unwrap();
        assert_eq!(cfg.name, "test-app");
        assert_eq!(cfg.entry, "src/App.mx");
        assert_eq!(cfg.runtime.runtime_type, "cpp");
        assert_eq!(cfg.type_mode, "infer");
        assert_eq!(cfg.navigation.cache.capacity().unwrap(), 0);
    }

    #[test]
    fn parse_navigation_cache_forms() {
        let n = MorphConfig::parse_str(r#"{"navigation":{"cache":3}}"#).unwrap();
        assert_eq!(n.navigation.cache.capacity().unwrap(), 3);
        let all = MorphConfig::parse_str(r#"{"navigation":{"cache":"all"}}"#).unwrap();
        assert_eq!(all.navigation.cache.capacity().unwrap(), -1);
        let bad = MorphConfig::parse_str(r#"{"navigation":{"cache":"sometimes"}}"#).unwrap();
        assert!(bad.navigation.cache.capacity().is_err());
    }

    #[test]
    fn parse_window_roles() {
        assert_eq!(WindowRole::parse("").unwrap(), WindowRole::Default);
        assert_eq!(WindowRole::parse("default").unwrap(), WindowRole::Default);
        assert_eq!(WindowRole::parse("dialog").unwrap(), WindowRole::Dialog);
        assert_eq!(WindowRole::parse("popup").unwrap(), WindowRole::Popup);
        assert_eq!(WindowRole::Popup.as_int(), 2);
        assert!(WindowRole::parse("sheet").is_err());
    }

    #[test]
    fn parse_window_ownership_config() {
        let cfg = MorphConfig::parse_str(
            r#"{"window":{"width":640,"parent":"main","modal":true,"role":"popup"}}"#,
        )
        .unwrap();
        assert_eq!(cfg.window.parent, "main");
        assert!(cfg.window.modal);
        assert_eq!(WindowRole::parse(&cfg.window.role).unwrap(), WindowRole::Popup);
        let bare = MorphConfig::parse_str("{}").unwrap();
        assert_eq!(bare.window.parent, "");
        assert!(!bare.window.modal);
        assert_eq!(WindowRole::parse(&bare.window.role).unwrap(), WindowRole::Default);
    }

    #[test]
    fn graphics_defaults_to_morph_opengl_only() {
        let cfg = MorphConfig::parse_str("{}").unwrap();
        assert_eq!(cfg.graphics.chain(), vec![GfxBackend::OpenGL]);
        // The trace-free guarantee: no sokol backend is compiled in.
        assert_eq!(cfg.graphics.sokol_backend(), None);
        let explicit = MorphConfig::parse_str(r#"{"graphics":{"fallback":["opengl"]}}"#).unwrap();
        assert_eq!(explicit.graphics.chain(), vec![GfxBackend::OpenGL]);
        assert_eq!(explicit.graphics.sokol_backend(), None);
    }

    #[test]
    fn graphics_chain_normalizes_alias_dedups_and_drops_unknown() {
        let cfg = MorphConfig::parse_str(
            r#"{"graphics":{"fallback":["D3D11","directx11","bogus","opengl","opengl"]}}"#,
        )
        .unwrap();
        assert_eq!(
            cfg.graphics.chain(),
            vec![GfxBackend::DirectX11, GfxBackend::OpenGL]
        );
        assert_eq!(cfg.graphics.unknown_entries(), vec!["bogus".to_string()]);
        assert_eq!(GfxBackend::parse("d3d11"), Some(GfxBackend::DirectX11));
        assert_eq!(GfxBackend::parse("auto"), None);
    }

    #[test]
    fn graphics_sokol_backend_is_first_supported_on_host() {
        // Vulkan is sokol-supported on Linux and Windows, not macOS.
        let cfg = MorphConfig::parse_str(r#"{"graphics":{"fallback":["vulkan","opengl"]}}"#)
            .unwrap();
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        assert_eq!(cfg.graphics.sokol_backend(), Some(GfxBackend::Vulkan));
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        assert_eq!(cfg.graphics.sokol_backend(), None);
        // WebGPU is web-first: never the compiled desktop backend.
        let web = MorphConfig::parse_str(r#"{"graphics":{"fallback":["webgpu"]}}"#).unwrap();
        assert_eq!(web.graphics.sokol_backend(), None);
    }

    #[test]
    fn graphics_glcore_parity_backend_parses_with_alias() {
        assert_eq!(GfxBackend::parse("glcore"), Some(GfxBackend::GLCore));
        assert_eq!(GfxBackend::parse("SOKOL-OpenGL"), Some(GfxBackend::GLCore));
        let cfg = MorphConfig::parse_str(r#"{"graphics":{"fallback":["glcore","opengl"]}}"#)
            .unwrap();
        assert_eq!(cfg.graphics.chain(), vec![GfxBackend::GLCore, GfxBackend::OpenGL]);
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        assert_eq!(cfg.graphics.sokol_backend(), Some(GfxBackend::GLCore));
    }

    #[test]
    fn accessibility_defaults_to_no_engine() {
        let cfg = MorphConfig::default();
        assert_eq!(cfg.accessibility.engine_enum(), AccessibilityEngine::None);
        assert_eq!(cfg.accessibility.active_engine(), AccessibilityEngine::None);
        assert!(!cfg.accessibility.accesskit_enabled());
        assert_eq!(cfg.accessibility.unknown_engine(), None);
        let explicit = MorphConfig::parse_str(r#"{"accessibility":{"engine":"none"}}"#).unwrap();
        assert_eq!(explicit.accessibility.engine_enum(), AccessibilityEngine::None);
    }

    #[test]
    fn accessibility_accesskit_parses_aliases_and_activates() {
        for name in ["accesskit", "AccessKit", "access-kit", "access_kit"] {
            assert_eq!(
                AccessibilityEngine::parse(name),
                Some(AccessibilityEngine::AccessKit),
                "{name}"
            );
        }
        let cfg =
            MorphConfig::parse_str(r#"{"accessibility":{"engine":"accesskit"}}"#).unwrap();
        assert!(cfg.accessibility.accesskit_enabled());
        assert_eq!(
            cfg.accessibility.active_engine(),
            AccessibilityEngine::AccessKit
        );
        assert_eq!(AccessibilityEngine::AccessKit.as_str(), "accesskit");
    }

    #[test]
    fn accessibility_morph_engine_is_reserved_not_active() {
        assert_eq!(
            AccessibilityEngine::parse("morph"),
            Some(AccessibilityEngine::Morph)
        );
        assert!(!AccessibilityEngine::Morph.implemented());
        let cfg = MorphConfig::parse_str(r#"{"accessibility":{"engine":"morph"}}"#).unwrap();
        // Reserved: parses, but compiles no engine today (build warns).
        assert_eq!(cfg.accessibility.engine_enum(), AccessibilityEngine::Morph);
        assert_eq!(cfg.accessibility.active_engine(), AccessibilityEngine::None);
        assert!(!cfg.accessibility.accesskit_enabled());
        assert_eq!(cfg.accessibility.unknown_engine(), None);
    }

    #[test]
    fn accessibility_unknown_engine_resolves_to_none_with_name_kept() {
        let cfg =
            MorphConfig::parse_str(r#"{"accessibility":{"engine":"bogus"}}"#).unwrap();
        assert_eq!(cfg.accessibility.engine_enum(), AccessibilityEngine::None);
        assert_eq!(
            cfg.accessibility.unknown_engine(),
            Some("bogus".to_string())
        );
    }

    #[test]
    fn parse_full_config() {
        let json = r#"{
            "name": "my-app",
            "entry": "src/App.mx",
            "runtime": {"type": "cpp", "version": "0.2.0"},
            "window": {"width": 1024, "height": 768, "title": "Hello"}
        }"#;
        let cfg = MorphConfig::parse_str(json).unwrap();
        assert_eq!(cfg.runtime.version, "0.2.0");
        assert_eq!(cfg.window.width, 1024);
    }

    #[test]
    fn parse_types_mode() {
        let cfg = MorphConfig::parse_str(r#"{"types":"strict"}"#).unwrap();
        assert_eq!(cfg.type_mode, "strict");
        let roundtrip: MorphConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(roundtrip.type_mode, "strict");
    }

    #[test]
    fn default_config_serializes_runtime_block() {
        let json = MorphConfig::default().to_json_pretty().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["runtime"]["type"], "cpp");
        assert_eq!(parsed["runtime"]["version"], "0.5.0");
        let roundtrip = MorphConfig::parse_str(&json).unwrap();
        assert_eq!(roundtrip.runtime.version, "0.5.0");
    }
}
