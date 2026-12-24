use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use crate::boundary_validation::{
    AnalysisContext, AnalysisIssue, AnalysisProfile, CruiserError, Result,
};

use super::cargo_features::{ActiveFeatures, FeatureState, is_optional};
use super::cfg_context::{CfgContext, CfgDecision};

pub(super) fn load_manifest(project_root: &Path) -> Result<toml::Value> {
    let manifest_path = project_root.join("Cargo.toml");
    let content = fs::read_to_string(&manifest_path).map_err(|error| {
        CruiserError::io(format!("Cargo manifest {}", manifest_path.display()), error)
    })?;
    content.parse().map_err(|error| {
        CruiserError::parse(
            format!("invalid Cargo.toml {}", manifest_path.display()),
            error,
        )
    })
}

/// Select a Cargo package while keeping observation paths relative to PROJECT_ROOT.
pub(super) fn selected_manifest(
    project_root: &Path,
    context: &AnalysisContext,
) -> Result<(PathBuf, toml::Value)> {
    let manifest = load_manifest(project_root)?;
    if manifest
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        == Some(context.package.as_str())
    {
        return Ok((project_root.to_path_buf(), manifest));
    }
    if manifest.get("workspace").is_none() {
        return Ok((project_root.to_path_buf(), manifest));
    }
    let output = std::process::Command::new("cargo")
        .current_dir(project_root)
        .args([
            "metadata",
            "--offline",
            "--locked",
            "--no-deps",
            "--format-version=1",
        ])
        .output()
        .map_err(|error| CruiserError::io("Cargo workspace metadata", error))?;
    if !output.status.success() {
        return Err(CruiserError::InvalidInput(format!(
            "Cargo workspace metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| CruiserError::parse("invalid Cargo workspace metadata", error))?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| CruiserError::InvalidInput("Cargo packages unavailable".into()))?;
    let members = metadata["workspace_members"]
        .as_array()
        .ok_or_else(|| CruiserError::InvalidInput("Cargo workspace members unavailable".into()))?;
    let matching: Vec<_> = packages
        .iter()
        .filter(|p| {
            p["name"].as_str() == Some(context.package.as_str()) && members.contains(&p["id"])
        })
        .collect();
    let [package] = matching.as_slice() else {
        return Err(CruiserError::InvalidInput(format!(
            "requested package {} is missing or ambiguous in the Cargo workspace",
            context.package
        )));
    };
    let path = package["manifest_path"]
        .as_str()
        .ok_or_else(|| CruiserError::InvalidInput("Cargo package manifest unavailable".into()))?;
    let path = Path::new(path)
        .canonicalize()
        .map_err(|error| CruiserError::io("Cargo package manifest", error))?;
    let root = project_root
        .canonicalize()
        .map_err(|error| CruiserError::io("Cargo project root", error))?;
    let package_root = path
        .parent()
        .filter(|p| p.starts_with(&root))
        .ok_or_else(|| {
            CruiserError::InvalidInput("selected Cargo package must be under PROJECT_ROOT".into())
        })?;
    Ok((package_root.to_path_buf(), load_manifest(package_root)?))
}

pub(super) fn declared_external_crates(
    manifest: &toml::Value,
    context: &AnalysisContext,
    cfg_context: &CfgContext,
    active_features: &ActiveFeatures,
) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut crates = BTreeSet::new();
    let mut context_dependent = BTreeSet::new();
    let mut source_union_candidates = BTreeSet::new();
    let sections = linked_dependency_sections(&context.compilation_target);
    for section in sections {
        collect_dependency_names(
            manifest_table(manifest.get(*section), section)?,
            Some(active_features),
            &mut crates,
            &mut context_dependent,
        )?;
    }
    source_union_candidates.extend(context_dependent.iter().cloned());
    let targets = manifest_table(manifest.get("target"), "target")?;
    if let Some(targets) = targets {
        for (selector, target) in targets {
            let target = target_table(selector, target)?;
            if selector == &context.target_triple {
                let previous_context_dependent = context_dependent.clone();
                for section in sections {
                    collect_dependency_names(
                        manifest_table(
                            target.get(*section),
                            &format!("target.{selector}.{section}"),
                        )?,
                        Some(active_features),
                        &mut crates,
                        &mut context_dependent,
                    )?;
                }
                source_union_candidates.extend(
                    context_dependent
                        .difference(&previous_context_dependent)
                        .cloned(),
                );
            } else if selector.starts_with("cfg(") {
                match cfg_context.evaluate_selector(selector) {
                    CfgDecision::Active => collect_runtime_dependency_names(
                        target,
                        selector,
                        sections,
                        Some(active_features),
                        &mut crates,
                    )?,
                    CfgDecision::Inactive => {}
                    CfgDecision::Unknown => {
                        collect_all_dependency_names(target, selector, &mut context_dependent)?;
                    }
                }
                collect_runtime_dependency_names(
                    target,
                    selector,
                    sections,
                    None,
                    &mut source_union_candidates,
                )?;
            }
        }
    }
    if context.analysis_profile == AnalysisProfile::SourceUnion {
        crates.extend(source_union_candidates);
    }
    context_dependent.retain(|name| !crates.contains(name));
    Ok((crates, context_dependent))
}

/// The manifest sections whose crates the compilation target links.
fn linked_dependency_sections(compilation_target: &str) -> &'static [&'static str] {
    let kind = compilation_target
        .split_once(':')
        .map_or(compilation_target, |(kind, _)| kind);
    match kind {
        "example" | "test" | "bench" => &["dependencies", "dev-dependencies"],
        _ => &["dependencies"],
    }
}

fn collect_dependency_names(
    table: Option<&toml::value::Table>,
    active_features: Option<&ActiveFeatures>,
    active: &mut BTreeSet<String>,
    context_dependent: &mut BTreeSet<String>,
) -> Result<()> {
    let Some(table) = table else { return Ok(()) };
    for (name, declaration) in table {
        let normalized = name.replace('-', "_");
        let optional = is_optional(name, declaration)?;
        let feature_active =
            active_features.is_some_and(|features| features.enables_dependency(name));
        if optional && !feature_active {
            context_dependent.insert(normalized);
        } else {
            active.insert(normalized);
        }
    }
    Ok(())
}

fn collect_all_dependency_names(
    target: &toml::value::Table,
    selector: &str,
    names: &mut BTreeSet<String>,
) -> Result<()> {
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let table = manifest_table(target.get(section), &format!("target.{selector}.{section}"))?;
        let mut active = BTreeSet::new();
        let mut conditional = BTreeSet::new();
        collect_dependency_names(table, None, &mut active, &mut conditional)?;
        names.extend(active);
        names.extend(conditional);
    }
    Ok(())
}

fn collect_runtime_dependency_names(
    target: &toml::value::Table,
    selector: &str,
    sections: &[&str],
    active_features: Option<&ActiveFeatures>,
    names: &mut BTreeSet<String>,
) -> Result<()> {
    for section in sections {
        let table = manifest_table(
            target.get(*section),
            &format!("target.{selector}.{section}"),
        )?;
        let mut active = BTreeSet::new();
        let mut conditional = BTreeSet::new();
        collect_dependency_names(table, active_features, &mut active, &mut conditional)?;
        names.extend(active);
        if active_features.is_none() {
            names.extend(conditional);
        }
    }
    Ok(())
}

pub(super) fn manifest_table<'a>(
    value: Option<&'a toml::Value>,
    name: &str,
) -> Result<Option<&'a toml::value::Table>> {
    value
        .map(|value| {
            value.as_table().ok_or_else(|| {
                CruiserError::InvalidInput(format!("Cargo.toml {name} must be a table"))
            })
        })
        .transpose()
}

