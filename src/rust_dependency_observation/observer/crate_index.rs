use std::collections::{BTreeMap, BTreeSet};

use super::super::rust_syntax::CrateNames;
use super::ModuleRecord;

/// What every module of the observed crate can look up. It is built after the macros are expanded,
/// because an expansion can add modules and names.
pub(super) struct CrateIndex<'a> {
    pub(super) records: &'a BTreeMap<String, ModuleRecord>,
    pub(super) crate_names: CrateNames,
    /// The names that the crate root binds by `extern crate self as`.
    pub(super) self_crate_aliases: BTreeSet<String>,
}

impl<'a> CrateIndex<'a> {
    pub(super) fn new(
        records: &'a BTreeMap<String, ModuleRecord>,
        external_crates: BTreeSet<String>,
    ) -> Self {
        let root_variants = || {
            records
                .get("crate")
                .into_iter()
                .flat_map(|root| &root.variants)
        };
        Self {
            records,
            crate_names: CrateNames::new(
                external_crates,
                root_variants()
                    .flat_map(|variant| variant.external_crate_aliases.iter().cloned())
                    .collect(),
            ),
            self_crate_aliases: root_variants()
                .flat_map(|variant| variant.self_crate_aliases.iter().cloned())
                .collect(),
        }
    }

    pub(super) fn contains_module(&self, id: &str) -> bool {
        self.records.contains_key(id)
    }
}
