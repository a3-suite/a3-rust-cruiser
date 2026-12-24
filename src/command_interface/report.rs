use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::boundary_validation::{
    AnalysisContext, AnalysisIssue, BoundaryViolation, Dependency, LogicalModule,
    ModuleDeclaration, NormalizedSddCoverage, PolicyEvaluation, UnmatchedPattern,
    ValidationDecision, ValidationResult,
};

pub struct ValidationReport {
    pub schema_version: String,
    pub serialization: String,
    pub ordering: String,
    pub analysis_context: AnalysisContext,
    pub modules: Vec<LogicalModule>,
    pub module_declarations: Vec<ModuleDeclaration>,
    pub dependencies: Vec<Dependency>,
    pub excluded_scopes: Vec<String>,
    pub violations: Vec<BoundaryViolation>,
    pub policy_evaluation: PolicyEvaluation,
    pub analysis_issues: Vec<AnalysisIssue>,
    pub unmatched_patterns: Vec<UnmatchedPattern>,
    pub decision: ValidationDecision,
    pub normalized_sdd_coverage: Option<NormalizedSddCoverage>,
}

pub fn build(result: ValidationResult, serialization: &str) -> ValidationReport {
    let ValidationResult {
        mut graph,
        mut violations,
        policy_evaluation,
        mut analysis_issues,
        unmatched_patterns,
        decision,
        normalized_sdd_coverage,
    } = result;
    graph.analysis_context.features.sort();
    graph.analysis_context.features.dedup();
    graph.analysis_context.cfg.sort();
    graph.analysis_context.cfg.dedup();
    dedup_preserving_order(&mut graph.analysis_context.include);
    dedup_preserving_order(&mut graph.analysis_context.exclude);
    graph.modules.sort_by(|left, right| left.id.cmp(&right.id));
    graph.module_declarations.sort_by(|left, right| {
        (
            left.parent.as_str(),
            left.child.as_str(),
            left.evidence.path.as_str(),
            left.evidence.line,
            left.evidence.column,
        )
            .cmp(&(
                right.parent.as_str(),
                right.child.as_str(),
                right.evidence.path.as_str(),
                right.evidence.line,
                right.evidence.column,
            ))
    });
    graph.dependencies.sort_by(|left, right| {
        (
            left.source.as_str(),
            left.target.as_str(),
            left.kind,
            left.evidence.path.as_str(),
            left.evidence.line,
            left.evidence.column,
        )
            .cmp(&(
                right.source.as_str(),
                right.target.as_str(),
                right.kind,
                right.evidence.path.as_str(),
                right.evidence.line,
                right.evidence.column,
            ))
    });
    graph.excluded_scopes.sort();
    violations.sort_by(BoundaryViolation::canonical_cmp);
    for issue in &mut analysis_issues {
        issue.observation.candidate_targets.sort();
        issue.observation.candidate_targets.dedup();
        issue.observation.dependency_kinds.sort();
        issue.observation.dependency_kinds.dedup();
        issue.policy_impact.rule_ids.sort();
        issue.policy_impact.rule_ids.dedup();
    }
    analysis_issues.sort_by(AnalysisIssue::canonical_cmp);
    ValidationReport {
        schema_version: if normalized_sdd_coverage.is_some() {
            "3".to_owned()
        } else {
            "2".to_owned()
        },
        serialization: serialization.to_owned(),
        ordering: "canonical".to_owned(),
        analysis_context: graph.analysis_context,
        modules: graph.modules,
        module_declarations: graph.module_declarations,
        dependencies: graph.dependencies,
        excluded_scopes: graph.excluded_scopes,
        violations,
        policy_evaluation,
        analysis_issues,
        unmatched_patterns,
        decision,
        normalized_sdd_coverage,
    }
}

fn dedup_preserving_order(values: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

pub fn to_json(report: &ValidationReport) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&report_value(report))
}

