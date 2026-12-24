use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Group, LineColumn, TokenStream, TokenTree};
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Item, ItemMod, ItemUse, Stmt, Token, UseTree, punctuated::Punctuated};

use super::super::cfg_context::{CfgContext, CfgDecision};
use super::{
    known_names::{
        is_builtin_attribute_name, is_builtin_derive_name, is_known_external_derive_crate,
        is_serde_neutral_flag, is_serde_neutral_literal_key, is_serde_path_valued_key,
        known_external_crate,
    },
    macro_safety::{MacroDefinitionScope, local_macro_safety},
    macro_syntax::{
        is_dependency_neutral_expression_macro, is_dependency_neutral_token_macro,
        is_dependency_observing_macro, is_futures_select_macro, is_json_macro, is_matches_macro,
        resolves_to_standard_thread_local, thread_local_declarations,
    },
    module_index::{
        UseAlias, collect_generic_bindings, collect_item_generic_bindings, collect_use_aliases,
        collect_use_bindings, collect_use_glob_imports, conditional_names, declared_item_name,
        declares_type, item_attributes,
    },
};

#[derive(Clone)]
pub(crate) struct ObservedPath {
    pub(crate) path: syn::Path,
    pub(crate) evidence_span: LineColumn,
    pub(crate) requires_complete_resolution: bool,
    pub(crate) local_bindings: BTreeSet<String>,
    pub(crate) aliases: BTreeMap<String, Vec<UseAlias>>,
    pub(crate) glob_imports: Vec<UseAlias>,
}

#[derive(Clone)]
pub(crate) struct ScopedUse {
    pub(crate) item: ItemUse,
    pub(crate) aliases: BTreeMap<String, Vec<UseAlias>>,
    pub(crate) glob_imports: Vec<UseAlias>,
}

pub(crate) struct PathVisitor<'a> {
    pub(crate) cfg_context: &'a CfgContext,
    pub(crate) external_crates: &'a BTreeSet<String>,
    pub(crate) declared_items: &'a BTreeSet<String>,
    /// macro_rules names reach child modules through textual scope, so any
    /// crate-wide definition may shadow a prelude macro of the same name.
    pub(crate) crate_macro_rules_names: &'a BTreeSet<String>,
    pub(crate) observe_attribute_paths: bool,
    pub(crate) paths: Vec<ObservedPath>,
    pub(crate) scoped_uses: Vec<ScopedUse>,
    pub(crate) local_bindings: BTreeSet<String>,
    pub(crate) local_item_bindings: BTreeSet<String>,
    /// The local names of the type namespace, the only ones that can root a longer path.
    pub(crate) local_type_bindings: BTreeSet<String>,
    pub(crate) aliases: BTreeMap<String, Vec<UseAlias>>,
    pub(crate) glob_imports: Vec<UseAlias>,
    pub(crate) macro_bindings: BTreeSet<String>,
    pub(crate) local_macro_bindings: BTreeSet<String>,
    pub(crate) safe_local_macro_bindings: BTreeSet<String>,
    pub(crate) observing_local_macro_bindings: BTreeSet<String>,
    pub(crate) inactive_expr_cfg: bool,
    pub(crate) in_expr: bool,
    pub(crate) in_item_macro: bool,
    pub(crate) cfg_guarded_macro: bool,
    pub(crate) no_implicit_prelude: bool,
    pub(crate) macro_spans: Vec<LineColumn>,
    pub(crate) cfg_spans: Vec<LineColumn>,
    pub(crate) strict_path_spans: Vec<LineColumn>,
}

