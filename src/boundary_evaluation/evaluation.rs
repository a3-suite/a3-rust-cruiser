use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::model::{
    AnalysisContext, AnalysisIssue, AnalysisObservationOutcome, BoundaryPolicy, BoundaryRule,
    BoundaryViolation, Dependency, DependencyKind, ObservedDependencyGraph, PolicyEvaluation,
    PolicyImpact, RuleKind, UnmatchedPattern, ValidationDecision, ViolationKind,
};
use super::pattern::{matches_any, matches_pattern, matches_pattern_or_descendant};

pub fn evaluate(
    graph: &ObservedDependencyGraph,
    policy: &BoundaryPolicy,
) -> Vec<BoundaryViolation> {
    let mut violations = Vec::new();

    for dependency in &graph.dependencies {
        let forbidden: Vec<&BoundaryRule> = policy
            .rules
            .iter()
            .filter(|rule| rule.kind == RuleKind::Forbidden && matches_dependency(rule, dependency))
            .collect();
        let allowed: Vec<&BoundaryRule> = policy
            .rules
            .iter()
            .filter(|rule| {
                rule.kind == RuleKind::Allowed && matches_source(rule, dependency.source.as_str())
            })
            .filter(|rule| matches_kind(rule, dependency.kind))
            .collect();

        if !forbidden.is_empty() {
            for rule in forbidden {
                violations.push(violation(rule, dependency, ViolationKind::Forbidden, None));
            }
        } else if let Some(rule) = allowed.first()
            && !any_allows(&allowed, &dependency.target)
        {
            violations.push(violation(rule, dependency, ViolationKind::NotAllowed, None));
        }
    }

    for rule in policy
        .rules
        .iter()
        .filter(|rule| rule.kind == RuleKind::Circular)
    {
        for (edge, cycle) in circular_rule_cycles(graph, rule) {
            violations.push(violation(rule, edge, ViolationKind::Circular, Some(cycle)));
        }
    }

    violations.sort_by(BoundaryViolation::canonical_cmp);
    violations
}

pub fn summarize(violations: &[BoundaryViolation]) -> PolicyEvaluation {
    let has = |kind| violations.iter().any(|violation| violation.kind == kind);
    let dependency_outcome = if has(ViolationKind::Forbidden) {
        "forbidden"
    } else if has(ViolationKind::NotAllowed) {
        "not-allowed"
    } else {
        "allowed"
    };
    let cycle_outcome = if has(ViolationKind::Circular) {
        "circular"
    } else {
        "acyclic"
    };
    PolicyEvaluation {
        dependency_outcome: dependency_outcome.to_owned(),
        cycle_outcome: cycle_outcome.to_owned(),
        forbidden_match_handling: "all-matches".to_owned(),
        allowed_match_handling: "union".to_owned(),
        cycle_handling: "independent".to_owned(),
    }
}

/// Whether the union of the `allowed` rules that apply to a dependency permits `target`.
fn any_allows(allowed: &[&BoundaryRule], target: &str) -> bool {
    allowed.iter().any(|rule| matches_any(&rule.to, target))
}

