use std::collections::{BTreeMap, BTreeSet};

use super::{
    Imports, ModuleRecord, ModuleVariant, RestrictedItem, UseAlias, UseBinding,
    crate_index::CrateIndex,
};
use crate::boundary_validation::TargetScope;

pub(super) struct PathResolver<'a> {
    index: &'a CrateIndex<'a>,
    exported_items: &'a BTreeMap<String, BTreeSet<String>>,
    /// Whether the resolved paths are imported. An import binds its last name in every namespace,
    /// while a path in an expression or a type reads only one.
    imports: bool,
}

/// What a path may depend on.
#[derive(Default)]
pub(super) struct Resolution {
    pub(super) targets: Vec<(String, TargetScope)>,
    /// Internal glob targets that may bind a path root an alias of unknown namespace also binds.
    pub(super) ambiguous_root_targets: Vec<String>,
}

impl Resolution {
    fn external(name: &str) -> Self {
        vec![(name.to_owned(), TargetScope::ExternalCrate)].into()
    }

    fn internal(module: String) -> Self {
        vec![(module, TargetScope::InternalModule)].into()
    }

    fn extend(&mut self, other: Self) {
        self.targets.extend(other.targets);
        self.ambiguous_root_targets
            .extend(other.ambiguous_root_targets);
    }
}

impl From<Vec<(String, TargetScope)>> for Resolution {
    fn from(targets: Vec<(String, TargetScope)>) -> Self {
        Self {
            targets,
            ambiguous_root_targets: Vec::new(),
        }
    }
}

pub(super) struct ResolutionScope<'a> {
    pub(super) aliases: &'a BTreeMap<String, Vec<UseAlias>>,
    pub(super) glob_imports: &'a [UseAlias],
}

impl<'a> From<&'a Imports> for ResolutionScope<'a> {
    fn from(imports: &'a Imports) -> Self {
        Self {
            aliases: &imports.aliases,
            glob_imports: &imports.globs,
        }
    }
}

struct PathResolutionContext<'a> {
    source_module: &'a str,
    source_variant: &'a ModuleVariant,
    aliases: &'a BTreeMap<String, Vec<UseAlias>>,
    glob_imports: &'a [UseAlias],
}

impl<'a> PathResolver<'a> {
    pub(super) fn new(
        index: &'a CrateIndex<'a>,
        exported_items: &'a BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        Self {
            index,
            exported_items,
            imports: false,
        }
    }

    pub(super) fn for_imports(self) -> Self {
        Self {
            imports: true,
            ..self
        }
    }

    /// Whether an external crate can root `path`: a path of one segment reads the type namespace
    /// only when it is imported.
    fn may_name_external_crate(&self, path: &[String]) -> bool {
        (path.len() > 1 || self.imports) && self.index.crate_names.contains(&path[0])
    }

    pub(super) fn may_reference_internal_module(
        &self,
        source_module: &str,
        aliases: &BTreeMap<String, Vec<UseAlias>>,
        glob_imports: &[UseAlias],
        path: &[String],
        alias_depth: usize,
    ) -> bool {
        let Some(first) = path.first() else {
            return false;
        };
        if starts_relative_path(first) {
            return true;
        }
        if alias_depth <= self.index.records.len()
            && let Some(candidates) = aliases.get(first)
        {
            return candidates.iter().any(|alias| {
                let mut expanded = alias.path.clone();
                expanded.extend_from_slice(&path[1..]);
                !alias.absolute_external
                    && self.may_reference_internal_module(
                        source_module,
                        aliases,
                        glob_imports,
                        &expanded,
                        alias_depth + 1,
                    )
            });
        }
        if !glob_imports.is_empty() {
            return true;
        }
        let local = format!("{source_module}::{first}");
        let crate_level = format!("crate::{first}");
        self.index.records.keys().any(|module| {
            module == &local
                || module.starts_with(&(local.clone() + "::"))
                || module == &crate_level
                || module.starts_with(&(crate_level.clone() + "::"))
        })
    }

    pub(super) fn candidate_targets_for_path(
        &self,
        source_id: &str,
        source_variant: &ModuleVariant,
        resolution_scope: &ResolutionScope<'_>,
        path: &[String],
        leading_colon: bool,
    ) -> Vec<String> {
        let mut candidates = BTreeSet::new();
        for end in (1..path.len()).rev() {
            for (target, scope) in self
                .resolve_path(
                    source_id,
                    source_variant,
                    resolution_scope,
                    &path[..end],
                    leading_colon,
                )
                .targets
            {
                if scope == TargetScope::InternalModule && target != source_id {
                    candidates.insert(target);
                }
            }
            if !candidates.is_empty() {
                break;
            }
        }
        if candidates.is_empty() {
            let provided = globs_rooted_by_globs(
                self,
                &PathResolutionContext {
                    source_module: source_id,
                    source_variant,
                    aliases: resolution_scope.aliases,
                    glob_imports: resolution_scope.glob_imports,
                },
            );
            for glob in resolution_scope.glob_imports.iter().chain(&provided) {
                for (target, target_scope) in self
                    .resolve_path(
                        source_id,
                        source_variant,
                        &ResolutionScope {
                            aliases: resolution_scope.aliases,
                            glob_imports: &[],
                        },
                        &glob.path,
                        glob.absolute_external,
                    )
                    .targets
                {
                    if target_scope == TargetScope::InternalModule && target != source_id {
                        candidates.insert(target);
                    }
                }
            }
        }
        candidates.into_iter().collect()
    }

    pub(super) fn resolve_path(
        &self,
        source_module: &str,
        source_variant: &ModuleVariant,
        scope: &ResolutionScope<'_>,
        path: &[String],
        absolute_external: bool,
    ) -> Resolution {
        let context = PathResolutionContext {
            source_module,
            source_variant,
            aliases: scope.aliases,
            glob_imports: scope.glob_imports,
        };
        resolve_path_inner(self, &context, path, absolute_external, 0)
    }
}

