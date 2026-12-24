use std::collections::BTreeSet;

use proc_macro2::LineColumn;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Item, ItemUse};

use super::super::{
    cfg_context::CfgDecision,
    rust_syntax::{
        ObservedPath, PathVisitor, declared_macro_bindings, is_crate_visible, known_language_name,
        known_prelude_name, local_macro_safety_bindings, path_to_string, syn_path_segments,
        use_leaves,
    },
};
use super::{
    ModuleVariant, Observer,
    crate_index::CrateIndex,
    path_resolution::{PathResolver, Resolution, ResolutionScope},
};
use crate::boundary_validation::{
    AnalysisIssue, AnalysisProfile, Dependency, DependencyKind, SourceEvidence, TargetScope,
};

impl Observer {
    pub(super) fn collect_dependencies(
        &self,
        record_id: &str,
        selected: &BTreeSet<String>,
        index: &CrateIndex<'_>,
        analysis_profile: AnalysisProfile,
    ) -> (Vec<Dependency>, Vec<AnalysisIssue>) {
        let mut dependencies = Vec::new();
        let mut issues = Vec::new();
        let Some(record) = self.records.get(record_id) else {
            return (dependencies, issues);
        };
        for variant in &record.variants {
            let mut collector = DependencyCollector {
                observer: self,
                index,
                selected,
                analysis_profile,
                source_id: &record.id,
                variant,
                dependencies: Vec::new(),
                issues: Vec::new(),
            };
            collector.collect();
            dependencies.append(&mut collector.dependencies);
            issues.append(&mut collector.issues);
        }
        (dependencies, issues)
    }

    fn observe_variant<'a>(
        &'a self,
        variant: &'a ModuleVariant,
        index: &'a CrateIndex<'_>,
        analysis_profile: AnalysisProfile,
    ) -> PathVisitor<'a> {
        let macro_bindings = declared_macro_bindings(&variant.ast, &self.cfg_context);
        let (safe_local_macro_bindings, observing_local_macro_bindings) =
            local_macro_safety_bindings(
                &variant.ast,
                &self.cfg_context,
                &variant.declared_items,
                variant.no_implicit_prelude,
            );
        let mut visitor = PathVisitor {
            cfg_context: &self.cfg_context,
            crate_names: &index.crate_names,
            declared_items: &variant.declared_items,
            crate_macro_rules_names: &self.crate_macro_rules_names,
            observe_attribute_paths: analysis_profile == AnalysisProfile::Compilation,
            paths: Vec::new(),
            scoped_uses: Vec::new(),
            local_bindings: BTreeSet::new(),
            local_item_bindings: BTreeSet::new(),
            local_type_bindings: BTreeSet::new(),
            aliases: variant.use_aliases.clone(),
            glob_imports: variant.glob_imports.clone(),
            macro_bindings,
            local_macro_bindings: variant.local_macro_bindings.clone(),
            safe_local_macro_bindings,
            observing_local_macro_bindings,
            inactive_expr_cfg: false,
            in_expr: false,
            in_item_macro: false,
            cfg_guarded_macro: false,
            no_implicit_prelude: variant.no_implicit_prelude,
            macro_spans: Vec::new(),
            cfg_spans: Vec::new(),
            strict_path_spans: Vec::new(),
        };
        visitor.visit_file(&variant.ast);
        visitor
    }
}

/// Collects what one variant of a module depends on.
struct DependencyCollector<'a> {
    observer: &'a Observer,
    index: &'a CrateIndex<'a>,
    selected: &'a BTreeSet<String>,
    analysis_profile: AnalysisProfile,
    source_id: &'a str,
    variant: &'a ModuleVariant,
    dependencies: Vec<Dependency>,
    issues: Vec<AnalysisIssue>,
}

/// One reference to resolve, with what its dependencies and issues report about it.
struct ReferenceSite<'a> {
    path: &'a [String],
    reported_path: &'a [String],
    absolute_external: bool,
    scope: &'a ResolutionScope<'a>,
    kind: DependencyKind,
    evidence: SourceEvidence,
}

