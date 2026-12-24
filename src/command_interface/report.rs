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
    pub effective_features: Vec<String>,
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
    graph.dependencies.sort_by(Dependency::canonical_cmp);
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
        effective_features: graph.effective_features,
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
        "analysis_context": analysis_context_value(&report.analysis_context, &report.effective_features),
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

fn analysis_context_value(context: &AnalysisContext, effective_features: &[String]) -> Value {
    json!({
        "analysis_profile": context.analysis_profile.as_str(),
        "package": context.package,
        "compilation_target": context.compilation_target,
        "features": context.features,
        "no_default_features": context.no_default_features,
        "effective_features": effective_features,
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
    let mut output = TextOutput::default();
    output.push_line(&format!("schema_version: {}", report.schema_version));
    output.push_line(&format!("serialization: {}", report.serialization));
    output.push_line(&format!("ordering: {}", report.ordering));
    output.push_line(&format!("decision: {}", decision_name(report.decision)));
    output.push_line(&format!(
        "analysis_profile: {}",
        report.analysis_context.analysis_profile.as_str()
    ));
    output.push_line(&format!("package: {}", report.analysis_context.package));
    output.push_line(&format!(
        "compilation_target: {}",
        report.analysis_context.compilation_target
    ));
    output.push_line(&format!(
        "target_triple: {}",
        report.analysis_context.target_triple
    ));
    output.push_line("features:");
    for feature in &report.analysis_context.features {
        output.push_line(&format!("  - {feature}"));
    }
    output.push_line(&format!(
        "no_default_features: {}",
        report.analysis_context.no_default_features
    ));
    output.push_line("effective_features:");
    for feature in &report.effective_features {
        output.push_line(&format!("  - {feature}"));
    }
    output.push_line("cfg:");
    for cfg in &report.analysis_context.cfg {
        output.push_line(&format!("  - {cfg}"));
    }
    output.push_line("include:");
    for include in &report.analysis_context.include {
        output.push_line(&format!("  - {include}"));
    }
    output.push_line("exclude:");
    for exclude in &report.analysis_context.exclude {
        output.push_line(&format!("  - {exclude}"));
    }
    output.push_line("modules:");
    for module in &report.modules {
        output.push_line(&format!("  - {}", module.id));
    }
    output.push_line("module_declarations:");
    for declaration in &report.module_declarations {
        output.push_line(&format!(
            "  - {} -> {} [{}:{}:{}]",
            declaration.parent,
            declaration.child,
            declaration.evidence.path,
            declaration.evidence.line,
            declaration.evidence.column
        ));
    }
    output.push_line("dependencies:");
    for dependency in &report.dependencies {
        output.push_line(&format!(
            "  - {} -> {} ({}, {}) [{}:{}:{}]",
            dependency.source,
            dependency.target,
            dependency.kind.as_str(),
            target_scope_name(dependency.target_scope),
            dependency.evidence.path,
            dependency.evidence.line,
            dependency.evidence.column
        ));
    }
    output.push_line("excluded_scopes:");
    for scope in &report.excluded_scopes {
        output.push_line(&format!("  - {scope}"));
    }
    output.push_line("violations:");
    for violation in &report.violations {
        output.push_line(&format!(
            "  - {} {} {} -> {} ({}, {}) [{}:{}:{}]",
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
            output.push_line(&format!("    cycle_path: {}", cycle_path.join(" -> ")));
        }
    }
    output.push_line("analysis_issues:");
    for issue in &report.analysis_issues {
        output.push_line(&format!(
            "  - {} [{}] {}",
            issue.code, issue.affected_scope, issue.reason
        ));
        output.push_line(&format!(
            "    observation: {}",
            issue.observation.outcome.as_str()
        ));
        if let Some(source_module) = &issue.observation.source_module {
            output.push_line(&format!("    source_module: {source_module}"));
        }
        if let Some(evidence) = &issue.observation.evidence {
            output.push_line(&format!(
                "    evidence: {}:{}:{}",
                evidence.path, evidence.line, evidence.column
            ));
        }
        output.push_line(&format!(
            "    candidate_targets: [{}]",
            issue.observation.candidate_targets.join(", ")
        ));
        output.push_line(&format!(
            "    dependency_kinds: [{}]",
            issue
                .observation
                .dependency_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        output.push_line(&format!(
            "    policy_impact: {} [{}]",
            issue.policy_impact.outcome.as_str(),
            issue.policy_impact.rule_ids.join(", ")
        ));
    }
    output.push_line("unmatched_patterns:");
    for unmatched in &report.unmatched_patterns {
        let rule = (unmatched.rule_id.as_ref()).map_or(String::new(), |id| format!(" [{id}]"));
        output.push_line(&format!(
            "  - {} {}{rule}",
            unmatched.field, unmatched.pattern
        ));
    }
    if let Some(coverage) = &report.normalized_sdd_coverage {
        output.push_line("normalized_sdd_coverage:");
        output.push_line("  source_provenance:");
        output.push_line(&format!(
            "    producer: {}",
            coverage.source_provenance.producer
        ));
        output.push_line("    artifacts:");
        for artifact in &coverage.source_provenance.artifacts {
            output.push_line(&format!(
                "      - {} v{} [{}] {}",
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
        output.push_line("  covered_modules:");
        for module in &coverage.covered_modules {
            output.push_line(&format!("    - {module}"));
        }
        output.push_line("  unresolved_modules:");
        for unresolved in &coverage.unresolved_modules {
            output.push_line(&format!(
                "    - {} [{}] {}",
                unresolved.module_id,
                unresolved.observed_file_paths.join(", "),
                unresolved.reason
            ));
        }
    }
    output.push_line(&format!(
        "policy_evaluation: dependency={} cycle={} forbidden={} allowed={} circular={}",
        report.policy_evaluation.dependency_outcome,
        report.policy_evaluation.cycle_outcome,
        report.policy_evaluation.forbidden_match_handling,
        report.policy_evaluation.allowed_match_handling,
        report.policy_evaluation.cycle_handling
    ));
    output.0
}

#[derive(Default)]
struct TextOutput(String);

impl TextOutput {
    /// Values such as cfg names, patterns, and paths may hold line breaks, which would otherwise
    /// forge report lines.
    fn push_line(&mut self, line: &str) {
        for character in line.chars() {
            if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                self.0.extend(character.escape_default());
            } else {
                self.0.push(character);
            }
        }
        self.0.push('\n');
    }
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
                no_default_features: false,
                cfg: Vec::new(),
                target_triple: "x86_64-unknown-linux-gnu".to_owned(),
                include: Vec::new(),
                exclude: Vec::new(),
            },
            effective_features: Vec::new(),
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
                effective_features: Vec::new(),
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
                no_default_features: false,
                cfg: Vec::new(),
                target_triple: "x86_64-unknown-linux-gnu".to_owned(),
                include: Vec::new(),
                exclude: Vec::new(),
            },
            effective_features: Vec::new(),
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
