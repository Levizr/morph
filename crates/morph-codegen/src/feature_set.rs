use morph_ir::{IRNode, IRStyle, IRWindow};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct FeatureSet {
    pub features: HashSet<String>,
}

impl FeatureSet {
    pub fn new() -> Self {
        Self::default()
    }

    fn scan_style(&mut self, s: &IRStyle) {
        if !s.border_radius.is_zero() {
            self.features.insert("radius".into());
        }
        if s.font_weight != "normal" && !s.font_weight.is_empty() {
            self.features.insert("bold".into());
        }
        if s.overflow_x == "auto"
            || s.overflow_x == "scroll"
            || s.overflow_y == "auto"
            || s.overflow_y == "scroll"
        {
            self.features.insert("scroll".into());
        }
        if s.scrollbar_width != 8.0
            || s.scrollbar_track_color != [0.85, 0.85, 0.85, 0.0]
            || s.scrollbar_thumb_color != [0.5, 0.5, 0.5, 0.6]
            || s.scrollbar_border_radius != 4.0
        {
            self.features.insert("scroll".into());
        }
        if s.position != "static" {
            self.features.insert("position".into());
        }
        if s.left.is_some() || s.right.is_some() || s.top.is_some() || s.bottom.is_some() {
            self.features.insert("position".into());
        }
        if s.z_index.is_some() {
            self.features.insert("zindex".into());
        }
        if (s.opacity - 1.0).abs() > f32::EPSILON {
            self.features.insert("opacity".into());
        }
        if s.display == "none" {
            self.features.insert("display_none".into());
        }
        if s.display == "inline" || s.display == "inline-block" {
            self.features.insert("inline".into());
        }
        if s.margin.iter().any(|&m| !m.is_zero()) {
            self.features.insert("margin_collapse".into());
        }
        if s.min_width.is_some()
            || s.max_width.is_some()
            || s.min_height.is_some()
            || s.max_height.is_some()
        {
            self.features.insert("min_max".into());
        }
        if s.box_sizing != "content-box" {
            self.features.insert("border_box".into());
        }
        if s.display == "flex" {
            self.features.insert("flex".into());
        }
        if s.display == "grid" || s.display == "inline-grid" {
            self.features.insert("grid".into());
        }
        if s.grid_template_columns.is_some()
            || s.grid_template_rows.is_some()
            || s.grid_auto_columns.is_some()
            || s.grid_auto_rows.is_some()
            || s.grid_template_areas.is_some()
            || s.grid_area.is_some()
            || s.row_gap.is_some()
            || s.column_gap.is_some()
        {
            self.features.insert("grid".into());
        }
        if !s.gap.is_zero() {
            self.features.insert("flex".into());
        }
        if s.justify_content != "flex-start"
            || s.align_items != "stretch"
            || s.align_self != "auto"
            || s.flex_wrap != "nowrap"
            || s.flex_grow != 0.0
            || s.flex_shrink != 1.0
            || s.flex_basis != "auto"
        {
            self.features.insert("flex".into());
        }
        if s.cursor != "default" && !s.cursor.is_empty() {
            self.features.insert("cursor".into());
        }
        if !s.list_style_type.is_empty() || !s.list_style_position.is_empty() {
            self.features.insert("listitem".into());
        }
        // Any border member access needs the mixin — including a lone
        // border-color (e.g. hover-only), which carries no width/style.
        // Per-side fields count too: a lone `border-top` must switch the
        // whole border pipeline on.
        if !s.border_width.is_zero()
            || (!s.border_style.is_empty() && s.border_style != "none")
            || s.border_color != [0.0, 0.0, 0.0, 1.0]
            || s.border_top_width.is_some()
            || s.border_right_width.is_some()
            || s.border_bottom_width.is_some()
            || s.border_left_width.is_some()
            || s.border_top_color.is_some()
            || s.border_right_color.is_some()
            || s.border_bottom_color.is_some()
            || s.border_left_color.is_some()
            || s.border_top_style.is_some()
            || s.border_right_style.is_some()
            || s.border_bottom_style.is_some()
            || s.border_left_style.is_some()
        {
            self.features.insert("border".into());
        }
        if s.transform_ops.is_some() || s.transform_raw.is_some() || s.transform_origin.is_some() {
            self.features.insert("transform".into());
        }
        if s.bg_gradient.is_some() {
            self.features.insert("gradient".into());
        }
        if s.border_gradient.is_some() {
            self.features.insert("gradient".into());
        }
        if s.box_shadows.is_some() {
            self.features.insert("shadow".into());
        }
        if s.outline_style.is_some() || s.outline_width.is_some() {
            self.features.insert("outline".into());
            self.features.insert("border".into());
        }
        if s.text_shadows.is_some() {
            self.features.insert("textshadow".into());
            self.features.insert("text".into());
        }
    }

    fn scan_reactive(&mut self, reactive_style: &std::collections::HashMap<String, String>) {
        for prop in reactive_style.keys() {
            for f in Self::reactive_feature(prop) {
                self.features.insert(f.into());
            }
            // Dynamic bindings hide their value from the compiler — a bound
            // background may resolve to a gradient at runtime.
            if prop == "background" || prop == "background-image" {
                self.features.insert("gradient".into());
            }
            // Color-typed props lower through the runtime set_color parser
            // (node_emitter/logic_emitter "color" arms) — static palettes
            // are constants, only reactive ones need it.
            if prop.contains("color") {
                self.features.insert("reactive_color".into());
            }
        }
    }

