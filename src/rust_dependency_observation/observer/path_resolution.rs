use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use super::{ModuleRecord, ModuleVariant, UseAlias, UseBinding};
use crate::boundary_validation::TargetScope;

pub(super) struct PathResolver<'a> {
    records: &'a BTreeMap<String, ModuleRecord>,
    external_crates: &'a BTreeSet<String>,
    self_crate_aliases: &'a BTreeSet<String>,
    exported_items: &'a BTreeMap<String, BTreeSet<String>>,
    /// Whether the resolved paths are imported. An import binds its last name in every namespace,
    /// while a path in an expression or a type reads only one.
    imports: bool,
    /// Internal glob targets that may bind a path root an alias of unknown namespace also binds.
    ambiguous_root_targets: RefCell<Vec<String>>,
}

pub(super) struct ResolutionScope<'a> {
    pub(super) aliases: &'a BTreeMap<String, Vec<UseAlias>>,
    pub(super) glob_imports: &'a [UseAlias],
}

struct PathResolutionContext<'a> {
    source_module: &'a str,
    source_variant: &'a ModuleVariant,
    aliases: &'a BTreeMap<String, Vec<UseAlias>>,
    glob_imports: &'a [UseAlias],
    all_modules: &'a BTreeSet<String>,
    exported_items: &'a BTreeMap<String, BTreeSet<String>>,
}