fn resolve_path_inner(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    path: &[String],
    absolute_external: bool,
    alias_depth: usize,
) -> Resolution {
    let mut resolved = resolve_bound_path(resolver, context, path, absolute_external, alias_depth);
    // A cfg branch where this module does not bind the name reaches the crate behind it, unless an
    // alias of an inner scope hides both.
    if let Some(first) = path.first()
        && !absolute_external
        && context.source_variant.conditional_names.contains(first)
        && context.aliases.get(first) == context.source_variant.imports.aliases.get(first)
        && resolver.may_name_external_crate(path)
    {
        let external = (first.clone(), TargetScope::ExternalCrate);
        if !resolved.targets.contains(&external) {
            resolved.targets.push(external);
        }
    }
    resolved
}

fn resolve_bound_path(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    path: &[String],
    absolute_external: bool,
    alias_depth: usize,
) -> Resolution {
    if path.is_empty() {
        return Resolution::default();
    }
    let names_self_crate = resolver.index.self_crate_aliases.contains(&path[0]);
    if absolute_external && !names_self_crate {
        let first = &path[0];
        return if resolver.index.crate_names.contains(first) {
            Resolution::external(first)
        } else {
            Resolution::default()
        };
    }
    if alias_depth > resolver.index.records.len() {
        return Resolution::default();
    }
    if names_self_crate || context.source_variant.self_crate_aliases.contains(&path[0]) {
        let mut crate_path = vec!["crate".to_owned()];
        crate_path.extend_from_slice(&path[1..]);
        let mut resolved =
            resolve_path_inner(resolver, context, &crate_path, false, alias_depth + 1);
        // Another cfg branch may bind the name to an external crate.
        if names_self_crate && resolver.index.crate_names.is_root_alias(&path[0])
            || !absolute_external
                && context
                    .source_variant
                    .external_crate_aliases
                    .contains(&path[0])
        {
            resolved
                .targets
                .push((path[0].clone(), TargetScope::ExternalCrate));
        }
        return resolved;
    }
    let may_name_extern_crate = path.len() > 1 || resolver.imports;
    if let Some(candidates) = context.aliases.get(&path[0]) {
        // A path of two or more segments resolves its root in the type namespace, where a glob
        // import can still provide the name when the alias binds only a value.
        let glob_may_bind_root = path.len() > 1 && !context.glob_imports.is_empty();
        let mut resolved = Resolution::default();
        // Another cfg branch of this module may bind the name by `extern crate`, unless the alias
        // comes from an inner scope and hides both.
        if may_name_extern_crate
            && context
                .source_variant
                .external_crate_aliases
                .contains(&path[0])
            && context.source_variant.imports.aliases.get(&path[0]) == Some(candidates)
        {
            resolved
                .targets
                .push((path[0].clone(), TargetScope::ExternalCrate));
        }
        let mut unknown_namespace = false;
        let mut type_bound = false;
        for alias in candidates {
            if glob_may_bind_root {
                match alias_namespace(resolver, context, alias, alias_depth) {
                    AliasNamespace::Value => continue,
                    AliasNamespace::Unknown => unknown_namespace = true,
                    AliasNamespace::Type => type_bound = true,
                }
            }
            let mut expanded = alias.path.clone();
            expanded.extend_from_slice(&path[1..]);
            // `use name;` names the crate, not itself.
            let imports_crate = alias.path == path[..1] && resolver.may_name_external_crate(path);
            resolved.extend(resolve_path_inner(
                resolver,
                context,
                &expanded,
                alias.absolute_external || imports_crate,
                alias_depth + 1,
            ));
        }
        if !glob_may_bind_root || type_bound {
            return resolved;
        }
        if unknown_namespace {
            // Only an internal glob proves the name exists; an external glob resolves any name.
            let ambiguous =
                resolve_glob_path(resolver, context, path, GlobEvidence::Binding, alias_depth)
                    .into_iter()
                    .filter(|target| {
                        target.1 == TargetScope::InternalModule
                            && !resolved.targets.contains(target)
                    })
                    .map(|(target, _)| target)
                    .collect::<Vec<_>>();
            resolved.ambiguous_root_targets.extend(ambiguous);
            return resolved;
        }
    }
    let (base, remainder) = match path[0].as_str() {
        first if starts_relative_path(first) => {
            let Some(root) = relative_root(context.source_module, path) else {
                return Resolution::default();
            };
            root
        }
        first => {
            let is_external_crate = resolver.may_name_external_crate(path);
            let is_module = |parent: &str| {
                resolver
                    .index
                    .contains_module(&format!("{parent}::{first}"))
            };
            if is_module(context.source_module) {
                (context.source_module.to_owned(), path)
            } else if may_name_extern_crate
                && context
                    .source_variant
                    .external_crate_aliases
                    .contains(first)
            {
                return Resolution::external(first);
            } else if first == "Self"
                || if path.len() > 1 {
                    &context.source_variant.declared_type_items
                } else {
                    &context.source_variant.declared_items
                }
                .contains(first)
            {
                return Resolution::internal(context.source_module.to_owned());
            } else if !is_external_crate && is_module("crate") {
                ("crate".to_owned(), path)
            } else {
                let evidence = if is_external_crate {
                    GlobEvidence::Binding
                } else {
                    GlobEvidence::Candidate
                };
                let mut resolved =
                    resolve_glob_path(resolver, context, path, evidence, alias_depth);
                // An external glob resolves any name, so it does not prove that it hides a crate.
                if is_external_crate {
                    resolved.retain(|(_, scope)| *scope == TargetScope::InternalModule);
                    // A glob that may or may not bind the name leaves both meanings.
                    if resolved.is_empty()
                        || context
                            .glob_imports
                            .iter()
                            .any(|glob| glob_yields_any_name(resolver, context, glob))
                    {
                        resolved.push((first.to_owned(), TargetScope::ExternalCrate));
                    }
                }
                return resolved.into();
            }
        }
    };
    let mut candidate = base;
    if resolver.index.contains_module(&candidate) {
        // Targets of the cfg branches that bind a module's name by `extern crate` instead.
        let mut resolved = Resolution::default();
        for (index, segment) in remainder.iter().enumerate() {
            let next = format!("{candidate}::{segment}");
            let extern_crate_targets = resolve_extern_crate_item(
                resolver,
                context,
                &candidate,
                &remainder[index..],
                alias_depth,
            );
            if resolver.index.contains_module(&next) {
                resolved.extend(extern_crate_targets.unwrap_or_default());
                candidate = next;
            } else {
                if segment == "self" && index + 1 == remainder.len() {
                    break;
                }
                let roots_more_segments = index + 1 < remainder.len();
                if let Some(targets) = extern_crate_targets {
                    resolved.extend(targets);
                    return resolved;
                }
                let declared_item = resolver
                    .index
                    .records
                    .get(&candidate)
                    .is_some_and(|record| {
                        record.variants.iter().any(|variant| {
                            if roots_more_segments {
                                // A use binding's namespace is unknown, so it may still root the path.
                                variant.declared_type_items.contains(segment)
                                    || variant.imports.aliases.contains_key(segment)
                            } else {
                                variant.declared_items.contains(segment)
                            }
                        })
                    })
                    || resolver
                        .exported_items
                        .get(&candidate)
                        .is_some_and(|items| items.contains(segment));
                if declared_item || alias_depth > 0 {
                    resolved
                        .targets
                        .push((candidate, TargetScope::InternalModule));
                }
                return resolved;
            }
        }
        resolved
            .targets
            .push((candidate, TargetScope::InternalModule));
        return resolved;
    }
    let external = candidate
        .split("::")
        .next()
        .unwrap_or(&candidate)
        .to_owned();
    Resolution::external(&external)
}

