use std::collections::{BTreeSet, HashMap, HashSet};
use std::str::FromStr;

use super::type_resolver::headers_for;
use crate::CallableSignature;

pub const INDENT: &str = "    ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeMode {
    /// Respect user-declared type annotations; infer types only for unannotated vars
    Strict,
    /// Ignore user annotations and always analyze the code to pick the best native type
    #[default]
    Infer,
}

impl FromStr for TypeMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "strict" => Ok(TypeMode::Strict),
            "infer" => Ok(TypeMode::Infer),
            _ => Err(format!("invalid type mode: {} (expected 'strict' or 'infer')", s)),
        }
    }
}

impl std::fmt::Display for TypeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TypeMode::Strict => write!(f, "strict"),
            TypeMode::Infer => write!(f, "infer"),
        }
    }
}

/// Which accessor halves a class property declares. Static and instance
/// accessors of the same name can coexist, so each half records its kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AccessorFlags {
    pub getter: bool,
    pub setter: bool,
    pub static_getter: bool,
    pub static_setter: bool,
}

impl AccessorFlags {
    pub const fn has_getter(&self, is_static: bool) -> bool {
        if is_static { self.static_getter } else { self.getter }
    }

    pub const fn has_setter(&self, is_static: bool) -> bool {
        if is_static { self.static_setter } else { self.setter }
    }
}

#[derive(Debug, Clone)]
pub struct Ctx {
    pub indent_level: usize,
    pub needed: BTreeSet<String>,
    /// Absolute path to the runtime cpp directory (used to emit global includes).
    pub runtime_path: Option<String>,
    /// Type resolution mode (strict vs infer).
    pub type_mode: TypeMode,
    pub template_params: HashSet<String>,
    pub class_names: HashSet<String>,
    /// Classes declared inside a function body. The C++ type is local to
    /// that function, so declarations that escape it emit `auto` while
    /// semantic type maps keep the class name for member lowering.
    pub local_class_names: HashSet<String>,
    pub interface_props: HashMap<String, HashMap<String, String>>, // iface name -> prop -> cpp type
    /// Inferred/declared field types per class (`#field` keys keep the `#`).
    pub class_field_types: HashMap<String, HashMap<String, String>>,
    /// Accessor properties per class: property -> getter/setter presence.
    pub class_accessors: HashMap<String, HashMap<String, AccessorFlags>>,
    /// Constructor shapes per class (rest parameter packing at `new` sites).
    pub class_constructors: HashMap<String, CallableSignature>,
    /// Visible user function shapes (rest parameter packing at call sites).
    pub fn_signatures: HashMap<String, CallableSignature>,
    /// Visible TypeScript enums by local name; member accesses inline to
    /// their number/string values.
    pub enums: HashMap<String, morph_parser::MxEnum>,
    pub var_types: HashMap<String, String>,
    /// Declared element type for variables whose C++ storage is `JsArray`
    /// (`string[]` params, destructured rest arrays, `.raw`). Indexed reads
    /// consult this before treating an element as a number.
    pub js_array_elem_types: HashMap<String, String>,
    /// `import * as ns` aliases to their C++ namespace prefix. Resolving a
    /// member (`ns.value`, `ns.Class`, `ns.Enum.Member`) starts here.
    pub namespace_aliases: HashMap<String, String>,
    /// C++ types for unannotated parameters at positions where the call
    /// site fixes the type (`.then((response) => ...)`). Keyed by the
    /// parameter span start so nested callbacks never collide.
    pub contextual_param_types: HashMap<u32, String>,
    pub shared_ptr_vars: HashSet<String>,
    pub unique_ptr_vars: HashSet<String>,
    /// Shared bindings currently being initialized through a heap cell,
    /// mapped to an owning cell variable. Initializer closures capture the
    /// cell (not the still-empty shared_ptr) by value so the cell outlives
    /// the frame; the binding itself is a reference into that cell.
    pub deferred_shared_boxes: HashMap<String, String>,
    pub fn_expr_depth: usize,
    pub fn_body_depth: usize,
    pub arrow_depth: usize,
    /// Set while emitting the signature of a closure stored as a JS
    /// function value: unannotated parameters become `JsValue` so the
    /// runtime call adapter can pass dynamic arguments without a generic
    /// lambda. Consumed once by `format_params`.
    pub force_js_value_params: bool,
    pub is_async_fn: usize,
    pub has_infinite_loop: bool,
    pub drop_return_value: bool,
    pub class_name: Option<String>,
    pub super_class_name: Option<String>,
    /// True while emitting a `static` method body: `this` denotes the class.
    pub in_static_method: bool,
    /// True while emitting a class constructor body (and its parameter
    /// defaults/initializer list). `new.target` reads the active target;
    /// plain functions and methods emit `undefined`.
    pub in_constructor: bool,
    pub event_handler: bool,
    pub state_vars: HashMap<String, String>,
    pub js_object_params: HashSet<String>,
    /// Locals holding Window handles (WID ints): `useWindow()` /
    /// `new Window()` results. Method/property lowering applies only
    /// to these names — user objects with same-named methods are untouched.
    pub window_vars: HashSet<String>,
    /// Private field names per class: class name -> set of private field names
    /// (original TS names). Used to mangle `#field` to `__private_class_field`.
    pub private_fields: HashMap<String, HashSet<String>>,
    pub async_fns: HashSet<String>,
    pub fn_return_types: HashMap<String, String>,
    pub current_fn: Option<String>,
    /// C++ return type of the function/lambda whose body is being emitted.
    /// `return Promise.resolve(value)` uses it to pick the matching
    /// `Result<T>::resolved(...)` form in sync functions.
    pub current_return_type: Option<String>,
    /// Build-time `import.meta.env` constants (`morph.config.json` keys).
    pub env: HashMap<String, String>,
    /// Per-app identity for file-backed platform APIs (`morphStorage`).
    pub app_id: String,
}

