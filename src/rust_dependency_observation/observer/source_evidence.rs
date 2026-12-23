use std::path::Path;

use proc_macro2::LineColumn;

use super::Observer;
use crate::boundary_validation::SourceEvidence;

impl Observer {
    pub(super) fn evidence(&self, path: &Path, start: LineColumn) -> SourceEvidence {
        SourceEvidence {
            path: self.relative_path(path),
            line: start.line,
            // proc-macro2 counts columns in characters from zero.
            column: start.column + 1,
        }
    }

    pub(super) fn relative_path(&self, path: &Path) -> String {
        path.strip_prefix(&self.project_root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/")
    }
}