impl PathVisitor<'_> {
    fn bindings_hiding(&self, path: &syn::Path) -> BTreeSet<String> {
        if path.segments.len() > 1 {
            self.local_type_bindings.clone()
        } else {
            self.local_bindings.clone()
        }
    }

    /// Binds the types a block declares and the names it imports from them, in any order.
    fn bind_block_types(&mut self, block: &syn::Block) {
        let items = block
            .stmts
            .iter()
            .filter_map(|statement| match statement {
                Stmt::Item(item)
                    if self.cfg_context.evaluate_attributes(item_attributes(item))
                        != CfgDecision::Inactive =>
                {
                    Some(item)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        // A cfg branch without the declaration reaches the crate behind it.
        let conditional = conditional_names(items.iter().copied(), self.cfg_context);
        self.local_type_bindings.extend(
            items
                .iter()
                .filter(|item| declares_type(item))
                .filter_map(|item| declared_item_name(item))
                .filter(|name| {
                    !conditional.contains(name)
                        || !(known_external_crate(name) || self.external_crates.contains(name))
                }),
        );
        loop {
            let mut imported = BTreeSet::new();
            for item in &items {
                if let Item::Use(item) = item
                    && item.leading_colon.is_none()
                {
                    split_local_imports(&item.tree, &self.local_type_bindings, &mut imported);
                }
            }
            let bound = self.local_type_bindings.len();
            self.local_type_bindings.extend(imported);
            if self.local_type_bindings.len() == bound {
                break;
            }
        }
    }

    /// The part of a `use` that does not import from an item of the enclosing blocks.
    fn without_local_imports(&self, item: &ItemUse) -> Option<ItemUse> {
        if item.leading_colon.is_some() {
            return Some(item.clone());
        }
        let tree =
            split_local_imports(&item.tree, &self.local_type_bindings, &mut BTreeSet::new())?;
        Some(ItemUse {
            tree,
            ..item.clone()
        })
    }

    /// Handles an attribute an active `cfg_attr` applies like the same attribute written alone.
    /// It is built here, outside the syntax tree being visited, so an expression in it cannot be
    /// visited and is reported as an unsupported expansion instead.
    fn visit_applied_attribute(&mut self, attribute: &Attribute, evidence_span: LineColumn) {
        if attribute.path().is_ident("cfg") {
            return;
        }
        if attribute.path().is_ident("cfg_attr") {
            if self
                .cfg_context
                .evaluate_attributes(std::slice::from_ref(attribute))
                == CfgDecision::Unknown
            {
                self.cfg_spans.push(evidence_span);
            }
            for meta in self.cfg_context.active_cfg_attr_contents(attribute) {
                let applied = Attribute {
                    meta,
                    ..attribute.clone()
                };
                self.visit_applied_attribute(&applied, evidence_span);
            }
            return;
        }
        if attribute.path().is_ident("derive") {
            if !known_builtin_derive(attribute, &self.aliases, self.external_crates) {
                self.macro_spans.push(evidence_span);
            }
            return;
        }
        if let Some(paths) = dependency_neutral_attribute_paths(attribute) {
            if self.observe_attribute_paths {
                for (path, _) in paths {
                    self.paths.push(ObservedPath {
                        evidence_span,
                        requires_complete_resolution: true,
                        local_bindings: self.bindings_hiding(&path),
                        path,
                        aliases: self.aliases.clone(),
                        glob_imports: self.glob_imports.clone(),
                    });
                }
            }
            return;
        }
        let builtin = attribute
            .path()
            .get_ident()
            .is_some_and(|name| is_builtin_attribute_name(&name.to_string()));
        let literal_value = match &attribute.meta {
            syn::Meta::NameValue(value) => matches!(value.value, syn::Expr::Lit(_)),
            _ => true,
        };
        if !builtin || !literal_value {
            self.macro_spans.push(evidence_span);
        }
    }
}

/// Returns the imports of `tree` that do not start at a name of `local_types`, and adds the names
/// the others bind to `imported`.
fn split_local_imports(
    tree: &UseTree,
    local_types: &BTreeSet<String>,
    imported: &mut BTreeSet<String>,
) -> Option<UseTree> {
    let root = match tree {
        UseTree::Path(path) => &path.ident,
        UseTree::Name(name) => &name.ident,
        UseTree::Rename(rename) => &rename.ident,
        UseTree::Glob(_) => return Some(tree.clone()),
        UseTree::Group(group) => {
            let items = group
                .items
                .iter()
                .filter_map(|item| split_local_imports(item, local_types, imported))
                .collect::<Punctuated<_, _>>();
            return (!items.is_empty()).then(|| {
                UseTree::Group(syn::UseGroup {
                    items,
                    ..group.clone()
                })
            });
        }
    };
    if !local_types.contains(&root.to_string()) {
        return Some(tree.clone());
    }
    collect_use_bindings(tree, Vec::new(), imported);
    None
}

impl<'ast> Visit<'ast> for PathVisitor<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        match self.cfg_context.evaluate_attributes(item_attributes(item)) {
            CfgDecision::Inactive => return,
            CfgDecision::Unknown => self.cfg_spans.push(item.span().start()),
            CfgDecision::Active => {}
        }
        let outer_bindings = self.local_bindings.clone();
        let outer_item_macro = self.in_item_macro;
        let outer_cfg_guarded_macro = self.cfg_guarded_macro;
        if let Item::Macro(item_macro) = item {
            self.in_item_macro = !item_macro.mac.path.is_ident("macro_rules");
            self.cfg_guarded_macro = has_cfg_attribute(&item_macro.attrs);
        }
        let outer_type_bindings = self.local_type_bindings.clone();
        collect_item_generic_bindings(item, &mut self.local_bindings);
        collect_item_generic_bindings(item, &mut self.local_type_bindings);
        syn::visit::visit_item(self, item);
        self.local_type_bindings = outer_type_bindings;
        self.local_bindings = outer_bindings;
        self.in_item_macro = outer_item_macro;
        self.cfg_guarded_macro = outer_cfg_guarded_macro;
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        match self.cfg_context.evaluate_attributes(&local.attrs) {
            CfgDecision::Inactive => return,
            CfgDecision::Unknown => self.cfg_spans.push(local.span().start()),
            CfgDecision::Active => {}
        }
        collect_pattern_bindings(&local.pat, &mut self.local_bindings);
        syn::visit::visit_local(self, local);
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        match self.cfg_context.evaluate_attributes(&field.attrs) {
            CfgDecision::Inactive => return,
            CfgDecision::Unknown => self.cfg_spans.push(field.span().start()),
            CfgDecision::Active => {}
        }
        syn::visit::visit_field(self, field);
    }

    fn visit_visibility(&mut self, _visibility: &'ast syn::Visibility) {
        // Restricted visibility paths define access scope; they do not reference a dependency.
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if self.inactive_expr_cfg {
            return;
        }
        if path.segments.len() == 1
            && path
                .get_ident()
                .is_some_and(|name| self.macro_bindings.contains(&name.to_string()))
        {
            return;
        }
        self.paths.push(ObservedPath {
            path: path.clone(),
            evidence_span: path.span().start(),
            requires_complete_resolution: false,
            local_bindings: self.bindings_hiding(path),
            aliases: self.aliases.clone(),
            glob_imports: self.glob_imports.clone(),
        });
        syn::visit::visit_path(self, path);
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        // Blocks are scanned for scoped uses before their paths reach visit_path, so the
        // inactive expression cfg must stop them here.
        if self.inactive_expr_cfg {
            return;
        }
        let outer_bindings = self.local_bindings.clone();
        let outer_item_bindings = self.local_item_bindings.clone();
        let outer_type_bindings = self.local_type_bindings.clone();
        let outer_aliases = self.aliases.clone();
        let outer_glob_imports = self.glob_imports.clone();
        let outer_macro_bindings = self.macro_bindings.clone();
        let outer_local_macro_bindings = self.local_macro_bindings.clone();
        let outer_safe_local_macro_bindings = self.safe_local_macro_bindings.clone();
        let outer_observing_local_macro_bindings = self.observing_local_macro_bindings.clone();
        self.bind_block_types(block);
        let mut block_uses = Vec::new();
        let mut block_scope_bindings = self.local_bindings.clone();
        for statement in &block.stmts {
            if let Stmt::Local(local) = statement
                && self.cfg_context.evaluate_attributes(&local.attrs) != CfgDecision::Inactive
            {
                collect_pattern_bindings(&local.pat, &mut block_scope_bindings);
            }
            if let Stmt::Item(item) = statement
                && self.cfg_context.evaluate_attributes(item_attributes(item))
                    != CfgDecision::Inactive
            {
                if let Item::Use(item) = item {
                    collect_use_bindings(&item.tree, Vec::new(), &mut self.macro_bindings);
                }
                if let Item::Use(item) = item
                    && let Some(item) = self.without_local_imports(item)
                {
                    collect_use_aliases(
                        &item.tree,
                        Vec::new(),
                        item.leading_colon.is_some(),
                        &mut self.aliases,
                    );
                    collect_use_glob_imports(
                        &item.tree,
                        Vec::new(),
                        item.leading_colon.is_some(),
                        &mut self.glob_imports,
                    );
                    block_uses.push(item);
                }
                if let Item::Macro(item) = item
                    && let Some(ident) = &item.ident
                {
                    self.macro_bindings.insert(ident.to_string());
                    self.local_macro_bindings.insert(ident.to_string());
                    if let Some(observes_arguments) = local_macro_safety(
                        item,
                        &MacroDefinitionScope {
                            declared_items: &block_scope_bindings,
                            macro_bindings: &self.macro_bindings,
                            no_implicit_prelude: self.no_implicit_prelude,
                        },
                    ) {
                        self.safe_local_macro_bindings.insert(ident.to_string());
                        if observes_arguments {
                            self.observing_local_macro_bindings
                                .insert(ident.to_string());
                        } else {
                            self.observing_local_macro_bindings
                                .remove(&ident.to_string());
                        }
                    } else {
                        self.safe_local_macro_bindings.remove(&ident.to_string());
                        self.observing_local_macro_bindings
                            .remove(&ident.to_string());
                    }
                }
                if let Some(name) = declared_item_name(item) {
                    self.local_bindings.insert(name.clone());
                    self.local_item_bindings.insert(name.clone());
                    block_scope_bindings.insert(name);
                }
            }
        }
        for item in block_uses {
            self.scoped_uses.push(ScopedUse {
                item,
                aliases: self.aliases.clone(),
                glob_imports: self.glob_imports.clone(),
            });
        }
        for statement in &block.stmts {
            match statement {
                Stmt::Item(Item::Use(_)) => {}
                Stmt::Local(local) => {
                    self.visit_local(local);
                    collect_pattern_bindings(&local.pat, &mut self.local_bindings);
                }
                _ => self.visit_stmt(statement),
            }
        }
        self.local_bindings = outer_bindings;
        self.local_item_bindings = outer_item_bindings;
        self.local_type_bindings = outer_type_bindings;
        self.aliases = outer_aliases;
        self.glob_imports = outer_glob_imports;
        self.macro_bindings = outer_macro_bindings;
        self.local_macro_bindings = outer_local_macro_bindings;
        self.safe_local_macro_bindings = outer_safe_local_macro_bindings;
        self.observing_local_macro_bindings = outer_observing_local_macro_bindings;
    }

    fn visit_expr(&mut self, expression: &'ast syn::Expr) {
        if self.inactive_expr_cfg {
            return;
        }
        let outer_in_expr = self.in_expr;
        let outer_inactive = self.inactive_expr_cfg;
        self.in_expr = true;
        self.inactive_expr_cfg = false;
        syn::visit::visit_expr(self, expression);
        self.in_expr = outer_in_expr;
        self.inactive_expr_cfg = outer_inactive;
    }

    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        let outer_bindings = self.local_bindings.clone();
        for input in &closure.inputs {
            collect_pattern_bindings(input, &mut self.local_bindings);
        }
        syn::visit::visit_expr_closure(self, closure);
        self.local_bindings = outer_bindings;
    }

    fn visit_expr_for_loop(&mut self, expression: &'ast syn::ExprForLoop) {
        let outer_bindings = self.local_bindings.clone();
        collect_pattern_bindings(&expression.pat, &mut self.local_bindings);
        syn::visit::visit_expr_for_loop(self, expression);
        self.local_bindings = outer_bindings;
    }

    fn visit_expr_if(&mut self, expression: &'ast syn::ExprIf) {
        let outer_bindings = self.local_bindings.clone();
        if let syn::Expr::Let(condition) = &*expression.cond {
            collect_pattern_bindings(&condition.pat, &mut self.local_bindings);
        }
        syn::visit::visit_expr_if(self, expression);
        self.local_bindings = outer_bindings;
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        let outer_bindings = self.local_bindings.clone();
        collect_pattern_bindings(&arm.pat, &mut self.local_bindings);
        syn::visit::visit_arm(self, arm);
        self.local_bindings = outer_bindings;
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        let outer_cfg_guarded_macro = self.cfg_guarded_macro;
        if let Stmt::Macro(statement_macro) = statement {
            self.cfg_guarded_macro = has_cfg_attribute(&statement_macro.attrs);
            match self.cfg_context.evaluate_attributes(&statement_macro.attrs) {
                CfgDecision::Inactive => {
                    self.cfg_guarded_macro = outer_cfg_guarded_macro;
                    return;
                }
                CfgDecision::Unknown => self.cfg_spans.push(statement_macro.span().start()),
                CfgDecision::Active => {}
            }
        }
        syn::visit::visit_stmt(self, statement);
        self.cfg_guarded_macro = outer_cfg_guarded_macro;
    }

    fn visit_expr_macro(&mut self, expression: &'ast syn::ExprMacro) {
        let outer_cfg_guarded_macro = self.cfg_guarded_macro;
        self.cfg_guarded_macro = has_cfg_attribute(&expression.attrs);
        syn::visit::visit_expr_macro(self, expression);
        self.cfg_guarded_macro = outer_cfg_guarded_macro;
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let outer_bindings = self.local_bindings.clone();
        collect_generic_bindings(&function.sig.generics, &mut self.local_bindings);
        for input in &function.sig.inputs {
            if let syn::FnArg::Typed(argument) = input {
                collect_pattern_bindings(&argument.pat, &mut self.local_bindings);
            }
        }
        for attribute in &function.attrs {
            self.visit_attribute(attribute);
        }
        self.visit_signature(&function.sig);
        self.visit_block(&function.block);
        self.local_bindings = outer_bindings;
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        match self.cfg_context.evaluate_attributes(&function.attrs) {
            CfgDecision::Inactive => return,
            CfgDecision::Unknown => self.cfg_spans.push(function.span().start()),
            CfgDecision::Active => {}
        }
        let outer_bindings = self.local_bindings.clone();
        collect_generic_bindings(&function.sig.generics, &mut self.local_bindings);
        for input in &function.sig.inputs {
            if let syn::FnArg::Typed(argument) = input {
                collect_pattern_bindings(&argument.pat, &mut self.local_bindings);
            }
        }
        let outer_type_bindings = self.local_type_bindings.clone();
        collect_generic_bindings(&function.sig.generics, &mut self.local_type_bindings);
        syn::visit::visit_impl_item_fn(self, function);
        self.local_type_bindings = outer_type_bindings;
        self.local_bindings = outer_bindings;
    }

    fn visit_trait_item_fn(&mut self, function: &'ast syn::TraitItemFn) {
        match self.cfg_context.evaluate_attributes(&function.attrs) {
            CfgDecision::Inactive => return,
            CfgDecision::Unknown => self.cfg_spans.push(function.span().start()),
            CfgDecision::Active => {}
        }
        let outer_bindings = self.local_bindings.clone();
        collect_generic_bindings(&function.sig.generics, &mut self.local_bindings);
        for input in &function.sig.inputs {
            if let syn::FnArg::Typed(argument) = input {
                collect_pattern_bindings(&argument.pat, &mut self.local_bindings);
            }
        }
        let outer_type_bindings = self.local_type_bindings.clone();
        collect_generic_bindings(&function.sig.generics, &mut self.local_type_bindings);
        syn::visit::visit_trait_item_fn(self, function);
        self.local_type_bindings = outer_type_bindings;
        self.local_bindings = outer_bindings;
    }

    fn visit_item_mod(&mut self, module: &'ast ItemMod) {
        // Inline module bodies are observed through their own ModuleRecord.
        for attribute in &module.attrs {
            self.visit_attribute(attribute);
        }
    }

    fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
        self.strict_path_spans.push(path.path.span().start());
        syn::visit::visit_type_path(self, path);
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn::TraitBound) {
        self.strict_path_spans.push(bound.path.span().start());
        syn::visit::visit_trait_bound(self, bound);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let Some((_, path, _)) = &item.trait_ {
            self.strict_path_spans.push(path.span().start());
        }
        syn::visit::visit_item_impl(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        syn::visit::visit_item_use(self, item);
    }

    fn visit_macro(&mut self, macro_item: &'ast syn::Macro) {
        if self.inactive_expr_cfg {
            return;
        }
        let identity = macro_item
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>();
        if identity.len() == 1
            && identity
                .first()
                .is_some_and(|name| self.local_macro_bindings.contains(name))
        {
            let safe = identity
                .first()
                .is_some_and(|name| self.safe_local_macro_bindings.contains(name));
            let observes_arguments = identity
                .first()
                .is_some_and(|name| self.observing_local_macro_bindings.contains(name));
            if self.in_item_macro
                || self.cfg_guarded_macro
                || !safe
                || (observes_arguments && !visit_macro_expressions(self, macro_item.tokens.clone()))
            {
                self.macro_spans.push(macro_item.span().start());
            }
            return;
        }
        if let Some(declarations) = thread_local_declarations(macro_item)
            && resolves_to_standard_thread_local(
                &macro_item.path,
                self.glob_imports.is_empty() && !self.no_implicit_prelude,
                self.crate_macro_rules_names,
                |name| {
                    self.aliases.contains_key(name)
                        || self.macro_bindings.contains(name)
                        || self.declared_items.contains(name)
                        || self.local_item_bindings.contains(name)
                },
            )
        {
            for declaration in &declarations {
                visit_thread_local_declaration(self, declaration);
            }
            return;
        }
        if is_dependency_observing_macro(&identity) {
            let observed = if is_matches_macro(&identity) {
                visit_matches_macro(self, macro_item.tokens.clone())
            } else if is_futures_select_macro(&identity) {
                visit_futures_select_macro(self, macro_item.tokens.clone())
            } else if is_json_macro(&identity) {
                visit_json_macro(self, macro_item.tokens.clone())
            } else {
                visit_macro_expressions(self, macro_item.tokens.clone())
            };
            if !observed {
                self.macro_spans.push(macro_item.span().start());
            }
            return;
        }
        if is_dependency_neutral_token_macro(&identity) {
            return;
        }
        if known_dependency_neutral_external_macro(
            &identity,
            &self.aliases,
            self.external_crates,
            self.declared_items,
            &self.local_item_bindings,
            macro_item.path.leading_colon.is_some(),
            0,
        ) {
            return;
        }
        if is_dependency_neutral_expression_macro(&identity) {
            if !visit_macro_expressions(self, macro_item.tokens.clone()) {
                self.macro_spans.push(macro_item.span().start());
            }
            return;
        }
        self.macro_spans.push(macro_item.span().start());
    }

    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        if attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr") {
            match self
                .cfg_context
                .evaluate_attributes(std::slice::from_ref(attribute))
            {
                CfgDecision::Inactive if self.in_expr => self.inactive_expr_cfg = true,
                CfgDecision::Unknown => self.cfg_spans.push(attribute.span().start()),
                CfgDecision::Active | CfgDecision::Inactive => {}
            }
            for meta in self.cfg_context.active_cfg_attr_contents(attribute) {
                let applied = Attribute {
                    meta,
                    ..attribute.clone()
                };
                self.visit_applied_attribute(&applied, attribute.span().start());
            }
            // Its name and predicate tokens are not paths to items.
            return;
        } else if attribute.path().is_ident("derive") {
            if !known_builtin_derive(attribute, &self.aliases, self.external_crates) {
                self.macro_spans.push(attribute.span().start());
            }
            return;
        } else if let Some(paths) = dependency_neutral_attribute_paths(attribute) {
            if self.observe_attribute_paths {
                for (path, evidence_span) in paths {
                    self.paths.push(ObservedPath {
                        evidence_span,
                        requires_complete_resolution: true,
                        local_bindings: self.bindings_hiding(&path),
                        path,
                        aliases: self.aliases.clone(),
                        glob_imports: self.glob_imports.clone(),
                    });
                }
            }
            return;
        } else if attribute
            .path()
            .get_ident()
            .is_some_and(|name| is_builtin_attribute_name(&name.to_string()))
        {
            // The name of a built-in attribute is not a path to an item; only its value can be.
            if let syn::Meta::NameValue(value) = &attribute.meta {
                self.visit_expr(&value.value);
            }
            return;
        } else {
            self.macro_spans.push(attribute.span().start());
        }
        syn::visit::visit_attribute(self, attribute);
    }
}