fn report_value(report: &ValidationReport) -> Value {
    let mut value = json!({
        "schema_version": report.schema_version,
        "serialization": report.serialization,
        "ordering": report.ordering,
        "analysis_context": analysis_context_value(&report.analysis_context),
        "modules": report.modules.iter().map(|module| json!({"id": module.id})).collect::<Vec<_>>(),
        "module_declarations": report.module_declarations.iter().map(module_declaration_value).collect::<Vec<_>>(),
        "dependencies": report.dependencies.iter().map(dependency_value).collect::<Vec<_>>(),
        "excluded_scopes": report.excluded_scopes,
        "violations": report.violations.iter().map(violation_value).collect::<Vec<_>>(),
        "policy_evaluation": {
            "dependency_outcome": report.policy_evaluation.dependency_outcome,
            "cycle_outcome": report.policy_evaluation.cycle_outcome,
            "forbidden_match_handling": report.policy_evaluation.forbidden_match_handling,
            "allowed_match_handling": report.policy_evaluation.allowed_match_handling,
            "cycle_handling": report.policy_evaluation.cycle_handling,
        },
        "analysis_issues": report.analysis_issues.iter().map(analysis_issue_value).collect::<Vec<_>>(),
        "unmatched_patterns": report.unmatched_patterns.iter().map(unmatched_pattern_value).collect::<Vec<_>>(),
        "decision": decision_name(report.decision),
    });
    if let Some(coverage) = &report.normalized_sdd_coverage {
        value["normalized_sdd_coverage"] = normalized_sdd_coverage_value(coverage);
    }
    value
}

fn normalized_sdd_coverage_value(coverage: &NormalizedSddCoverage) -> Value {
    json!({
        "source_provenance": {
            "producer": coverage.source_provenance.producer,
            "artifacts": coverage.source_provenance.artifacts.iter().map(|artifact| json!({
                "dsl_name": artifact.dsl_name,
                "version": artifact.version,
                "artifact_identity": {
                    "axes": artifact.artifact_identity_axes,
                },
                "sha256": artifact.sha256,
            })).collect::<Vec<_>>(),
        },
        "covered_modules": coverage.covered_modules,
        "unresolved_modules": coverage.unresolved_modules.iter().map(|unresolved| json!({
            "module_id": unresolved.module_id,
            "observed_file_paths": unresolved.observed_file_paths,
            "reason": unresolved.reason,
        })).collect::<Vec<_>>(),
    })
}

fn analysis_issue_value(issue: &AnalysisIssue) -> Value {
    let mut observation = Map::new();
    observation.insert(
        "outcome".to_owned(),
        json!(issue.observation.outcome.as_str()),
    );
    if let Some(source_module) = &issue.observation.source_module {
        observation.insert("source_module".to_owned(), json!(source_module));
    }
    if let Some(evidence) = &issue.observation.evidence {
        observation.insert("evidence".to_owned(), source_evidence_value(evidence));
    }
    observation.insert(
        "candidate_targets".to_owned(),
        json!(issue.observation.candidate_targets),
    );
    observation.insert(
        "dependency_kinds".to_owned(),
        json!(
            issue
                .observation
                .dependency_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
        ),
    );
    json!({
        "code": issue.code,
        "reason": issue.reason,
        "affected_scope": issue.affected_scope,
        "observation": Value::Object(observation),
        "policy_impact": {
            "outcome": issue.policy_impact.outcome.as_str(),
            "rule_ids": issue.policy_impact.rule_ids,
        },
    })
}

fn unmatched_pattern_value(unmatched: &UnmatchedPattern) -> Value {
    let mut value = Map::new();
    if let Some(rule_id) = &unmatched.rule_id {
        value.insert("rule_id".to_owned(), json!(rule_id));
    }
    value.insert("field".to_owned(), json!(unmatched.field));
    value.insert("pattern".to_owned(), json!(unmatched.pattern));
    Value::Object(value)
}