impl<'a> PathResolver<'a> {
    pub(super) fn new(
        records: &'a BTreeMap<String, ModuleRecord>,
        external_crates: &'a BTreeSet<String>,
        self_crate_aliases: &'a BTreeSet<String>,
        exported_items: &'a BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        Self {
            records,
            external_crates,
            self_crate_aliases,
            exported_items,
            imports: false,
            ambiguous_root_targets: RefCell::new(Vec::new()),
        }
    }

    pub(super) fn for_imports(self) -> Self {
        Self {
            imports: true,
            ..self
        }
    }

    /// The internal targets that make the last resolved path ambiguous, if any.
    pub(super) fn take_ambiguous_root_targets(&self) -> Vec<String> {
        self.ambiguous_root_targets.take()
    }

    /// Whether every module can name an external crate `name`, which includes the names that the
    /// crate root binds by `extern crate`.
    pub(super) fn names_external_crate(&self, name: &str) -> bool {
        super::super::rust_syntax::known_external_crate(name)
            || self.external_crates.contains(name)
            || self.root_binds_external_crate(name)
    }

    /// Whether an external crate can root `path`: a path of one segment reads the type namespace
    /// only when it is imported.
    fn may_name_external_crate(&self, path: &[String]) -> bool {
        (path.len() > 1 || self.imports) && self.names_external_crate(&path[0])
    }

    fn root_binds_external_crate(&self, name: &str) -> bool {
        self.records.get("crate").is_some_and(|root| {
            root.variants
                .iter()
                .any(|variant| variant.external_crate_aliases.contains(name))
        })
    }

    pub(super) fn may_reference_internal_module(
        &self,
        source_module: &str,
        aliases: &BTreeMap<String, Vec<UseAlias>>,
        glob_imports: &[UseAlias],
        path: &[String],
        all_modules: &BTreeSet<String>,
        alias_depth: usize,
    ) -> bool {
        let Some(first) = path.first() else {
            return false;
        };
        if matches!(first.as_str(), "crate" | "self" | "super") {
            return true;
        }
        if alias_depth <= self.records.len()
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
                        all_modules,
                        alias_depth + 1,
                    )
            });
        }
        if !glob_imports.is_empty() {
            return true;
        }
        let local = format!("{source_module}::{first}");
        let crate_level = format!("crate::{first}");
        all_modules.iter().any(|module| {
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
        all_modules: &BTreeSet<String>,
    ) -> Vec<String> {
        let mut candidates = BTreeSet::new();
        for end in (1..path.len()).rev() {
            for (target, scope) in self.resolve_path(
                source_id,
                source_variant,
                resolution_scope,
                &path[..end],
                leading_colon,
                all_modules,
            ) {
                if scope == TargetScope::InternalModule && target != source_id {
                    candidates.insert(target);
                }
            }
            if !candidates.is_empty() {
                break;
            }
        }
        if candidates.is_empty() {
            for glob in resolution_scope.glob_imports {
                for (target, target_scope) in self.resolve_path(
                    source_id,
                    source_variant,
                    &ResolutionScope {
                        aliases: resolution_scope.aliases,
                        glob_imports: &[],
                    },
                    &glob.path,
                    glob.absolute_external,
                    all_modules,
                ) {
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
        all_modules: &BTreeSet<String>,
    ) -> Vec<(String, TargetScope)> {
        let context = PathResolutionContext {
            source_module,
            source_variant,
            aliases: scope.aliases,
            glob_imports: scope.glob_imports,
            all_modules,
            exported_items: self.exported_items,
        };
        self.resolve_path_with_exports(&context, path, absolute_external)
    }

    fn resolve_path_with_exports(
        &self,
        context: &PathResolutionContext<'_>,
        path: &[String],
        absolute_external: bool,
    ) -> Vec<(String, TargetScope)> {
        resolve_path_inner(self, context, path, absolute_external, 0)
    }
}

fn resolve_path_inner(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    path: &[String],
    absolute_external: bool,
    alias_depth: usize,
) -> Vec<(String, TargetScope)> {
    let mut resolved = resolve_bound_path(resolver, context, path, absolute_external, alias_depth);
    // A cfg branch where this module does not bind the name reaches the crate behind it, unless an
    // alias of an inner scope hides both.
    if let Some(first) = path.first()
        && !absolute_external
        && context.source_variant.conditional_names.contains(first)
        && context.aliases.get(first) == context.source_variant.use_aliases.get(first)
        && resolver.may_name_external_crate(path)
    {
        let external = (first.clone(), TargetScope::ExternalCrate);
        if !resolved.contains(&external) {
            resolved.push(external);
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
) -> Vec<(String, TargetScope)> {
    if path.is_empty() {
        return Vec::new();
    }
    let names_self_crate = resolver.self_crate_aliases.contains(&path[0]);
    if absolute_external && !names_self_crate {
        let first = &path[0];
        return if resolver.names_external_crate(first) {
            vec![(first.clone(), TargetScope::ExternalCrate)]
        } else {
            Vec::new()
        };
    }
    if alias_depth > resolver.records.len() {
        return Vec::new();
    }
    if names_self_crate || context.source_variant.self_crate_aliases.contains(&path[0]) {
        let mut crate_path = vec!["crate".to_owned()];
        crate_path.extend_from_slice(&path[1..]);
        let mut resolved =
            resolve_path_inner(resolver, context, &crate_path, false, alias_depth + 1);
        // Another cfg branch may bind the name to an external crate.
        if names_self_crate && resolver.root_binds_external_crate(&path[0])
            || !absolute_external
                && context
                    .source_variant
                    .external_crate_aliases
                    .contains(&path[0])
        {
            resolved.push((path[0].clone(), TargetScope::ExternalCrate));
        }
        return resolved;
    }
    let may_name_extern_crate = path.len() > 1 || resolver.imports;
    if let Some(candidates) = context.aliases.get(&path[0]) {
        // A path of two or more segments resolves its root in the type namespace, where a glob
        // import can still provide the name when the alias binds only a value.
        let glob_may_bind_root = path.len() > 1 && !context.glob_imports.is_empty();
        let mut resolved = Vec::new();
        // Another cfg branch of this module may bind the name by `extern crate`, unless the alias
        // comes from an inner scope and hides both.
        if may_name_extern_crate
            && context
                .source_variant
                .external_crate_aliases
                .contains(&path[0])
            && context.source_variant.use_aliases.get(&path[0]) == Some(candidates)
        {
            resolved.push((path[0].clone(), TargetScope::ExternalCrate));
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
            resolved.extend(resolve_path_inner(
                resolver,
                context,
                &expanded,
                alias.absolute_external,
                alias_depth + 1,
            ));
        }
        if !glob_may_bind_root || type_bound {
            return resolved;
        }
        if unknown_namespace {
            // Only an internal glob proves the name exists; an external glob resolves any name.
            if let Some(glob_resolved) = resolve_glob_path(resolver, context, path, alias_depth) {
                let ambiguous = glob_resolved
                    .into_iter()
                    .filter(|target| {
                        target.1 == TargetScope::InternalModule && !resolved.contains(target)
                    })
                    .map(|(target, _)| target);
                resolver
                    .ambiguous_root_targets
                    .borrow_mut()
                    .extend(ambiguous);
            }
            return resolved;
        }
    }
    let (base, remainder) = match path[0].as_str() {
        "crate" => ("crate".to_owned(), &path[1..]),
        "self" => (context.source_module.to_owned(), &path[1..]),
        "super" => {
            let mut current = context.source_module.split("::").collect::<Vec<_>>();
            let super_count = path
                .iter()
                .take_while(|segment| segment.as_str() == "super")
                .count();
            if current.len() <= super_count {
                return Vec::new();
            }
            current.truncate(current.len() - super_count);
            (current.join("::"), &path[super_count..])
        }
        first => {
            let is_external_crate = resolver.may_name_external_crate(path);
            let is_module =
                |parent: &str| context.all_modules.contains(&format!("{parent}::{first}"));
            if is_module(context.source_module) {
                (context.source_module.to_owned(), path)
            } else if may_name_extern_crate
                && context
                    .source_variant
                    .external_crate_aliases
                    .contains(first)
            {
                return vec![(first.to_owned(), TargetScope::ExternalCrate)];
            } else if first == "Self"
                || if path.len() > 1 {
                    &context.source_variant.declared_type_items
                } else {
                    &context.source_variant.declared_items
                }
                .contains(first)
            {
                return vec![(
                    context.source_module.to_owned(),
                    TargetScope::InternalModule,
                )];
            } else if !is_external_crate && is_module("crate") {
                ("crate".to_owned(), path)
            } else {
                let mut resolved =
                    resolve_glob_path(resolver, context, path, alias_depth).unwrap_or_default();
                // An external glob resolves any name, so it does not prove that it hides a crate.
                if is_external_crate {
                    resolved.retain(|(_, scope)| *scope == TargetScope::InternalModule);
                    if resolved.is_empty() {
                        resolved.push((first.to_owned(), TargetScope::ExternalCrate));
                    }
                }
                return resolved;
            }
        }
    };
    let mut candidate = base;
    if context.all_modules.contains(&candidate) {
        // Targets of the cfg branches that bind a module's name by `extern crate` instead.
        let mut resolved = Vec::new();
        for (index, segment) in remainder.iter().enumerate() {
            let next = format!("{candidate}::{segment}");
            let extern_crate_targets = resolve_extern_crate_item(
                resolver,
                context,
                &candidate,
                &remainder[index..],
                alias_depth,
            );
            if context.all_modules.contains(&next) {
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
                let declared_item = resolver.records.get(&candidate).is_some_and(|record| {
                    record.variants.iter().any(|variant| {
                        if roots_more_segments {
                            // A use binding's namespace is unknown, so it may still root the path.
                            variant.declared_type_items.contains(segment)
                                || variant.use_aliases.contains_key(segment)
                        } else {
                            variant.declared_items.contains(segment)
                        }
                    })
                }) || context
                    .exported_items
                    .get(&candidate)
                    .is_some_and(|items| items.contains(segment));
                if declared_item || alias_depth > 0 {
                    resolved.push((candidate, TargetScope::InternalModule));
                }
                return resolved;
            }
        }
        resolved.push((candidate, TargetScope::InternalModule));
        return resolved;
    }
    let external = candidate
        .split("::")
        .next()
        .unwrap_or(&candidate)
        .to_owned();
    vec![(external, TargetScope::ExternalCrate)]
}

/// Resolves a path that continues from `module` through a name bound there by `extern crate`.
fn resolve_extern_crate_item(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    module: &str,
    path: &[String],
    alias_depth: usize,
) -> Option<Vec<(String, TargetScope)>> {
    let (name, rest) = path.split_first()?;
    let variants = &resolver.records.get(module)?.variants;
    // A path that ends here may name a value declared under the same name instead.
    if rest.is_empty()
        && !resolver.imports
        && variants
            .iter()
            .any(|variant| variant.declared_value_items.contains(name))
    {
        return None;
    }
    let mut resolved = Vec::new();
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
        resolved.push((name.clone(), TargetScope::ExternalCrate));
        names_crate = true;
    }
    if !names_crate {
        return None;
    }
    // Another cfg branch may bind the name with `use` or a type declaration, which is observed as
    // this module's item, as is a value imported under the same name. A child module is observed
    // as itself.
    let names_child_module = context.all_modules.contains(&format!("{module}::{name}"));
    let may_name_internal_item = variants.iter().any(|variant| {
        variant.use_aliases.contains_key(name)
            || !names_child_module && variant.declared_type_items.contains(name)
            || rest.is_empty() && variant.declared_value_items.contains(name)
    });
    // The crate root adds the name to the extern prelude, so only another module is depended on.
    if module != "crate" || may_name_internal_item {
        resolved.push((module.to_owned(), TargetScope::InternalModule));
    }
    Some(resolved)
}

#[derive(Clone, Copy, PartialEq)]
enum AliasNamespace {
    Type,
    Value,
    Unknown,
}

/// Rewrites a `crate`, `self` or `super` rooted path of `module` so that it reads the same from
/// any module.
fn crate_rooted(module: &str, alias: &UseAlias) -> Option<UseAlias> {
    let mut base = module.split("::").map(str::to_owned).collect::<Vec<_>>();
    let skipped = match alias.path.first()?.as_str() {
        _ if alias.absolute_external => return None,
        "crate" => {
            base.clear();
            0
        }
        "self" => 1,
        "super" => {
            let supers = alias
                .path
                .iter()
                .take_while(|part| *part == "super")
                .count();
            if base.len() <= supers {
                return None;
            }
            base.truncate(base.len() - supers);
            supers
        }
        _ => return None,
    };
    base.extend_from_slice(&alias.path[skipped..]);
    Some(UseAlias {
        path: base,
        absolute_external: false,
    })
}

/// Rewrites a path that starts at a module visible to the importing one, which `use` also allows.
fn local_module_rooted(context: &PathResolutionContext<'_>, alias: &UseAlias) -> Option<UseAlias> {
    let first = alias.path.first()?;
    if alias.absolute_external || context.aliases.contains_key(first) {
        return None;
    }
    let base = [
        format!("{}::{first}", context.source_module),
        format!("crate::{first}"),
    ]
    .into_iter()
    .find(|candidate| context.all_modules.contains(candidate))?;
    let mut path = base.split("::").map(str::to_owned).collect::<Vec<_>>();
    path.extend_from_slice(&alias.path[1..]);
    Some(UseAlias {
        path,
        absolute_external: false,
    })
}

/// Rewrites a path of `module` that starts at one of its child modules.
fn child_module_rooted(
    context: &PathResolutionContext<'_>,
    module: &str,
    alias: &UseAlias,
) -> Option<UseAlias> {
    let first = alias.path.first()?;
    if alias.absolute_external || !context.all_modules.contains(&format!("{module}::{first}")) {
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
        || !(resolver.self_crate_aliases.contains(first)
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
    context: &PathResolutionContext<'_>,
    path: &[String],
    alias_depth: usize,
) -> Option<Vec<String>> {
    let (root, segments) = path.split_first()?;
    if root != "crate" || alias_depth > resolver.records.len() {
        return None;
    }
    let mut module = root.clone();
    for segment in segments {
        let child = format!("{module}::{segment}");
        let variants = &resolver.records.get(&module)?.variants;
        let reexports = variants
            .iter()
            .filter_map(|variant| variant.use_aliases.get(segment))
            .flatten()
            .collect::<Vec<_>>();
        if context.all_modules.contains(&child) {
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
                .or_else(|| child_module_rooted(context, &module, reexport))?;
            let found =
                canonical_module_path(resolver, context, &rooted.path, alias_depth + 1)?.join("::");
            // cfg variants may re-export different modules under one name.
            if *target.get_or_insert_with(|| found.clone()) != found {
                return None;
            }
        }
        module = target?;
    }
    context
        .all_modules
        .contains(&module)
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
    if alias_depth > resolver.records.len() {
        return AliasNamespace::Unknown;
    }
    // A path starting at another alias is judged through that alias's targets.
    if !alias.absolute_external
        && alias.path.len() > 1
        // A self crate alias takes precedence over a use alias, as in path resolution.
        && !resolver.self_crate_aliases.contains(&alias.path[0])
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
        .or_else(|| local_module_rooted(context, alias));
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
        let Some(path) = canonical_module_path(resolver, context, parent, alias_depth) else {
            return AliasNamespace::Unknown;
        };
        canonical = path;
        &canonical[..]
    } else {
        parent
    };
    let parents = resolve_path_inner(resolver, context, parent, false, alias_depth + 1);
    let mut namespace = AliasNamespace::Unknown;
    for (module, scope) in parents {
        if scope != TargetScope::InternalModule {
            return AliasNamespace::Unknown;
        }
        let Some(record) = resolver.records.get(&module) else {
            return AliasNamespace::Unknown;
        };
        if context.all_modules.contains(&format!("{module}::{name}"))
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
            resolve_glob_path(
                resolver,
                context,
                &[name.clone(), String::new()],
                alias_depth + 1,
            )
            .is_some()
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
            .filter_map(|variant| variant.use_aliases.get(name))
            .flatten()
            .collect::<Vec<_>>();
        // Declared names include `use` bindings, which are judged by their targets below.
        let mut found = record
            .variants
            .iter()
            .any(|variant| {
                variant.declared_items.contains(name) && !variant.use_aliases.contains_key(name)
            })
            .then_some(AliasNamespace::Value);
        for reexport in reexports {
            let Some(rooted) = crate_rooted(&module, reexport)
                .or_else(|| child_module_rooted(context, &module, reexport))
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

fn resolve_glob_path(
    resolver: &PathResolver<'_>,
    context: &PathResolutionContext<'_>,
    path: &[String],
    alias_depth: usize,
) -> Option<Vec<(String, TargetScope)>> {
    if alias_depth >= resolver.records.len() {
        return None;
    }
    let mut resolved = Vec::new();
    let direct_context = PathResolutionContext {
        source_module: context.source_module,
        source_variant: context.source_variant,
        aliases: context.aliases,
        glob_imports: &[],
        all_modules: context.all_modules,
        exported_items: context.exported_items,
    };
    for glob in context.glob_imports {
        let mut expanded = glob.path.clone();
        expanded.extend_from_slice(path);
        resolved.extend(resolve_path_inner(
            resolver,
            &direct_context,
            &expanded,
            glob.absolute_external,
            0,
        ));
    }
    resolved.sort_by(|left, right| {
        left.0.cmp(&right.0).then_with(|| {
            let rank = |scope| match scope {
                TargetScope::InternalModule => 0,
                TargetScope::ExternalCrate => 1,
            };
            rank(left.1).cmp(&rank(right.1))
        })
    });
    resolved.dedup();
    (!resolved.is_empty()).then_some(resolved)
}

pub(super) fn build_export_index(
    records: &BTreeMap<String, ModuleRecord>,
    external_crates: &BTreeSet<String>,
    self_crate_aliases: &BTreeSet<String>,
    all_modules: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut exported_items = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for module_id in all_modules {
        collect_exported_items(
            records,
            external_crates,
            self_crate_aliases,
            module_id,
            all_modules,
            &mut exported_items,
            &mut visiting,
        );
    }
    exported_items
}

fn collect_exported_items(
    records: &BTreeMap<String, ModuleRecord>,
    external_crates: &BTreeSet<String>,
    self_crate_aliases: &BTreeSet<String>,
    module_id: &str,
    all_modules: &BTreeSet<String>,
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
    if let Some(record) = records.get(module_id) {
        for variant in &record.variants {
            items.extend(variant.public_items.iter().cloned());
            for binding in &variant.public_use_bindings {
                if public_use_binding_is_visible(
                    records,
                    external_crates,
                    self_crate_aliases,
                    module_id,
                    variant,
                    binding,
                    all_modules,
                    exported_items,
                    visiting,
                ) {
                    items.insert(binding.name.clone());
                }
            }
            let glob_imports = variant.public_glob_imports.clone();
            for glob in glob_imports {
                let resolver =
                    PathResolver::new(records, external_crates, self_crate_aliases, exported_items);
                let context = PathResolutionContext {
                    source_module: module_id,
                    source_variant: variant,
                    aliases: &variant.use_aliases,
                    glob_imports: &variant.glob_imports,
                    all_modules,
                    exported_items,
                };
                let targets = resolver.resolve_path_with_exports(
                    &context,
                    &glob.path,
                    glob.absolute_external,
                );
                for (target, scope) in targets {
                    if scope == TargetScope::InternalModule && target != module_id {
                        items.extend(collect_exported_items(
                            records,
                            external_crates,
                            self_crate_aliases,
                            &target,
                            all_modules,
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

#[allow(clippy::too_many_arguments)]
fn public_use_binding_is_visible(
    records: &BTreeMap<String, ModuleRecord>,
    external_crates: &BTreeSet<String>,
    self_crate_aliases: &BTreeSet<String>,
    module_id: &str,
    variant: &ModuleVariant,
    binding: &UseBinding,
    all_modules: &BTreeSet<String>,
    exported_items: &mut BTreeMap<String, BTreeSet<String>>,
    visiting: &mut BTreeSet<String>,
) -> bool {
    let Some(name) = binding.path.last() else {
        return false;
    };
    if binding.path.len() == 1 {
        return variant.public_items.contains(name);
    }
    let resolver = PathResolver::new(records, external_crates, self_crate_aliases, exported_items);
    let context = PathResolutionContext {
        source_module: module_id,
        source_variant: variant,
        aliases: &variant.use_aliases,
        glob_imports: &variant.glob_imports,
        all_modules,
        exported_items,
    };
    let parent_path = &binding.path[..binding.path.len() - 1];
    let targets =
        resolver.resolve_path_with_exports(&context, parent_path, binding.absolute_external);
    targets.into_iter().any(|(target, scope)| {
        if scope != TargetScope::InternalModule {
            return true;
        }
        if target == module_id && variant.public_items.contains(name) {
            return true;
        }
        if all_modules.contains(&format!("{target}::{name}")) {
            return true;
        }
        collect_exported_items(
            records,
            external_crates,
            self_crate_aliases,
            &target,
            all_modules,
            exported_items,
            visiting,
        )
        .contains(name)
    })
}