/// Resolves a path that continues from `module` through a name bound there by `extern crate`.
fn resolve_extern_crate_item(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    module: &str,
    path: &[String],
    alias_depth: usize,
) -> Option<Resolution> {
    let (name, rest) = path.split_first()?;
    let variants = &resolver.index.records.get(module)?.variants;
    // A path that ends here may name a value declared under the same name instead.
    if rest.is_empty()
        && !resolver.imports
        && variants
            .iter()
            .any(|variant| variant.declared_value_items.contains(name))
    {
        return None;
    }
    let mut resolved = Resolution::default();
    let mut names_crate = false;
    if variants
        .iter()
        .any(|variant| variant.self_crate_aliases.contains(name))
    {
        let mut crate_path = vec!["crate".to_owned()];
        crate_path.extend_from_slice(rest);
        resolved.extend(resolve_path_inner(
            resolver,
            context,
            &crate_path,
            false,
            alias_depth + 1,
        ));
        names_crate = true;
    }
    if variants
        .iter()
        .any(|variant| variant.external_crate_aliases.contains(name))
    {
        resolved
            .targets
            .push((name.clone(), TargetScope::ExternalCrate));
        names_crate = true;
    }
    if !names_crate {
        return None;
    }
    // Another cfg branch may bind the name with `use` or a type declaration, which is observed as
    // this module's item, as is a value imported under the same name. A child module is observed
    // as itself.
    let names_child_module = resolver.index.contains_module(&format!("{module}::{name}"));
    let may_name_internal_item = variants.iter().any(|variant| {
        variant.imports.aliases.contains_key(name)
            || !names_child_module && variant.declared_type_items.contains(name)
            || rest.is_empty() && variant.declared_value_items.contains(name)
    });
    // The crate root adds the name to the extern prelude, so only another module is depended on.
    if module != "crate" || may_name_internal_item {
        resolved
            .targets
            .push((module.to_owned(), TargetScope::InternalModule));
    }
    Some(resolved)
}