    fn reactive_feature(prop: &str) -> Vec<&'static str> {
        match prop {
            "z-index" => vec!["zindex"],
            "opacity" => vec!["opacity"],
            "position" | "left" | "right" | "top" | "bottom" => vec!["position"],
            "cursor" => vec!["cursor"],
            "border-width"
            | "border-style"
            | "border-color"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-image"
            | "border-image-slice" => vec!["border"],
            "scrollbar-width"
            | "scrollbar-color"
            | "scrollbar-track-color"
            | "scrollbar-thumb-color"
            | "scrollbar-border-radius"
            | "scroll-behavior" => vec!["scroll"],
            "flex-direction" | "flex-wrap" | "flex-basis" | "flex-grow" | "flex-shrink"
            | "justify-content" | "align-items" | "align-self" | "gap" => vec!["flex", "grid"],
            "grid-template-columns"
            | "grid-template-rows"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-template-areas"
            | "grid-area"
            | "grid-column"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-row"
            | "grid-row-start"
            | "grid-row-end"
            | "align-content"
            | "justify-items"
            | "justify-self"
            | "row-gap"
            | "column-gap" => vec!["grid"],
            "overflow" | "overflow-x" | "overflow-y" => vec!["scroll"],
            "display" => vec!["flex", "grid", "display_none", "inline"],
            "font-weight" => vec!["bold"],
            "letter-spacing" => vec!["text"],
            "text-shadow" => vec!["textshadow"],
            "outline" | "outline-width" | "outline-color" | "outline-style" | "outline-offset" => {
                vec!["outline", "border"]
            }
            "border-radius" => vec!["radius"],
            "min-width" | "max-width" | "min-height" | "max-height" => vec!["min_max"],
            "box-sizing" => vec!["border_box"],
            "margin" => vec!["margin_collapse"],
            "transform" | "transform-box" => vec!["transform"],
            "fill" | "stroke" | "fill-opacity" | "stroke-opacity" => vec!["svg_animate_css"],
            "animation" | "animation-name" | "animation-duration" => vec!["animation"],
            _ => vec![],
        }
    }

    /// Enable features for raw CSS declarations (stylesheet rules and
    /// conditional-class swaps). A `position: fixed` rule must keep
    /// `MORPH_FEATURE_POSITION` linked even when its class applies
    /// dynamically at runtime — the IR static style never sees that swap,
    /// so scanning only static styles misses it (docs/dev/bugs#2).
    /// Over-approx is safe: an unused rule only keeps a small behavior linked.
    pub fn scan_css_map(&mut self, props: &HashMap<String, String>) {
        for (prop, val) in props {
            self.scan_css_prop(prop, val);
        }
        self.derive_features();
    }

    /// Same scan for stylesheet rules, whose declarations are an ordered
    /// slice (later declarations win).
    pub fn scan_css_pairs(&mut self, props: &[(String, String)]) {
        for (prop, val) in props {
            self.scan_css_prop(prop, val);
        }
        self.derive_features();
    }

    fn scan_css_prop(&mut self, prop: &String, val: &String) {
        for f in Self::reactive_feature(prop) {
            self.features.insert(f.into());
        }
        if prop.contains("color") {
            self.features.insert("reactive_color".into());
        }
        // Static rules carry their value: only real gradients need it.
        if (prop == "background" || prop == "background-image") && val.contains("gradient(") {
            self.features.insert("gradient".into());
        }
        if prop == "border-image" && val.contains("gradient(") {
            self.features.insert("gradient".into());
        }
        // Any real shadow list needs the shadow pipeline; `none`
        // clears without emitting anything.
        if prop == "box-shadow" && !val.trim().eq_ignore_ascii_case("none") {
            self.features.insert("shadow".into());
        }
        if prop.starts_with("outline") {
            self.features.insert("outline".into());
            // Outline geometry reuses the border-box/paint path.
            self.features.insert("border".into());
        }
        if prop == "text-shadow" && !val.trim().eq_ignore_ascii_case("none") {
            self.features.insert("textshadow".into());
        }
        if prop == "display" && val.trim() == "none" {
            self.features.insert("display_none".into());
        }
        match prop.as_str() {
            "flex" | "flex-grow" | "flex-shrink" | "flex-basis" => {
                self.features.insert("flex".into());
            }
            "border"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-image"
            | "border-image-slice" => {
                self.features.insert("border".into());
            }
            "grid-template-columns"
            | "grid-template-rows"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-template-areas"
            | "grid-area"
            | "grid-column"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-row"
            | "grid-row-start"
            | "grid-row-end"
            | "align-content"
            | "justify-items"
            | "justify-self"
            | "row-gap"
            | "column-gap" => {
                self.features.insert("grid".into());
            }
            "overflow-x" | "overflow-y" => {
                self.features.insert("scroll".into());
            }
            _ => {}
        }
    }

    pub fn scan<'a>(&mut self, windows: impl IntoIterator<Item = &'a IRWindow>) {
        for win in windows {
            if win.renderer == "forge" {
                self.features.insert("forge".into());
            }
            if !win.ref_vars.is_empty() {
                self.features.insert("ref".into());
                // Handles exist to drive scrolling: link the scroll surface
                // (flags, scrollbar style fields) with them.
                self.features.insert("scroll".into());
            }
            // Reactive runtime: any state/shared/event/effect/channel/mid
            // decl means signals + effect machinery must link. (Static
            // apps with none of these get a loop without the pump calls
            // and skip effect.cpp — the lean-binary promise.)
            if !win.state_vars.is_empty()
                || !win.shared_vars.is_empty()
                || !win.event_decls.is_empty()
                || !win.effect_decls.is_empty()
                || !win.channel_subs.is_empty()
                || !win.mid_assignments.is_empty()
                || !win.mutable_locals.is_empty()
                || !win.body_effects.is_empty()
            {
                self.features.insert("reactivity".into());
            }
            if !win.event_decls.is_empty() || !win.channel_subs.is_empty() {
                self.features.insert("channels".into());
            }
            // Body markers: lowered handler/effect/premain text carries
            // API usage no decl list captures (fetch, timers, coroutines,
            // ownership keys inside `new Window` opts).
            let mut bodies: Vec<&str> = Vec::new();
            for f in &win.premain_functions {
                bodies.push(f.as_str());
            }
            for ed in &win.effect_decls {
                if let Some(l) = ed.get("lambda") {
                    bodies.push(l.as_str());
                }
            }
            for eff in &win.body_effects {
                bodies.push(eff.as_str());
            }
            for sub in &win.channel_subs {
                if let Some(b) = sub.get("body") {
                    bodies.push(b.as_str());
                }
            }
            let has = |m: &str| bodies.iter().any(|b| b.contains(m));
            if has("morph::net::") {
                self.features.insert("net".into());
                // Network workers + coroutine resume run through the
                // task scheduler — net implies tasks.
                self.features.insert("tasks".into());
            }
            if has("set_timeout(")
                || has("setTimeout(")
                || has("set_interval(")
                || has("setInterval(")
                || has("clear_timer(")
                || has("clearTimeout(")
                || has("clearInterval(")
                || has("co_await")
                || has("morph::Task")
            {
                self.features.insert("tasks".into());
            }
            if has("request_animation_frame(")
                || has("requestAnimationFrame(")
                || has("cancel_animation_frame(")
                || has("cancelAnimationFrame(")
            {
                self.features.insert("animation_frame".into());
            }
            if has("morph::dialog::") {
                self.features.insert("dialog".into());
            }
            if has("queue_microtask(") || has("queueMicrotask(") {
                self.features.insert("microtasks".into());
            }
            // Ownership keys inside `new Window` opts (pre-morpher text
            // keeps `parent:`/`modal:`/`role:` literally). Over-approx is
            // safe: a user data object with a `parent` key just keeps the
            // (small) follow machinery linked.
            if has("parent:") || has("modal:") || has("role:") {
                self.features.insert("ownership".into());
            }
            for kfs in win.keyframes.values() {
                for kf in kfs {
                    self.scan_style(&kf.style);
                    if kf.raw.keys().any(|p| p == "opacity") {
                        self.features.insert("opacity".into());
                    }
                    if kf.raw.keys().any(|p| p == "transform") {
                        self.features.insert("transform".into());
                    }
                    if kf.raw.keys().any(|p| p == "left" || p == "top") {
                        self.features.insert("position".into());
                    }
                    if kf.raw.keys().any(|p| p == "background-image") {
                        self.features.insert("gradient".into());
                    }
                    if kf.raw.keys().any(|p| p == "border-image") {
                        self.features.insert("gradient".into());
                    }
                    if kf.raw.keys().any(|p| p == "box-shadow") {
                        self.features.insert("shadow".into());
                    }
                }
            }
            for node in Self::walk(&win.nodes) {
                if node.node_ref.is_some() {
                    self.features.insert("ref".into());
                }
                if node.node_type == "__text__" || node.node_type == "__expr__" {
                    self.features.insert("text".into());
                    // Inline text flow is core behavior, not an optional
                    // feature: mixed static/dynamic runs must group on one
                    // line even when no CSS rule uses `display: inline`.
                    self.features.insert("inline".into());
                }
                if node.node_type == "button" {
                    self.features.insert("button".into());
                    self.features.insert("radius".into());
                }
                if node.node_type == "input" || node.node_type == "textarea" {
                    self.features.insert("input".into());
                    self.features.insert("text".into());
                    self.features.insert("cursor".into());
                    self.features.insert("radius".into());
                    self.features.insert("event".into());
                    // Fields accept arbitrary typing (emoji included).
                    self.features.insert("harfbuzz".into());
                }
                if node.node_type == "textarea" {
                    self.features.insert("textarea".into());
                    // Multiline fields scroll their own text; the scrollbar
                    // style fields and scroll plumbing live behind SCROLL.
                    self.features.insert("scroll".into());
                }
                if node.node_type == "select" {
                    self.features.insert("select".into());
                    self.features.insert("text".into());
                    self.features.insert("radius".into());
                    self.features.insert("border".into());
                    self.features.insert("event".into());
                    self.features.insert("hover".into());
                    self.features.insert("cursor".into());
                    self.features.insert("zindex".into());
                    self.features.insert("position".into());
                    self.features.insert("harfbuzz".into());
                }
                if node.node_type == "label" {
                    self.features.insert("label".into());
                }
                if node.node_type == "br" {
                    self.features.insert("linebreak".into());
                    self.features.insert("text".into());
                }
                if node.node_type == "li"
                    || !node.style.list_style_type.is_empty()
                    || !node.style.list_style_position.is_empty()
                {
                    self.features.insert("listitem".into());
                    if node.node_type == "li" {
                        self.features.insert("text".into());
                    }
                }
                if node.node_type == "img" {
                    self.features.insert("image".into());
                }
                if node.node_type == "viewport" {
                    self.features.insert("viewport".into());
                    // Registry textures ride the dynamic-texture machinery.
                    self.features.insert("image".into());
                    // Driver pointer hooks need the GLFW cursor-position
                    // callback even when the element has no hover styles,
                    // cursor style, or JSX mousemove handlers.
                    self.features.insert("hover".into());
                }
                if node.node_type == "svg" || node.svg_scene.is_some() {
                    self.features.insert("svg".into());
                    if let Some(scene) = &node.svg_scene {
                        for capability in &scene.features {
                            self.features.insert(format!("svg_{capability}"));
                            if capability == "text" {
                                self.features.insert("harfbuzz".into());
                            }
                        }
                    }
                }
                if node.node_type == "__list__" {
                    self.features.insert("list".into());
                }
                if node.item_template.is_some() {
                    self.features.insert("list".into());
                }
                self.scan_style(&node.style);
                if !node.media_styles.is_empty() {
                    self.features.insert("media".into());
                }
                for media in &node.media_styles {
                    self.scan_style(&media.style);
                }
                if let Some(ref hs) = node.hover_style {
                    self.features.insert("hover".into());
                    self.scan_style(hs);
                }
                if let Some(ref hs) = node.active_style {
                    self.features.insert("active".into());
                    self.scan_style(hs);
                }
                if !node.events.is_empty() {
                    self.features.insert("event".into());
                }
                // Mouse/pointer tracking needs the cursor callback even
                // with no :hover styles present.
                for ev in &node.events {
                    if matches!(
                        ev.trigger.as_str(),
                        "mousemove" | "mouseenter" | "mouseleave" | "pointermove"
                    ) {
                        self.features.insert("hover".into());
                        break;
                    }
                }
                // Handler targets are translated at emit time; scan both
                // the source spelling (`setTimeout`) and the lowered
                // (`set_timeout`) form so timers in event handlers link
                // the scheduler TU.
                for ev in &node.events {
                    let t = ev.target.as_str();
                    if t.contains("setTimeout(")
                        || t.contains("setInterval(")
                        || t.contains("clearTimeout(")
                        || t.contains("clearInterval(")
                        || t.contains("set_timeout(")
                        || t.contains("set_interval(")
                        || t.contains("clear_timer(")
                        || t.contains("co_await")
                        || t.contains("morph::Task")
                    {
                        self.features.insert("tasks".into());
                    }
                    if t.contains("requestAnimationFrame(")
                        || t.contains("request_animation_frame(")
                        || t.contains("cancelAnimationFrame(")
                        || t.contains("cancel_animation_frame(")
                    {
                        self.features.insert("animation_frame".into());
                    }
                    if t.contains("morph::dialog::") {
                        self.features.insert("dialog".into());
                    }
                    if t.contains("fetch(") || t.contains("morph::net::") {
                        self.features.insert("net".into());
                        self.features.insert("tasks".into());
                    }
                }
                // Ownership keys inside handler lambdas (`new Window`
                // opts and desugared `<a parent/modal/role>` links).
                // Both pre-lowering (`parent:`) and lowered
                // (`{"parent", …}`) shapes count; over-approx is safe.
                for ev in &node.events {
                    let t = ev.target.as_str();
                    if t.contains("\"parent\"")
                        || t.contains("\"modal\"")
                        || t.contains("\"role\"")
                        || t.contains("parent:")
                        || t.contains("modal:")
                        || t.contains("role:")
                    {
                        self.features.insert("ownership".into());
                        break;
                    }
                }
                if !node.animations.is_empty() || !node.hover_animations.is_empty() {
                    self.features.insert("animation".into());
                    // Keyframe/transition drivers run through effects.
                    self.features.insert("reactivity".into());
                }
                // Any dynamic binding (reactive text/attrs/style, show/hide
                // conditionals, lists) lowers to create_effect.
                if !node.reactive_attrs.is_empty()
                    || !node.reactive_text.is_empty()
                    || !node.reactive_class.is_empty()
                    || !node.reactive_style.is_empty()
                    || !node.class_conditional_effects.is_empty()
                    || !node.condition_expr.is_empty()
                    || !node.list_expr.is_empty()
                    || node.item_template.is_some()
                {
                    self.features.insert("reactivity".into());
                }
                if !node.reactive_text.is_empty() {
                    // Runtime content can be anything (emoji included).
                    self.features.insert("harfbuzz".into());
                }
                if Self::needs_harfbuzz(&node.text_content) {
                    self.features.insert("harfbuzz".into());
                }
                if !node.reactive_style.is_empty() {
                    self.scan_reactive(&node.reactive_style);
                }
                // Conditional class swaps apply whole stylesheets at runtime,
                // so their props must enable features exactly like reactive
                // styles do — otherwise e.g. a swapped-in `display: none`
                // compiles against a runtime with the behavior compiled out.
                for eff in &node.class_conditional_effects {
                    self.scan_css_map(&eff.on_styles);
                    self.scan_css_map(&eff.off_styles);
                }
                // Dynamic-class rules apply whole declarations at runtime
                // too (gradients/shadows in a thumb class must link).
                for rule in &node.dynamic_class_rules {
                    self.scan_css_pairs(&rule.styles);
                }
            }
        }
        self.derive_features();
    }

    /// Cross-feature implications: dirty rendering follows any interactive
    /// feature, and animation always needs the transform-revert path.
    /// Runs at the end of every scan entry point so independently-added
    /// features (e.g. stylesheet rules scanned after the window walk) imply
    /// the same machinery.
    fn derive_features(&mut self) {
        if ["scroll", "event", "cursor", "animation", "hover", "active"]
            .iter()
            .any(|f| self.features.contains(*f))
        {
            self.features.insert("dirty_rendering".into());
        }
        // The runtime's CSS-animation engine (core/node/animation.cpp) always
        // touches the transform-revert path, so enabling animation requires the
        // transform feature to be compiled in too.
        if self.features.contains("animation") {
            self.features.insert("transform".into());
        }
        // SVG CSS animation samples through the shared keyframe engine.
        if self.features.contains("svg_animate_css") {
            self.features.insert("animation".into());
            self.features.insert("svg".into());
        }
    }

    /// Route-level ownership: any non-default parent/modal/role in a
    /// route `windowConfig` keeps the follow/policy machinery linked.
    /// Call once per manifest route (build command owns the loop).
    pub fn note_route_ownership(&mut self, parent: &str, modal: bool, role: &str) {
        if !parent.is_empty() || modal || !role.is_empty() {
            self.features.insert("ownership".into());
        }
    }

    /// App-level `[window]` ownership defaults (`role` already interned).
    pub fn note_app_ownership(&mut self, parent: &str, modal: bool, role: i64) {
        if !parent.is_empty() || modal || role != 0 {
            self.features.insert("ownership".into());
        }
    }

    /// Page cache from resolved `navigation.cache` (0 = destroy path).
    pub fn note_page_cache(&mut self, on: bool) {
        if on {
            self.features.insert("pagecache".into());
        }
    }

    /// Graphics backend from the resolved `graphics.fallback` chain: the
    /// one sokol backend compiled into this binary, if any. `None` (the
    /// Morph-OpenGL-only default) enables nothing — no `MORPH_GFX_SOKOL*`
    /// define reaches the compile line and the sokol translation units stay
    /// out of the link, so an OpenGL binary carries no sokol trace.
    /// `backend` is the canonical name (`metal`, `directx11`, `webgpu`,
    /// `vulkan`, or the internal parity backend `glcore`). `first` marks
    /// the chain head being a sokol backend — the runtime then prefers the
    /// sokol present path (compile-time `MORPH_GFX_SOKOL_FIRST`), falling
    /// back to Morph OpenGL only if sokol setup fails.
    pub fn note_graphics(&mut self, backend: Option<&str>, first: bool) {
        if let Some(b) = backend {
            self.features.insert("gfx_sokol".into());
            self.features.insert(format!("gfx_sokol_{b}"));
            if first {
                self.features.insert("gfx_sokol_first".into());
            }
        }
    }

    /// Agent inspection bridge: compiled in only for debug-profile builds
    /// (`morph build` without `--release`) and `morph dev`'s devrt —
    /// never user-set, never in `morph.config.json`. Release builds carry
    /// no agent translation unit, socket, or strings (the trace-free rule,
    /// same as the graphics gating above). The build command owns the
    /// call (it owns the profile); devrt adds the define directly.
    pub fn note_agent(&mut self, on: bool) {
        if on {
            self.features.insert("agent".into());
        }
    }

    /// Accessibility engine from `accessibility.engine`
    /// (`morph_config::AccessibilityConfig`): the canonical selected
    /// engine name (`accesskit`, or the reserved `morph`), or `None` for
    /// no engine. Like graphics, unset compiles nothing. Unlike the agent
    /// bridge, this is an end-user feature: it applies in any profile
    /// when the app configures it.
    pub fn note_accessibility(&mut self, engine: Option<&str>) {
        if let Some(e) = engine {
            self.features.insert("accessibility".into());
            self.features.insert(format!("accessibility_{e}"));
        }
    }

    /// True when text needs HarfBuzz shaping: emoji/symbol codepoints,
    /// complex scripts (Arabic, Hebrew, Indic, Thai/Lao/Tibetan/Myanmar,
    /// Khmer, Hangul Jamo), or joiners that only occur in emoji sequences.
    /// Everything else (Latin, Cyrillic, Greek, CJK ideographs, kana,
    /// precomposed Hangul) shapes 1:1 in FreeType — typographically correct.
    fn needs_harfbuzz(text: &str) -> bool {
        for c in text.chars() {
            let cp = c as u32;
            let emoji = (0x1F000..=0x1FAFF).contains(&cp)
                || (0x2600..=0x26FF).contains(&cp)
                || (0x2700..=0x27BF).contains(&cp)
                || (0x2B00..=0x2BFF).contains(&cp)
                || cp == 0x20E3
                || cp == 0xFE0F
                || cp == 0x200D
                || (0x1F1E6..=0x1F1FF).contains(&cp);
            let complex = (0x0590..=0x05FF).contains(&cp)
                || (0x0600..=0x077F).contains(&cp)
                || (0x0900..=0x0DFF).contains(&cp)
                || (0x0E00..=0x0EFF).contains(&cp)
                || (0x0F00..=0x0FFF).contains(&cp)
                || (0x1000..=0x109F).contains(&cp)
                || (0x1780..=0x17FF).contains(&cp)
                || (0x1100..=0x11FF).contains(&cp);
            if emoji || complex {
                return true;
            }
        }
        false
    }

    pub fn required_headers(&self) -> Vec<String> {
        let mut h = vec!["ui/rect.h".to_string()];
        // The main loop calls process_tasks()/run_pending_effects() only
        // when the template emits them (reactive/tasks flags), so these
        // headers follow the same flags instead of riding unconditional.
        if self.features.contains("reactivity") || self.features.contains("tasks") {
            h.push("reactivity/task.h".into());
        }
        if self.features.contains("reactivity") {
            h.push("reactivity/signal.h".into());
        }
        if self.features.contains("animation_frame") {
            h.push("core/animation_frame.h".into());
        }
        if self.features.contains("microtasks") {
            h.push("reactivity/microtask.h".into());
        }
        if self.features.contains("channels") {
            h.push("reactivity/channel.h".into());
        }
        if self.features.contains("text") {
            h.push("ui/text.h".into());
        }
        if self.features.contains("button") {
            h.push("ui/button.h".into());
        }
        if self.features.contains("input") {
            h.push("ui/input.h".into());
        }
        if self.features.contains("select") {
            h.push("ui/select.h".into());
        }
        if self.features.contains("listitem") {
            h.push("ui/list_item.h".into());
        }
        if self.features.contains("linebreak") {
            h.push("ui/line_break.h".into());
        }
        if self.features.contains("label") {
            h.push("ui/label.h".into());
        }
        if self.features.contains("ref") {
            h.push("core/node_handle.h".into());
        }
        if self.features.contains("event") {
            h.push("core/event.h".into());
        }
        if self.features.contains("image") {
            h.push("ui/image.h".into());
        }
        if self.features.contains("viewport") {
            h.push("viewport/viewport_node.h".into());
            h.push("viewport/viewport_texture.h".into());
        }
        if self.features.contains("svg") {
            h.push("ui/svg.h".into());
        }
        if self.features.contains("list") {
            h.push("ui/morph_list.h".into());
        }
        h
    }

    pub fn required_defines(&self) -> Vec<String> {
        let mut d = Vec::new();
        if self.features.contains("scroll") {
            d.push("MORPH_FEATURE_SCROLL".into());
        }
        if self.features.contains("radius") {
            d.push("MORPH_FEATURE_RADIUS".into());
        }
        if self.features.contains("text") {
            d.push("MORPH_FEATURE_TEXT".into());
        }
        if self.features.contains("bold") {
            d.push("MORPH_FEATURE_BOLD".into());
        }
        if self.features.contains("position") {
            d.push("MORPH_FEATURE_POSITION".into());
        }
        if self.features.contains("zindex") {
            d.push("MORPH_FEATURE_ZINDEX".into());
        }
        if self.features.contains("opacity") {
            d.push("MORPH_FEATURE_OPACITY".into());
        }
        if self.features.contains("flex") {
            d.push("MORPH_FEATURE_FLEX".into());
        }
        if self.features.contains("cursor") {
            d.push("MORPH_FEATURE_CURSOR".into());
        }
        if self.features.contains("border") {
            d.push("MORPH_FEATURE_BORDER".into());
        }
        if self.features.contains("transform") {
            d.push("MORPH_FEATURE_TRANSFORM".into());
        }
        if self.features.contains("gradient") {
            d.push("MORPH_FEATURE_GRADIENT".into());
        }
        if self.features.contains("grid") {
            d.push("MORPH_FEATURE_GRID".into());
        }
        if self.features.contains("shadow") {
            d.push("MORPH_FEATURE_SHADOW".into());
        }
        if self.features.contains("animation") {
            d.push("MORPH_FEATURE_ANIMATION".into());
        }
        if self.features.contains("media") {
            d.push("MORPH_FEATURE_MEDIA".into());
        }
        if self.features.contains("outline") {
            d.push("MORPH_FEATURE_OUTLINE".into());
        }
        if self.features.contains("textshadow") {
            d.push("MORPH_FEATURE_TEXT_SHADOW".into());
        }
        if self.features.contains("display_none") {
            d.push("MORPH_FEATURE_DISPLAY_NONE".into());
        }
        if self.features.contains("inline") {
            d.push("MORPH_FEATURE_INLINE".into());
        }
        if self.features.contains("margin_collapse") {
            d.push("MORPH_FEATURE_MARGIN_COLLAPSE".into());
        }
        if self.features.contains("min_max") {
            d.push("MORPH_FEATURE_MIN_MAX".into());
        }
        if self.features.contains("border_box") {
            d.push("MORPH_FEATURE_BORDER_BOX".into());
        }
        if self.features.contains("image") {
            d.push("MORPH_FEATURE_IMAGE".into());
        }
        if self.features.contains("viewport") {
            d.push("MORPH_FEATURE_VIEWPORT".into());
        }
        if self.features.contains("svg") {
            d.push("MORPH_FEATURE_SVG".into());
            if self.features.contains("svg_path") {
                d.push("MORPH_FEATURE_SVG_PATH".into());
            }
            if self.features.contains("svg_arc") {
                d.push("MORPH_FEATURE_SVG_ARC".into());
            }
            if self.features.contains("svg_stroke") {
                d.push("MORPH_FEATURE_SVG_STROKE".into());
            }
            if self.features.contains("svg_use") {
                d.push("MORPH_FEATURE_SVG_USE".into());
            }
            if self.features.contains("svg_gradient") {
                d.push("MORPH_FEATURE_SVG_GRADIENT".into());
            }
            if self.features.contains("svg_clip") {
                d.push("MORPH_FEATURE_SVG_CLIP".into());
            }
            if self.features.contains("svg_mask") {
                d.push("MORPH_FEATURE_SVG_MASK".into());
            }
            if self.features.contains("svg_pattern") {
                d.push("MORPH_FEATURE_SVG_PATTERN".into());
            }
            if self.features.contains("svg_text") {
                d.push("MORPH_FEATURE_SVG_TEXT".into());
            }
            if self.features.contains("svg_image") {
                d.push("MORPH_FEATURE_SVG_IMAGE".into());
            }
            if self.features.contains("svg_nested") {
                d.push("MORPH_FEATURE_SVG_NESTED".into());
            }
            if self.features.contains("svg_animate_css") {
                d.push("MORPH_FEATURE_SVG_ANIMATE_CSS".into());
            }
        }
        if self.features.contains("microtasks") {
            d.push("MORPH_FEATURE_MICROTASKS".into());
        }
        if self.features.contains("input") {
            d.push("MORPH_FEATURE_INPUT".into());
        }
        if self.features.contains("textarea") {
            d.push("MORPH_FEATURE_TEXTAREA".into());
        }
        if self.features.contains("linebreak") {
            d.push("MORPH_FEATURE_LINE_BREAK".into());
        }
        if self.features.contains("ref") {
            d.push("MORPH_FEATURE_REF".into());
        }
        if self.features.contains("select") {
            d.push("MORPH_FEATURE_SELECT".into());
        }
        if self.features.contains("listitem") {
            d.push("MORPH_FEATURE_LIST_ITEM".into());
        }
        if self.features.contains("label") {
            d.push("MORPH_FEATURE_LABEL".into());
        }
        if self.features.contains("event") {
            d.push("MORPH_FEATURE_EVENT".into());
        }
        if self.features.contains("dirty_rendering") || self.features.contains("scroll") {
            d.push("MORPH_FEATURE_DIRTY_RENDERING".into());
        }
        if self.features.contains("forge") {
            d.push("MORPH_RENDERER_FORGE".into());
        }
        // sokol_gfx (see GraphicsConfig::note_graphics): the umbrella define
        // gates the gfx/ translation units and backend link libraries in
        // morph-build; the per-backend define selects the sokol backend in
        // gfx/sokol_impl.cpp. Absent entirely in OpenGL-only builds.
        if self.features.contains("gfx_sokol") {
            d.push("MORPH_GFX_SOKOL".into());
        }
        if self.features.contains("gfx_sokol_first") {
            d.push("MORPH_GFX_SOKOL_FIRST".into());
        }
        for (feature, define) in [
            ("gfx_sokol_metal", "MORPH_GFX_SOKOL_METAL"),
            ("gfx_sokol_directx11", "MORPH_GFX_SOKOL_D3D11"),
            ("gfx_sokol_webgpu", "MORPH_GFX_SOKOL_WGPU"),
            ("gfx_sokol_vulkan", "MORPH_GFX_SOKOL_VULKAN"),
            ("gfx_sokol_glcore", "MORPH_GFX_SOKOL_GLCORE"),
        ] {
            if self.features.contains(feature) {
                d.push(define.into());
            }
        }
        // Agent inspection bridge (debug-profile builds + devrt only).
        if self.features.contains("agent") {
            d.push("MORPH_FEATURE_AGENT".into());
        }
        // Accessibility engines (config-selected, any profile): umbrella
        // plus the picked engine. Absent entirely when unset/"none".
        if self.features.contains("accessibility") {
            d.push("MORPH_FEATURE_ACCESSIBILITY".into());
        }
        for (feature, define) in [
            ("accessibility_accesskit", "MORPH_FEATURE_ACCESSKIT"),
            ("accessibility_morph", "MORPH_FEATURE_ACCESSIBILITY_MORPH"),
        ] {
            if self.features.contains(feature) {
                d.push(define.into());
            }
        }
        // Cursor-position callback (hover/active visuals, cursor shapes,
        // scrollbar drags) — one gate for the whole hover pipeline.
        if self.features.contains("hover")
            || self.features.contains("active")
            || self.features.contains("cursor")
            || self.features.contains("scroll")
        {
            d.push("MORPH_FEATURE_HOVER".into());
        }
        // No runtime `#ifdef` consumes this one (list machinery is
        // header-only) — it exists so the build can pick -O2 for
        // list-heavy apps (see opt_flag).
        if self.features.contains("list") {
            d.push("MORPH_FEATURE_LIST".into());
        }
        // Lean-binary subsystem flags (derived from scan, never user-set
        // — same rule as every CSS flag above). Each gates whole TUs
        // and/or template branches; dev builds define them all.
        if self.features.contains("reactivity") {
            d.push("MORPH_FEATURE_REACTIVITY".into());
        }
        if self.features.contains("tasks") {
            d.push("MORPH_FEATURE_TASKS".into());
        }
        if self.features.contains("animation_frame") {
            d.push("MORPH_FEATURE_ANIMATION_FRAME".into());
        }
        if self.features.contains("dialog") {
            d.push("MORPH_FEATURE_DIALOG".into());
        }
        if self.features.contains("net") {
            d.push("MORPH_FEATURE_NET".into());
            // Workers + coroutine resume run through the scheduler.
            if !self.features.contains("tasks") {
                d.push("MORPH_FEATURE_TASKS".into());
            }
        }
        if self.features.contains("ownership") {
            d.push("MORPH_FEATURE_OWNERSHIP".into());
        }
        if self.features.contains("pagecache") {
            d.push("MORPH_FEATURE_PAGECACHE".into());
        }
        // HarfBuzz text shaping: emoji, complex scripts, dynamic text,
        // and input fields. Everything else shapes 1:1 in FreeType.
        if self.features.contains("harfbuzz") {
            d.push("MORPH_FEATURE_HARFBUZZ".into());
        }
        d
    }

    fn walk(nodes: &[IRNode]) -> Vec<&IRNode> {
        let mut out = Vec::new();
        for n in nodes {
            out.push(n);
            out.extend(Self::walk(&n.children));
            out.extend(Self::walk(&n.then_nodes));
            out.extend(Self::walk(&n.else_nodes));
            if let Some(ref tmpl) = n.item_template {
                out.push(tmpl);
                out.extend(Self::walk(&tmpl.children));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_with_hover_border_color() -> IRNode {
        let mut node = IRNode {
            node_id: "node_0001".to_string(),
            node_type: "div".to_string(),
            ..Default::default()
        };
        let mut hover = IRStyle::default();
        hover.border_color = [0.5, 0.5, 0.5, 1.0];
        node.hover_style = Some(hover);
        node
    }

    #[test]
    fn hover_only_border_color_enables_border_feature() {
        // Regression: hover border-color with no width/style still emits
        // `->borderColor`, which needs MORPH_FEATURE_BORDER compiled in.
        let win = IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            modal: false,
            renderer: "flash".to_string(),
            nodes: vec![node_with_hover_border_color()],
            startup_logs: Vec::new(),
            premain_functions: Vec::new(),
            module_init_calls: Vec::new(),
            extra_headers: Vec::new(),
            state_vars: Vec::new(),
            ref_vars: Vec::new(),
            reactive_consts: Vec::new(),
            reactive_const_types: Default::default(),
            fn_return_types: Default::default(),
            route_props: Vec::new(),
            shared_vars: Vec::new(),
            effect_decls: Vec::new(),
            cpp_imports: Vec::new(),
            event_decls: Vec::new(),
            mid_assignments: Vec::new(),
            module_bindings: Vec::new(),
            channel_subs: Vec::new(),
            keyframes: std::collections::HashMap::new(),
            mutable_locals: Vec::new(),
            body_effects: Vec::new(),
        };
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(fs.features.contains("border"));
        assert!(fs.required_defines().contains(&"MORPH_FEATURE_BORDER".to_string()));
    }

    fn text_window(text: &str, node_type: &str) -> IRWindow {
        let mut node = IRNode {
            node_id: "node_0001".to_string(),
            node_type: node_type.to_string(),
            text_content: text.to_string(),
            ..Default::default()
        };
        if node_type == "input" {
            node.text_content = String::new();
        }
        IRWindow {
            window_id: "main".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            modal: false,
            renderer: "flash".to_string(),
            nodes: vec![node],
            startup_logs: Vec::new(),
            premain_functions: Vec::new(),
            module_init_calls: Vec::new(),
            extra_headers: Vec::new(),
            state_vars: Vec::new(),
            ref_vars: Vec::new(),
            reactive_consts: Vec::new(),
            reactive_const_types: Default::default(),
            fn_return_types: Default::default(),
            route_props: Vec::new(),
            shared_vars: Vec::new(),
            effect_decls: Vec::new(),
            cpp_imports: Vec::new(),
            event_decls: Vec::new(),
            mid_assignments: Vec::new(),
            module_bindings: Vec::new(),
            channel_subs: Vec::new(),
            keyframes: std::collections::HashMap::new(),
            mutable_locals: Vec::new(),
            body_effects: Vec::new(),
        }
    }

    fn defines_for(text: &str, node_type: &str) -> Vec<String> {
        let win = text_window(text, node_type);
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        fs.required_defines()
    }

    #[test]
    fn harfbuzz_triggers_on_emoji_and_complex_scripts() {
        for text in ["hello 🎉", "مرحبا", "नमस्ते", "שלום", "สวัสดี", "👨‍👩‍👧"]
        {
            let d = defines_for(text, "__text__");
            assert!(
                d.contains(&"MORPH_FEATURE_HARFBUZZ".to_string()),
                "{text:?} should shape via HarfBuzz"
            );
        }
    }

    #[test]
    fn harfbuzz_stays_off_for_plain_and_cjk_text() {
        for text in [
            "hello world",
            "123",
            "Bonjour le monde",
            "日本語テスト",
            "한글",
            "Ελληνικά",
            "Кириллица",
        ] {
            let d = defines_for(text, "__text__");
            assert!(
                !d.contains(&"MORPH_FEATURE_HARFBUZZ".to_string()),
                "{text:?} should shape in FreeType"
            );
        }
    }

    #[test]
    fn harfbuzz_forced_by_reactive_text_and_inputs() {
        let d = defines_for("", "input");
        assert!(d.contains(&"MORPH_FEATURE_HARFBUZZ".to_string()), "inputs take anything");
        let mut win = text_window("plain", "__text__");
        win.nodes[0].reactive_text = "{name}".to_string();
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(fs.required_defines().contains(&"MORPH_FEATURE_HARFBUZZ".to_string()));
    }

    #[test]
    fn ownership_detected_in_handler_lambdas() {
        // Desugared `<a parent/modal>` links and `new Window` lambdas
        // carry ownership keys in node events, not premain text.
        use morph_ir::IREvent;
        for target in [
            "JsValue __w = __morph_create_window(1, JsObject{{\"parent\", 3}, {\"modal\", true}});",
            "new Window(\"/settings\", { width: 500, parent: w, modal: true })",
        ] {
            let mut win = text_window("plain", "__text__");
            win.nodes[0].events.push(IREvent {
                trigger: "click".to_string(),
                action: "call".to_string(),
                target: target.to_string(),
                shadowed: vec![],
                ..Default::default()
            });
            let mut fs = FeatureSet::new();
            fs.scan(std::slice::from_ref(&win));
            assert!(
                fs.required_defines().contains(&"MORPH_FEATURE_OWNERSHIP".to_string()),
                "{target:?} should enable ownership"
            );
        }
    }

    #[test]
    fn keyboard_handler_enables_event_define() {
        // Key callbacks are registered under MORPH_FEATURE_EVENT. Keyboard
        // handlers must not depend on an <input> being present.
        use morph_ir::IREvent;
        let mut win = text_window("plain", "__text__");
        win.nodes[0].events.push(IREvent {
            trigger: "keydown".to_string(),
            action: "call".to_string(),
            target: "keyDown(e)".to_string(),
            shadowed: vec![],
            ..Default::default()
        });
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(
            fs.required_defines().contains(&"MORPH_FEATURE_EVENT".to_string()),
            "keyboard handlers should enable the event feature"
        );
    }

    #[test]
    fn timers_detected_in_handler_lambdas() {
        // Timer calls in node handlers are translated at emit time; both
        // the JS spelling and the lowered runtime spelling must link the
        // scheduler TU (otherwise the app fails at link with an undefined
        // `morph::set_timeout`).
        use morph_ir::IREvent;
        for target in [
            "setTimeout(() => done(), 10)",
            "setInterval(() => tick(), 100)",
            "clearTimeout(id)",
            "clearInterval(id)",
            "morph::set_timeout(std::function<void()>([]() { done(); }), 10)",
        ] {
            let mut win = text_window("plain", "__text__");
            win.nodes[0].events.push(IREvent {
                trigger: "click".to_string(),
                action: "call".to_string(),
                target: target.to_string(),
                shadowed: vec![],
                ..Default::default()
            });
            let mut fs = FeatureSet::new();
            fs.scan(std::slice::from_ref(&win));
            assert!(
                fs.required_defines().contains(&"MORPH_FEATURE_TASKS".to_string()),
                "{target:?} should enable tasks"
            );
        }
    }

    #[test]
    fn stylesheet_position_rule_enables_position_feature() {
        // Regression for docs/dev/bugs#2: `.toast { position: fixed }` must
        // keep MORPH_FEATURE_POSITION linked even when no static node style
        // carries it (the class applies dynamically at runtime).
        let win = text_window("plain", "__text__");
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(!fs.required_defines().contains(&"MORPH_FEATURE_POSITION".to_string()));
        let props = HashMap::from([
            ("position".to_string(), "fixed".to_string()),
            ("bottom".to_string(), "22px".to_string()),
        ]);
        fs.scan_css_map(&props);
        assert!(fs.required_defines().contains(&"MORPH_FEATURE_POSITION".to_string()));
    }

    #[test]
    fn static_position_style_enables_position_feature() {
        let mut win = text_window("plain", "__text__");
        win.nodes[0].style.position = "fixed".to_string();
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(fs.required_defines().contains(&"MORPH_FEATURE_POSITION".to_string()));
    }

    #[test]
    fn graphics_off_by_default_and_defines_when_noted() {
        // OpenGL-only apps (and every pre-graphics-config test window)
        // must see zero sokol defines in the compile line.
        let mut fs = FeatureSet::new();
        assert!(!fs.required_defines().iter().any(|d| d.starts_with("MORPH_GFX")));
        fs.note_graphics(Some("vulkan"), false);
        let d = fs.required_defines();
        assert!(d.contains(&"MORPH_GFX_SOKOL".to_string()));
        assert!(d.contains(&"MORPH_GFX_SOKOL_VULKAN".to_string()));
        assert!(!d.contains(&"MORPH_GFX_SOKOL_METAL".to_string()));
        assert!(!d.contains(&"MORPH_GFX_SOKOL_FIRST".to_string()), "not chain head");
        let mut first = FeatureSet::new();
        first.note_graphics(Some("glcore"), true);
        let df = first.required_defines();
        assert!(df.contains(&"MORPH_GFX_SOKOL_FIRST".to_string()));
        assert!(df.contains(&"MORPH_GFX_SOKOL_GLCORE".to_string()));
    }

    #[test]
    fn agent_and_accessibility_defines_only_when_noted() {
        // Default/new apps: no agent or accessibility define anywhere.
        let mut fs = FeatureSet::new();
        let d0 = fs.required_defines();
        assert!(!d0.contains(&"MORPH_FEATURE_AGENT".to_string()));
        assert!(!d0.iter().any(|d| d.starts_with("MORPH_FEATURE_ACCESS")));
        // Agent: only when the build profile notes it (debug/dev builds).
        fs.note_agent(false);
        assert!(!fs.required_defines().contains(&"MORPH_FEATURE_AGENT".to_string()));
        fs.note_agent(true);
        assert!(fs.required_defines().contains(&"MORPH_FEATURE_AGENT".to_string()));
        // Accessibility: umbrella + picked engine, config-driven.
        let mut ak = FeatureSet::new();
        ak.note_accessibility(Some("accesskit"));
        let da = ak.required_defines();
        assert!(da.contains(&"MORPH_FEATURE_ACCESSIBILITY".to_string()));
        assert!(da.contains(&"MORPH_FEATURE_ACCESSKIT".to_string()));
        assert!(!da.contains(&"MORPH_FEATURE_ACCESSIBILITY_MORPH".to_string()));
        // Reserved own engine: umbrella + its (future) define, no AccessKit.
        let mut mo = FeatureSet::new();
        mo.note_accessibility(Some("morph"));
        let dm = mo.required_defines();
        assert!(dm.contains(&"MORPH_FEATURE_ACCESSIBILITY".to_string()));
        assert!(dm.contains(&"MORPH_FEATURE_ACCESSIBILITY_MORPH".to_string()));
        assert!(!dm.contains(&"MORPH_FEATURE_ACCESSKIT".to_string()));
        // No engine noted: nothing.
        let mut none = FeatureSet::new();
        none.note_accessibility(None);
        assert!(!none
            .required_defines()
            .iter()
            .any(|d| d.starts_with("MORPH_FEATURE_ACCESS")));
    }

    #[test]
    fn viewport_enables_viewport_and_image_features() {
        let win = text_window("plain", "viewport");
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        let d = fs.required_defines();
        assert!(d.contains(&"MORPH_FEATURE_VIEWPORT".to_string()));
        assert!(d.contains(&"MORPH_FEATURE_IMAGE".to_string()));
        assert!(
            d.contains(&"MORPH_FEATURE_HOVER".to_string()),
            "viewport driver pointer hooks need cursor tracking"
        );
        assert!(fs.required_headers().contains(&"viewport/viewport_node.h".to_string()));
        // No viewport anywhere: neither define appears.
        let plain = text_window("plain", "div");
        let mut fs2 = FeatureSet::new();
        fs2.scan(std::slice::from_ref(&plain));
        assert!(!fs2.required_defines().contains(&"MORPH_FEATURE_VIEWPORT".to_string()));
        assert!(!fs2.required_defines().contains(&"MORPH_FEATURE_HOVER".to_string()));
    }

    #[test]
    fn svg_scene_enables_capability_defines_and_header() {
        let mut node = IRNode {
            node_id: "node_0001".to_string(),
            node_type: "svg".to_string(),
            ..Default::default()
        };
        let mut scene = morph_svg::SvgScene {
            view_box: Some([0.0, 0.0, 10.0, 10.0]),
            width: None,
            height: None,
            image_context: true,
            preserve_aspect_ratio: Default::default(),
            shapes: Vec::new(),
            gradients: Vec::new(),
            clips: Vec::new(),
            masks: Vec::new(),
            patterns: Vec::new(),
            images: Vec::new(),
            elements: Vec::new(),
            features: vec!["path".into()],
        };
        node.svg_scene = Some(Box::new(scene.clone()));
        let win = IRWindow { nodes: vec![node], ..Default::default() };
        let mut fs = FeatureSet::new();
        fs.scan(std::slice::from_ref(&win));
        assert!(fs.required_headers().contains(&"ui/svg.h".to_string()));
        let defines = fs.required_defines();
        assert!(defines.contains(&"MORPH_FEATURE_SVG".to_string()));
        assert!(defines.contains(&"MORPH_FEATURE_SVG_PATH".to_string()));
        assert!(!defines.contains(&"MORPH_FEATURE_SVG_ARC".to_string()));
        assert!(!defines.contains(&"MORPH_FEATURE_SVG_STROKE".to_string()));
        assert!(!defines.contains(&"MORPH_FEATURE_SVG_USE".to_string()));
        assert!(!defines.contains(&"MORPH_FEATURE_SVG_GRADIENT".to_string()));
        assert!(!defines.contains(&"MORPH_FEATURE_SVG_CLIP".to_string()));

        scene.features = vec![
            "path".into(),
            "arc".into(),
            "stroke".into(),
            "use".into(),
            "gradient".into(),
            "clip".into(),
            "mask".into(),
            "pattern".into(),
            "text".into(),
            "image".into(),
            "nested".into(),
        ];
        let mut fs = FeatureSet::new();
        let node2 = IRNode {
            node_id: "node_0002".to_string(),
            node_type: "svg".to_string(),
            svg_scene: Some(Box::new(scene)),
            ..Default::default()
        };
        let win = IRWindow { nodes: vec![node2], ..Default::default() };
        fs.scan(std::slice::from_ref(&win));
        let defines = fs.required_defines();
        for want in [
            "MORPH_FEATURE_SVG",
            "MORPH_FEATURE_SVG_PATH",
            "MORPH_FEATURE_SVG_ARC",
            "MORPH_FEATURE_SVG_STROKE",
            "MORPH_FEATURE_SVG_USE",
            "MORPH_FEATURE_SVG_GRADIENT",
            "MORPH_FEATURE_SVG_CLIP",
            "MORPH_FEATURE_SVG_MASK",
            "MORPH_FEATURE_SVG_PATTERN",
            "MORPH_FEATURE_SVG_TEXT",
            "MORPH_FEATURE_SVG_IMAGE",
            "MORPH_FEATURE_SVG_NESTED",
            "MORPH_FEATURE_HARFBUZZ",
        ] {
            assert!(defines.contains(&want.to_string()), "{want} should be defined");
        }
    }

    #[test]
    fn stylesheet_shorthands_enable_matching_features() {
        let mut fs = FeatureSet::new();
        let props = HashMap::from([
            ("display".to_string(), "none".to_string()),
            ("overflow-x".to_string(), "auto".to_string()),
            ("border".to_string(), "1px solid #fff".to_string()),
            ("flex".to_string(), "1".to_string()),
        ]);
        fs.scan_css_map(&props);
        let defines = fs.required_defines();
        for want in [
            "MORPH_FEATURE_DISPLAY_NONE",
            "MORPH_FEATURE_SCROLL",
            "MORPH_FEATURE_BORDER",
            "MORPH_FEATURE_FLEX",
            "MORPH_FEATURE_DIRTY_RENDERING",
        ] {
            assert!(defines.contains(&want.to_string()), "{want} should be defined");
        }
    }
}