fn known_dependency_neutral_external_macro(
    path: &[String],
    aliases: &BTreeMap<String, Vec<UseAlias>>,
    external_crates: &BTreeSet<String>,
    declared_items: &BTreeSet<String>,
    local_item_bindings: &BTreeSet<String>,
    external_root_proven: bool,
    alias_depth: usize,
) -> bool {
    const MAX_ALIAS_DEPTH: usize = 16;
    if alias_depth > MAX_ALIAS_DEPTH {
        return false;
    }
    let Some(first) = path.first() else {
        return false;
    };
    if !external_root_proven && let Some(candidates) = aliases.get(first) {
        return !candidates.is_empty()
            && candidates.iter().all(|alias| {
                let Some(root) = alias.path.first() else {
                    return false;
                };
                let external_root_proven = external_root_proven || alias.absolute_external;
                if !external_root_proven
                    && (declared_items.contains(root) || local_item_bindings.contains(root))
                {
                    return false;
                }
                let mut expanded = alias.path.clone();
                expanded.extend_from_slice(&path[1..]);
                known_dependency_neutral_external_macro(
                    &expanded,
                    aliases,
                    external_crates,
                    declared_items,
                    local_item_bindings,
                    external_root_proven,
                    alias_depth + 1,
                )
            });
    }
    path == ["syn", "Token"]
        && external_crates.contains("syn")
        && (external_root_proven
            || (!declared_items.contains("syn") && !local_item_bindings.contains("syn")))
}