impl Default for Ctx {
    fn default() -> Self {
        Self {
            indent_level: 1,
            needed: BTreeSet::new(),
            runtime_path: None,
            type_mode: TypeMode::Infer,
            template_params: HashSet::new(),
            class_names: HashSet::new(),
            local_class_names: HashSet::new(),
            interface_props: HashMap::new(),
            class_field_types: HashMap::new(),
            class_accessors: HashMap::new(),
            class_constructors: HashMap::new(),
            fn_signatures: HashMap::new(),
            enums: HashMap::new(),
            var_types: HashMap::new(),
            js_array_elem_types: HashMap::new(),
            namespace_aliases: HashMap::new(),
            contextual_param_types: HashMap::new(),
            shared_ptr_vars: HashSet::new(),
            unique_ptr_vars: HashSet::new(),
            deferred_shared_boxes: HashMap::new(),
            fn_expr_depth: 0,
            fn_body_depth: 0,
            arrow_depth: 0,
            force_js_value_params: false,
            is_async_fn: 0,
            has_infinite_loop: false,
            drop_return_value: false,
            class_name: None,
            super_class_name: None,
            in_static_method: false,
            in_constructor: false,
            event_handler: false,
            state_vars: HashMap::new(),
            js_object_params: HashSet::new(),
            window_vars: HashSet::new(),
            private_fields: HashMap::new(),
            async_fns: HashSet::new(),
            fn_return_types: HashMap::new(),
            current_fn: None,
            current_return_type: None,
            env: HashMap::new(),
            app_id: "app".to_string(),
        }
    }
}

impl Ctx {
    pub fn indent(&self) -> String {
        INDENT.repeat(self.indent_level)
    }