/// Lists the patterns that match no observed module. A mismatch is not necessarily a mistake:
/// a policy shared across targets or features may name modules that this analysis does not have.
pub fn find_unmatched_patterns(
    policy: &BoundaryPolicy,
    context: &AnalysisContext,
    observed_module_ids: &BTreeSet<String>,
) -> Vec<UnmatchedPattern> {
    let rule_patterns = policy.rules.iter().flat_map(|rule| {
        let internal_targets = rule.to.iter().filter(|pattern| can_match_module(pattern));
        let fields = (rule.from.iter().map(|pattern| ("from", pattern)))
            .chain(internal_targets.map(|pattern| ("to", pattern)))
            .chain(rule.modules.iter().map(|pattern| ("modules", pattern)));
        fields.map(|(field, pattern)| (Some(&rule.id), field, pattern))
    });
    let includes = context.include.iter().map(|p| (None, "include", p));
    let excludes = context.exclude.iter().map(|p| (None, "exclude", p));
    rule_patterns
        .chain(includes)
        .chain(excludes)
        .filter(|(_, _, pattern)| {
            !observed_module_ids
                .iter()
                .any(|module_id| matches_pattern(pattern, module_id))
        })
        .map(|(rule_id, field, pattern)| UnmatchedPattern {
            rule_id: rule_id.cloned(),
            field,
            pattern: pattern.clone(),
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A `to` pattern that names an external crate matches no module by design.
fn can_match_module(pattern: &str) -> bool {
    matches!(pattern.split("::").next(), Some("crate" | "*" | "**"))
}

pub fn decide(possible_issue_count: usize, violation_count: usize) -> ValidationDecision {
    if violation_count > 0 {
        ValidationDecision::NonConformant
    } else if possible_issue_count > 0 {
        ValidationDecision::Indeterminate
    } else {
        ValidationDecision::Conformant
    }
}

pub fn assess_policy_impact(issues: &mut [AnalysisIssue], policy: &BoundaryPolicy) {
    for issue in issues {
        issue.policy_impact = match issue.observation.outcome {
            AnalysisObservationOutcome::DependencyNeutral => PolicyImpact::none(),
            AnalysisObservationOutcome::ComponentAttributionUnresolved => {
                issue.policy_impact.clone()
            }
            AnalysisObservationOutcome::UnresolvedDependencyCandidate
            | AnalysisObservationOutcome::AnalysisContextUnresolved => {
                let mut rule_ids = match issue.observation.source_module.as_deref() {
                    Some(source) => policy_impact_rule_ids(issue, source, policy),
                    None => policy
                        .rules
                        .iter()
                        .filter(|rule| issue_kind_can_match(issue, rule))
                        .map(|rule| rule.id.clone())
                        .collect(),
                };
                rule_ids.sort();
                rule_ids.dedup();
                if rule_ids.is_empty() {
                    PolicyImpact::none()
                } else {
                    PolicyImpact::possible(rule_ids)
                }
            }
        };
    }
}

fn policy_impact_rule_ids(
    issue: &AnalysisIssue,
    source: &str,
    policy: &BoundaryPolicy,
) -> Vec<String> {
    let source_can_match = |patterns: &[String]| {
        patterns.iter().any(|pattern| {
            if issue.observation.includes_descendant_modules {
                matches_pattern_or_descendant(pattern, source)
            } else {
                matches_pattern(pattern, source)
            }
        })
    };
    let target_can_match = |patterns: &[String]| {
        issue.observation.candidate_targets.is_empty()
            || issue
                .observation
                .candidate_targets
                .iter()
                .any(|target| matches_any(patterns, target))
    };
    let mut ids = policy
        .rules
        .iter()
        .filter(|rule| rule.kind == RuleKind::Forbidden)
        .filter(|rule| source_can_match(&rule.from) && issue_kind_can_match(issue, rule))
        .filter(|rule| target_can_match(&rule.to))
        .map(|rule| rule.id.clone())
        .collect::<Vec<_>>();

    let allowed = policy
        .rules
        .iter()
        .filter(|rule| rule.kind == RuleKind::Allowed)
        .filter(|rule| source_can_match(&rule.from) && issue_kind_can_match(issue, rule))
        .collect::<Vec<_>>();
    if !allowed.is_empty() {
        let may_be_rejected = issue.observation.candidate_targets.is_empty()
            || issue
                .observation
                .candidate_targets
                .iter()
                .any(|target| !any_allows(&allowed, target));
        if may_be_rejected {
            ids.extend(allowed.into_iter().map(|rule| rule.id.clone()));
        }
    }

    ids.extend(
        policy
            .rules
            .iter()
            .filter(|rule| rule.kind == RuleKind::Circular)
            .filter(|rule| issue_kind_can_match(issue, rule))
            .filter(|rule| source_can_match(&rule.modules) && target_can_match(&rule.modules))
            .map(|rule| rule.id.clone()),
    );
    ids
}

fn issue_kind_can_match(issue: &AnalysisIssue, rule: &BoundaryRule) -> bool {
    issue.observation.dependency_kinds.is_empty()
        || rule.dependency_kinds.is_empty()
        || issue
            .observation
            .dependency_kinds
            .iter()
            .any(|kind| rule.dependency_kinds.contains(kind))
}

fn violation(
    rule: &BoundaryRule,
    dependency: &Dependency,
    kind: ViolationKind,
    cycle_path: Option<Vec<String>>,
) -> BoundaryViolation {
    BoundaryViolation {
        kind,
        rule_id: rule.id.clone(),
        severity: rule.severity,
        source: dependency.source.clone(),
        target: dependency.target.clone(),
        dependency_kind: dependency.kind,
        evidence: dependency.evidence.clone(),
        cycle_path,
    }
}

fn matches_dependency(rule: &BoundaryRule, dependency: &Dependency) -> bool {
    matches_source(rule, dependency.source.as_str())
        && matches_any(&rule.to, dependency.target.as_str())
        && matches_kind(rule, dependency.kind)
}

fn matches_source(rule: &BoundaryRule, source: &str) -> bool {
    matches_any(&rule.from, source)
}

fn matches_kind(rule: &BoundaryRule, kind: DependencyKind) -> bool {
    rule.dependency_kinds.is_empty() || rule.dependency_kinds.contains(&kind)
}

fn circular_rule_cycles<'a>(
    graph: &'a ObservedDependencyGraph,
    rule: &BoundaryRule,
) -> Vec<(&'a Dependency, Vec<String>)> {
    let nodes: BTreeSet<&str> = graph
        .modules
        .iter()
        .map(|module| module.id.as_str())
        .filter(|id| matches_any(&rule.modules, id))
        .collect();
    let edges = dependency_edges(graph.dependencies.iter().filter(|dependency| {
        nodes.contains(dependency.source.as_str())
            && nodes.contains(dependency.target.as_str())
            && matches_kind(rule, dependency.kind)
    }));
    shortest_cycles(&edges, |source, target| source != target)
}

/// The first observed dependency of each source and target module.
pub(super) type DependencyEdges<'a> = BTreeMap<&'a str, BTreeMap<&'a str, &'a Dependency>>;

pub(super) fn dependency_edges<'a>(
    dependencies: impl Iterator<Item = &'a Dependency>,
) -> DependencyEdges<'a> {
    let mut edges = DependencyEdges::new();
    for dependency in dependencies {
        edges
            .entry(&dependency.source)
            .or_default()
            .entry(&dependency.target)
            .or_insert(dependency);
    }
    edges
}