fn dependency_neutral_attribute_paths(
    attribute: &Attribute,
) -> Option<Vec<(syn::Path, LineColumn)>> {
    if is_rustfmt_skip_attribute(attribute) {
        return Some(Vec::new());
    }
    if !attribute.path().is_ident("serde") {
        return None;
    }
    let syn::Meta::List(list) = &attribute.meta else {
        return None;
    };
    let parser = Punctuated::<syn::Meta, Token![,]>::parse_terminated;
    let metas = parser.parse2(list.tokens.clone()).ok()?;
    let mut paths = Vec::new();
    for meta in metas {
        match meta {
            syn::Meta::Path(path)
                if path
                    .get_ident()
                    .is_some_and(|name| is_serde_neutral_flag(&name.to_string())) => {}
            syn::Meta::NameValue(value)
                if value
                    .path
                    .get_ident()
                    .is_some_and(|name| is_serde_neutral_literal_key(&name.to_string()))
                    && matches!(&value.value, syn::Expr::Lit(_)) => {}
            syn::Meta::NameValue(value)
                if value
                    .path
                    .get_ident()
                    .is_some_and(|name| is_serde_path_valued_key(&name.to_string())) =>
            {
                let syn::Expr::Lit(expression) = value.value else {
                    return None;
                };
                let syn::Lit::Str(literal) = expression.lit else {
                    return None;
                };
                let expression_path = syn::parse_str::<syn::ExprPath>(&literal.value()).ok()?;
                if expression_path.qself.is_some()
                    || expression_path
                        .path
                        .segments
                        .iter()
                        .any(|segment| !matches!(segment.arguments, syn::PathArguments::None))
                {
                    return None;
                }
                paths.push((expression_path.path, literal.span().start()));
            }
            _ => return None,
        }
    }
    Some(paths)
}

