use std::collections::{BTreeMap, BTreeSet};

use syn::{Attribute, File, Item, ItemUse, UseTree};

use super::super::cfg_context::{CfgContext, CfgDecision};
use super::use_tree::use_leaves;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UseAlias {
    pub(crate) path: Vec<String>,
    pub(crate) absolute_external: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UseBinding {
    pub(crate) name: String,
    pub(crate) path: Vec<String>,
    pub(crate) absolute_external: bool,
}

/// The names and globs that the `use` items of a scope bring in.
#[derive(Clone, Default)]
pub(crate) struct Imports {
    pub(crate) aliases: BTreeMap<String, Vec<UseAlias>>,
    pub(crate) globs: Vec<UseAlias>,
}

impl Imports {
    pub(super) fn add(&mut self, item: &ItemUse) {
        for leaf in use_leaves(&item.tree) {
            if let Some(name) = leaf.name {
                insert_use_alias(self.aliases.entry(name).or_default(), item, leaf.path);
            }
        }
        collect_use_glob_imports(item, &mut self.globs);
    }
}

pub(crate) fn item_attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        Item::Verbatim(_) => &[],
        _ => &[],
    }
}

/// The items of `file` that some observed cfg branch may compile.
pub(crate) fn active_items<'a>(
    file: &'a File,
    cfg_context: &'a CfgContext,
) -> impl Iterator<Item = &'a Item> {
    file.items.iter().filter(|item| {
        cfg_context.evaluate_attributes(item_attributes(item)) != CfgDecision::Inactive
    })
}

pub(crate) fn declared_item_names(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for item in active_items(file, cfg_context) {
        let name = match item {
            Item::Use(item) => {
                collect_use_bindings(&item.tree, &mut names);
                None
            }
            _ => declared_item_name(item),
        };
        if let Some(name) = name {
            names.insert(name);
        }
    }
    names
}

/// Names declared in the type namespace, the only ones that can root a path of two or more segments.
/// Names bound by `extern crate` have their own indexes.
pub(crate) fn declared_type_names(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter(|item| declares_type(item))
        .filter_map(declared_item_name)
        .collect()
}

pub(super) fn declares_type(item: &Item) -> bool {
    matches!(
        item,
        Item::Enum(_)
            | Item::Mod(_)
            | Item::Struct(_)
            | Item::Trait(_)
            | Item::TraitAlias(_)
            | Item::Type(_)
            | Item::Union(_)
    )
}

/// Names that no item binds in some cfg branch, when every branch is observed at once. Only a
/// pair of `cfg(x)` and `cfg(not(x))` is recognized as binding the name in every branch.
pub(crate) fn conditional_names<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    cfg_context: &CfgContext,
) -> BTreeSet<String> {
    if !cfg_context.observes_all_branches() {
        return BTreeSet::new();
    }
    let mut conditions: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for item in items {
        let mut names = BTreeSet::new();
        match item {
            Item::Use(item) => collect_use_bindings(&item.tree, &mut names),
            Item::ExternCrate(_) => names.extend(declared_item_name(item)),
            _ if declares_type(item) => names.extend(declared_item_name(item)),
            _ => {}
        }
        let predicates = item_attributes(item)
            .iter()
            .filter(|attribute| {
                attribute.path().is_ident("cfg")
                    || cfg_context
                        .active_cfg_attr_contents(attribute)
                        .iter()
                        .any(|applied| applied.path().is_ident("cfg"))
            })
            .filter_map(|attribute| attribute.meta.require_list().ok())
            .map(|predicate| predicate.tokens.to_string())
            .collect::<Vec<_>>();
        for name in names {
            conditions.entry(name).or_default().push(predicates.clone());
        }
    }
    conditions
        .into_iter()
        .filter(|(_, bindings)| {
            !bindings.iter().any(|predicates| match &predicates[..] {
                [] => true,
                [predicate] => negated_predicate(predicate).is_some_and(|negated| {
                    bindings.iter().any(|other| other[..] == [negated.clone()])
                }),
                _ => false,
            })
        })
        .map(|(name, _)| name)
        .collect()
}

/// The `x` of `not(x)`.
fn negated_predicate(predicate: &str) -> Option<String> {
    match syn::parse_str::<syn::Meta>(predicate) {
        Ok(syn::Meta::List(list)) if list.path.is_ident("not") => Some(list.tokens.to_string()),
        _ => None,
    }
}