#[derive(Clone, Copy, PartialEq)]
enum AliasNamespace {
    Type,
    Value,
    Unknown,
}

pub(super) fn starts_relative_path(first: &str) -> bool {
    matches!(first, "crate" | "self" | "super")
}

/// The module that the leading `crate`, `self` or `super` of a path in `module` names, with the
/// segments after it. None if the path has no such root or leaves the crate.
pub(super) fn relative_root<'a>(
    module: &str,
    path: &'a [String],
) -> Option<(String, &'a [String])> {
    match path.first()?.as_str() {
        "crate" => Some(("crate".to_owned(), &path[1..])),
        "self" => Some((module.to_owned(), &path[1..])),
        "super" => {
            let mut base = module.split("::").collect::<Vec<_>>();
            let supers = path.iter().take_while(|part| *part == "super").count();
            if base.len() <= supers {
                return None;
            }
            base.truncate(base.len() - supers);
            Some((base.join("::"), &path[supers..]))
        }
        _ => None,
    }
}

/// Rewrites a `crate`, `self` or `super` rooted path of `module` so that it reads the same from
/// any module.
fn crate_rooted(module: &str, alias: &UseAlias) -> Option<UseAlias> {
    if alias.absolute_external {
        return None;
    }
    let (base, remainder) = relative_root(module, &alias.path)?;
    let mut path = base.split("::").map(str::to_owned).collect::<Vec<_>>();
    path.extend_from_slice(remainder);
    Some(UseAlias {
        path,
        absolute_external: false,
    })
}

/// Rewrites a path that starts at a module visible to the importing one, which `use` also allows.
fn local_module_rooted(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    alias: &UseAlias,
) -> Option<UseAlias> {
    let first = alias.path.first()?;
    if alias.absolute_external || context.aliases.contains_key(first) {
        return None;
    }
    let base = [
        format!("{}::{first}", context.source_module),
        format!("crate::{first}"),
    ]
    .into_iter()
    .find(|candidate| resolver.index.contains_module(candidate))?;
    let mut path = base.split("::").map(str::to_owned).collect::<Vec<_>>();
    path.extend_from_slice(&alias.path[1..]);
    Some(UseAlias {
        path,
        absolute_external: false,
    })
}

/// Rewrites a path of `module` that starts at one of its child modules.
fn child_module_rooted(
    resolver: &PathResolver<'_>,
    module: &str,
    alias: &UseAlias,
) -> Option<UseAlias> {
    let first = alias.path.first()?;
    if alias.absolute_external
        || !resolver
            .index
            .contains_module(&format!("{module}::{first}"))
    {
        return None;
    }
    let mut path = module.split("::").map(str::to_owned).collect::<Vec<_>>();
    path.extend_from_slice(&alias.path);
    Some(UseAlias {
        path,
        absolute_external: false,
    })
}

/// Records a conclusive namespace, failing when it is unknown or differs from the recorded one.
fn agrees(found: &mut Option<AliasNamespace>, namespace: AliasNamespace) -> bool {
    namespace != AliasNamespace::Unknown && *found.get_or_insert(namespace) == namespace
}

/// Rewrites a path that starts at a self crate alias.
fn self_crate_rooted(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    alias: &UseAlias,
) -> Option<UseAlias> {
    let first = alias.path.first()?;
    if alias.path.len() == 1
        || !(resolver.index.self_crate_aliases.contains(first)
            || context.source_variant.self_crate_aliases.contains(first))
    {
        return None;
    }
    let mut path = vec!["crate".to_owned()];
    path.extend_from_slice(&alias.path[1..]);
    Some(UseAlias {
        path,
        absolute_external: false,
    })
}

/// The module a `crate`-rooted path names, following the modules re-exported along it.
fn canonical_module_path(
    resolver: &PathResolver<'_>,
    path: &[String],
    alias_depth: usize,
) -> Option<Vec<String>> {
    let (root, segments) = path.split_first()?;
    if root != "crate" || alias_depth > resolver.index.records.len() {
        return None;
    }
    let mut module = root.clone();
    for segment in segments {
        let child = format!("{module}::{segment}");
        let variants = &resolver.index.records.get(&module)?.variants;
        let reexports = variants
            .iter()
            .filter_map(|variant| variant.imports.aliases.get(segment))
            .flatten()
            .collect::<Vec<_>>();
        if resolver.index.contains_module(&child) {
            // cfg branches may give one name to a module and to a re-export.
            if !reexports.is_empty() {
                return None;
            }
            module = child;
            continue;
        }
        // Another cfg branch may supply the name through a glob instead.
        if variants
            .iter()
            .any(|variant| !variant.public_glob_imports.is_empty())
        {
            return None;
        }
        let mut target = None;
        for reexport in reexports {
            let rooted = crate_rooted(&module, reexport)
                .or_else(|| child_module_rooted(resolver, &module, reexport))?;
            let found = canonical_module_path(resolver, &rooted.path, alias_depth + 1)?.join("::");
            // cfg variants may re-export different modules under one name.
            if *target.get_or_insert_with(|| found.clone()) != found {
                return None;
            }
        }
        module = target?;
    }
    resolver
        .index
        .contains_module(&module)
        .then(|| module.split("::").map(str::to_owned).collect())
}