fn is_rustfmt_skip_attribute(attribute: &Attribute) -> bool {
    attribute.path().segments.len() == 2
        && attribute.path().segments[0].ident == "rustfmt"
        && attribute.path().segments[1].ident == "skip"
}

fn known_builtin_derive(
    attribute: &Attribute,
    aliases: &BTreeMap<String, Vec<UseAlias>>,
    external_crates: &BTreeSet<String>,
) -> bool {
    let parser = Punctuated::<syn::Path, Token![,]>::parse_terminated;
    attribute.parse_args_with(parser).is_ok_and(|paths| {
        paths.iter().all(|path| {
            if known_external_derive_path(path, aliases, external_crates, 0) {
                return true;
            }
            path.get_ident().is_some_and(|name| {
                !aliases.contains_key(&name.to_string())
                    && is_builtin_derive_name(&name.to_string())
            })
        })
    })
}

fn known_external_derive_path(
    path: &syn::Path,
    aliases: &BTreeMap<String, Vec<UseAlias>>,
    external_crates: &BTreeSet<String>,
    alias_depth: usize,
) -> bool {
    const MAX_ALIAS_DEPTH: usize = 16;
    if alias_depth > MAX_ALIAS_DEPTH {
        return false;
    }
    let segments = path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>();
    let Some(first) = segments.first() else {
        return false;
    };
    if segments.len() == 1
        && let Some(candidates) = aliases.get(first)
    {
        return !candidates.is_empty()
            && candidates.iter().all(|alias| {
                known_external_derive_alias(
                    alias,
                    &segments[1..],
                    aliases,
                    external_crates,
                    alias_depth,
                )
            });
    }
    let Some(last) = segments.last() else {
        return false;
    };
    if !matches!(last.as_str(), "Deserialize" | "Serialize") {
        return false;
    }
    if external_crates.contains(first) && is_known_external_derive_crate(first) {
        return true;
    }
    let Some(candidates) = aliases.get(first) else {
        return false;
    };
    !candidates.is_empty()
        && candidates.iter().all(|alias| {
            known_external_derive_alias(
                alias,
                &segments[1..],
                aliases,
                external_crates,
                alias_depth,
            )
        })
}