fn target_table<'a>(selector: &str, target: &'a toml::Value) -> Result<&'a toml::value::Table> {
    target.as_table().ok_or_else(|| {
        CruiserError::InvalidInput(format!("Cargo.toml target.{selector} must be a table"))
    })
}

/// Every dependency table of the manifest, with the selector of the `target` table it is under.
pub(super) fn all_dependency_tables(
    manifest: &toml::Value,
) -> Result<Vec<(Option<&str>, &toml::value::Table)>> {
    const SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut tables = Vec::new();
    for section in SECTIONS {
        if let Some(table) = manifest_table(manifest.get(section), section)? {
            tables.push((None, table));
        }
    }
    for (selector, target) in manifest_table(manifest.get("target"), "target")?
        .into_iter()
        .flatten()
    {
        let target = target_table(selector, target)?;
        for section in SECTIONS {
            let name = format!("target.{selector}.{section}");
            if let Some(table) = manifest_table(target.get(section), &name)? {
                tables.push((Some(selector.as_str()), table));
            }
        }
    }
    for (name, declaration) in tables.iter().flat_map(|(_, table)| table.iter()) {
        if !(declaration.is_str() || declaration.is_table()) {
            return Err(CruiserError::InvalidInput(format!(
                "dependency {name} must be a version string or table"
            )));
        }
    }
    Ok(tables)
}

pub(super) fn validate_selected_package(
    manifest: &toml::Value,
    context: &AnalysisContext,
) -> Result<()> {
    validate_manifest_target_shapes(manifest)?;
    let manifest_package = manifest
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| {
            CruiserError::InvalidInput("Cargo.toml package.name is missing".to_owned())
        })?;
    if manifest_package != context.package {
        return Err(CruiserError::InvalidInput(format!(
            "requested package {} does not match Cargo package {manifest_package}",
            context.package
        )));
    }
    Ok(())
}