/// The namespace of the item an alias imports, known only for items declared in this crate,
/// directly or through re-exports rooted at `crate`, `self`, `super` or a child module.
fn alias_namespace(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    alias: &UseAlias,
    alias_depth: usize,
) -> AliasNamespace {
    if alias_depth > resolver.index.records.len() {
        return AliasNamespace::Unknown;
    }
    // A path starting at another alias is judged through that alias's targets.
    if !alias.absolute_external
        && alias.path.len() > 1
        // A self crate alias takes precedence over a use alias, as in path resolution.
        && !resolver.index.self_crate_aliases.contains(&alias.path[0])
        && !context.source_variant.self_crate_aliases.contains(&alias.path[0])
        && let Some(candidates) = context.aliases.get(&alias.path[0])
        && candidates
            .iter()
            .all(|candidate| candidate.path != alias.path[..1])
    {
        let mut found = None;
        for candidate in candidates {
            let mut path = candidate.path.clone();
            path.extend_from_slice(&alias.path[1..]);
            let expanded = UseAlias {
                path,
                absolute_external: candidate.absolute_external,
            };
            let namespace = alias_namespace(resolver, context, &expanded, alias_depth + 1);
            if !agrees(&mut found, namespace) {
                return AliasNamespace::Unknown;
            }
        }
        return found.unwrap_or(AliasNamespace::Unknown);
    }
    // A crate-rooted parent lets a truncated resolution be told apart from the named module.
    let rooted = self_crate_rooted(resolver, context, alias)
        .or_else(|| crate_rooted(context.source_module, alias))
        .or_else(|| local_module_rooted(resolver, context, alias));
    let alias = rooted.as_ref().unwrap_or(alias);
    let Some((name, parent)) = alias.path.split_last() else {
        return AliasNamespace::Unknown;
    };
    if alias.absolute_external || parent.is_empty() {
        return AliasNamespace::Unknown;
    }
    // Resolution would stop short of a re-exported module, so a crate-rooted parent is first
    // rewritten to the module it names.
    let canonical;
    let parent = if parent[0] == "crate" {
        let Some(path) = canonical_module_path(resolver, parent, alias_depth) else {
            return AliasNamespace::Unknown;
        };
        canonical = path;
        &canonical[..]
    } else {
        parent
    };
    let parents = resolve_path_inner(resolver, context, parent, false, alias_depth + 1);
    let mut namespace = AliasNamespace::Unknown;
    for (module, scope) in parents.targets {
        if scope != TargetScope::InternalModule {
            return AliasNamespace::Unknown;
        }
        let Some(record) = resolver.index.records.get(&module) else {
            return AliasNamespace::Unknown;
        };
        if resolver.index.contains_module(&format!("{module}::{name}"))
            || record.variants.iter().any(|variant| {
                variant.declared_type_items.contains(name)
                    || variant.external_crate_aliases.contains(name)
                    || variant.self_crate_aliases.contains(name)
            })
        {
            // cfg branches may declare a value alone under the name of a type.
            return if record
                .variants
                .iter()
                .any(|variant| variant.declared_value_items.contains(name))
            {
                AliasNamespace::Unknown
            } else {
                AliasNamespace::Type
            };
        }
        // A glob import there may add a type of the same name beside the declared value: another
        // module exposes only its public globs, and this module's globs are those in scope here.
        let glob_may_add_type = if module == context.source_module {
            !resolve_glob_path(
                resolver,
                context,
                &[name.clone(), String::new()],
                GlobEvidence::Candidate,
                alias_depth + 1,
            )
            .is_empty()
        } else {
            record
                .variants
                .iter()
                .any(|variant| !variant.public_glob_imports.is_empty())
        };
        if glob_may_add_type {
            return AliasNamespace::Unknown;
        }
        let reexports = record
            .variants
            .iter()
            .filter_map(|variant| variant.imports.aliases.get(name))
            .flatten()
            .collect::<Vec<_>>();
        // Declared names include `use` bindings, which are judged by their targets below.
        let mut found = record
            .variants
            .iter()
            .any(|variant| {
                variant.declared_items.contains(name) && !variant.imports.aliases.contains_key(name)
            })
            .then_some(AliasNamespace::Value);
        for reexport in reexports {
            let Some(rooted) = crate_rooted(&module, reexport)
                .or_else(|| child_module_rooted(resolver, &module, reexport))
            else {
                return AliasNamespace::Unknown;
            };
            // cfg variants may bind different namespaces, so only an agreement is conclusive.
            let namespace = alias_namespace(resolver, context, &rooted, alias_depth + 1);
            if !agrees(&mut found, namespace) {
                return AliasNamespace::Unknown;
            }
        }
        match found {
            Some(AliasNamespace::Value) => namespace = AliasNamespace::Value,
            Some(other) => return other,
            None => return AliasNamespace::Unknown,
        }
    }
    namespace
}