fn known_external_derive_alias(
    alias: &UseAlias,
    suffix: &[String],
    aliases: &BTreeMap<String, Vec<UseAlias>>,
    external_crates: &BTreeSet<String>,
    alias_depth: usize,
) -> bool {
    let Some(root) = alias.path.first() else {
        return false;
    };
    if alias.absolute_external && !external_crates.contains(root) && !known_external_crate(root) {
        return false;
    }
    let mut expanded = alias.path.clone();
    expanded.extend_from_slice(suffix);
    if expanded.is_empty() {
        return false;
    }
    let mut expanded_path = syn::Path {
        leading_colon: None,
        segments: Punctuated::new(),
    };
    for segment in expanded {
        expanded_path
            .segments
            .push(syn::PathSegment::from(syn::Ident::new(
                &segment,
                proc_macro2::Span::call_site(),
            )));
    }
    known_external_derive_path(&expanded_path, aliases, external_crates, alias_depth + 1)
}

/// Declarations parsed from macro tokens do not live for the visited `'ast`
/// borrow, so they are visited through a lifetime-independent receiver.
fn visit_thread_local_declaration(visitor: &mut PathVisitor<'_>, declaration: &syn::ItemStatic) {
    visitor.visit_item_static(declaration);
}

fn visit_macro_expressions(visitor: &mut PathVisitor<'_>, tokens: TokenStream) -> bool {
    let parser = Punctuated::<syn::Expr, Token![,]>::parse_terminated;
    if let Ok(expressions) = parser.parse2(tokens.clone()) {
        for expression in &expressions {
            visitor.visit_expr(expression);
        }
        return true;
    }
    let wrapped = TokenStream::from(TokenTree::Group(Group::new(Delimiter::Bracket, tokens)));
    if let Ok(expression) = syn::parse2::<syn::Expr>(wrapped) {
        visitor.visit_expr(&expression);
        true
    } else {
        false
    }
}

