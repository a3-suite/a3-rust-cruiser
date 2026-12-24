use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use syn::File;

mod dependency_collection;
mod macro_expansion;
mod module_discovery;
mod observation;
mod path_resolution;
mod source_evidence;

use super::{
    cfg_context::CfgContext,
    rust_syntax::{
        UseAlias, UseBinding, conditional_names, declared_external_crate_aliases,
        declared_item_names, declared_self_crate_aliases, declared_type_names,
        declared_value_names, glob_imports, has_no_implicit_prelude, local_macro_bindings,
        public_glob_imports, public_item_names, public_use_bindings, use_aliases,
    },
};
use crate::boundary_validation::{AnalysisIssue, ModuleDeclaration};

pub struct RustDependencyObserver;

struct ModuleRecord {
    id: String,
    variants: Vec<ModuleVariant>,
}

struct ModuleVariant {
    path: PathBuf,
    module_directory: PathBuf,
    ast: File,
    declared_items: BTreeSet<String>,
    declared_type_items: BTreeSet<String>,
    declared_value_items: BTreeSet<String>,
    public_items: BTreeSet<String>,
    public_use_bindings: Vec<UseBinding>,
    use_aliases: BTreeMap<String, Vec<UseAlias>>,
    glob_imports: Vec<UseAlias>,
    public_glob_imports: Vec<UseAlias>,
    local_macro_bindings: BTreeSet<String>,
    external_crate_aliases: BTreeSet<String>,
    self_crate_aliases: BTreeSet<String>,
    conditional_names: BTreeSet<String>,
    no_implicit_prelude: bool,
}

impl ModuleVariant {
    fn new(path: PathBuf, module_directory: PathBuf, ast: File, cfg_context: &CfgContext) -> Self {
        let mut variant = Self {
            path,
            module_directory,
            ast,
            declared_items: Default::default(),
            declared_type_items: Default::default(),
            declared_value_items: Default::default(),
            public_items: Default::default(),
            public_use_bindings: Default::default(),
            use_aliases: Default::default(),
            glob_imports: Default::default(),
            public_glob_imports: Default::default(),
            local_macro_bindings: Default::default(),
            external_crate_aliases: Default::default(),
            self_crate_aliases: Default::default(),
            conditional_names: Default::default(),
            no_implicit_prelude: false,
        };
        variant.refresh_indexes(cfg_context);
        variant
    }

    /// Derives every index from `ast`, so that a rewritten AST cannot leave one stale.
    fn refresh_indexes(&mut self, cfg_context: &CfgContext) {
        self.declared_items = declared_item_names(&self.ast, cfg_context);
        self.declared_type_items = declared_type_names(&self.ast, cfg_context);
        self.declared_value_items = declared_value_names(&self.ast, cfg_context);
        self.public_items = public_item_names(&self.ast, cfg_context);
        self.public_use_bindings = public_use_bindings(&self.ast, cfg_context);
        self.use_aliases = use_aliases(&self.ast, cfg_context);
        self.glob_imports = glob_imports(&self.ast, cfg_context);
        self.public_glob_imports = public_glob_imports(&self.ast, cfg_context);
        self.local_macro_bindings = local_macro_bindings(&self.ast, cfg_context);
        self.external_crate_aliases = declared_external_crate_aliases(&self.ast, cfg_context);
        self.self_crate_aliases = declared_self_crate_aliases(&self.ast, cfg_context);
        self.conditional_names = conditional_names(&self.ast.items, cfg_context);
        self.no_implicit_prelude = has_no_implicit_prelude(&self.ast);
    }
}

struct Observer {
    project_root: PathBuf,
    cfg_context: CfgContext,
    external_crates: BTreeSet<String>,
    context_dependent_crates: BTreeSet<String>,
    self_crate_aliases: BTreeSet<String>,
    crate_macro_rules_names: BTreeSet<String>,
    records: BTreeMap<String, ModuleRecord>,
    exported_items: BTreeMap<String, BTreeSet<String>>,
    declarations: Vec<ModuleDeclaration>,
    issues: Vec<AnalysisIssue>,
}
