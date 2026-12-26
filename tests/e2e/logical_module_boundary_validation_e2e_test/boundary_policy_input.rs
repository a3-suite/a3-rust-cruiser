// contract_id: contract.logical-module-boundary.boundary-policy-input
// flow_id: logical-module-boundary-policy-input

use super::*;

#[test]
fn should_resolved_attribution_is_exclusive_with_other_policy_sources() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-exclusive-input");
    write_resolved_implementation_attribution(&fixture);

    // Act
    let output = run_resolved_attribution_check(&fixture, &["--policy", "policy.yaml"]);

    // Assert
    assert_execution_failure(&output, "boundary policy inputs are mutually exclusive");
}

#[test]
fn should_public_resolved_implementation_attribution_is_accepted() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-public-input");
    write_resolved_implementation_attribution(&fixture);

    // Act
    let report = completed_json(
        &run_resolved_attribution_check(&fixture, &["--include", "crate"]),
        0,
    );

    // Assert
    assert_eq!(report["decision"], "conformant");
    assert_eq!(
        report["normalized_sdd_coverage"]["source_provenance"]["producer"],
        "owner-resolved-current-family"
    );
    assert_eq!(
        report["normalized_sdd_coverage"]["covered_modules"],
        serde_json::json!(["crate"])
    );
    assert_eq!(
        report["normalized_sdd_coverage"]["unresolved_modules"],
        serde_json::json!([])
    );
    assert_provenance_artifacts(&report);
    assert_eq!(
        report["analysis_context"]["include"],
        serde_json::json!(["crate"])
    );
}