fn visit_matches_macro(visitor: &mut PathVisitor<'_>, tokens: TokenStream) -> bool {
    let arguments = split_macro_tokens(tokens, ',');
    if arguments.len() != 2 {
        return false;
    }
    let Ok(expression) = syn::parse2::<syn::Expr>(arguments[0].clone()) else {
        return false;
    };
    let (pattern, guard) = if let Ok(pattern) = syn::Pat::parse_multi.parse2(arguments[1].clone()) {
        (pattern, None)
    } else {
        let Some((pattern_tokens, guard_tokens)) = split_macro_keyword(arguments[1].clone(), "if")
        else {
            return false;
        };
        let Ok(pattern) = syn::Pat::parse_multi.parse2(pattern_tokens) else {
            return false;
        };
        let Ok(guard) = syn::parse2::<syn::Expr>(guard_tokens) else {
            return false;
        };
        (pattern, Some(guard))
    };
    visitor.visit_expr(&expression);
    visitor.visit_pat(&pattern);
    if let Some(guard) = guard {
        visitor.visit_expr(&guard);
    }
    true
}

/// Arms are `pattern = future => body` or `default`/`complete => body`.
/// Bodies are parsed as `match` arm bodies so that a block body may omit its
/// trailing comma, as the futures macros accept.
fn visit_futures_select_macro(visitor: &mut PathVisitor<'_>, tokens: TokenStream) -> bool {
    let mut rest = tokens;
    while !rest.is_empty() {
        let Ok((head, arm, remaining)) = parse_futures_select_arm.parse2(rest) else {
            return false;
        };
        if let Some((pattern, future)) = head {
            visitor.visit_expr(&future);
            visitor.visit_arm(&syn::Arm {
                pat: pattern,
                ..arm
            });
        } else {
            visitor.visit_expr(&arm.body);
        }
        rest = remaining;
    }
    true
}

type FuturesSelectArm = (Option<(syn::Pat, syn::Expr)>, syn::Arm, TokenStream);