    pub fn sub(&self) -> Self {
        let mut sub = Ctx {
            indent_level: self.indent_level + 1,
            needed: BTreeSet::new(),
            runtime_path: self.runtime_path.clone(),
            type_mode: self.type_mode,
            template_params: self.template_params.clone(),
            class_names: self.class_names.clone(),
            local_class_names: self.local_class_names.clone(),
            interface_props: self.interface_props.clone(),
            class_field_types: self.class_field_types.clone(),
            class_accessors: self.class_accessors.clone(),
            class_constructors: self.class_constructors.clone(),
            fn_signatures: self.fn_signatures.clone(),
            enums: self.enums.clone(),
            var_types: self.var_types.clone(),
            js_array_elem_types: self.js_array_elem_types.clone(),
            namespace_aliases: self.namespace_aliases.clone(),
            contextual_param_types: self.contextual_param_types.clone(),
            shared_ptr_vars: self.shared_ptr_vars.clone(),
            unique_ptr_vars: self.unique_ptr_vars.clone(),
            deferred_shared_boxes: self.deferred_shared_boxes.clone(),
            fn_expr_depth: self.fn_expr_depth,
            fn_body_depth: self.fn_body_depth,
            arrow_depth: self.arrow_depth,
            is_async_fn: self.is_async_fn,
            has_infinite_loop: self.has_infinite_loop,
            drop_return_value: self.drop_return_value,
            class_name: self.class_name.clone(),
            super_class_name: self.super_class_name.clone(),
            in_static_method: self.in_static_method,
            in_constructor: self.in_constructor,
            event_handler: self.event_handler,
            state_vars: self.state_vars.clone(),
            js_object_params: self.js_object_params.clone(),
            window_vars: self.window_vars.clone(),
            async_fns: self.async_fns.clone(),
            fn_return_types: self.fn_return_types.clone(),
            current_fn: self.current_fn.clone(),
            current_return_type: self.current_return_type.clone(),
            env: self.env.clone(),
            app_id: self.app_id.clone(),
            ..Default::default()
        };
        // Preserve indent_level correctly: sub indent = parent+1
        sub.indent_level = self.indent_level + 1;
        sub
    }

    pub fn merge(&mut self, child: Ctx) {
        for h in child.needed {
            self.needed.insert(h);
        }
        self.has_infinite_loop = self.has_infinite_loop || child.has_infinite_loop;
        self.is_async_fn = self.is_async_fn.max(child.is_async_fn);
        self.drop_return_value = self.drop_return_value || child.drop_return_value;
        // var_types and shared_ptr_vars are shared via clone, but merge new entries
        for (k, v) in child.var_types {
            self.var_types.insert(k, v);
        }
        for (k, v) in child.js_array_elem_types {
            self.js_array_elem_types.insert(k, v);
        }
        for (k, v) in child.contextual_param_types {
            self.contextual_param_types.insert(k, v);
        }
        for v in child.shared_ptr_vars {
            self.shared_ptr_vars.insert(v);
        }
        for v in child.unique_ptr_vars {
            self.unique_ptr_vars.insert(v);
        }
        for (k, v) in child.deferred_shared_boxes {
            self.deferred_shared_boxes.insert(k, v);
        }
        for v in child.async_fns {
            self.async_fns.insert(v);
        }
        for (k, v) in child.fn_return_types {
            self.fn_return_types.insert(k, v);
        }
        self.local_class_names.extend(child.local_class_names);
        for (k, v) in child.private_fields {
            self.private_fields.entry(k).or_default().extend(v);
        }
        for (k, v) in child.class_field_types {
            self.class_field_types.entry(k).or_default().extend(v);
        }
        for (k, v) in child.class_accessors {
            self.class_accessors.entry(k).or_default().extend(v);
        }
    }

    pub fn need(&mut self, cpp_type: &str) {
        for h in headers_for(cpp_type) {
            self.needed.insert(h.to_string());
        }
    }

    pub fn generate_includes(&self) -> String {
        if self.needed.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for h in &self.needed {
            let include = if let Some(ref rt) = self.runtime_path {
                // Transform relative runtime includes to absolute paths
                if h.starts_with("\"../../runtime/cpp/") {
                    // h is like "\"../../runtime/cpp/types/js_types.h\"" (with quotes)
                    // Remove leading quote, prefix, and trailing quote
                    let without_prefix = &h[19..]; // remove "\"../../runtime/cpp/"
                    let suffix = without_prefix.trim_end_matches('"');
                    format!("\"{}/{}\"", rt.trim_end_matches('/'), suffix)
                } else {
                    h.to_string()
                }
            } else {
                h.to_string()
            };
            out.push_str(&format!("#include {}\n", include));
        }
        out.trim_end().to_string()
    }

    pub fn async_result_type(&self, resolved: &str) -> String {
        if resolved == "void" || resolved == "auto" {
            return "morph::Task".to_string();
        }
        if resolved.starts_with("morph::Result") || resolved.starts_with("morph::Task") {
            return resolved.to_string();
        }
        format!("morph::Result<{}>", resolved)
    }
}