#[test]
fn should_public_resolved_attribution_accept_multiple_scopes_and_artifacts() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-multiple-scopes");
    fixture.write(
        "src/main.rs",
        "mod provider;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n",
    );
    fixture.write("src/provider.rs", "pub struct Provider;\n");
    let attribution = resolved_implementation_attribution(&fixture)
        .replace("scope_path: fixture", "scope_path: scope-a")
        .replace("canonical_scope: fixture", "canonical_scope: scope-a")
        .replace(
            "    - dsl_name: physical-structure\n",
            "    - dsl_name: logical-structure\n      version: 2\n      artifact_identity:\n        axes:\n          scope_path: scope-b\n      sha256: dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\n    - dsl_name: projection\n      version: 2\n      artifact_identity:\n        axes:\n          scope_path: scope-b\n      sha256: eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\n    - dsl_name: physical-structure\n",
        )
        .replace(
            "file_attributions:\n  - observed_file_path: src/main.rs\n    canonical_scope: scope-a\n    component_id: application\n    element_id: main",
            "file_attributions:\n  - observed_file_path: src/main.rs\n    canonical_scope: scope-a\n    component_id: application\n    element_id: main\n  - observed_file_path: src/provider.rs\n    canonical_scope: scope-b\n    component_id: provider\n    element_id: provider-file",
        )
        .replace(
            "scope_dependencies: []",
            "scope_dependencies:\n  - from_scope: scope-a\n    to_scope: scope-b\n    contract_refs:\n      - contract_id: contract.example",
        );
    fixture.write("resolved-implementation-attribution.sdd.yml", &attribution);

    // Act
    let report = completed_json(&run_resolved_attribution_check(&fixture, &[]), 0);
    let artifacts = report["normalized_sdd_coverage"]["source_provenance"]["artifacts"]
        .as_array()
        .expect("provenance artifacts array");

    // Assert
    assert_eq!(report["decision"], "conformant");
    assert_eq!(artifacts.len(), 5);
    assert_provenance_artifacts(&report);
    let identities: Vec<(&str, &str)> = artifacts
        .iter()
        .map(|artifact| {
            (
                artifact["dsl_name"].as_str().expect("DSL name"),
                artifact["artifact_identity"]["axes"]["scope_path"]
                    .as_str()
                    .unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        identities,
        [
            ("logical-structure", "scope-a"),
            ("logical-structure", "scope-b"),
            ("physical-structure", ""),
            ("projection", "scope-a"),
            ("projection", "scope-b"),
        ]
    );
    assert_eq!(
        report["normalized_sdd_coverage"]["covered_modules"],
        serde_json::json!(["crate", "crate::provider"])
    );
    assert_eq!(
        report["normalized_sdd_coverage"]["unresolved_modules"],
        serde_json::json!([])
    );

    // Arrange
    let no_edge_fixture = TempFixture::new("resolved-attribution-missing-scope-edge");
    no_edge_fixture.write(
        "src/main.rs",
        "mod provider;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n",
    );
    no_edge_fixture.write("src/provider.rs", "pub struct Provider;\n");
    no_edge_fixture.write(
        "resolved-implementation-attribution.sdd.yml",
        &attribution.replace(
            "scope_dependencies:\n  - from_scope: scope-a\n    to_scope: scope-b\n    contract_refs:\n      - contract_id: contract.example",
            "scope_dependencies: []",
        ),
    );

    // Act
    let report_without_edge =
        completed_json(&run_resolved_attribution_check(&no_edge_fixture, &[]), 1);

    // Assert
    assert_eq!(report_without_edge["decision"], "non-conformant");
}

#[test]
fn should_public_resolved_attribution_is_indeterminate_when_unresolved() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-public-unresolved");
    let content = resolved_implementation_attribution(&fixture).replacen(
        "file_attributions:\n  - observed_file_path: src/main.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: main",
        "file_attributions: []",
        1,
    );
    fixture.write("resolved-implementation-attribution.sdd.yml", &content);

    // Act
    let report = completed_json(&run_resolved_attribution_check(&fixture, &[]), 2);

    // Assert
    assert_eq!(report["decision"], "indeterminate");
    assert_eq!(
        report["normalized_sdd_coverage"]["unresolved_modules"][0]["module_id"],
        "crate"
    );
    let unresolved = &report["normalized_sdd_coverage"]["unresolved_modules"][0];
    assert_eq!(
        unresolved["observed_file_paths"],
        serde_json::json!(["src/main.rs"])
    );
    assert!(
        unresolved["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );
}

#[test]
fn should_public_resolved_attribution_path_module_is_indeterminate() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-public-path-module");
    fixture.write(
        "src/main.rs",
        "#[path = \"restricted.rs\"]\nmod restricted;\nmod provider;\nfn main() {}\n",
    );
    fixture.write("src/restricted.rs", "use crate::provider::Thing;\n");
    fixture.write("src/provider.rs", "pub struct Thing;\n");
    let content = resolved_implementation_attribution(&fixture).replacen(
        "component_dependencies: []",
        "  - observed_file_path: src/restricted.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: restricted\n  - observed_file_path: src/provider.rs\n    canonical_scope: fixture\n    component_id: provider\n    element_id: provider\ncomponent_dependencies: []",
        1,
    );
    fixture.write("resolved-implementation-attribution.sdd.yml", &content);

    // Act
    let report = completed_json(&run_resolved_attribution_check(&fixture, &[]), 2);

    // Assert
    assert_eq!(report["decision"], "indeterminate");
    assert_eq!(
        report["normalized_sdd_coverage"]["unresolved_modules"][0]["module_id"],
        "crate::restricted"
    );
}

#[test]
fn should_public_resolved_attribution_forbidden_scope_edge_is_non_conformant() {
    // Arrange
    let fixture = TempFixture::new("resolved-attribution-public-forbidden");
    fixture.write(
        "src/main.rs",
        "mod provider;\nuse crate::provider::Thing;\nfn main() { let _ = Thing; }\n",
    );
    fixture.write("src/provider.rs", "pub struct Thing;\n");
    let content = resolved_implementation_attribution(&fixture)
        .replace("canonical_scope: fixture", "canonical_scope: scope-a")
        .replacen(
            "component_dependencies: []",
            "  - observed_file_path: src/provider.rs\n    canonical_scope: scope-b\n    component_id: provider\n    element_id: provider\ncomponent_dependencies: []",
            1,
        );
    fixture.write("resolved-implementation-attribution.sdd.yml", &content);

    // Act
    let report = completed_json(&run_resolved_attribution_check(&fixture, &[]), 1);

    // Assert
    assert_eq!(report["decision"], "non-conformant");
}

#[test]
fn should_invalid_resolved_attribution_is_rejected_before_analysis() {
    // Arrange
    let cases = [
        ("malformed", "invalid resolved attribution YAML"),
        (
            "unknown-version",
            "unsupported resolved attribution version: 9",
        ),
        (
            "unknown-name",
            "unexpected resolved attribution name: unknown-attribution",
        ),
        ("provenance-mismatch", "unsupported provenance version"),
        ("legacy-contracts-field", "unknown field `contracts`"),
        ("legacy-coverage-field", "unknown field `coverage`"),
        (
            "missing-component-dependencies",
            "missing field `component_dependencies`",
        ),
        (
            "missing-scope-dependencies",
            "missing field `scope_dependencies`",
        ),
        ("empty-file-scope", "canonical scope must not be empty"),
        ("empty-component-id", "component ID must not be empty"),
        ("empty-element-id", "element ID must not be empty"),
        (
            "empty-component-dependency-scope",
            "component dependency scope must not be empty",
        ),
        (
            "empty-component-dependency-source",
            "component dependency source must not be empty",
        ),
        (
            "empty-component-dependency-target",
            "component dependency target must not be empty",
        ),
        (
            "empty-scope-dependency-source",
            "scope dependency source must not be empty",
        ),
        (
            "empty-scope-dependency-target",
            "scope dependency target must not be empty",
        ),
        ("legacy-contract-subject-ref", "unknown field `subject_ref`"),
        (
            "empty-contract-id",
            "scope dependency contract ID must not be empty",
        ),
        (
            "empty-contract-refs",
            "normalized scope dependency requires at least one contract reference",
        ),
    ];

    // Act
    let outputs = cases.map(|(label, expected)| {
        let fixture = TempFixture::new(label);
        let valid = resolved_implementation_attribution(&fixture);
        let content = match label {
            "malformed" => "not: [valid".to_owned(),
            "unknown-version" => valid.replacen("version: 1", "version: 9", 1),
            "unknown-name" => valid.replacen(
                "name: resolved-implementation-attribution",
                "name: unknown-attribution",
                1,
            ),
            "provenance-mismatch" => valid.replacen(
                "    - dsl_name: logical-structure\n      version: 2",
                "    - dsl_name: logical-structure\n      version: 9",
                1,
            ),
            "legacy-contracts-field" => {
                valid.replacen("source_provenance:", "contracts: {}\nsource_provenance:", 1)
            }
            "legacy-coverage-field" => {
                valid.replacen("file_attributions:", "coverage: {}\nfile_attributions:", 1)
            }
            "missing-component-dependencies" => {
                valid.replacen("component_dependencies: []\n", "", 1)
            }
            "missing-scope-dependencies" => valid.replacen("scope_dependencies: []\n", "", 1),
            "empty-file-scope" => {
                valid.replacen("canonical_scope: fixture", "canonical_scope: ''", 1)
            }
            "empty-component-id" => {
                valid.replacen("component_id: application", "component_id: ''", 1)
            }
            "empty-element-id" => valid.replacen("element_id: main", "element_id: ''", 1),
            "empty-component-dependency-scope" => valid.replacen(
                "component_dependencies: []",
                "component_dependencies:\n  - canonical_scope: ''\n    from_component_id: application\n    to_component_id: provider",
                1,
            ),
            "empty-component-dependency-source" => valid.replacen(
                "component_dependencies: []",
                "component_dependencies:\n  - canonical_scope: fixture\n    from_component_id: ''\n    to_component_id: provider",
                1,
            ),
            "empty-component-dependency-target" => valid.replacen(
                "component_dependencies: []",
                "component_dependencies:\n  - canonical_scope: fixture\n    from_component_id: application\n    to_component_id: ''",
                1,
            ),
            "empty-scope-dependency-source" => valid.replacen(
                "scope_dependencies: []",
                "scope_dependencies:\n  - from_scope: ''\n    to_scope: scope-b\n    contract_refs:\n      - contract_id: contract.example",
                1,
            ),
            "empty-scope-dependency-target" => valid.replacen(
                "scope_dependencies: []",
                "scope_dependencies:\n  - from_scope: fixture\n    to_scope: ''\n    contract_refs:\n      - contract_id: contract.example",
                1,
            ),
            "legacy-contract-subject-ref" => valid.replacen(
                "scope_dependencies: []",
                "scope_dependencies:\n  - from_scope: fixture\n    to_scope: scope-b\n    contract_refs:\n      - subject_ref: provider\n        contract_id: contract.example",
                1,
            ),
            "empty-contract-id" => valid.replacen(
                "scope_dependencies: []",
                "scope_dependencies:\n  - from_scope: fixture\n    to_scope: scope-b\n    contract_refs:\n      - contract_id: ''",
                1,
            ),
            "empty-contract-refs" => valid.replacen(
                "scope_dependencies: []",
                "scope_dependencies:\n  - from_scope: fixture\n    to_scope: scope-b\n    contract_refs: []",
                1,
            ),
            _ => unreachable!("known normalized input case"),
        };
        fixture.write("resolved-implementation-attribution.sdd.yml", &content);
        fixture.write("Cargo.toml", "not valid TOML = [\n");
        (run_resolved_attribution_check(&fixture, &[]), expected)
    });

    // Assert
    for (output, expected) in outputs {
        assert_execution_failure(&output, expected);
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("invalid Cargo.toml"),
            "resolved attribution diagnostic must precede dependency observation: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn should_documented_boundary_policy_shape_is_accepted() {
    // Arrange
    let fixture = TempFixture::new("documented-policy-shape");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-application-to-infrastructure\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n    modules: []\n    dependency_kinds: [import]\n",
    );

    // Act
    let output = run_check(&fixture, "json");

    // Assert
    assert_completed_output(&output, 0, "conformant");
}

#[test]
fn should_omitted_boundary_policy_collections_default_to_empty() {
    // Arrange
    let fixture = TempFixture::new("policy-default-collections");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-application-to-infrastructure\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n",
    );

    // Act
    let output = run_check(&fixture, "json");

    // Assert
    assert_completed_output(&output, 0, "conformant");
}