/// Rewrites a glob's path to start at `crate`, following the aliases and self crate aliases that root it.
fn glob_path_rooted(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    glob: &UseAlias,
    alias_depth: usize,
) -> Option<Vec<String>> {
    let first = glob.path.first()?;
    let names_self_crate = resolver.index.self_crate_aliases.contains(first);
    if glob.absolute_external && !names_self_crate
        // Another cfg branch may bind the name to an external crate.
        || names_self_crate && resolver.index.crate_names.is_root_alias(first)
        || alias_depth > resolver.index.records.len()
    {
        return None;
    }
    if names_self_crate || context.source_variant.self_crate_aliases.contains(first) {
        let mut path = vec!["crate".to_owned()];
        path.extend_from_slice(&glob.path[1..]);
        return Some(path);
    }
    if let Some([alias]) = context.aliases.get(first).map(Vec::as_slice)
        && alias.path != glob.path[..1]
    {
        let mut path = alias.path.clone();
        path.extend_from_slice(&glob.path[1..]);
        let expanded = UseAlias {
            path,
            absolute_external: alias.absolute_external,
        };
        return glob_path_rooted(resolver, context, &expanded, alias_depth + 1);
    }
    crate_rooted(context.source_module, glob)
        .or_else(|| child_module_rooted(resolver, context.source_module, glob))
        .map(|rooted| rooted.path)
        .or_else(|| {
            context
                .source_variant
                .declared_type_items
                .contains(first)
                .then(|| {
                    context
                        .source_module
                        .split("::")
                        .map(str::to_owned)
                        .chain(glob.path.iter().cloned())
                        .collect()
                })
        })
}

/// Whether a `crate`-rooted path names something other than a module of this crate, such as an enum
/// or a type of another crate.
fn names_no_local_module(resolver: &PathResolver<'_>, path: &[String], alias_depth: usize) -> bool {
    let Some((name, parent)) = path.split_last() else {
        return false;
    };
    let Some(parent) = canonical_module_path(resolver, parent, alias_depth) else {
        return false;
    };
    let module = parent.join("::");
    let Some(record) = resolver.index.records.get(&module) else {
        return false;
    };
    if resolver.index.contains_module(&format!("{module}::{name}"))
        // Another cfg branch may supply a module of that name through a glob.
        || public_globs_may_provide_module(resolver, &module, record, name)
    {
        return false;
    }
    let mut reexports = record
        .variants
        .iter()
        .filter_map(|variant| variant.imports.aliases.get(name))
        .flatten()
        .peekable();
    if reexports.peek().is_none() {
        return record
            .variants
            .iter()
            .any(|variant| variant.declared_type_items.contains(name));
    }
    reexports.all(|reexport| {
        if names_external_crate(resolver, &module, reexport) {
            // Only the naming convention tells a type of another crate from a module, whose glob
            // may bring in any name.
            return reexport
                .path
                .last()
                .is_some_and(|item| item.starts_with(char::is_uppercase));
        }
        crate_rooted(&module, reexport)
            .or_else(|| child_module_rooted(resolver, &module, reexport))
            .is_some_and(|rooted| names_no_local_module(resolver, &rooted.path, alias_depth + 1))
    })
}

/// Whether a `use` path of `module` starts at another crate, with nothing there to hide its name.
fn names_external_crate(resolver: &PathResolver<'_>, module: &str, path: &UseAlias) -> bool {
    let first = &path.path[0];
    if resolver.index.self_crate_aliases.contains(first)
        || !resolver.index.crate_names.contains(first)
    {
        return false;
    }
    path.absolute_external
        || !resolver
            .index
            .contains_module(&format!("{module}::{first}"))
            && resolver.index.records.get(module).is_some_and(|record| {
                record.variants.iter().all(|variant| {
                    !variant.declared_type_items.contains(first)
                        && !variant.self_crate_aliases.contains(first)
                        && variant.imports.aliases.get(first).is_none_or(|aliases| {
                            aliases.iter().all(|alias| alias.path == path.path[..1])
                        })
                })
            })
}

/// Whether `source_module` is `module` or lies inside it.
fn is_within(source_module: &str, module: &str) -> bool {
    source_module
        .strip_prefix(module)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// The items of `module` whose restricted visibility reaches `source_module`.
fn restricted_items_seen_from<'a>(
    variant: &'a ModuleVariant,
    source_module: &'a str,
    module: &'a str,
) -> impl Iterator<Item = &'a RestrictedItem> {
    variant.restricted_items.iter().filter(move |item| {
        relative_root(module, &item.scope).is_some_and(|(base, rest)| {
            let scope = std::iter::once(base.as_str())
                .chain(rest.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("::");
            is_within(source_module, &scope)
        })
    })
}

/// Whether a public glob of `module` may supply a module of this crate named `name`. A glob whose
/// origin is not identified may.
fn public_globs_may_provide_module(
    resolver: &PathResolver<'_>,
    module: &str,
    record: &ModuleRecord,
    name: &str,
) -> bool {
    record
        .variants
        .iter()
        .flat_map(|variant| &variant.public_glob_imports)
        .filter(|glob| !names_external_crate(resolver, module, glob))
        .any(|glob| {
            let Some(rooted) =
                crate_rooted(module, glob).or_else(|| child_module_rooted(resolver, module, glob))
            else {
                return true;
            };
            match canonical_module_path(resolver, &rooted.path, 0) {
                Some(origin) => module_provides_type(resolver, module, &origin.join("::"), name),
                None => !names_declared_type(resolver, &rooted.path),
            }
        })
}

