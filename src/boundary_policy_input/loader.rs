use std::path::Path;

use crate::boundary_validation::{
    BoundaryPolicyAssessment, BoundaryPolicyInput, BoundaryPolicyLoader, LoadedBoundaryPolicy,
    Result,
};

use super::{normalized_sdd, yaml};

pub(crate) struct ProjectBoundaryPolicyLoader;

impl BoundaryPolicyLoader for ProjectBoundaryPolicyLoader {
    fn load(
        &self,
        input: &BoundaryPolicyInput,
        project_root: &Path,
    ) -> Result<LoadedBoundaryPolicy> {
        match input {
            BoundaryPolicyInput::Yaml { path } => Ok(LoadedBoundaryPolicy {
                policy: yaml::load(path)?,
                analysis_issues: Vec::new(),
                assessment: BoundaryPolicyAssessment::None,
            }),
            BoundaryPolicyInput::ResolvedImplementationAttribution { path } => {
                let content = normalized_sdd::read(path)?;
                normalized_sdd::load(&content, project_root)
                    .map_err(|error| error.with_context(input.source_context()))
            }
        }
    }
}