#[test]
fn should_unknown_boundary_policy_field_is_rejected() {
    // Arrange
    let fixture = TempFixture::new("unknown-policy-field");
    fixture.write("policy.yaml", "rules: []\nunknown_field: true\n");

    // Act
    let output = run_check(&fixture, "json");

    // Assert
    assert_execution_failure(&output, "invalid boundary policy YAML");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            fixture
                .join("policy.yaml")
                .to_str()
                .expect("policy path is UTF-8")
        )
    );
}

#[test]
fn should_unsupported_boundary_policy_enum_is_rejected() {
    // Arrange
    let fixture = TempFixture::new("unsupported-policy-enum");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: required-dependency\n    kind: required\n    severity: error\n",
    );

    // Act
    let output = run_check(&fixture, "json");

    // Assert
    assert_execution_failure(&output, "invalid boundary policy YAML");
}

#[test]
fn should_malformed_resolved_attribution_report_its_path() {
    // Arrange
    let fixture = TempFixture::new("malformed-resolved-attribution-path");
    let path = fixture.join("resolved-implementation-attribution.sdd.yml");
    fixture.write(
        "resolved-implementation-attribution.sdd.yml",
        "not: [valid\n",
    );
    fixture.write("Cargo.toml", "not valid TOML = [\n");

    // Act
    let output = run_resolved_attribution_check(&fixture, &[]);

    // Assert
    assert_execution_failure(&output, "invalid resolved attribution YAML");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains(path.to_str().expect("attribution path is UTF-8"))
    );
}