fn analysis_context_value(context: &AnalysisContext) -> Value {
    json!({
        "analysis_profile": context.analysis_profile.as_str(),
        "package": context.package,
        "compilation_target": context.compilation_target,
        "features": context.features,
        "cfg": context.cfg,
        "target_triple": context.target_triple,
        "include": context.include,
        "exclude": context.exclude,
    })
}

fn source_evidence_value(evidence: &crate::boundary_validation::SourceEvidence) -> Value {
    json!({
        "path": evidence.path,
        "line": evidence.line,
        "column": evidence.column,
    })
}

fn module_declaration_value(declaration: &ModuleDeclaration) -> Value {
    json!({
        "declaration_id": declaration.declaration_id,
        "parent": declaration.parent,
        "child": declaration.child,
        "evidence": source_evidence_value(&declaration.evidence),
    })
}

fn dependency_value(dependency: &Dependency) -> Value {
    json!({
        "candidate_id": dependency.candidate_id,
        "source": dependency.source,
        "target": dependency.target,
        "kind": dependency.kind.as_str(),
        "target_scope": target_scope_name(dependency.target_scope),
        "evidence": source_evidence_value(&dependency.evidence),
    })
}

fn violation_value(violation: &BoundaryViolation) -> Value {
    let mut value = Map::new();
    value.insert("kind".to_owned(), json!(rule_name(violation.kind)));
    value.insert("rule_id".to_owned(), json!(violation.rule_id));
    value.insert(
        "severity".to_owned(),
        json!(severity_name(violation.severity)),
    );
    value.insert("source".to_owned(), json!(violation.source));
    value.insert("target".to_owned(), json!(violation.target));
    value.insert(
        "dependency_kind".to_owned(),
        json!(violation.dependency_kind.as_str()),
    );
    value.insert(
        "evidence".to_owned(),
        source_evidence_value(&violation.evidence),
    );
    if let Some(cycle_path) = &violation.cycle_path {
        value.insert("cycle_path".to_owned(), json!(cycle_path));
    }
    Value::Object(value)
}

