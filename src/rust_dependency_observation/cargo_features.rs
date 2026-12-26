use std::collections::{BTreeMap, BTreeSet};

use crate::boundary_validation::{AnalysisContext, CruiserError, Result};

use super::cargo_project::{all_dependency_tables, manifest_table};
use super::cfg_context::{CfgContext, CfgDecision};

/// What the selected package enables, by the rules of Cargo's resolver 2. The features of the
/// dependencies themselves and the unification across packages are not resolved.
#[derive(Debug, Default)]
pub(super) struct ActiveFeatures {
    /// The enabled features of the package.
    features: BTreeSet<String>,
    /// The manifest names of the enabled optional dependencies.
    dependencies: BTreeSet<String>,
    /// The manifest names of the dependencies that are not optional.
    required_dependencies: BTreeSet<String>,
    /// The features asked of each enabled dependency.
    dependency_features: BTreeSet<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FeatureState {
    Active,
    Inactive,
    /// It depends on the manifest of a dependency.
    Undetermined,
}

/// The declarations of one dependency name in all sections and targets.
#[derive(Debug, Default)]
struct DeclaredDependency {
    optional: bool,
    optional_on_target: bool,
    required_on_target: bool,
}

impl ActiveFeatures {
    pub(super) fn resolve(
        manifest: &toml::Value,
        context: &AnalysisContext,
        cfg_context: &CfgContext,
    ) -> Result<Self> {
        let mut active = Self::default();
        let mut declared = BTreeMap::<String, DeclaredDependency>::new();
        let mut optional_features = Vec::new();
        for (selector, table) in all_dependency_tables(manifest)? {
            let on_target = selector.is_none_or(|selector| {
                selector == context.target_triple
                    || (selector.starts_with("cfg(")
                        && cfg_context.evaluate_selector(selector) != CfgDecision::Inactive)
            });
            for (name, declaration) in table {
                let dependency = declared.entry(name.clone()).or_default();
                let optional = is_optional(name, declaration)?;
                dependency.optional |= optional;
                dependency.optional_on_target |= optional && on_target;
                dependency.required_on_target |= !optional && on_target;
                if on_target {
                    let features = declaration
                        .get("features")
                        .and_then(toml::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(toml::Value::as_str)
                        .map(|feature| (name.clone(), feature.to_owned()));
                    if optional {
                        optional_features.extend(features);
                    } else {
                        active.dependency_features.extend(features);
                    }
                }
            }
        }
        let table = feature_table(manifest, &declared)?;

        let mut pending = Vec::new();
        for requested in &context.features {
            let known = match requested.split_once('/') {
                Some((name, feature)) => {
                    !feature.contains('/') && declared.contains_key(name.trim_end_matches('?'))
                }
                None => table.contains_key(requested),
            };
            if !known {
                return Err(CruiserError::InvalidInput(format!(
                    "Cargo package {} does not have feature: {requested}",
                    context.package
                )));
            }
            pending.push(requested.as_str());
        }
        if !context.no_default_features {
            pending.push("default");
        }
        while let Some(entry) = pending.pop() {
            if let Some(name) = entry.strip_prefix("dep:") {
                active.dependencies.insert(name.to_owned());
            } else if let Some((name, feature)) = entry.split_once('/') {
                active
                    .dependency_features
                    .insert((name.trim_end_matches('?').to_owned(), feature.to_owned()));
                if declared
                    .get(name)
                    .is_some_and(|dependency| dependency.optional_on_target)
                {
                    active.dependencies.insert(name.to_owned());
                    pending.push(name);
                }
            } else if let Some(entries) = table.get(entry)
                && active.features.insert(entry.to_owned())
            {
                pending.extend(entries.iter().map(String::as_str));
            }
        }
        // What was asked of a dependency applies only if the dependency is enabled.
        let enabled = &active.dependencies;
        active.dependency_features.retain(|(name, _)| {
            declared.get(name).is_some_and(|dependency| {
                dependency.required_on_target
                    || (dependency.optional_on_target && enabled.contains(name))
            })
        });
        active.dependencies.retain(|name| {
            declared
                .get(name)
                .is_some_and(|dependency| dependency.optional_on_target)
        });
        active.dependency_features.extend(
            optional_features
                .into_iter()
                .filter(|(name, _)| active.dependencies.contains(name)),
        );
        active.required_dependencies.extend(
            declared
                .into_iter()
                .filter(|(_, dependency)| dependency.required_on_target)
                .map(|(name, _)| name),
        );
        Ok(active)
    }

    pub(super) fn names(&self) -> &BTreeSet<String> {
        &self.features
    }

    /// Whether the optional dependency is enabled.
    pub(super) fn enables_dependency(&self, name: &str) -> bool {
        self.dependencies.contains(name)
    }

    /// The state of an entry of `required-features`.
    pub(super) fn state(&self, required: &str) -> FeatureState {
        match required.split_once('/') {
            None if self.features.contains(required) => FeatureState::Active,
            Some((name, feature))
                if self.dependencies.contains(name)
                    || self.required_dependencies.contains(name) =>
            {
                if self
                    .dependency_features
                    .contains(&(name.to_owned(), feature.to_owned()))
                {
                    FeatureState::Active
                } else {
                    FeatureState::Undetermined
                }
            }
            _ => FeatureState::Inactive,
        }
    }
}

pub(super) fn is_optional(name: &str, declaration: &toml::Value) -> Result<bool> {
    declaration.get("optional").map_or(Ok(false), |value| {
        value.as_bool().ok_or_else(|| {
            CruiserError::InvalidInput(format!("dependency {name}.optional must be a boolean"))
        })
    })
}

/// The `[features]` table with the implicit features. An optional dependency has one unless the
/// table names it with `dep:`.
fn feature_table(
    manifest: &toml::Value,
    declared: &BTreeMap<String, DeclaredDependency>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let mut table = BTreeMap::new();
    for (feature, entries) in manifest_table(manifest.get("features"), "features")?
        .into_iter()
        .flatten()
    {
        let entries = entries.as_array().ok_or_else(|| {
            CruiserError::InvalidInput(format!("Cargo.toml feature {feature} must be an array"))
        })?;
        let entries = entries
            .iter()
            .map(|entry| {
                entry.as_str().map(str::to_owned).ok_or_else(|| {
                    CruiserError::InvalidInput(format!(
                        "Cargo.toml feature {feature} entries must be text"
                    ))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        table.insert(feature.clone(), entries);
    }
    let explicit = table
        .values()
        .flatten()
        .filter_map(|entry| entry.strip_prefix("dep:"))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for (name, dependency) in declared {
        if dependency.optional && !explicit.contains(name) {
            table
                .entry(name.clone())
                .or_insert_with(|| vec![format!("dep:{name}")]);
        }
    }
    Ok(table)
}