/// Finds, for each edge that `is_reported` selects and that closes a cycle, the shortest such
/// cycle, paired with the first edge of its canonical path. Enumerating every simple cycle would
/// grow exponentially with the number of modules that depend on each other.
pub(super) fn shortest_cycles<'a>(
    edges: &DependencyEdges<'a>,
    is_reported: impl Fn(&str, &str) -> bool,
) -> Vec<(&'a Dependency, Vec<String>)> {
    let mut cycles = BTreeSet::new();
    for (&source, targets) in edges {
        for &target in targets.keys() {
            if is_reported(source, target)
                && let Some(path) = shortest_path(edges, target, source)
            {
                cycles.insert(canonical_cycle(path));
            }
        }
    }
    cycles
        .into_iter()
        .map(|cycle| (edges[cycle[0].as_str()][cycle[1].as_str()], cycle))
        .collect()
}

fn shortest_path<'a>(
    edges: &DependencyEdges<'a>,
    from: &'a str,
    to: &'a str,
) -> Option<Vec<String>> {
    let mut previous = BTreeMap::from([(from, from)]);
    let mut queue = VecDeque::from([from]);
    while let Some(current) = queue.pop_front() {
        if current == to {
            let mut path = vec![to.to_owned()];
            let mut node = to;
            while node != from {
                node = previous[node];
                path.push(node.to_owned());
            }
            path.reverse();
            return Some(path);
        }
        for &next in edges.get(current).into_iter().flat_map(BTreeMap::keys) {
            if !previous.contains_key(next) {
                previous.insert(next, current);
                queue.push_back(next);
            }
        }
    }
    None
}