impl DependencyCollector<'_> {
    fn collect(&mut self) {
        let variant = self.variant;
        let top_level_scope = ResolutionScope {
            aliases: &variant.use_aliases,
            glob_imports: &variant.glob_imports,
        };
        for item in &variant.ast.items {
            if let Item::Use(use_item) = item
                && self
                    .observer
                    .cfg_context
                    .evaluate_attributes(&use_item.attrs)
                    != CfgDecision::Inactive
            {
                self.collect_use(use_item, &top_level_scope);
            }
        }
        let PathVisitor {
            paths,
            scoped_uses,
            strict_path_spans,
            macro_spans,
            cfg_spans,
            ..
        } = self
            .observer
            .observe_variant(variant, self.index, self.analysis_profile);
        for scoped_use in &scoped_uses {
            self.collect_use(
                &scoped_use.item,
                &ResolutionScope {
                    aliases: &scoped_use.aliases,
                    glob_imports: &scoped_use.glob_imports,
                },
            );
        }
        if self.analysis_profile == AnalysisProfile::Compilation {
            self.push_visitor_issues(macro_spans, cfg_spans);
        }
        for observed_path in &paths {
            self.collect_observed_path(observed_path, &strict_path_spans);
        }
    }

    fn push_visitor_issues(&mut self, macro_spans: Vec<LineColumn>, cfg_spans: Vec<LineColumn>) {
        for macro_span in macro_spans {
            self.issues
                .push(AnalysisIssue::unresolved_dependency_candidate(
                    "analysis.unsupported-macro-expansion",
                    "macro expansion is outside the MVP observer boundary",
                    format!("{}:{}", self.source_id, macro_span.line),
                    self.source_id.to_owned(),
                    self.evidence(macro_span),
                    Vec::new(),
                    DependencyKind::ALL.to_vec(),
                ));
        }
        for cfg_span in cfg_spans {
            self.issues.push(AnalysisIssue::analysis_context_unresolved(
                "analysis.unsupported-analysis-context",
                "cfg and feature conditions are not evaluated by the MVP observer",
                format!("{}:{}", self.source_id, cfg_span.line),
                Some(self.source_id.to_owned()),
                Some(self.evidence(cfg_span)),
                DependencyKind::ALL.to_vec(),
            ));
        }
    }

    fn collect_use(&mut self, use_item: &ItemUse, scope: &ResolutionScope<'_>) {
        let kind = if is_crate_visible(&use_item.vis) {
            DependencyKind::ReExport
        } else {
            DependencyKind::Import
        };
        let resolver = PathResolver::new(self.index, &self.observer.exported_items).for_imports();
        for leaf in use_leaves(&use_item.tree) {
            let path = leaf.resolution_path();
            if path.len() == 1 && self.variant.local_macro_bindings.contains(&path[0]) {
                continue;
            }
            let site = ReferenceSite {
                path: &path,
                reported_path: &leaf.reported_path(),
                absolute_external: use_item.leading_colon.is_some(),
                scope,
                kind,
                evidence: self.evidence(use_item.span().start()),
            };
            let Some(mut targets) = self.resolve(&resolver, &site) else {
                continue;
            };
            if targets.is_empty()
                && let Some(first) = path
                    .first()
                    .filter(|first| self.index.crate_names.contains(first))
            {
                targets.push((first.clone(), TargetScope::ExternalCrate));
            }
            if targets.is_empty() {
                self.push_unresolved(&resolver, &site, "use path");
            } else {
                self.push_dependencies(&site, targets);
            }
        }
    }

    fn collect_observed_path(
        &mut self,
        observed_path: &ObservedPath,
        strict_path_spans: &[LineColumn],
    ) {
        let compilation = self.analysis_profile == AnalysisProfile::Compilation;
        let is_attribute_path = observed_path.requires_complete_resolution;
        let path = &observed_path.path;
        let segments = syn_path_segments(path);
        let Some(first) = segments.first() else {
            return;
        };
        let scope = ResolutionScope {
            aliases: &observed_path.aliases,
            glob_imports: &observed_path.glob_imports,
        };
        let site = ReferenceSite {
            path: &segments,
            reported_path: &segments,
            absolute_external: path.leading_colon.is_some(),
            scope: &scope,
            kind: DependencyKind::PathReference,
            evidence: self.evidence(observed_path.evidence_span),
        };
        if observed_path.local_bindings.contains(first) {
            if is_attribute_path && compilation {
                self.push_unsupported_name(
                    &site,
                    format!(
                        "unable to resolve attribute path {} because its root is shadowed",
                        path_to_string(&segments)
                    ),
                    Vec::new(),
                );
            }
            return;
        }
        let resolver = PathResolver::new(self.index, &self.observer.exported_items);
        let Some(targets) = self.resolve(&resolver, &site) else {
            return;
        };
        let names_language_or_prelude = known_language_name(first)
            || (!self.variant.no_implicit_prelude && known_prelude_name(first));
        if targets.is_empty() {
            let may_reference_internal = resolver.may_reference_internal_module(
                self.source_id,
                scope.aliases,
                scope.glob_imports,
                &segments,
                0,
            );
            if names_language_or_prelude && (!is_attribute_path || !may_reference_internal) {
                return;
            }
            let requires_resolution = compilation
                && (is_attribute_path
                    || segments.len() > 1
                    || strict_path_spans.contains(&path.span().start()));
            if starts_relative_path(first) || requires_resolution || may_reference_internal {
                self.push_unresolved(&resolver, &site, "path");
            }
            return;
        }
        if is_attribute_path && compilation {
            // A same-module item is ambiguous only when it hides a prelude, language, or crate name.
            let declared_item_shadow = segments.len() > 1
                && !site.absolute_external
                && !starts_relative_path(first)
                && !scope.aliases.contains_key(first)
                && self.variant.declared_items.contains(first)
                && (names_language_or_prelude || self.index.crate_names.contains(first))
                && targets.iter().all(|(target, scope)| {
                    *scope == TargetScope::InternalModule && target == self.source_id
                });
            if declared_item_shadow || targets.iter().any(|target| *target != targets[0]) {
                let candidates = self.other_modules(&targets);
                self.push_unsupported_name(
                    &site,
                    format!(
                        "unable to prove a unique resolution for attribute path {}",
                        path_to_string(&segments)
                    ),
                    candidates,
                );
                return;
            }
        }
        self.push_dependencies(&site, targets);
    }

    /// The targets of `site`, unless an alias of unknown namespace and an internal glob may both
    /// bind its root: that is reported with every internal candidate, while source-union observes
    /// all of them.
    fn resolve(
        &mut self,
        resolver: &PathResolver<'_>,
        site: &ReferenceSite<'_>,
    ) -> Option<Vec<(String, TargetScope)>> {
        let Resolution {
            mut targets,
            ambiguous_root_targets,
        } = resolver.resolve_path(
            self.source_id,
            self.variant,
            site.scope,
            site.path,
            site.absolute_external,
        );
        if ambiguous_root_targets.is_empty() {
            return Some(targets);
        }
        targets.extend(
            ambiguous_root_targets
                .into_iter()
                .map(|target| (target, TargetScope::InternalModule)),
        );
        if self.analysis_profile != AnalysisProfile::Compilation {
            return Some(targets);
        }
        let candidates = self.other_modules(&targets);
        self.push_unsupported_name(
            site,
            format!(
                "unable to prove a unique resolution for path {}",
                path_to_string(site.reported_path)
            ),
            candidates,
        );
        None
    }

    /// The modules among `targets` other than the source itself.
    fn other_modules(&self, targets: &[(String, TargetScope)]) -> Vec<String> {
        targets
            .iter()
            .filter(|(target, scope)| {
                *scope == TargetScope::InternalModule && target != self.source_id
            })
            .map(|(target, _)| target.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn push_dependencies(&mut self, site: &ReferenceSite<'_>, targets: Vec<(String, TargetScope)>) {
        for (target, target_scope) in targets {
            if target_scope == TargetScope::InternalModule
                && (target == self.source_id || !self.selected.contains(&target))
            {
                continue;
            }
            self.dependencies.push(Dependency {
                candidate_id: candidate_id(self.source_id, &target, site.kind, &site.evidence),
                source: self.source_id.to_owned(),
                target,
                kind: site.kind,
                target_scope,
                evidence: site.evidence.clone(),
            });
        }
    }

    fn push_unresolved(
        &mut self,
        resolver: &PathResolver<'_>,
        site: &ReferenceSite<'_>,
        description: &str,
    ) {
        let reason = format!(
            "unable to resolve {description} {}",
            path_to_string(site.reported_path)
        );
        let first = site.path.first();
        if first.is_some_and(|first| self.observer.context_dependent_crates.contains(first)) {
            self.issues.push(AnalysisIssue::analysis_context_unresolved(
                "analysis.unsupported-analysis-context",
                reason,
                self.source_id,
                Some(self.source_id.to_owned()),
                Some(site.evidence.clone()),
                vec![site.kind],
            ));
            return;
        }
        let code = if first.is_some_and(|first| starts_relative_path(first)) {
            "analysis.unresolved-reference"
        } else {
            "analysis.unsupported-name-resolution"
        };
        let candidates = resolver.candidate_targets_for_path(
            self.source_id,
            self.variant,
            site.scope,
            site.path,
            site.absolute_external,
        );
        self.push_unresolved_candidate(code, site, reason, candidates);
    }

    fn push_unsupported_name(
        &mut self,
        site: &ReferenceSite<'_>,
        reason: String,
        candidates: Vec<String>,
    ) {
        self.push_unresolved_candidate(
            "analysis.unsupported-name-resolution",
            site,
            reason,
            candidates,
        );
    }

    fn push_unresolved_candidate(
        &mut self,
        code: &str,
        site: &ReferenceSite<'_>,
        reason: String,
        candidates: Vec<String>,
    ) {
        self.issues
            .push(AnalysisIssue::unresolved_dependency_candidate(
                code,
                reason,
                self.source_id,
                self.source_id.to_owned(),
                site.evidence.clone(),
                candidates,
                vec![site.kind],
            ));
    }

    fn evidence(&self, start: LineColumn) -> SourceEvidence {
        self.observer.evidence(&self.variant.path, start)
    }
}

/// Whether `first` starts a path that can only name something of this crate.
fn starts_relative_path(first: &str) -> bool {
    matches!(first, "crate" | "self" | "super")
}

fn candidate_id(
    source: &str,
    target: &str,
    kind: DependencyKind,
    evidence: &SourceEvidence,
) -> String {
    format!(
        "dep:{source}:{target}:{}:{}:{}:{}",
        kind.as_str(),
        evidence.path,
        evidence.line,
        evidence.column
    )
}