#[test]
fn should_invalid_boundary_policy_rules_are_rejected() {
    // Arrange
    let cases = [
        (
            "invalid-policy-rule-id",
            "rules:\n  - id: not_kebab_case\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::domain]\n",
            "invalid or duplicate boundary policy rule id",
        ),
        (
            "duplicate-policy-rule-id",
            "rules:\n  - id: duplicate-rule\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::domain]\n  - id: duplicate-rule\n    kind: allowed\n    severity: warning\n    from: [crate]\n    to: [crate::domain]\n",
            "invalid or duplicate boundary policy rule id",
        ),
        (
            "missing-policy-from",
            "rules:\n  - id: missing-from\n    kind: forbidden\n    severity: error\n    to: [crate::domain]\n",
            "requires at least one from pattern",
        ),
        (
            "missing-policy-to",
            "rules:\n  - id: missing-to\n    kind: allowed\n    severity: warning\n    from: [crate]\n",
            "requires at least one to pattern",
        ),
        (
            "missing-circular-modules",
            "rules:\n  - id: missing-modules\n    kind: circular\n    severity: error\n",
            "requires at least one modules pattern",
        ),
        (
            "circular-policy-with-from",
            "rules:\n  - id: circular-with-from\n    kind: circular\n    severity: error\n    from: [crate]\n    modules: [crate::**]\n",
            "cannot define from or to patterns",
        ),
        (
            "forbidden-policy-with-modules",
            "rules:\n  - id: forbidden-with-modules\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::domain]\n    modules: [crate::**]\n",
            "cannot define modules patterns",
        ),
        (
            "invalid-policy-pattern",
            "rules:\n  - id: invalid-pattern\n    kind: forbidden\n    severity: error\n    from: ['crate::?']\n    to: [crate::domain]\n",
            "invalid logical module pattern",
        ),
        (
            "empty-policy-pattern-segment",
            "rules:\n  - id: empty-segment\n    kind: forbidden\n    severity: error\n    from: ['crate::']\n    to: [crate::domain]\n",
            "invalid logical module pattern",
        ),
        (
            "unknown-policy-severity",
            "rules:\n  - id: unknown-severity\n    kind: forbidden\n    severity: fatal\n    from: [crate]\n    to: [crate::domain]\n",
            "fatal",
        ),
        (
            "unknown-policy-dependency-kind",
            "rules:\n  - id: unknown-kind\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::domain]\n    dependency_kinds: [call]\n",
            "call",
        ),
        (
            "unknown-policy-rule-field",
            "rules:\n  - id: unknown-field\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::domain]\n    surprise: true\n",
            "surprise",
        ),
    ];

    // Act
    let outputs = cases
        .into_iter()
        .map(|(label, policy, expected)| {
            let fixture = TempFixture::new(label);
            fixture.write("policy.yaml", policy);
            let path = fixture.join("policy.yaml");
            (run_check(&fixture, "json"), expected, path)
        })
        .collect::<Vec<_>>();

    // Assert
    for (output, expected, path) in outputs {
        assert_execution_failure(&output, expected);
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(path.to_str().expect("policy path is UTF-8"))
        );
    }
}

