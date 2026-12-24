use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::super::{cargo_features::ActiveFeatures, cargo_project, cfg_context::CfgContext};
use super::{
    Observer, RustDependencyObserver, crate_index::CrateIndex, macro_expansion, path_resolution,
};
use crate::boundary_validation::{
    AnalysisContext, AnalysisIssue, AnalysisProfile, CruiserError, Dependency, DependencyObserver,
    LogicalModule, ObservedDependencyGraph, Result,
};

impl DependencyObserver for RustDependencyObserver {
    fn observe(
        &self,
        project_root: &Path,
        context: AnalysisContext,
    ) -> Result<(ObservedDependencyGraph, Vec<AnalysisIssue>)> {
        observe(project_root, context)
    }
}

fn observe(
    project_root: &Path,
    mut context: AnalysisContext,
) -> Result<(ObservedDependencyGraph, Vec<AnalysisIssue>)> {
    let project_root = &project_root
        .canonicalize()
        .map_err(|error| CruiserError::io("Cargo project root", error))?;
    context.features.sort();
    context.features.dedup();
    context.cfg.sort();
    context.cfg.dedup();
    let (package_root, manifest) = cargo_project::selected_manifest(project_root, &context)?;
    cargo_project::validate_selected_package(&manifest, &context)?;
    let mut cfg_context = CfgContext::resolve(project_root, &context);
    let active_features = ActiveFeatures::resolve(&manifest, &context, &cfg_context)?;
    cfg_context.enable_features(active_features.names());
    let (entry, target_issues) =
        cargo_project::target_entry(&package_root, &manifest, &context, &active_features)?;
    let (mut external_crates, context_dependent_crates) = cargo_project::declared_external_crates(
        &manifest,
        &context,
        &cfg_context,
        &active_features,
    )?;
    let target_kind = context
        .compilation_target
        .split_once(':')
        .map_or(context.compilation_target.as_str(), |(kind, _)| kind);
    if target_kind != "lib"
        && let Some(library) =
            cargo_project::linked_library_name(&package_root, &manifest, &context.package)?
    {
        // A binary/example/test target in the same package links the package
        // library under its crate name. The selected target remains the
        // observation boundary, so treat that library crate as external to
        // this graph rather than inventing a second source root.
        external_crates.insert(library);
    }
    let mut observer = Observer {
        project_root: project_root.to_path_buf(),
        cfg_context,
        context_dependent_crates,
        crate_macro_rules_names: BTreeSet::new(),
        records: BTreeMap::new(),
        exported_items: BTreeMap::new(),
        declarations: Vec::new(),
        issues: target_issues,
    };
    observer.discover_module("crate", &entry)?;
    if context.analysis_profile == AnalysisProfile::Compilation {
        macro_expansion::expand_supported_item_macros(
            &mut observer.records,
            &observer.cfg_context,
            &external_crates,
        );
    }
    observer.crate_macro_rules_names = observer
        .records
        .values()
        .flat_map(|record| record.variants.iter())
        .flat_map(|variant| variant.local_macro_bindings.iter().cloned())
        .collect();
    macro_expansion::register_thread_local_names(
        &mut observer.records,
        &observer.cfg_context,
        &observer.crate_macro_rules_names,
    );

    let all_module_ids: BTreeSet<String> = observer.records.keys().cloned().collect();
    let index = CrateIndex::new(&observer.records, external_crates);
    observer.exported_items = path_resolution::build_export_index(&index);
    let excluded_scopes: Vec<String> = all_module_ids
        .iter()
        .filter(|id| context.excludes(id))
        .cloned()
        .collect();
    let selected: BTreeSet<String> = all_module_ids
        .iter()
        .filter(|id| context.selects(id))
        .cloned()
        .collect();

    let mut dependencies = Vec::new();
    let record_ids: Vec<String> = observer.records.keys().cloned().collect();
    for record_id in record_ids {
        if !selected.contains(&record_id) {
            continue;
        }
        let (record_dependencies, record_issues) =
            observer.collect_dependencies(&record_id, &selected, &index, context.analysis_profile);
        dependencies.extend(record_dependencies);
        observer.issues.extend(record_issues);
    }
    dependencies.sort_by(Dependency::canonical_cmp);
    dependencies.dedup_by(|left, right| left.canonical_cmp(right).is_eq());

    let modules = selected
        .iter()
        .map(|id| {
            let mut source_paths = observer
                .records
                .get(id)
                .into_iter()
                .flat_map(|record| record.variants.iter())
                .map(|variant| observer.relative_path(&variant.path))
                .collect::<Vec<_>>();
            source_paths.sort();
            source_paths.dedup();
            LogicalModule {
                id: id.clone(),
                source_paths,
            }
        })
        .collect();
    observer.declarations.sort_by(|left, right| {
        (left.parent.as_str(), left.child.as_str())
            .cmp(&(right.parent.as_str(), right.child.as_str()))
    });
    observer
        .declarations
        .dedup_by(|left, right| left.declaration_id == right.declaration_id);
    observer.issues.sort_by(AnalysisIssue::canonical_cmp);
    observer.issues.dedup();

    let graph = ObservedDependencyGraph {
        analysis_context: context,
        effective_features: active_features.names().iter().cloned().collect(),
        modules,
        module_declarations: observer.declarations,
        dependencies,
        excluded_scopes,
        observed_module_ids: all_module_ids,
    };
    Ok((graph, observer.issues))
}