pub fn to_text(report: &ValidationReport) -> String {
    let mut output = String::new();
    output.push_str(&format!("schema_version: {}\n", report.schema_version));
    output.push_str(&format!("serialization: {}\n", report.serialization));
    output.push_str(&format!("ordering: {}\n", report.ordering));
    output.push_str(&format!("decision: {}\n", decision_name(report.decision)));
    output.push_str(&format!(
        "analysis_profile: {}\n",
        report.analysis_context.analysis_profile.as_str()
    ));
    output.push_str(&format!("package: {}\n", report.analysis_context.package));
    output.push_str(&format!(
        "compilation_target: {}\n",
        report.analysis_context.compilation_target
    ));
    output.push_str(&format!(
        "target_triple: {}\n",
        report.analysis_context.target_triple
    ));
    output.push_str("features:\n");
    for feature in &report.analysis_context.features {
        output.push_str(&format!("  - {feature}\n"));
    }
    output.push_str("cfg:\n");
    for cfg in &report.analysis_context.cfg {
        output.push_str(&format!("  - {cfg}\n"));
    }
    output.push_str("include:\n");
    for include in &report.analysis_context.include {
        output.push_str(&format!("  - {include}\n"));
    }
    output.push_str("exclude:\n");
    for exclude in &report.analysis_context.exclude {
        output.push_str(&format!("  - {exclude}\n"));
    }
    output.push_str("modules:\n");
    for module in &report.modules {
        output.push_str(&format!("  - {}\n", module.id));
    }
    output.push_str("module_declarations:\n");
    for declaration in &report.module_declarations {
        output.push_str(&format!(
            "  - {} -> {} [{}:{}:{}]\n",
            declaration.parent,
            declaration.child,
            declaration.evidence.path,
            declaration.evidence.line,
            declaration.evidence.column
        ));
    }
    output.push_str("dependencies:\n");
    for dependency in &report.dependencies {
        output.push_str(&format!(
            "  - {} -> {} ({}, {}) [{}:{}:{}]\n",
            dependency.source,
            dependency.target,
            dependency.kind.as_str(),
            target_scope_name(dependency.target_scope),
            dependency.evidence.path,
            dependency.evidence.line,
            dependency.evidence.column
        ));
    }
    output.push_str("excluded_scopes:\n");
    for scope in &report.excluded_scopes {
        output.push_str(&format!("  - {scope}\n"));
    }
    output.push_str("violations:\n");
    for violation in &report.violations {
        output.push_str(&format!(
            "  - {} {} {} -> {} ({}, {}) [{}:{}:{}]\n",
            violation.rule_id,
            rule_name(violation.kind),
            violation.source,
            violation.target,
            severity_name(violation.severity),
            violation.dependency_kind.as_str(),
            violation.evidence.path,
            violation.evidence.line,
            violation.evidence.column
        ));
        if let Some(cycle_path) = &violation.cycle_path {
            output.push_str(&format!("    cycle_path: {}\n", cycle_path.join(" -> ")));
        }
    }
    output.push_str("analysis_issues:\n");
    for issue in &report.analysis_issues {
        output.push_str(&format!(
            "  - {} [{}] {}\n",
            issue.code, issue.affected_scope, issue.reason
        ));
        output.push_str(&format!(
            "    observation: {}\n",
            issue.observation.outcome.as_str()
        ));
        if let Some(source_module) = &issue.observation.source_module {
            output.push_str(&format!("    source_module: {source_module}\n"));
        }
        if let Some(evidence) = &issue.observation.evidence {
            output.push_str(&format!(
                "    evidence: {}:{}:{}\n",
                evidence.path, evidence.line, evidence.column
            ));
        }
        output.push_str(&format!(
            "    candidate_targets: [{}]\n",
            issue.observation.candidate_targets.join(", ")
        ));
        output.push_str(&format!(
            "    dependency_kinds: [{}]\n",
            issue
                .observation
                .dependency_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        output.push_str(&format!(
            "    policy_impact: {} [{}]\n",
            issue.policy_impact.outcome.as_str(),
            issue.policy_impact.rule_ids.join(", ")
        ));
    }
    output.push_str("unmatched_patterns:\n");
    for unmatched in &report.unmatched_patterns {
        let rule = (unmatched.rule_id.as_ref()).map_or(String::new(), |id| format!(" [{id}]"));
        output.push_str(&format!(
            "  - {} {}{rule}\n",
            unmatched.field, unmatched.pattern
        ));
    }
    if let Some(coverage) = &report.normalized_sdd_coverage {
        output.push_str("normalized_sdd_coverage:\n");
        output.push_str("  source_provenance:\n");
        output.push_str(&format!(
            "    producer: {}\n",
            coverage.source_provenance.producer
        ));
        output.push_str("    artifacts:\n");
        for artifact in &coverage.source_provenance.artifacts {
            output.push_str(&format!(
                "      - {} v{} [{}] {}\n",
                artifact.dsl_name,
                artifact.version,
                artifact
                    .artifact_identity_axes
                    .iter()
                    .map(|(key, value)| format!("{key}={value}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                artifact.sha256
            ));
        }
        output.push_str("  covered_modules:\n");
        for module in &coverage.covered_modules {
            output.push_str(&format!("    - {module}\n"));
        }
        output.push_str("  unresolved_modules:\n");
        for unresolved in &coverage.unresolved_modules {
            output.push_str(&format!(
                "    - {} [{}] {}\n",
                unresolved.module_id,
                unresolved.observed_file_paths.join(", "),
                unresolved.reason
            ));
        }
    }
    output.push_str(&format!(
        "policy_evaluation: dependency={} cycle={} forbidden={} allowed={} circular={}\n",
        report.policy_evaluation.dependency_outcome,
        report.policy_evaluation.cycle_outcome,
        report.policy_evaluation.forbidden_match_handling,
        report.policy_evaluation.allowed_match_handling,
        report.policy_evaluation.cycle_handling
    ));
    output
}

fn decision_name(decision: ValidationDecision) -> &'static str {
    match decision {
        ValidationDecision::Conformant => "conformant",
        ValidationDecision::NonConformant => "non-conformant",
        ValidationDecision::Indeterminate => "indeterminate",
    }
}

fn rule_name(kind: crate::boundary_validation::ViolationKind) -> &'static str {
    match kind {
        crate::boundary_validation::ViolationKind::Forbidden => "forbidden",
        crate::boundary_validation::ViolationKind::NotAllowed => "not-allowed",
        crate::boundary_validation::ViolationKind::Circular => "circular",
    }
}

fn target_scope_name(scope: crate::boundary_validation::TargetScope) -> &'static str {
    match scope {
        crate::boundary_validation::TargetScope::InternalModule => "internal-module",
        crate::boundary_validation::TargetScope::ExternalCrate => "external-crate",
    }
}

fn severity_name(severity: crate::boundary_validation::Severity) -> &'static str {
    match severity {
        crate::boundary_validation::Severity::Error => "error",
        crate::boundary_validation::Severity::Warning => "warning",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{ValidationReport, build, to_json, to_text};
    use crate::boundary_validation::{
        AnalysisContext, AnalysisIssue, AnalysisProfile, NormalizedSddCoverage,
        NormalizedSddProvenance, NormalizedSddSourceArtifact, ObservedDependencyGraph,
        PolicyEvaluation, UnresolvedModuleAttribution, ValidationDecision, ValidationResult,
    };

    #[test]
    fn should_include_the_decision_in_a_text_report() {
        // Arrange
        let report = ValidationReport {
            schema_version: "2".to_owned(),
            serialization: "text".to_owned(),
            ordering: "canonical".to_owned(),
            analysis_context: AnalysisContext {
                analysis_profile: AnalysisProfile::Compilation,
                package: "fixture".to_owned(),
                compilation_target: "bin:fixture".to_owned(),
                features: Vec::new(),
                cfg: Vec::new(),
                target_triple: "x86_64-unknown-linux-gnu".to_owned(),
                include: Vec::new(),
                exclude: Vec::new(),
            },
            modules: Vec::new(),
            module_declarations: Vec::new(),
            dependencies: Vec::new(),
            excluded_scopes: Vec::new(),
            violations: Vec::new(),
            policy_evaluation: PolicyEvaluation {
                dependency_outcome: "allowed".to_owned(),
                cycle_outcome: "acyclic".to_owned(),
                forbidden_match_handling: "all-matches".to_owned(),
                allowed_match_handling: "union".to_owned(),
                cycle_handling: "independent".to_owned(),
            },
            analysis_issues: Vec::new(),
            unmatched_patterns: Vec::new(),
            decision: ValidationDecision::Conformant,
            normalized_sdd_coverage: None,
        };

        // Act
        let text = to_text(&report);

        // Assert
        assert!(text.contains("decision: conformant"));
    }

    #[test]
    fn should_report_normalized_coverage_without_changing_legacy_schema() {
        // Arrange
        let coverage = NormalizedSddCoverage {
            source_provenance: NormalizedSddProvenance {
                producer: "owner-resolved-current-family".to_owned(),
                artifacts: vec![NormalizedSddSourceArtifact {
                    dsl_name: "logical-structure".to_owned(),
                    version: 2,
                    artifact_identity_axes: BTreeMap::from([(
                        "scope_path".to_owned(),
                        "scope-a".to_owned(),
                    )]),
                    sha256: "a".repeat(64),
                }],
            },
            covered_modules: vec!["crate::application".to_owned()],
            unresolved_modules: vec![UnresolvedModuleAttribution {
                module_id: "crate::provider".to_owned(),
                observed_file_paths: vec!["src/provider.rs".to_owned()],
                reason: "no physical element matched".to_owned(),
            }],
        };
        let mut report = empty_report();
        let legacy_json = to_json(&report).expect("legacy JSON");
        report.schema_version = "3".to_owned();
        report.normalized_sdd_coverage = Some(coverage);

        // Act
        let normalized_json = to_json(&report).expect("normalized JSON");
        let normalized_text = to_text(&report);

        // Assert
        assert!(legacy_json.contains("\"schema_version\": \"2\""));
        assert!(!legacy_json.contains("normalized_sdd_coverage"));
        assert!(normalized_json.contains("\"schema_version\": \"3\""));
        assert!(normalized_json.contains("normalized_sdd_coverage"));
        assert!(normalized_json.contains("source_provenance"));
        assert!(normalized_json.contains("artifact_identity"));
        assert!(!normalized_json.contains("family_id"));
        assert!(!normalized_json.contains("artifact_digests"));
        assert!(normalized_json.contains("observed_file_paths"));
        assert!(normalized_text.contains("normalized_sdd_coverage:"));
        assert!(normalized_text.contains("crate::provider [src/provider.rs]"));
    }

    #[test]
    fn should_project_a_dependency_neutral_issue_into_a_json_report() {
        // Arrange
        let empty = empty_report();
        let result = ValidationResult {
            graph: ObservedDependencyGraph {
                analysis_context: empty.analysis_context,
                modules: Vec::new(),
                module_declarations: Vec::new(),
                dependencies: Vec::new(),
                excluded_scopes: Vec::new(),
                observed_module_ids: BTreeSet::new(),
            },
            violations: Vec::new(),
            policy_evaluation: empty.policy_evaluation,
            analysis_issues: vec![AnalysisIssue::dependency_neutral(
                "analysis.unsupported-syntax",
                "syntax was proven dependency-neutral",
                "crate",
                Some("crate".to_owned()),
                None,
            )],
            unmatched_patterns: Vec::new(),
            decision: ValidationDecision::Conformant,
            normalized_sdd_coverage: None,
        };

        // Act
        let json = to_json(&build(result, "json")).expect("JSON report");
        let report: serde_json::Value = serde_json::from_str(&json).expect("valid JSON report");

        // Assert
        assert_eq!(report["serialization"], "json");
        assert_eq!(report["ordering"], "canonical");
        assert_eq!(report["decision"], "conformant");
        assert_eq!(report["violations"], serde_json::json!([]));
        let issue = &report["analysis_issues"][0];
        assert_eq!(issue["code"], "analysis.unsupported-syntax");
        assert_eq!(issue["reason"], "syntax was proven dependency-neutral");
        assert_eq!(issue["affected_scope"], "crate");
        assert_eq!(issue["observation"]["outcome"], "dependency-neutral");
        assert_eq!(issue["policy_impact"]["outcome"], "none");
        assert_eq!(issue["policy_impact"]["rule_ids"], serde_json::json!([]));
    }

    fn empty_report() -> ValidationReport {
        ValidationReport {
            schema_version: "2".to_owned(),
            serialization: "text".to_owned(),
            ordering: "canonical".to_owned(),
            analysis_context: AnalysisContext {
                analysis_profile: AnalysisProfile::Compilation,
                package: "fixture".to_owned(),
                compilation_target: "bin:fixture".to_owned(),
                features: Vec::new(),
                cfg: Vec::new(),
                target_triple: "x86_64-unknown-linux-gnu".to_owned(),
                include: Vec::new(),
                exclude: Vec::new(),
            },
            modules: Vec::new(),
            module_declarations: Vec::new(),
            dependencies: Vec::new(),
            excluded_scopes: Vec::new(),
            violations: Vec::new(),
            policy_evaluation: PolicyEvaluation {
                dependency_outcome: "allowed".to_owned(),
                cycle_outcome: "acyclic".to_owned(),
                forbidden_match_handling: "all-matches".to_owned(),
                allowed_match_handling: "union".to_owned(),
                cycle_handling: "independent".to_owned(),
            },
            analysis_issues: Vec::new(),
            unmatched_patterns: Vec::new(),
            decision: ValidationDecision::Conformant,
            normalized_sdd_coverage: None,
        }
    }
}
