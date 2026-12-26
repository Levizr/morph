use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::IRStyle;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IRNode {
    pub node_id: String,
    pub node_type: String,
    pub style: IRStyle,
    pub hover_style: Option<IRStyle>,
    pub active_style: Option<IRStyle>,
    /// Full base-style variants for width-based `@media` queries. Each
    /// variant covers an inclusive integer viewport range; an empty list
    /// means the node is not responsive.
    #[serde(default)]
    pub media_styles: Vec<IRMediaStyle>,
    pub children: Vec<Self>,
    pub events: Vec<IREvent>,
    pub text_content: String,
    pub attrs: HashMap<String, String>,
    pub reactive_attrs: HashMap<String, String>,
    pub reactive_text: String,
    pub reactive_class: String,
    /// Stylesheet rules that may apply to this node when its runtime
    /// `className` carries the required tokens (fully-dynamic classes,
    /// e.g. `` `thumb ${item.thumb}` ``). Precompiled at build time in
    /// stylesheet source order; codegen emits a token-presence check +
    /// declaration assignments per rule, bracketed by a restore of the
    /// node's build-time base style so removed tokens un-apply.
    /// Empty for fully-static nodes and for analyzed ternaries that the
    /// conditional-class path already covers without stylesheet rules.
    #[serde(default)]
    pub dynamic_class_rules: Vec<IRDynamicClassRule>,
    pub reactive_style: HashMap<String, String>,
    /// `ref={handle}` target. Holds the emitted `morph::NodeHandle`
    /// expression (entry statics are bare names, route mounts use
    /// `ctx->…`). Empty when the node has no ref. Boxed so a rarely used
    /// field does not inflate every `IRNode` stack slot in the builder.
    #[serde(default, rename = "ref")]
    pub node_ref: Option<Box<str>>,
    pub class_conditional_effects: Vec<IRConditionalClassEffect>,
    pub condition_expr: String,
    pub then_nodes: Vec<Self>,
    pub else_nodes: Vec<Self>,
    pub list_expr: String,
    pub list_key_expr: String,
    pub item_template: Option<Box<Self>>,
    pub list_item_param: String,
    pub list_index_param: String,
    /// Per-item `morphState` slots owned by component instances inside
    /// this list's item template. Allocated fresh by each item factory and
    /// destroyed with the row node.
    #[serde(default)]
    pub list_state_vars: Vec<HashMap<String, String>>,
    /// Component helper functions emitted for this list's item template.
    /// Each entry is a complete C++ function definition; codegen turns it
    /// into a method on the per-item state struct.
    #[serde(default)]
    pub list_helper_fns: Vec<String>,
    pub animations: Vec<IRAnimation>,
    pub hover_animations: Vec<IRAnimation>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub transition_duration: f32,
    pub transition_easing: String,
    /// Enums visible where this node was authored. Reactive expressions
    /// (text/condition/list/style/attrs) are raw JS translated later by
    /// codegen, so `Color.Red` must inline there too.
    #[serde(default)]
    pub enums: HashMap<String, morph_parser::MxEnum>,
    /// Class names visible where this node was authored. Reactive
    /// expressions are translated later by codegen, so `typeof C` and
    /// `value instanceof C` must recognize imported/local classes there.
    #[serde(default)]
    pub classes: std::collections::HashSet<String>,
    /// `import * as ns` aliases visible where this node was authored,
    /// keyed by local alias → C++ namespace prefix. Reactive expressions
    /// translate later in codegen and resolve `ns.member` through these.
    #[serde(default)]
    pub namespace_aliases: HashMap<String, String>,
    /// Getter/setter flags for every class visible where this node was
    /// authored. Reactive expressions translate in codegen, so
    /// `obj.value`/`lib.Class.value` need the same accessor lowering as
    /// module snippets.
    #[serde(default)]
    pub class_accessors: HashMap<String, HashMap<String, morpher::AccessorFlags>>,
    /// Rest-parameter function shapes visible where this node was
    /// authored. Reactive JSX expressions are translated in codegen, so
    /// direct calls need the same call-site packing as module snippets.
    #[serde(default)]
    pub rest_functions: HashMap<String, usize>,
    /// Rest-parameter constructor shapes visible at this node.
    #[serde(default)]
    pub rest_constructors: HashMap<String, usize>,
    /// SVG scene for `node_type == "svg"`: normalized shapes, resolved
    /// paint/stroke styles, viewBox, and used capabilities. Present only
    /// on SVG root nodes; produced by the JSX frontend for inline `<svg>`
    /// and by the XML frontend for `<img src="…svg">` (sealed
    /// `image_context` scenes), and emitted by codegen into `SvgNode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_scene: Option<Box<morph_svg::SvgScene>>,
}