pub(super) fn target_entry(
    project_root: &Path,
    manifest: &toml::Value,
    context: &AnalysisContext,
    active_features: &ActiveFeatures,
) -> Result<(PathBuf, Vec<AnalysisIssue>)> {
    let target = context.compilation_target.as_str();
    let (target_kind, target_name) = match target.split_once(':') {
        Some((kind, name)) => (kind, Some(name)),
        None => (target, None),
    };
    let mut issues = Vec::new();
    let path = match target_kind {
        "lib" => {
            let path = library_path(project_root, manifest)?.ok_or_else(|| {
                CruiserError::InvalidInput(format!("library target not found: {target}"))
            })?;
            let library = library_name(manifest, &context.package);
            // Without the source there is no library whose name could be suggested.
            if path.is_file() && target_name.is_some_and(|name| name != library) {
                return Err(CruiserError::InvalidInput(format!(
                    "library target not found: {target}; the library target of the package is lib:{library}"
                )));
            }
            path
        }
        "bin" | "example" | "test" | "bench" => {
            let target_name = target_name.filter(|name| !name.is_empty()).ok_or_else(|| {
                CruiserError::InvalidInput(format!("{target_kind} target requires a name"))
            })?;
            resolve_named_target(
                project_root,
                manifest,
                target_kind,
                target_name,
                context,
                active_features,
                &mut issues,
            )?
        }
        _ => {
            return Err(CruiserError::InvalidInput(format!(
                "unsupported compilation target for MVP: {target}"
            )));
        }
    };
    if path.is_file() {
        Ok((path, issues))
    } else {
        Err(CruiserError::InvalidInput(format!(
            "target source file not found: {}",
            path.display()
        )))
    }
}

/// The crate name under which the other targets of the package link its library, if it has one.
pub(super) fn linked_library_name(
    project_root: &Path,
    manifest: &toml::Value,
    package: &str,
) -> Result<Option<String>> {
    let has_library = library_path(project_root, manifest)?.is_some_and(|path| path.is_file());
    Ok(has_library.then(|| library_name(manifest, package)))
}

fn library_name(manifest: &toml::Value, package: &str) -> String {
    manifest
        .get("lib")
        .and_then(|lib| lib.get("name"))
        .and_then(toml::Value::as_str)
        .map_or_else(|| package.replace('-', "_"), str::to_owned)
}

/// The source of the library target, or none if the manifest does not have the target.
fn library_path(project_root: &Path, manifest: &toml::Value) -> Result<Option<PathBuf>> {
    let explicit = manifest.get("lib").and_then(toml::Value::as_table);
    if explicit.is_none() && !package_auto_enabled(manifest, "autolib")? {
        return Ok(None);
    }
    let path = explicit
        .and_then(|target| target.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    Ok(Some(project_root.join(path)))
}

fn resolve_named_target(
    project_root: &Path,
    manifest: &toml::Value,
    kind: &str,
    name: &str,
    context: &AnalysisContext,
    active_features: &ActiveFeatures,
    issues: &mut Vec<AnalysisIssue>,
) -> Result<PathBuf> {
    let explicit = explicit_target(manifest, kind, name);
    if let Some(target) = explicit {
        collect_required_feature_issues(target, context, active_features, issues)?;
        if let Some(path) = target.get("path").and_then(toml::Value::as_str) {
            return Ok(project_root.join(path));
        }
    } else if !package_auto_enabled(manifest, auto_target_key(kind))? {
        return Err(CruiserError::InvalidInput(format!(
            "{kind} target not found: {kind}:{name}"
        )));
    }

    let candidates = conventional_target_paths(project_root, kind, name, &context.package);
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .or_else(|| explicit.is_some().then(|| candidates[0].clone()))
        .ok_or_else(|| {
            CruiserError::InvalidInput(format!("{kind} target not found: {kind}:{name}"))
        })
}

fn explicit_target<'a>(
    manifest: &'a toml::Value,
    kind: &str,
    name: &str,
) -> Option<&'a toml::value::Table> {
    manifest
        .get(kind)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .find(|target| {
            target
                .get("name")
                .and_then(toml::Value::as_str)
                .is_some_and(|target_name| target_name == name)
        })
}