fn parse_futures_select_arm(input: syn::parse::ParseStream<'_>) -> syn::Result<FuturesSelectArm> {
    let head = if (input.peek(syn::Ident) && input.peek2(syn::Token![=>]))
        && input
            .fork()
            .parse::<syn::Ident>()
            .is_ok_and(|name| name == "default" || name == "complete")
    {
        input.parse::<syn::Ident>()?;
        None
    } else {
        let pattern = syn::Pat::parse_multi_with_leading_vert(input)?;
        input.parse::<syn::Token![=]>()?;
        let future = input.parse::<syn::Expr>()?;
        Some((pattern, future))
    };
    // The arm body is parsed by `syn::Arm`, which needs a pattern in front of it.
    let mut arm_tokens: TokenStream = "_".parse().expect("`_` is a valid token stream");
    arm_tokens.extend(input.parse::<TokenStream>()?);
    let (arm, remaining) = (|stream: syn::parse::ParseStream<'_>| {
        let arm = stream.parse::<syn::Arm>()?;
        let remaining = stream.parse::<TokenStream>()?;
        Ok((arm, remaining))
    })
    .parse2(arm_tokens)?;
    if arm.guard.is_some() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "select arms take no guard",
        ));
    }
    Ok((head, arm, remaining))
}

fn visit_json_macro(visitor: &mut PathVisitor<'_>, tokens: TokenStream) -> bool {
    visit_json_fragment(visitor, tokens)
}

fn visit_json_fragment(visitor: &mut PathVisitor<'_>, tokens: TokenStream) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let mut trees = tokens.clone().into_iter();
    if let (Some(TokenTree::Ident(identifier)), None) = (trees.next(), trees.next())
        && matches!(identifier.to_string().as_str(), "null" | "true" | "false")
    {
        return true;
    }
    if let Ok(expression) = syn::parse2::<syn::Expr>(tokens.clone()) {
        visitor.visit_expr(&expression);
        return true;
    }
    let groups = tokens.clone().into_iter().collect::<Vec<_>>();
    if groups.len() == 1
        && let TokenTree::Group(group) = &groups[0]
    {
        return visit_json_fragment(visitor, group.stream());
    }
    let entries = split_macro_tokens(tokens.clone(), ',');
    if entries.len() > 1 {
        return entries
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .all(|entry| visit_json_entry(visitor, entry));
    }
    visit_json_entry(visitor, tokens)
}

fn visit_json_entry(visitor: &mut PathVisitor<'_>, entry: TokenStream) -> bool {
    if let Some((_, value)) = split_macro_tokens_once(entry.clone(), ':') {
        return visit_json_fragment(visitor, value);
    }
    if let Ok(expression) = syn::parse2::<syn::Expr>(entry.clone()) {
        visitor.visit_expr(&expression);
        return true;
    }
    let groups = entry.into_iter().collect::<Vec<_>>();
    groups.len() == 1
        && matches!(&groups[0], TokenTree::Group(_))
        && visit_json_fragment(
            visitor,
            match &groups[0] {
                TokenTree::Group(group) => group.stream(),
                _ => TokenStream::new(),
            },
        )
}

fn split_macro_tokens(tokens: TokenStream, separator: char) -> Vec<TokenStream> {
    let mut parts = Vec::new();
    let mut current = TokenStream::new();
    for token in tokens {
        if matches!(&token, TokenTree::Punct(punct) if punct.as_char() == separator) {
            parts.push(current);
            current = TokenStream::new();
        } else {
            current.extend(std::iter::once(token));
        }
    }
    parts.push(current);
    parts
}

fn split_macro_tokens_once(
    tokens: TokenStream,
    separator: char,
) -> Option<(TokenStream, TokenStream)> {
    let mut before = TokenStream::new();
    let mut found = false;
    let mut after = TokenStream::new();
    for token in tokens {
        if !found && matches!(&token, TokenTree::Punct(punct) if punct.as_char() == separator) {
            found = true;
        } else if found {
            after.extend(std::iter::once(token));
        } else {
            before.extend(std::iter::once(token));
        }
    }
    found.then_some((before, after))
}

fn split_macro_keyword(tokens: TokenStream, keyword: &str) -> Option<(TokenStream, TokenStream)> {
    let mut before = TokenStream::new();
    let mut found = false;
    let mut after = TokenStream::new();
    for token in tokens {
        if !found && matches!(&token, TokenTree::Ident(identifier) if identifier == keyword) {
            found = true;
        } else if found {
            after.extend(std::iter::once(token));
        } else {
            before.extend(std::iter::once(token));
        }
    }
    found.then_some((before, after))
}

fn collect_pattern_bindings(pattern: &syn::Pat, bindings: &mut BTreeSet<String>) {
    struct BindingVisitor<'a>(&'a mut BTreeSet<String>);
    impl<'ast> Visit<'ast> for BindingVisitor<'_> {
        fn visit_pat_ident(&mut self, pattern: &'ast syn::PatIdent) {
            self.0.insert(pattern.ident.to_string());
            syn::visit::visit_pat_ident(self, pattern);
        }
    }
    BindingVisitor(bindings).visit_pat(pattern);
}

fn has_cfg_attribute(attributes: &[Attribute]) -> bool {
    attributes
        .iter()
        .any(|attribute| attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr"))
}
