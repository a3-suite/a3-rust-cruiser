use std::collections::BTreeSet;

use super::known_names::known_external_crate;

/// The names that a path can use for an external crate from every module, unless the module binds
/// the name itself.
pub(crate) struct CrateNames {
    declared: BTreeSet<String>,
    root_aliases: BTreeSet<String>,
}

impl CrateNames {
    pub(crate) fn new(declared: BTreeSet<String>, root_aliases: BTreeSet<String>) -> Self {
        Self {
            declared,
            root_aliases,
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        known_external_crate(name) || self.declared.contains(name) || self.is_root_alias(name)
    }

    /// Whether the crate root binds `name` by `extern crate`.
    pub(crate) fn is_root_alias(&self, name: &str) -> bool {
        self.root_aliases.contains(name)
    }

    /// The crates that the manifest declares. Only these prove which crate a name stands for,
    /// because a root alias can give any crate the name of another.
    pub(crate) fn declared(&self) -> &BTreeSet<String> {
        &self.declared
    }
}
