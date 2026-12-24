mod error;
mod use_case;

#[cfg(test)]
pub(crate) use crate::boundary_evaluation::UnresolvedModuleAttribution;
pub(crate) use crate::boundary_evaluation::{
    AnalysisContext, AnalysisIssue, AnalysisProfile, BoundaryPolicy, BoundaryPolicyAssessment,
    BoundaryRule, BoundaryViolation, Dependency, DependencyKind, LoadedBoundaryPolicy,
    LogicalModule, ModuleDeclaration, NormalizedSddCoverage, NormalizedSddPolicy,
    NormalizedSddProvenance, NormalizedSddSourceArtifact, ObservedDependencyGraph,
    PolicyEvaluation, RuleKind, ScopedComponentAttribution, Severity, SourceEvidence, TargetScope,
    UnmatchedPattern, ValidationDecision, ValidationResult, ViolationKind, matches_pattern,
};
pub(crate) use error::{CruiserError, Result};
pub(crate) use use_case::{
    BoundaryPolicyInput, BoundaryPolicyLoader, DependencyObserver, PreparedBoundaryPolicy, validate,
};