/// Whether a `crate`-rooted path names a type that its module declares, where no public glob but
/// those of its own types may give another cfg branch a module of that name.
fn names_declared_type(resolver: &PathResolver<'_>, path: &[String]) -> bool {
    path.split_last().is_some_and(|(name, parent)| {
        canonical_module_path(resolver, parent, 0)
            .and_then(|parent| resolver.index.records.get(&parent.join("::")))
            .is_some_and(|record| {
                record
                    .variants
                    .iter()
                    .any(|variant| variant.declared_type_items.contains(name))
                    && record.variants.iter().all(|variant| {
                        variant.public_glob_imports.iter().all(|glob| {
                            let path = match glob.path.split_first() {
                                Some((first, rest)) if first == "self" => rest,
                                _ => &glob.path,
                            };
                            matches!(path, [own] if variant.declared_type_items.contains(own))
                        })
                    })
            })
    })
}

/// Whether a glob of `module_id` may bring `name` into any namespace of `source_module`.
fn module_provides_name(
    resolver: &PathResolver<'_>,
    source_module: &str,
    module_id: &str,
    name: &str,
) -> bool {
    let Some(record) = resolver.index.records.get(module_id) else {
        return false;
    };
    // Private names of a module are visible only inside it.
    let sees_private_names = is_within(source_module, module_id);
    resolver
        .exported_items
        .get(module_id)
        .is_some_and(|items| items.contains(name))
        || record.variants.iter().any(|variant| {
            variant.public_items.contains(name)
                || sees_private_names && variant.declared_items.contains(name)
                || restricted_items_seen_from(variant, source_module, module_id)
                    .any(|item| item.names.contains(name))
        })
}

/// Whether a glob of `module_id` may bring `name` into the type namespace of `source_module`.
fn module_provides_type(
    resolver: &PathResolver<'_>,
    source_module: &str,
    module_id: &str,
    name: &str,
) -> bool {
    // A value cannot root a path; the namespace of a re-export is not known here.
    module_provides_name(resolver, source_module, module_id, name)
        && (resolver
            .index
            .contains_module(&format!("{module_id}::{name}"))
            || resolver.index.records.get(module_id).is_some_and(|record| {
                record.variants.iter().any(|variant| {
                    variant.declared_type_items.contains(name)
                        || variant.imports.aliases.contains_key(name)
                        || !variant.declared_items.contains(name)
                })
            }))
}

/// Whether something other than a glob may bind the first name of a glob's path.
fn glob_root_is_bound(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    glob: &UseAlias,
) -> bool {
    let Some(first) = glob.path.first() else {
        return true;
    };
    let variant = context.source_variant;
    glob.absolute_external
        || starts_relative_path(first)
        || context.aliases.contains_key(first)
        || resolver.index.self_crate_aliases.contains(first)
        || resolver.index.crate_names.contains(first)
        || variant.self_crate_aliases.contains(first)
        || variant.external_crate_aliases.contains(first)
        || variant.declared_type_items.contains(first)
        || [context.source_module, "crate"].iter().any(|parent| {
            resolver
                .index
                .contains_module(&format!("{parent}::{first}"))
        })
}

/// The globs in scope whose root only another glob provides, rewritten to start at `crate`.
/// Globs with any other possible root are left out, so these only add targets.
fn globs_rooted_by_globs(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
) -> Vec<UseAlias> {
    let (bound, unbound): (Vec<_>, Vec<_>) = context
        .glob_imports
        .iter()
        .partition(|glob| glob_root_is_bound(resolver, context, glob));
    if unbound.is_empty() {
        return Vec::new();
    }
    let mut pending = bound
        .into_iter()
        .filter_map(|glob| {
            let path = glob_path_rooted(resolver, context, glob, 0)?;
            canonical_module_path(resolver, &path, 0)
        })
        .collect::<Vec<_>>();
    let mut searched = BTreeSet::new();
    let mut rooted = BTreeSet::new();
    while let Some(module) = pending.pop() {
        if !searched.insert(module.clone()) {
            continue;
        }
        let module_id = module.join("::");
        for glob in &unbound {
            let first = &glob.path[0];
            if module_provides_type(resolver, context.source_module, &module_id, first) {
                let mut path = module.clone();
                path.extend_from_slice(&glob.path);
                pending.extend(canonical_module_path(resolver, &path, 0));
                rooted.insert(path);
            }
        }
    }
    rooted
        .into_iter()
        .map(|path| UseAlias {
            path,
            absolute_external: false,
        })
        .collect()
}

/// Whether a glob whose module or type is not identified gets a target for any name at all.
fn glob_yields_any_name(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    glob: &UseAlias,
) -> bool {
    if glob_path_rooted(resolver, context, glob, 0).is_some_and(|rooted| {
        canonical_module_path(resolver, &rooted, 0).is_some()
            || names_no_local_module(resolver, &rooted, 0)
    }) {
        return false;
    }
    let direct_context = PathResolutionContext {
        source_module: context.source_module,
        source_variant: context.source_variant,
        aliases: context.aliases,
        glob_imports: &[],
    };
    let mut impossible = glob.path.clone();
    impossible.push(String::new());
    resolve_path_inner(
        resolver,
        &direct_context,
        &impossible,
        glob.absolute_external,
        0,
    )
    .targets
    .iter()
    .any(|(_, scope)| *scope == TargetScope::InternalModule)
}