/// Names of items declared in the value namespace only.
pub(crate) fn declared_value_names(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter(|item| matches!(item, Item::Const(_) | Item::Fn(_) | Item::Static(_)))
        .filter_map(declared_item_name)
        .collect()
}

pub(crate) fn public_item_names(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter(|item| !matches!(item, Item::Use(_)))
        .filter(|item| item_visibility(item).is_some_and(is_crate_visible))
        .filter_map(declared_item_name)
        .collect()
}

pub(crate) fn public_use_bindings(file: &File, cfg_context: &CfgContext) -> Vec<UseBinding> {
    let mut bindings = Vec::new();
    for item in active_items(file, cfg_context) {
        if let Item::Use(item) = item
            && is_crate_visible(&item.vis)
        {
            bindings.extend(use_leaves(&item.tree).into_iter().filter_map(|leaf| {
                Some(UseBinding {
                    name: leaf.name?,
                    path: leaf.path,
                    absolute_external: item.leading_colon.is_some(),
                })
            }));
        }
    }
    bindings
}

pub(crate) fn module_imports(file: &File, cfg_context: &CfgContext) -> Imports {
    let mut imports = Imports::default();
    for item in active_items(file, cfg_context) {
        if let Item::Use(item) = item {
            imports.add(item);
        }
    }
    imports
}

pub(crate) fn public_glob_imports(file: &File, cfg_context: &CfgContext) -> Vec<UseAlias> {
    let mut imports = Vec::new();
    for item in active_items(file, cfg_context) {
        if let Item::Use(item) = item
            && is_crate_visible(&item.vis)
        {
            collect_use_glob_imports(item, &mut imports);
        }
    }
    imports
}

/// The names of an item visible only within the module that `scope` names.
pub(crate) struct RestrictedItem {
    pub(crate) scope: Vec<String>,
    pub(crate) names: BTreeSet<String>,
}

pub(crate) fn restricted_items(file: &File, cfg_context: &CfgContext) -> Vec<RestrictedItem> {
    active_items(file, cfg_context)
        .filter_map(|item| {
            let visibility = item_visibility(item)?;
            let syn::Visibility::Restricted(restricted) = visibility else {
                return None;
            };
            if is_crate_visible(visibility) {
                return None;
            }
            let mut names = declared_item_name(item).into_iter().collect();
            if let Item::Use(item) = item {
                collect_use_bindings(&item.tree, &mut names);
            }
            Some(RestrictedItem {
                scope: syn_path_segments(&restricted.path),
                names,
            })
        })
        .collect()
}

pub(crate) fn is_crate_visible(visibility: &syn::Visibility) -> bool {
    match visibility {
        syn::Visibility::Public(_) => true,
        syn::Visibility::Restricted(restricted) => restricted.path.is_ident("crate"),
        syn::Visibility::Inherited => false,
    }
}

fn item_visibility(item: &Item) -> Option<&syn::Visibility> {
    match item {
        Item::Const(item) => Some(&item.vis),
        Item::Enum(item) => Some(&item.vis),
        Item::ExternCrate(item) => Some(&item.vis),
        Item::Fn(item) => Some(&item.vis),
        Item::Macro(_) => None,
        Item::Mod(item) => Some(&item.vis),
        Item::Static(item) => Some(&item.vis),
        Item::Struct(item) => Some(&item.vis),
        Item::Trait(item) => Some(&item.vis),
        Item::TraitAlias(item) => Some(&item.vis),
        Item::Type(item) => Some(&item.vis),
        Item::Union(item) => Some(&item.vis),
        Item::Use(item) => Some(&item.vis),
        Item::ForeignMod(_) | Item::Impl(_) | Item::Verbatim(_) => None,
        _ => None,
    }
}

pub(super) fn declared_item_name(item: &Item) -> Option<String> {
    match item {
        Item::Const(item) => Some(item.ident.to_string()),
        Item::Enum(item) => Some(item.ident.to_string()),
        Item::ExternCrate(item) => Some(
            item.rename
                .as_ref()
                .map_or(&item.ident, |(_, rename)| rename)
                .to_string(),
        ),
        Item::Fn(item) => Some(item.sig.ident.to_string()),
        Item::Macro(item) => item.ident.as_ref().map(ToString::to_string),
        Item::Mod(item) => Some(item.ident.to_string()),
        Item::Static(item) => Some(item.ident.to_string()),
        Item::Struct(item) => Some(item.ident.to_string()),
        Item::Trait(item) => Some(item.ident.to_string()),
        Item::TraitAlias(item) => Some(item.ident.to_string()),
        Item::Type(item) => Some(item.ident.to_string()),
        Item::Union(item) => Some(item.ident.to_string()),
        Item::Use(_) | Item::ForeignMod(_) | Item::Impl(_) | Item::Verbatim(_) => None,
        _ => None,
    }
}