impl Default for IRNode {
    fn default() -> Self {
        Self {
            node_id: String::new(),
            node_type: String::new(),
            style: IRStyle::new(),
            hover_style: None,
            active_style: None,
            media_styles: vec![],
            children: vec![],
            events: vec![],
            text_content: String::new(),
            attrs: HashMap::new(),
            reactive_attrs: HashMap::new(),
            reactive_text: String::new(),
            reactive_class: String::new(),
            dynamic_class_rules: Vec::new(),
            reactive_style: HashMap::new(),
            node_ref: None,
            class_conditional_effects: vec![],
            condition_expr: String::new(),
            then_nodes: vec![],
            else_nodes: vec![],
            list_expr: String::new(),
            list_key_expr: String::new(),
            item_template: None,
            list_item_param: "item".to_string(),
            list_index_param: String::new(),
            list_state_vars: vec![],
            list_helper_fns: vec![],
            animations: vec![],
            hover_animations: vec![],
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            transition_duration: 0.0,
            transition_easing: "ease-in-out".to_string(),
            enums: HashMap::new(),
            classes: std::collections::HashSet::new(),
            namespace_aliases: HashMap::new(),
            class_accessors: HashMap::new(),
            rest_functions: HashMap::new(),
            rest_constructors: HashMap::new(),
            svg_scene: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IRWindow {
    pub window_id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub visible: bool,
    pub min_width: Option<u32>,
    pub max_width: Option<u32>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
    pub modal: bool,
    pub renderer: String,
    pub nodes: Vec<IRNode>,
    pub startup_logs: Vec<String>,
    pub premain_functions: Vec<String>,
    /// Fully-qualified module initializer calls (`::app::<ns>::__morph_module_init`)
    /// that run once before `main` enters the event loop. Entry and route
    /// builds contribute; codegen dedupes and calls them in order.
    #[serde(default)]
    pub module_init_calls: Vec<String>,
    pub extra_headers: Vec<String>,
    pub state_vars: Vec<HashMap<String, String>>,
    /// `morphRef()` declarations: `source` (JS name), `name` (C++
    /// identifier), `scope` (`window` or `ctx`), `expr` (emitted handle
    /// expression). Window handles are emitted as app-global statics;
    /// route handles live in the mount context.
    #[serde(default)]
    pub ref_vars: Vec<HashMap<String, String>>,
    pub reactive_consts: Vec<String>,
    /// C++ types of reactive const wrappers, keyed by original and mangled
    /// name. Codegen seeds these as ambient types so member access picks
    /// `->` for `shared_ptr` class instances and brackets for JS objects.
    #[serde(default)]
    pub reactive_const_types: HashMap<String, String>,
    /// C++ return types of inner/module functions, keyed by source name.
    /// Seeded into ambient state types for node expressions so a call
    /// result can choose bracket access (`make()["name"]`).
    #[serde(default)]
    pub fn_return_types: HashMap<String, String>,
    /// Mutable body locals (`let` reassigned by body-level flow): `name`
    /// (emitted, instance-mangled), `init` (source text), `type` (C++
    /// signal type). Declared as `Signal<T>` statics; body effects seed
    /// them on every run.
    #[serde(default)]
    pub mutable_locals: Vec<HashMap<String, String>>,
    /// Setup effects for body-level flow (`if`/`for`/`...` outside
    /// functions), one `[]() -> auto {...}` lambda per component that has
    /// any. Emitted before node construction so JSX reads seeded values.
    #[serde(default)]
    pub body_effects: Vec<String>,
    /// Route root prop declarations (empty for entry windows): one entry
    /// per declared prop — `name`, `class` (C++ type class), `optional`.
    /// Props are context members (`ctx-><name>`, like state); the mount
    /// prologue assigns each from the runtime `__props` object.
    #[serde(default)]
    pub route_props: Vec<HashMap<String, String>>,
    pub effect_decls: Vec<HashMap<String, String>>,
    /// morphShared declarations, one entry per declaration site.
    pub shared_vars: Vec<HashMap<String, String>>,
    /// morphEvent declarations, one entry per visible event binding:
    /// `key` (module path + name identity), `ns` (module namespace),
    /// `accessor` (`evt_<name>`), `event` (source name), `channel`
    /// (legacy string id, dev-TU only), `module` (display path for
    /// header mapping comments). The build TU emits one static
    /// `Channel` per entry and lowers string channel references to
    /// the accessor; the dev TU keeps the string registry.
    #[serde(default)]
    pub event_decls: Vec<HashMap<String, String>>,
    /// Event subscriptions: `channel` + `body` (a `[](const JsValue&)`
    /// listener). Emitters subscribe at startup.
    pub channel_subs: Vec<HashMap<String, String>>,
    /// `mid` native index assignments, one entry per (tagged instance ×
    /// state slot): `ns` (component scope), `comp`, `mid`, `const`
    /// (`MID_*`), `index` (ordinal among tagged instances), `signal`
    /// (backing `__st_` static), `getter`/`setter`/`init`, `module`, `loc`.
    #[serde(default)]
    pub mid_assignments: Vec<HashMap<String, String>>,
    /// Universal module bindings (functions/vars/classes + re-export
    /// aliases): `key` (module path + name identity), `kind`
    /// (`function`/`var`/`class`/`alias`), `ns`, `name`, `module`, plus
    /// `target_ns`/`target_name` for aliases. Codegen emits definitions
    /// in the defining namespace and `using`-aliases for re-exports.
    #[serde(default)]
    pub module_bindings: Vec<HashMap<String, String>>,
    pub cpp_imports: Vec<HashMap<String, String>>,
    pub keyframes: HashMap<String, Vec<IRKeyframe>>,
}

/// One breakpoint variant produced by `@media` cascade resolution. The
/// style is complete (base + every matching media rule), so the runtime
/// can swap it in without replaying declarations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IRMediaStyle {
    pub min_width: u32,
    pub max_width: Option<u32>,
    pub style: IRStyle,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IREvent {
    pub trigger: String,
    pub action: String,
    pub target: String,
    /// Handler-local bindings that shadow ambient state/prop/import names.
    /// Codegen filters these out of `state_vars`/`state_types` so a DOM
    /// handler parameter or destructured payload field is not rewritten to
    /// the outer signal accessor.
    #[serde(default)]
    pub shadowed: Vec<String>,
    /// Rest-parameter function shapes visible where this handler was
    /// written, keyed by the local callee name. Event handlers are
    /// translated textually at emit time, so they need their own copy of
    /// the callable metadata that module/component snippets get from the
    /// instance frame.
    #[serde(default)]
    pub rest_functions: HashMap<String, usize>,
    /// Rest-parameter constructor shapes visible at the handler site.
    #[serde(default)]
    pub rest_constructors: HashMap<String, usize>,
    /// Enum metadata visible at the handler site. Handler targets are raw
    /// JS strings translated in codegen, so `Color.Red` must inline there.
    #[serde(default)]
    pub enums: HashMap<String, morph_parser::MxEnum>,
    /// Class names visible at the handler site. Handler targets are raw JS
    /// strings translated in codegen, so `instanceof C`/`typeof C` must
    /// recognize classes there.
    #[serde(default)]
    pub classes: std::collections::HashSet<String>,
    /// `import * as ns` aliases visible at the handler site. Handler
    /// targets translate later in codegen and resolve `ns.member` through
    /// these (values, functions, classes, enums).
    #[serde(default)]
    pub namespace_aliases: HashMap<String, String>,
    /// Getter/setter flags for every class visible at the handler site.
    /// `obj.value` must call the lowered accessor, like ambient snippets.
    #[serde(default)]
    pub class_accessors: HashMap<String, HashMap<String, morpher::AccessorFlags>>,
}

/// One stylesheet rule a dynamic `className` may activate at runtime:
/// it applies while every token in `required_classes` is present in the
/// element's class string. `styles` keeps declaration source order
/// (later declarations win, like the cascade).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IRDynamicClassRule {
    pub required_classes: Vec<String>,
    pub styles: Vec<(String, String)>,
}

/// A conditional class style effect: when `condition` (a C++ bool expr) is true,
///
/// apply `on_styles`; otherwise apply `off_styles` (CSS property → value),
/// or reset affected fields to defaults when `off_styles` is empty.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IRConditionalClassEffect {
    pub condition: String,
    pub on_styles: HashMap<String, String>,
    pub off_styles: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IRAnimation {
    pub name: String,
    pub easing: String,
    pub direction: String,
    pub fill_mode: String,
    pub play_state: String,
    pub duration: f32,
    pub delay: f32,
    pub iterations: f32,
}

impl Default for IRAnimation {
    fn default() -> Self {
        Self {
            name: String::new(),
            easing: "linear".into(),
            direction: "normal".into(),
            fill_mode: "none".into(),
            play_state: "running".into(),
            duration: 0.0,
            delay: 0.0,
            iterations: 1.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IRKeyframe {
    pub offset: f32,
    pub style: IRStyle,
    /// IR style field names explicitly declared (e.g. "opacity", "bg_color").
    pub declared: Vec<String>,
    /// Raw CSS values needing layout-time resolution (transforms, % lengths).
    /// Property name (CSS) → CSS string.
    pub raw: HashMap<String, String>,
}