/// What a glob must show to give a path a target.
#[derive(Clone, Copy, PartialEq)]
enum GlobEvidence {
    /// It may bind the first name.
    Candidate,
    /// It binds the first name, so that it can hide another meaning of the name.
    Binding,
}

/// The targets the globs in scope give `path`. None is ambiguous, because a glob's own path is resolved
/// without the globs that could make its root so.
fn resolve_glob_path(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    path: &[String],
    evidence: GlobEvidence,
    alias_depth: usize,
) -> Vec<(String, TargetScope)> {
    if alias_depth >= resolver.index.records.len() {
        return Vec::new();
    }
    let mut resolved = Vec::new();
    let direct_context = PathResolutionContext {
        source_module: context.source_module,
        source_variant: context.source_variant,
        aliases: context.aliases,
        glob_imports: &[],
    };
    let provided = if resolver.may_name_external_crate(path) {
        Vec::new()
    } else {
        globs_rooted_by_globs(resolver, context)
    };
    for glob in context.glob_imports.iter().chain(&provided) {
        let mut expanded = glob.path.clone();
        let mut absolute_external = glob.absolute_external;
        if evidence == GlobEvidence::Binding
            && let Some(rooted) = glob_path_rooted(resolver, context, glob, 0)
        {
            if let Some(module) = canonical_module_path(resolver, &rooted, 0) {
                // A single segment is imported in every namespace.
                let provides = if path.len() == 1 {
                    module_provides_name
                } else {
                    module_provides_type
                };
                if !provides(
                    resolver,
                    context.source_module,
                    &module.join("::"),
                    &path[0],
                ) {
                    continue;
                }
                expanded = module;
                absolute_external = false;
            } else if names_no_local_module(resolver, &rooted, 0) {
                // Resolution stops at the type and yields a target even for a name it lacks.
                continue;
            }
        }
        expanded.extend_from_slice(path);
        resolved.extend(
            resolve_path_inner(resolver, &direct_context, &expanded, absolute_external, 0).targets,
        );
    }
    resolved.sort();
    resolved.dedup();
    resolved
}

pub(super) fn build_export_index(index: &CrateIndex<'_>) -> BTreeMap<String, BTreeSet<String>> {
    let mut exported_items = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for module_id in index.records.keys() {
        collect_exported_items(index, module_id, &mut exported_items, &mut visiting);
    }
    exported_items
}

fn collect_exported_items(
    index: &CrateIndex<'_>,
    module_id: &str,
    exported_items: &mut BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
) -> BTreeSet<String> {
    if let Some(items) = exported_items.get(module_id) {
        return items.clone();
    }
    if !visiting.insert(module_id.to_owned()) {
        return BTreeSet::new();
    }
    let mut items = BTreeSet::new();
    if let Some(record) = index.records.get(module_id) {
        for variant in &record.variants {
            items.extend(variant.public_items.iter().cloned());
            for binding in &variant.public_use_bindings {
                if public_use_binding_is_visible(
                    index,
                    module_id,
                    variant,
                    binding,
                    exported_items,
                    visiting,
                ) {
                    items.insert(binding.name.clone());
                }
            }
            for glob in &variant.public_glob_imports {
                let resolver = PathResolver::new(index, exported_items);
                let resolution = resolver.resolve_path(
                    module_id,
                    variant,
                    &ResolutionScope::from(&variant.imports),
                    &glob.path,
                    glob.absolute_external,
                );
                for (target, scope) in resolution.targets {
                    if scope == TargetScope::InternalModule && target != module_id {
                        items.extend(collect_exported_items(
                            index,
                            &target,
                            exported_items,
                            visiting,
                        ));
                    }
                }
            }
        }
    }
    visiting.remove(module_id);
    exported_items.insert(module_id.to_owned(), items.clone());
    items
}

fn public_use_binding_is_visible(
    index: &CrateIndex<'_>,
    module_id: &str,
    variant: &ModuleVariant,
    binding: &UseBinding,
    exported_items: &mut BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    let Some(name) = binding.path.last() else {
        return false;
    };
    if binding.path.len() == 1 {
        return variant.public_items.contains(name);
    }
    let resolver = PathResolver::new(index, exported_items);
    let parent_path = &binding.path[..binding.path.len() - 1];
    let resolution = resolver.resolve_path(
        module_id,
        variant,
        &ResolutionScope::from(&variant.imports),
        parent_path,
        binding.absolute_external,
    );
    resolution.targets.into_iter().any(|(target, scope)| {
        if scope != TargetScope::InternalModule {
            return true;
        }
        if target == module_id && variant.public_items.contains(name) {
            return true;
        }
        if index.contains_module(&format!("{target}::{name}")) {
            return true;
        }
        collect_exported_items(index, &target, exported_items, visiting).contains(name)
    })
}