pub(crate) fn declared_macro_bindings(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    let mut bindings = BTreeSet::new();
    for item in active_items(file, cfg_context) {
        if let Item::Macro(item) = item
            && let Some(ident) = &item.ident
        {
            bindings.insert(ident.to_string());
        }
        if let Item::Use(item) = item {
            collect_use_bindings(&item.tree, &mut bindings);
        }
    }
    bindings
}

pub(crate) fn local_macro_bindings(file: &File, cfg_context: &CfgContext) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter(|item| matches!(item, Item::Macro(_)))
        .filter_map(declared_item_name)
        .collect()
}

/// Names bound by `extern crate`, except those bound to this crate itself.
pub(crate) fn declared_external_crate_aliases(
    file: &File,
    cfg_context: &CfgContext,
) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter(|item| matches!(item, Item::ExternCrate(item) if item.ident != "self"))
        .filter_map(declared_item_name)
        .collect()
}

pub(crate) fn declared_self_crate_aliases(
    file: &File,
    cfg_context: &CfgContext,
) -> BTreeSet<String> {
    active_items(file, cfg_context)
        .filter_map(|item| match item {
            Item::ExternCrate(item) if item.ident == "self" => {
                item.rename.as_ref().map(|(_, rename)| rename.to_string())
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn has_no_implicit_prelude(file: &File) -> bool {
    file.attrs
        .iter()
        .any(|attribute| attribute.path().is_ident("no_implicit_prelude"))
}

/// Adds the names that `tree` binds.
pub(super) fn collect_use_bindings(tree: &UseTree, names: &mut BTreeSet<String>) {
    names.extend(use_leaves(tree).into_iter().filter_map(|leaf| leaf.name));
}

fn collect_use_glob_imports(item: &ItemUse, imports: &mut Vec<UseAlias>) {
    for leaf in use_leaves(&item.tree) {
        if leaf.name.is_none() {
            insert_use_alias(imports, item, leaf.path);
        }
    }
}

pub(super) fn collect_item_generic_bindings(item: &Item, bindings: &mut BTreeSet<String>) {
    let generics = match item {
        Item::Enum(item) => Some(&item.generics),
        Item::Fn(item) => Some(&item.sig.generics),
        Item::Impl(item) => Some(&item.generics),
        Item::Struct(item) => Some(&item.generics),
        Item::Trait(item) => Some(&item.generics),
        Item::TraitAlias(item) => Some(&item.generics),
        Item::Type(item) => Some(&item.generics),
        Item::Union(item) => Some(&item.generics),
        _ => None,
    };
    if let Some(generics) = generics {
        collect_generic_bindings(generics, bindings);
    }
}

pub(super) fn collect_generic_bindings(generics: &syn::Generics, bindings: &mut BTreeSet<String>) {
    for parameter in &generics.params {
        match parameter {
            syn::GenericParam::Type(parameter) => {
                bindings.insert(parameter.ident.to_string());
            }
            syn::GenericParam::Const(parameter) => {
                bindings.insert(parameter.ident.to_string());
            }
            syn::GenericParam::Lifetime(_) => {}
        }
    }
}

fn insert_use_alias(aliases: &mut Vec<UseAlias>, item: &ItemUse, path: Vec<String>) {
    let alias = UseAlias {
        path,
        absolute_external: item.leading_colon.is_some(),
    };
    if !aliases.contains(&alias) {
        aliases.push(alias);
    }
}

pub(crate) fn has_path_attribute(attributes: &[Attribute], cfg_context: &CfgContext) -> bool {
    attributes
        .iter()
        .any(|attribute| cfg_context.has_active_path_attribute(attribute))
}

pub(crate) fn path_to_string(path: &[String]) -> String {
    path.join("::")
}

pub(crate) fn syn_path_segments(path: &syn::Path) -> Vec<String> {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect()
}