/// Closes a path of distinct modules into a cycle that starts at the smallest one, so that every
/// rotation of the cycle reads the same.
fn canonical_cycle(mut path: Vec<String>) -> Vec<String> {
    let smallest = (0..path.len())
        .min_by_key(|&index| &path[index])
        .unwrap_or(0);
    path.rotate_left(smallest);
    path.extend(path.first().cloned());
    path
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::model::{
        AnalysisContext, AnalysisIssue, AnalysisProfile, BoundaryPolicy, BoundaryRule, Dependency,
        DependencyKind, LogicalModule, ObservedDependencyGraph, PolicyImpactOutcome, RuleKind,
        Severity, SourceEvidence, TargetScope, ValidationDecision, ViolationKind,
    };
    use super::{assess_policy_impact, decide, evaluate, summarize};

    #[test]
    fn should_keep_dependency_neutral_issues_conformant() {
        // Arrange
        let mut issues = vec![AnalysisIssue::dependency_neutral(
            "analysis.unsupported-syntax",
            "syntax was proven dependency-neutral",
            "crate",
            Some("crate".to_owned()),
            None,
        )];

        // Act
        assess_policy_impact(&mut issues, &BoundaryPolicy { rules: Vec::new() });
        let possible_issue_count = issues
            .iter()
            .filter(|issue| issue.policy_impact.outcome == PolicyImpactOutcome::Possible)
            .count();

        // Assert
        assert_eq!(issues[0].policy_impact.outcome, PolicyImpactOutcome::None);
        assert_eq!(
            decide(possible_issue_count, 0),
            ValidationDecision::Conformant
        );
    }

    #[test]
    fn should_report_a_canonical_cycle_path_for_a_circular_rule() {
        // Arrange
        let mut graph = graph_with_dependency("crate::application", "crate::infrastructure");
        graph.dependencies.push(Dependency {
            candidate_id: "reverse".to_owned(),
            source: "crate::infrastructure".to_owned(),
            target: "crate::application".to_owned(),
            kind: DependencyKind::PathReference,
            target_scope: TargetScope::InternalModule,
            evidence: SourceEvidence {
                path: "src/infrastructure.rs".to_owned(),
                line: 1,
                column: 1,
            },
        });
        let policy = BoundaryPolicy {
            rules: vec![BoundaryRule {
                id: "circular-core-modules".to_owned(),
                kind: RuleKind::Circular,
                severity: Severity::Error,
                from: Vec::new(),
                to: Vec::new(),
                modules: vec!["crate::**".to_owned()],
                dependency_kinds: Vec::new(),
            }],
        };

        // Act
        let violations = evaluate(&graph, &policy);
        let evaluation = summarize(&violations);

        // Assert
        assert_eq!(evaluation.cycle_outcome, "circular");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].kind, ViolationKind::Circular);
        assert_eq!(
            violations[0]
                .cycle_path
                .as_ref()
                .map(|path| path.join(" -> ")),
            Some("crate::application -> crate::infrastructure -> crate::application".to_owned())
        );
    }

    #[test]
    fn should_keep_dependency_outcome_within_the_contract_value_set() {
        // Arrange
        let mut graph = graph_with_dependency("crate::application", "crate::infrastructure");
        graph.modules.push(LogicalModule {
            id: "crate::domain".to_owned(),
            source_paths: vec!["src/domain.rs".to_owned()],
        });
        graph.dependencies.push(Dependency {
            candidate_id: "allowed".to_owned(),
            source: "crate::application".to_owned(),
            target: "crate::domain".to_owned(),
            kind: DependencyKind::Import,
            target_scope: TargetScope::InternalModule,
            evidence: SourceEvidence {
                path: "src/application.rs".to_owned(),
                line: 2,
                column: 1,
            },
        });
        let policy = BoundaryPolicy {
            rules: vec![BoundaryRule {
                id: "allowed-application-domain".to_owned(),
                kind: RuleKind::Allowed,
                severity: Severity::Warning,
                from: vec!["crate::application".to_owned()],
                to: vec!["crate::domain".to_owned()],
                modules: Vec::new(),
                dependency_kinds: Vec::new(),
            }],
        };

        // Act
        let evaluation = summarize(&evaluate(&graph, &policy));

        // Assert
        assert_eq!(evaluation.dependency_outcome, "not-allowed");
    }

    #[test]
    fn should_filter_circular_rule_edges_by_dependency_kind() {
        // Arrange
        let mut graph = graph_with_dependency("crate::application", "crate::infrastructure");
        graph.dependencies.push(Dependency {
            candidate_id: "reverse".to_owned(),
            source: "crate::infrastructure".to_owned(),
            target: "crate::application".to_owned(),
            kind: DependencyKind::PathReference,
            target_scope: TargetScope::InternalModule,
            evidence: SourceEvidence {
                path: "src/infrastructure.rs".to_owned(),
                line: 1,
                column: 1,
            },
        });
        let policy = BoundaryPolicy {
            rules: vec![BoundaryRule {
                id: "circular-paths-only".to_owned(),
                kind: RuleKind::Circular,
                severity: Severity::Error,
                from: Vec::new(),
                to: Vec::new(),
                modules: vec!["crate::**".to_owned()],
                dependency_kinds: vec![DependencyKind::PathReference],
            }],
        };

        // Act
        let violations = evaluate(&graph, &policy);
        let evaluation = summarize(&violations);

        // Assert
        assert_eq!(evaluation.cycle_outcome, "acyclic");
        assert!(violations.is_empty());
    }

    fn graph_with_dependency(source: &str, target: &str) -> ObservedDependencyGraph {
        ObservedDependencyGraph {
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
            modules: vec![
                LogicalModule {
                    id: source.to_owned(),
                    source_paths: vec!["src/application.rs".to_owned()],
                },
                LogicalModule {
                    id: target.to_owned(),
                    source_paths: vec!["src/provider.rs".to_owned()],
                },
            ],
            module_declarations: Vec::new(),
            dependencies: vec![Dependency {
                candidate_id: "candidate".to_owned(),
                source: source.to_owned(),
                target: target.to_owned(),
                kind: DependencyKind::Import,
                target_scope: TargetScope::InternalModule,
                evidence: SourceEvidence {
                    path: "src/application.rs".to_owned(),
                    line: 1,
                    column: 1,
                },
            }],
            excluded_scopes: Vec::new(),
            observed_module_ids: BTreeSet::new(),
        }
    }
}
