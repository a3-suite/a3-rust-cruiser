mod loader;
pub(crate) mod normalized_sdd;
mod yaml;

pub(crate) use loader::ProjectBoundaryPolicyLoader;

/// merge key（`<<`）は展開せず通常のキーとして扱い、未知のフィールドとして拒否する。
/// `null` は文字列フィールドでは文字列 `"null"` として受理する。どちらも serde-saphyr の既定と異なる。
fn parse_yaml<T: serde::de::DeserializeOwned>(content: &str) -> Result<T, serde_saphyr::Error> {
    serde_saphyr::from_str_with_options(
        content,
        serde_saphyr::options! {
            merge_keys: serde_saphyr::options::MergeKeyPolicy::AsOrdinary,
            null_as_string: true,
        },
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::parse_yaml;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Rule {
        id: String,
    }

    #[test]
    fn should_reject_merge_key_as_unknown_field() {
        let result = parse_yaml::<BTreeMap<String, Rule>>("base: &b {id: a}\nrule:\n  <<: *b\n");
        assert!(result.is_err());
    }

    #[test]
    fn should_read_null_as_string_for_string_field() {
        let rule: Rule = parse_yaml("id: null\n").expect("null should be read as a string");
        assert_eq!(rule.id, "null");
    }
}
