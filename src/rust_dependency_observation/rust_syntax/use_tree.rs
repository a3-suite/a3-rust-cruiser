use syn::UseTree;

/// One import of a `use` tree.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UseLeaf {
    /// The path of the imported item, or of the item whose content a glob imports.
    pub(crate) path: Vec<String>,
    /// The name the import binds, which a glob does not have.
    pub(crate) name: Option<String>,
    /// Whether the import reads `path` in the type namespace only, as a glob and `{self}` do.
    type_only: bool,
}

impl UseLeaf {
    /// The path to resolve. A final `self` keeps a value of the same name from being read.
    pub(crate) fn resolution_path(&self) -> Vec<String> {
        let mut path = self.path.clone();
        if self.type_only && !path.is_empty() {
            path.push("self".to_owned());
        }
        path
    }

    /// The path as it is written, except the `*` of a glob.
    pub(crate) fn reported_path(&self) -> Vec<String> {
        match self.name {
            Some(_) => self.resolution_path(),
            None => self.path.clone(),
        }
    }
}

/// Every import of `tree`, in source order.
pub(crate) fn use_leaves(tree: &UseTree) -> Vec<UseLeaf> {
    let mut leaves = Vec::new();
    collect_use_leaves(tree, Vec::new(), &mut leaves);
    leaves
}

fn collect_use_leaves(tree: &UseTree, prefix: Vec<String>, leaves: &mut Vec<UseLeaf>) {
    let (ident, name) = match tree {
        UseTree::Path(path) => {
            let mut next = prefix;
            next.push(path.ident.to_string());
            return collect_use_leaves(&path.tree, next, leaves);
        }
        UseTree::Group(group) => {
            for item in &group.items {
                collect_use_leaves(item, prefix.clone(), leaves);
            }
            return;
        }
        UseTree::Glob(_) => {
            leaves.push(UseLeaf {
                path: prefix,
                name: None,
                type_only: true,
            });
            return;
        }
        UseTree::Name(name) => (&name.ident, None),
        UseTree::Rename(rename) => (&rename.ident, Some(rename.rename.to_string())),
    };
    let type_only = ident == "self" && !prefix.is_empty();
    let mut path = prefix;
    if !type_only {
        path.push(ident.to_string());
    }
    leaves.push(UseLeaf {
        name: name.or_else(|| path.last().cloned()),
        path,
        type_only,
    });
}

#[cfg(test)]
mod tests {
    use super::use_leaves;

    #[test]
    fn should_list_every_import_with_its_path_name_and_namespace() {
        // Arrange
        let item: syn::ItemUse = syn::parse_str(
            "use crate::api::{self, self as renamed, Client as ClientAlias, Server, prelude::*};",
        )
        .expect("the use tree fixture must parse");

        // Act
        let leaves = use_leaves(&item.tree);

        // Assert
        let leaves = leaves
            .iter()
            .map(|leaf| {
                (
                    leaf.path.join("::"),
                    leaf.name.as_deref(),
                    leaf.resolution_path().join("::"),
                    leaf.reported_path().join("::"),
                )
            })
            .collect::<Vec<_>>();
        let expected = [
            (
                "crate::api",
                Some("api"),
                "crate::api::self",
                "crate::api::self",
            ),
            (
                "crate::api",
                Some("renamed"),
                "crate::api::self",
                "crate::api::self",
            ),
            (
                "crate::api::Client",
                Some("ClientAlias"),
                "crate::api::Client",
                "crate::api::Client",
            ),
            (
                "crate::api::Server",
                Some("Server"),
                "crate::api::Server",
                "crate::api::Server",
            ),
            (
                "crate::api::prelude",
                None,
                "crate::api::prelude::self",
                "crate::api::prelude",
            ),
        ]
        .map(|(path, name, resolution, reported)| {
            (
                path.to_owned(),
                name,
                resolution.to_owned(),
                reported.to_owned(),
            )
        });
        assert_eq!(leaves, expected);
    }
}