fn collect_required_feature_issues(
    target: &toml::value::Table,
    context: &AnalysisContext,
    active_features: &ActiveFeatures,
    issues: &mut Vec<AnalysisIssue>,
) -> Result<()> {
    let required = required_features(target)?;
    for (state, problem) in [
        (FeatureState::Inactive, "requires inactive features"),
        (
            FeatureState::Undetermined,
            "requires features that depend on the manifest of a dependency",
        ),
    ] {
        let unmet = required
            .iter()
            .copied()
            .filter(|feature| active_features.state(feature) == state)
            .collect::<Vec<_>>();
        if !unmet.is_empty() {
            issues.push(AnalysisIssue::analysis_context_unresolved(
                "analysis.unsupported-analysis-context",
                format!(
                    "target {} {problem}: {}",
                    context.compilation_target,
                    unmet.join(", ")
                ),
                context.compilation_target.clone(),
                None,
                None,
                crate::boundary_validation::DependencyKind::ALL.to_vec(),
            ));
        }
    }
    Ok(())
}

fn required_features(target: &toml::value::Table) -> Result<Vec<&str>> {
    let Some(value) = target.get("required-features") else {
        return Ok(Vec::new());
    };
    let features = value.as_array().ok_or_else(|| {
        CruiserError::InvalidInput("required-features must be an array".to_owned())
    })?;
    features
        .iter()
        .map(|feature| {
            feature.as_str().ok_or_else(|| {
                CruiserError::InvalidInput("required-features entries must be text".to_owned())
            })
        })
        .collect()
}

fn package_auto_enabled(manifest: &toml::Value, key: &str) -> Result<bool> {
    match manifest.get("package").and_then(|package| package.get(key)) {
        Some(value) => value.as_bool().ok_or_else(|| {
            CruiserError::InvalidInput(format!("Cargo.toml package.{key} must be a boolean"))
        }),
        None => Ok(true),
    }
}

fn validate_manifest_target_shapes(manifest: &toml::Value) -> Result<()> {
    for key in [
        "autolib",
        "autobins",
        "autoexamples",
        "autotests",
        "autobenches",
    ] {
        package_auto_enabled(manifest, key)?;
    }
    if let Some(lib) = manifest.get("lib") {
        let lib = lib.as_table().ok_or_else(|| {
            CruiserError::InvalidInput("Cargo.toml lib target must be a table".to_owned())
        })?;
        if lib.get("path").is_some_and(|path| !path.is_str()) {
            return Err(CruiserError::InvalidInput(
                "Cargo.toml lib.path must be text".to_owned(),
            ));
        }
        if let Some(name) = lib.get("name") {
            let name = name.as_str().ok_or_else(|| {
                CruiserError::InvalidInput("Cargo.toml lib.name must be text".to_owned())
            })?;
            if name.is_empty() || name.contains('-') {
                return Err(CruiserError::InvalidInput(format!(
                    "Cargo.toml lib.name must be a crate name without hyphens: {name:?}"
                )));
            }
        }
    }
    for kind in ["bin", "example", "test", "bench"] {
        let Some(value) = manifest.get(kind) else {
            continue;
        };
        let targets = value.as_array().ok_or_else(|| {
            CruiserError::InvalidInput(format!("Cargo.toml {kind} targets must be an array"))
        })?;
        for target in targets {
            let target = target.as_table().ok_or_else(|| {
                CruiserError::InvalidInput(format!("Cargo.toml {kind} target must be a table"))
            })?;
            if !target.get("name").is_some_and(toml::Value::is_str) {
                return Err(CruiserError::InvalidInput(format!(
                    "Cargo.toml {kind} target.name must be text"
                )));
            }
            if target.get("path").is_some_and(|path| !path.is_str()) {
                return Err(CruiserError::InvalidInput(format!(
                    "Cargo.toml {kind} target.path must be text"
                )));
            }
            required_features(target)?;
        }
    }
    Ok(())
}

fn auto_target_key(kind: &str) -> &str {
    match kind {
        "bin" => "autobins",
        "example" => "autoexamples",
        "test" => "autotests",
        "bench" => "autobenches",
        _ => "",
    }
}

fn conventional_target_paths(
    project_root: &Path,
    kind: &str,
    name: &str,
    package: &str,
) -> Vec<PathBuf> {
    match kind {
        "bin" if name == package => vec![
            project_root.join("src/main.rs"),
            project_root.join(format!("src/bin/{name}.rs")),
            project_root.join(format!("src/bin/{name}/main.rs")),
        ],
        "bin" => vec![
            project_root.join(format!("src/bin/{name}.rs")),
            project_root.join(format!("src/bin/{name}/main.rs")),
        ],
        "example" => vec![
            project_root.join(format!("examples/{name}.rs")),
            project_root.join(format!("examples/{name}/main.rs")),
        ],
        "test" => vec![project_root.join(format!("tests/{name}.rs"))],
        "bench" => vec![project_root.join(format!("benches/{name}.rs"))],
        _ => Vec::new(),
    }
}