#[test]
fn should_invalid_policy_be_reported_before_dependency_observation() {
    // Arrange
    let fixture = TempFixture::new("policy-before-observation");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: missing-to\n    kind: forbidden\n    severity: error\n    from: [crate]\n",
    );
    fixture.write("Cargo.toml", "[package");

    // Act
    let output = run_check(&fixture, "json");

    // Assert
    assert_execution_failure(&output, "requires at least one to pattern");
}

fn mutual_dependency_fixture(label: &str, provider_component: &str) -> TempFixture {
    let fixture = TempFixture::new(label);
    fixture.write(
        "src/main.rs",
        "mod provider;\npub struct Marker;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n",
    );
    fixture.write(
        "src/provider.rs",
        "use crate::Marker;\npub struct Provider;\n",
    );
    let content = resolved_implementation_attribution(&fixture).replacen(
        "component_dependencies: []",
        &format!("  - observed_file_path: src/provider.rs\n    canonical_scope: fixture\n    component_id: {provider_component}\n    element_id: provider\ncomponent_dependencies:\n  - canonical_scope: fixture\n    from_component_id: application\n    to_component_id: provider"),
        1,
    );
    fixture.write("resolved-implementation-attribution.sdd.yml", &content);
    fixture
}

#[test]
fn should_module_cycle_across_components_report_circular_violation() {
    // Arrange
    let across = mutual_dependency_fixture("cycle-across-components", "provider");
    let inside = mutual_dependency_fixture("cycle-inside-component", "application");

    // Act
    let report = completed_json(&run_resolved_attribution_check(&across, &[]), 1);
    let inside_report = completed_json(&run_resolved_attribution_check(&inside, &[]), 0);

    // Assert
    let circular = report["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .filter(|violation| violation["kind"] == "circular")
        .collect::<Vec<_>>();
    assert_eq!(circular.len(), 1);
    assert_eq!(circular[0]["rule_id"], "sdd-v2-circular");
    assert_eq!(
        circular[0]["cycle_path"],
        serde_json::json!(["crate", "crate::provider", "crate"])
    );
    assert_eq!(circular[0]["dependency_kind"], "import");
    assert_eq!(circular[0]["evidence"]["path"], "src/main.rs");
    assert_eq!(circular[0]["evidence"]["line"], 3);
    assert_eq!(report["policy_evaluation"]["cycle_outcome"], "circular");
    assert_eq!(inside_report["violations"], serde_json::json!([]));
}

#[test]
fn should_each_crossing_dependency_report_its_shortest_cycle() {
    // Arrange
    let fixture = mutual_dependency_fixture("shortest-cycle", "provider");
    fixture.write(
        "src/main.rs",
        "mod helper;\nmod other;\nmod provider;\npub struct Marker;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n",
    );
    fixture.write(
        "src/provider.rs",
        "use crate::Marker;\nuse crate::helper::Helper;\nuse crate::other::Other;\npub struct Provider;\n",
    );
    fixture.write("src/helper.rs", "use crate::Marker;\npub struct Helper;\n");
    // The detour through `other` closes a longer cycle that is shortest for no crossing edge.
    fixture.write(
        "src/other.rs",
        "use crate::helper::Helper;\npub struct Other;\n",
    );
    let path = "resolved-implementation-attribution.sdd.yml";
    let content = std::fs::read_to_string(fixture.join(path))
        .expect("attribution")
        .replacen(
            "component_dependencies:",
            "  - observed_file_path: src/helper.rs\n    canonical_scope: fixture\n    component_id: provider\n    element_id: helper\n  - observed_file_path: src/other.rs\n    canonical_scope: fixture\n    component_id: provider\n    element_id: other\ncomponent_dependencies:",
            1,
        );
    fixture.write(path, &content);

    // Act
    let report = completed_json(&run_resolved_attribution_check(&fixture, &[]), 1);

    // Assert
    let cycles = report["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .filter(|violation| violation["kind"] == "circular")
        .map(|violation| violation["cycle_path"].clone())
        .collect::<Vec<_>>();
    assert_eq!(cycles.len(), 2);
    for expected in [
        serde_json::json!(["crate", "crate::provider", "crate"]),
        serde_json::json!(["crate", "crate::provider", "crate::helper", "crate"]),
    ] {
        assert!(cycles.contains(&expected), "missing {expected}: {cycles:?}");
    }
}

#[test]
fn should_cyclic_resolved_dependency_declarations_are_rejected() {
    // Arrange
    let components = |edges: &[(&str, &str)]| {
        let entries: String = edges
            .iter()
            .map(|(from, to)| {
                format!("\n  - canonical_scope: fixture\n    from_component_id: {from}\n    to_component_id: {to}")
            })
            .collect();
        format!("component_dependencies:{entries}")
    };
    let scopes = |edges: &[(&str, &str)]| {
        let entries: String = edges
            .iter()
            .map(|(from, to)| {
                format!("\n  - from_scope: {from}\n    to_scope: {to}\n    contract_refs:\n      - contract_id: contract.{from}")
            })
            .collect();
        format!("scope_dependencies:{entries}")
    };
    let component_error = "resolved component dependencies must not be cyclic";
    let scope_error = "resolved scope dependencies must not be cyclic";
    let cases = [
        (
            "self-component",
            "component_dependencies: []",
            components(&[("a", "a")]),
            component_error,
        ),
        (
            "cyclic-components",
            "component_dependencies: []",
            components(&[("a", "b"), ("b", "c"), ("c", "a")]),
            component_error,
        ),
        (
            "self-scope",
            "scope_dependencies: []",
            scopes(&[("a", "a")]),
            scope_error,
        ),
        (
            "cyclic-scopes",
            "scope_dependencies: []",
            scopes(&[("a", "b"), ("b", "c"), ("c", "a")]),
            scope_error,
        ),
    ];

    for (label, empty, cyclic, expected) in cases {
        let fixture = TempFixture::new(label);
        let content = resolved_implementation_attribution(&fixture).replacen(empty, &cyclic, 1);
        fixture.write("resolved-implementation-attribution.sdd.yml", &content);
        // A broken manifest shows that the declaration is rejected before observation.
        fixture.write("Cargo.toml", "[package");

        // Act
        let output = run_resolved_attribution_check(&fixture, &[]);

        // Assert
        assert_execution_failure(&output, expected);
    }
}

#[test]
fn should_duplicate_scope_dependency_is_rejected() {
    // Arrange
    let fixture = TempFixture::new("duplicate-scope-dependency");
    let valid = with_scopes(
        &resolved_implementation_attribution(&fixture),
        &["a", "b", "c"],
    );
    let declare = |second_provider: &str| {
        valid.replacen(
            "scope_dependencies: []",
            &format!(
                "scope_dependencies:\n  - from_scope: a\n    to_scope: b\n    contract_refs:\n      - contract_id: contract.a\n      - contract_id: contract.c\n  - from_scope: a\n    to_scope: {second_provider}\n    contract_refs:\n      - contract_id: contract.b"
            ),
            1,
        )
    };
    fixture.write("resolved-implementation-attribution.sdd.yml", &declare("c"));
    completed_json(&run_resolved_attribution_check(&fixture, &[]), 0);
    fixture.write("resolved-implementation-attribution.sdd.yml", &declare("b"));
    // A broken manifest shows that the declaration is rejected before observation.
    fixture.write("Cargo.toml", "[package");

    // Act
    let output = run_resolved_attribution_check(&fixture, &[]);

    // Assert
    assert_execution_failure(&output, "resolved scope dependency entries must be unique");
}

#[test]
fn should_scope_dependency_on_an_unknown_scope_is_rejected() {
    for (from, to) in [("fixture", "missing"), ("missing", "fixture")] {
        // Arrange
        let fixture = TempFixture::new("unknown-scope-dependency");
        let content = resolved_implementation_attribution(&fixture).replacen(
            "scope_dependencies: []",
            &format!(
                "scope_dependencies:\n  - from_scope: {from}\n    to_scope: {to}\n    contract_refs:\n      - contract_id: contract.example"
            ),
            1,
        );
        fixture.write("resolved-implementation-attribution.sdd.yml", &content);
        // A broken manifest shows that the declaration is rejected before observation.
        fixture.write("Cargo.toml", "[package");

        // Act
        let output = run_resolved_attribution_check(&fixture, &[]);

        // Assert
        assert_execution_failure(
            &output,
            "resolved scope dependency refers to an unknown scope",
        );
    }
}

#[test]
fn should_scope_without_both_provenance_artifacts_is_rejected() {
    let cases: [&[(&str, &str)]; 4] = [
        &[("logical-structure", "scope_path: other")],
        &[("projection", "scope_path: other")],
        // Both DSLs gain one artifact, for different scopes.
        &[
            ("logical-structure", "scope_path: other"),
            ("projection", "scope_path: another"),
        ],
        // A second artifact of one scope differs only by an extra identity axis.
        &[(
            "logical-structure",
            "scope_path: fixture\n          view: second",
        )],
    ];

    for added in cases {
        // Arrange
        let fixture = TempFixture::new("incomplete-scope-provenance");
        let artifacts: String = added
            .iter()
            .map(|(dsl_name, axes)| {
                format!(
                    "    - dsl_name: {dsl_name}\n      version: 2\n      artifact_identity:\n        axes:\n          {axes}\n      sha256: dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\n"
                )
            })
            .collect();
        let content = resolved_implementation_attribution(&fixture).replacen(
            "    - dsl_name: physical-structure\n",
            &format!("{artifacts}    - dsl_name: physical-structure\n"),
            1,
        );
        fixture.write("resolved-implementation-attribution.sdd.yml", &content);
        // A broken manifest shows that the provenance is rejected before observation.
        fixture.write("Cargo.toml", "[package");

        // Act
        let output = run_resolved_attribution_check(&fixture, &[]);

        // Assert
        assert_execution_failure(
            &output,
            "one logical structure and one projection per scope",
        );
    }
}

fn with_scopes(attribution: &str, scopes: &[&str]) -> String {
    let artifacts: String = scopes
        .iter()
        .flat_map(|scope| ["logical-structure", "projection"].map(|dsl_name| (dsl_name, scope)))
        .map(|(dsl_name, scope)| {
            format!(
                "    - dsl_name: {dsl_name}\n      version: 2\n      artifact_identity:\n        axes:\n          scope_path: {scope}\n      sha256: dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\n"
            )
        })
        .collect();
    attribution.replacen(
        "    - dsl_name: physical-structure\n",
        &format!("{artifacts}    - dsl_name: physical-structure\n"),
        1,
    )
}

fn assert_provenance_artifacts(report: &Value) {
    let artifacts = report["normalized_sdd_coverage"]["source_provenance"]["artifacts"]
        .as_array()
        .expect("provenance artifacts array");
    assert!(!artifacts.is_empty());
    for artifact in artifacts {
        assert!(artifact["dsl_name"].is_string());
        assert!(artifact["artifact_identity"]["axes"].is_object());
    }
}

#[test]
fn should_resolved_component_dependencies_decide_edges_inside_one_scope() {
    // Arrange
    let fixture = TempFixture::new("resolved-component-edges");
    fixture.write(
        "src/main.rs",
        "mod provider;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n",
    );
    fixture.write("src/provider.rs", "pub struct Provider;\n");
    let attribute = |component: &str, dependencies: &str| {
        resolved_implementation_attribution(&fixture).replacen(
            "component_dependencies: []",
            &format!("  - observed_file_path: src/provider.rs\n    canonical_scope: fixture\n    component_id: {component}\n    element_id: provider\ncomponent_dependencies: {dependencies}"),
            1,
        )
    };
    let path = "resolved-implementation-attribution.sdd.yml";

    // Act
    fixture.write(path, &attribute("application", "[]"));
    let same_component = run_resolved_attribution_check(&fixture, &[]);
    fixture.write(path, &attribute("provider", "[]"));
    let undeclared = run_resolved_attribution_check(&fixture, &[]);
    fixture.write(
        path,
        &attribute("provider", "\n  - canonical_scope: fixture\n    from_component_id: application\n    to_component_id: provider"),
    );
    let declared = run_resolved_attribution_check(&fixture, &[]);
    fixture.write(
        path,
        &attribute("provider", "\n  - canonical_scope: fixture\n    from_component_id: provider\n    to_component_id: application"),
    );
    let reversed = run_resolved_attribution_check(&fixture, &[]);

    // Assert
    assert_completed_output(&same_component, 0, "conformant");
    assert_completed_output(&undeclared, 1, "non-conformant");
    assert_completed_output(&declared, 0, "conformant");
    assert_completed_output(&reversed, 1, "non-conformant");
}

#[test]
fn should_conflicting_owners_inside_one_module_are_unresolved() {
    // Arrange
    let fixture = TempFixture::new("resolved-owner-conflict");
    fixture.write(
        "src/main.rs",
        "#[cfg(feature = \"file\")]\nmod platform;\n#[cfg(not(feature = \"file\"))]\nmod platform {}\nfn main() {}\n",
    );
    fixture.write("src/platform.rs", "pub fn run() {}\n");
    let attribution = resolved_implementation_attribution(&fixture).replacen(
        "component_dependencies: []",
        "  - observed_file_path: src/platform.rs\n    canonical_scope: fixture\n    component_id: other\n    element_id: platform\ncomponent_dependencies: []",
        1,
    );
    fixture.write("resolved-implementation-attribution.sdd.yml", &attribution);

    let aligned = attribution.replacen(
        "component_id: other\n    element_id: platform",
        "component_id: application\n    element_id: main",
        1,
    );

    // Act
    let report = completed_json(
        &run_resolved_attribution_check(&fixture, &["--analysis-profile", "source-union"]),
        2,
    );
    let unresolved: Vec<&str> = report["normalized_sdd_coverage"]["unresolved_modules"]
        .as_array()
        .expect("unresolved modules")
        .iter()
        .map(|module| module["module_id"].as_str().expect("module ID"))
        .collect();

    // Assert
    assert_eq!(unresolved, ["crate::platform"]);
    assert_eq!(report["violations"], serde_json::json!([]));
    let conflict = &report["normalized_sdd_coverage"]["unresolved_modules"][0];
    assert_eq!(
        conflict["observed_file_paths"],
        serde_json::json!(["src/main.rs", "src/platform.rs"])
    );
    assert!(
        conflict["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );

    // Arrange
    fixture.write("resolved-implementation-attribution.sdd.yml", &aligned);

    // Act
    let aligned_report = completed_json(
        &run_resolved_attribution_check(&fixture, &["--analysis-profile", "source-union"]),
        0,
    );

    // Assert
    assert_eq!(
        aligned_report["normalized_sdd_coverage"]["unresolved_modules"],
        serde_json::json!([])
    );
    assert!(
        aligned_report["normalized_sdd_coverage"]["covered_modules"]
            .as_array()
            .is_some_and(|modules| modules.contains(&"crate::platform".into()))
    );
}
