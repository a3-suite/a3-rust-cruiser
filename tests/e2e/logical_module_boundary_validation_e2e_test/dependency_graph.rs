// contract_id: contract.logical-module-boundary.dependency-graph
// flow_id: logical-module-boundary-dependency-graph

use super::*;

#[test]
fn should_not_report_restricted_visibility_paths_as_dependencies() {
    // Arrange
    let fixture = TempFixture::new("restricted-visibility-is-not-a-dependency");
    fixture.write("src/main.rs", "mod outer;\nfn main() {}\n");
    fixture.write("src/outer.rs", "pub mod inner;\n");
    fixture.write(
        "src/outer/inner.rs",
        "pub(crate) struct CrateVisible;\npub(super) struct ParentVisible;\npub(in crate::outer) struct OuterVisible;\n",
    );
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert_eq!(report["decision"], "conformant");
    assert!(!dependency_exists(
        &report,
        "crate::outer::inner",
        "crate",
        "path-reference",
        "internal-module"
    ));
    assert!(!dependency_exists(
        &report,
        "crate::outer::inner",
        "crate::outer",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_typed_dependencies_and_declarations_are_reported() {
    // Arrange
    let fixture = TempFixture::new("typed-dependencies");
    fixture.write_manifest("[dependencies]\nserde-json = \"1\"\n");
    fixture.write(
        "src/main.rs",
        "use serde_json;\nmod application;\nmod domain;\nmod excluded;\nfn main() {}\n",
    );
    fixture.write(
        "src/application.rs",
        "use crate::domain::Thing;\npub use crate::domain::Thing as PublicThing;\npub fn run(_: crate::domain::Thing) -> Thing { Thing }\n",
    );
    fixture.write("src/domain.rs", "pub struct Thing;\n");
    fixture.write("src/excluded.rs", "pub struct Ignored;\n");

    // Act
    let output = run_check_with(&fixture, "bin", "json", &["--exclude", "crate::excluded"]);
    let report = completed_json(&output, 0);

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "compilation"
    );
    assert_eq!(report["analysis_context"]["package"], fixture.package());
    assert_eq!(
        report["analysis_context"]["compilation_target"],
        fixture.target()
    );
    assert!(array_contains(
        &report["modules"],
        "id",
        "crate::application"
    ));
    assert!(array_contains(&report["modules"], "id", "crate::domain"));
    assert!(
        report["module_declarations"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["parent"] == "crate" && item["child"] == "crate::application")
            })
    );
    for kind in ["import", "re-export", "path-reference"] {
        assert!(dependency_exists(
            &report,
            "crate::application",
            "crate::domain",
            kind,
            "internal-module"
        ));
    }
    assert!(dependency_exists(
        &report,
        "crate",
        "serde_json",
        "import",
        "external-crate"
    ));
    assert_eq!(
        report["excluded_scopes"],
        serde_json::json!(["crate::excluded"])
    );
}

#[test]
fn should_aliases_and_multiple_super_segments_are_resolved() {
    // Arrange
    let fixture = TempFixture::new("aliases-and-super");
    fixture.write("src/main.rs", "mod outer;\nmod shared;\nfn main() {}\n");
    fixture.write("src/outer.rs", "pub mod inner;\npub mod sibling;\n");
    fixture.write(
        "src/outer/inner.rs",
        "use crate::outer::sibling::Choice as Alias;\npub fn choose(_: Alias) -> super::super::shared::Thing { super::super::shared::Thing }\n",
    );
    fixture.write("src/outer/sibling.rs", "pub enum Choice { One }\n");
    fixture.write("src/shared.rs", "pub struct Thing;\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate::outer::inner",
        "crate::outer::sibling",
        "import",
        "internal-module"
    ));
    assert!(dependency_exists(
        &report,
        "crate::outer::inner",
        "crate::shared",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_source_union_observes_source_authored_dependencies_without_expansion_issues() {
    // Arrange
    let fixture = TempFixture::new("source-union");
    fixture.write(
        "src/main.rs",
        "mod left;\nmod right;\n#[cfg(feature = \"left\")]\nmod platform { use crate::left as selected; pub fn run() { let _ = selected::Thing; } }\n#[cfg(not(feature = \"left\"))]\nmod platform { use crate::right as selected; pub fn run() { let _ = selected::Thing; } }\nfn main() { println!(\"hello\"); }\n",
    );
    fixture.write("src/left.rs", "pub struct Thing;\n");
    fixture.write("src/right.rs", "pub struct Thing;\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-platform-right\n    kind: forbidden\n    severity: error\n    from: [crate::platform]\n    to: [crate::right]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        1,
    );

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert_eq!(report["decision"], "non-conformant");
    assert!(dependency_exists(
        &report,
        "crate::platform",
        "crate::left",
        "path-reference",
        "internal-module"
    ));
    assert!(dependency_exists(
        &report,
        "crate::platform",
        "crate::right",
        "path-reference",
        "internal-module"
    ));
    assert_eq!(report["violations"][0]["rule_id"], "forbid-platform-right");
    assert!(array_contains(&report["modules"], "id", "crate::platform"));
    assert!(
        report["module_declarations"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["parent"] == "crate" && item["child"] == "crate::left")
            })
    );
    assert_eq!(report["excluded_scopes"], serde_json::json!([]));
}

#[test]
fn should_glob_import_and_reexport_chain_resolve_in_both_profiles() {
    // Arrange
    let fixture = TempFixture::new("glob-import-reexport");
    fixture.write(
        "src/main.rs",
        "mod api;\nmod facade;\nmod direct;\nmod chain;\nfn main() {}\n",
    );
    fixture.write("src/api.rs", "pub struct Public;\npub trait Contract {}\n");
    fixture.write("src/facade.rs", "pub use crate::api::*;\n");
    fixture.write(
        "src/direct.rs",
        "use crate::api::*;\npub fn accept(_: Public) {}\n",
    );
    fixture.write(
        "src/chain.rs",
        "use crate::facade::*;\npub fn accept(_: Public) {}\n",
    );
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let compilation = completed_json(&run_check(&fixture, "json"), 0);
    let source_union = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        source_union["analysis_context"]["analysis_profile"],
        "source-union"
    );
    for report in [&compilation, &source_union] {
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
        assert_eq!(report["decision"], "conformant");
        assert!(dependency_exists(
            report,
            "crate::direct",
            "crate::api",
            "import",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::facade",
            "crate::api",
            "re-export",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::chain",
            "crate::facade",
            "import",
            "internal-module"
        ));
    }
}

#[test]
fn should_crate_visible_glob_reexport_resolves_in_both_profiles() {
    // Arrange
    let fixture = TempFixture::new("crate-visible-glob-reexport");
    fixture.write(
        "src/main.rs",
        "mod api;\nmod facade;\nmod direct;\nmod chain;\nfn main() {}\n",
    );
    fixture.write("src/api.rs", "pub(crate) struct CrateVisible;\n");
    fixture.write("src/facade.rs", "pub(crate) use crate::api::*;\n");
    fixture.write(
        "src/direct.rs",
        "use crate::api::*;\npub fn accept(_: CrateVisible) {}\n",
    );
    fixture.write(
        "src/chain.rs",
        "use crate::facade::*;\npub fn accept(_: CrateVisible) {}\n",
    );
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let compilation = completed_json(&run_check(&fixture, "json"), 0);
    let source_union = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        source_union["analysis_context"]["analysis_profile"],
        "source-union"
    );
    for report in [&compilation, &source_union] {
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
        assert_eq!(report["decision"], "conformant");
        assert!(dependency_exists(
            report,
            "crate::direct",
            "crate::api",
            "import",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::facade",
            "crate::api",
            "re-export",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::chain",
            "crate::facade",
            "import",
            "internal-module"
        ));
    }
}

#[test]
fn should_crate_visible_super_glob_reexport_resolves_in_both_profiles() {
    // Arrange
    let fixture = TempFixture::new("crate-visible-super-glob-reexport");
    fixture.write(
        "src/main.rs",
        "mod api;\npub(crate) use api::*;\nmod facade;\nmod consumer;\nfn main() {}\n",
    );
    fixture.write("src/api.rs", "pub(crate) struct CrateVisible;\n");
    fixture.write("src/facade.rs", "pub(crate) use super::*;\n");
    fixture.write(
        "src/consumer.rs",
        "use crate::facade::*;\npub fn accept(_: CrateVisible) {}\n",
    );
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let compilation = completed_json(&run_check(&fixture, "json"), 0);
    let source_union = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        source_union["analysis_context"]["analysis_profile"],
        "source-union"
    );
    for report in [&compilation, &source_union] {
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
        assert_eq!(report["decision"], "conformant");
        assert!(dependency_exists(
            report,
            "crate",
            "crate::api",
            "re-export",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::facade",
            "crate",
            "re-export",
            "internal-module"
        ));
        assert!(dependency_exists(
            report,
            "crate::consumer",
            "crate::facade",
            "import",
            "internal-module"
        ));
    }
}

#[test]
fn should_source_union_observes_arguments_of_a_conditionally_redefined_macro() {
    let observing = "macro_rules! emit { ($x:expr) => { $x }; }";
    let discarding = "#[cfg(any())]\nmacro_rules! emit { ($x:expr) => { () }; }";
    let call = "emit!(crate::dep::run());";
    for source in [
        format!("{observing}\n{discarding}\nfn main() {{ {call} }}"),
        format!("{discarding}\n{observing}\nfn main() {{ {call} }}"),
        format!("fn main() {{ {observing}\n{discarding}\n{call}\n{observing} }}"),
        "fn main() { #[cfg(any())] macro_rules! matches { ($x:expr, $p:pat) => { false }; }\nlet _ = matches!(crate::dep::run(), ()); }".to_owned(),
    ] {
        // Arrange
        let fixture = TempFixture::new("source-union-redefined-macro");
        fixture.write(
            "src/main.rs",
            &format!("mod dep {{ pub fn run() {{}} }}\n{source}\n"),
        );
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(
            &run_check_with(
                &fixture,
                "bin",
                "json",
                &["--analysis-profile", "source-union"],
            ),
            0,
        );

        // Assert
        assert!(
            dependency_exists(
                &report,
                "crate",
                "crate::dep",
                "path-reference",
                "internal-module"
            ),
            "{source}"
        );
    }
}

#[test]
fn should_glob_import_keeps_unresolved_names_indeterminate_in_source_union() {
    // Arrange
    let fixture = TempFixture::new("glob-unresolved-source-union");
    fixture.write(
        "src/main.rs",
        "mod api;\nmod facade;\nmod consumer;\nfn main() {}\n",
    );
    fixture.write("src/api.rs", "pub struct Public;\n");
    fixture.write("src/facade.rs", "pub use crate::api::*;\n");
    fixture.write(
        "src/consumer.rs",
        "use crate::facade::*;\npub fn accept(_: Missing) {}\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: glob-resolution-sensitive\n    kind: circular\n    severity: error\n    modules: [crate, 'crate::**']\n",
    );

    // Act
    let compilation = json_report(&run_check(&fixture, "json"), 2);
    let source_union = json_report(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        2,
    );

    // Assert
    assert_eq!(
        source_union["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(
        source_union["analysis_context"]["package"],
        fixture.package()
    );
    assert_eq!(
        source_union["analysis_context"]["compilation_target"],
        fixture.target()
    );
    assert_eq!(
        source_union["analysis_context"]["target_triple"],
        "x86_64-unknown-linux-gnu"
    );
    assert_eq!(
        source_union["analysis_context"]["features"],
        serde_json::json!([])
    );
    assert_eq!(
        source_union["analysis_context"]["cfg"],
        serde_json::json!([])
    );
    for report in [&compilation, &source_union] {
        assert_issue_impact(
            report,
            "analysis.unsupported-name-resolution",
            &["glob-resolution-sensitive"],
        );
        let issue = report["analysis_issues"]
            .as_array()
            .expect("issues array")
            .iter()
            .find(|issue| issue["code"] == "analysis.unsupported-name-resolution")
            .expect("glob unresolved issue");
        assert_eq!(
            issue["observation"]["outcome"],
            "unresolved-dependency-candidate"
        );
        assert_eq!(
            issue["observation"]["dependency_kinds"],
            serde_json::json!(["path-reference"])
        );
    }
}

#[test]
fn should_glob_reexport_does_not_resolve_private_items() {
    // Arrange
    let fixture = TempFixture::new("glob-private-item");
    fixture.write(
        "src/main.rs",
        "mod api;\nmod facade;\nmod consumer;\nfn main() {}\n",
    );
    fixture.write("src/api.rs", "pub struct Public;\nstruct Hidden;\n");
    fixture.write("src/facade.rs", "pub use crate::api::*;\n");
    fixture.write(
        "src/consumer.rs",
        "use crate::facade::*;\npub fn accept(_: Hidden) {}\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: glob-private-resolution\n    kind: circular\n    severity: error\n    modules: [crate, 'crate::**']\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 2);

    // Assert
    assert_issue_impact(
        &report,
        "analysis.unsupported-name-resolution",
        &["glob-private-resolution"],
    );
}

#[test]
fn should_handle_public_reexport_cycle_deterministically() {
    // Arrange
    let fixture = TempFixture::new("cyclic-public-reexports");
    fixture.write(
        "src/main.rs",
        "mod left;\nmod right;\nuse crate::left::Thing;\nfn main() { let _ = std::any::type_name::<Thing>(); }\n",
    );
    fixture.write("src/left.rs", "pub use crate::right::Thing;\n");
    fixture.write("src/right.rs", "pub use crate::left::Thing;\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(report["decision"], "conformant");
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert!(dependency_exists(
        &report,
        "crate::left",
        "crate::right",
        "re-export",
        "internal-module"
    ));
    assert!(dependency_exists(
        &report,
        "crate::right",
        "crate::left",
        "re-export",
        "internal-module"
    ));
}

#[test]
fn should_source_union_unions_cfg_gated_alias_candidates() {
    // Arrange
    let fixture = TempFixture::new("source-union-cfg-aliases");
    fixture.write(
        "src/main.rs",
        "mod left;\nmod right;\n#[cfg(feature = \"left\")]\nuse crate::left as selected;\n#[cfg(not(feature = \"left\"))]\nuse crate::right as selected;\nfn main() { let _ = selected::Thing; }\n",
    );
    fixture.write("src/left.rs", "pub struct Thing;\n");
    fixture.write("src/right.rs", "pub struct Thing;\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-selected-right\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::right]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        1,
    );

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert!(dependency_exists(
        &report,
        "crate",
        "crate::left",
        "path-reference",
        "internal-module"
    ));
    assert!(dependency_exists(
        &report,
        "crate",
        "crate::right",
        "path-reference",
        "internal-module"
    ));
    assert_eq!(report["violations"][0]["rule_id"], "forbid-selected-right");
}

#[test]
fn should_source_union_includes_conditional_external_dependencies() {
    // Arrange
    let fixture = TempFixture::new("source-union-conditional-external");
    fixture.write_manifest("[dependencies]\noptional-dep = { version = \"1\", optional = true }\n");
    fixture.write(
        "src/main.rs",
        "#[cfg(feature = \"optional\")]\nuse optional_dep::Value;\nfn main() {}\n",
    );

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert_eq!(report["decision"], "conformant");
    assert!(dependency_exists(
        &report,
        "crate",
        "optional_dep",
        "import",
        "external-crate"
    ));
}

#[test]
fn should_source_union_preserves_conditional_dependency_kind_boundaries() {
    // Arrange
    let fixture = policy_sensitive_fixture("source-union-target-cfg-dependencies");
    fixture.write_manifest(
        "[target.'cfg(unix)'.dependencies]\ncfg-runtime = \"1\"\n[target.'cfg(unix)'.dev-dependencies]\ncfg-dev = \"1\"\n[target.'cfg(unix)'.build-dependencies]\ncfg-build = \"1\"\n",
    );
    let source = "use cfg_runtime;\nuse cfg_dev;\nuse cfg_build;\nfn run() {}\n";
    fixture.write("src/main.rs", source);
    fixture.write("tests/contract.rs", source);

    // Act
    let binary_report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        2,
    );
    let test_report = completed_json(
        &run_check_with(
            &fixture,
            "test:contract",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        2,
    );

    // Assert
    assert_eq!(
        binary_report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert!(dependency_target_exists(
        &binary_report,
        "crate",
        "cfg_runtime"
    ));
    assert!(!dependency_target_exists(
        &binary_report,
        "crate",
        "cfg_dev"
    ));
    assert!(!dependency_target_exists(
        &binary_report,
        "crate",
        "cfg_build"
    ));
    assert_issue(&binary_report, "analysis.unsupported-name-resolution");

    assert!(dependency_target_exists(
        &test_report,
        "crate",
        "cfg_runtime"
    ));
    assert!(dependency_target_exists(&test_report, "crate", "cfg_dev"));
    assert!(!dependency_target_exists(
        &test_report,
        "crate",
        "cfg_build"
    ));
    assert_issue(&test_report, "analysis.unsupported-name-resolution");
}

#[test]
fn should_supported_compilation_targets_select_their_entry_files() {
    // Arrange
    let fixture = TempFixture::new("explicit-targets");
    fixture.write_manifest(
        "[lib]\npath = \"sources/library.rs\"\n[[bin]]\nname = \"tool\"\npath = \"sources/tool.rs\"\n[[example]]\nname = \"demo\"\npath = \"sources/demo.rs\"\n[[test]]\nname = \"contract\"\npath = \"sources/contract.rs\"\n[[bench]]\nname = \"performance\"\npath = \"sources/performance.rs\"\n",
    );
    for path in [
        "sources/library.rs",
        "sources/tool.rs",
        "sources/demo.rs",
        "sources/contract.rs",
        "sources/performance.rs",
    ] {
        fixture.write(path, "pub fn entry() {}\n");
    }
    let targets = [
        "lib",
        "bin:tool",
        "example:demo",
        "test:contract",
        "bench:performance",
    ];

    // Act
    let reports: Vec<_> = targets
        .iter()
        .map(|target| completed_json(&run_check_with(&fixture, target, "json", &[]), 0))
        .collect();

    // Assert
    for (target, report) in targets.iter().zip(reports) {
        assert_eq!(report["analysis_context"]["compilation_target"], *target);
        assert_eq!(
            report["analysis_context"]["analysis_profile"],
            "compilation"
        );
        assert_eq!(report["decision"], "conformant");
    }
}

#[test]
fn should_conventional_compilation_target_paths_are_supported() {
    // Arrange
    let fixture = TempFixture::new("conventional-targets");
    fixture.write("src/lib.rs", "pub fn library() {}\n");
    fixture.write("src/bin/tool.rs", "fn main() {}\n");
    fixture.write("src/bin/nested/main.rs", "fn main() {}\n");
    fixture.write("examples/demo.rs", "fn main() {}\n");
    fixture.write("examples/nested/main.rs", "fn main() {}\n");
    fixture.write("tests/contract.rs", "fn contract() {}\n");
    fixture.write("benches/performance.rs", "fn benchmark() {}\n");
    let targets = [
        "lib",
        "bin:fixture-conventional-targets",
        "bin:tool",
        "bin:nested",
        "example:demo",
        "example:nested",
        "test:contract",
        "bench:performance",
    ];

    // Act
    let reports: Vec<_> = targets
        .iter()
        .map(|target| completed_json(&run_check_with(&fixture, target, "json", &[]), 0))
        .collect();

    // Assert
    for (target, report) in targets.iter().zip(reports) {
        assert_eq!(report["analysis_context"]["compilation_target"], *target);
        assert_eq!(
            report["analysis_context"]["analysis_profile"],
            "compilation"
        );
    }
}

#[test]
fn should_required_feature_activates_the_selected_target() {
    // Arrange
    let fixture = TempFixture::new("active-target-feature");
    fixture.write_manifest(
        "[features]\ncli = []\n[[bin]]\nname = \"tool\"\npath = \"src/bin/tool.rs\"\nrequired-features = [\"cli\"]\n",
    );
    fixture.write("src/bin/tool.rs", "fn main() {}\n");

    // Act
    let output = run_check_with(&fixture, "bin:tool", "json", &["--feature", "cli"]);

    // Assert
    let report = completed_json(&output, 0);
    assert_eq!(
        report["analysis_context"]["features"],
        serde_json::json!(["cli"])
    );
    assert_eq!(report["analysis_context"]["compilation_target"], "bin:tool");
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "compilation"
    );
}

/// The expected features and crates are what `cargo build -v` passes to rustc.
#[test]
fn should_effective_features_follow_the_rules_of_cargo() {
    const OPTIONAL: &str = "[dependencies]\nx = { version = \"1\", optional = true }\ny-z = { version = \"1\", optional = true }\n";
    const OTHER_TARGET: &str =
        "[target.'cfg(windows)'.dependencies]\nx = { version = \"1\", optional = true }\n";
    type Texts = &'static [&'static str];
    let cases: [(&str, &str, Texts, Texts, Texts); 22] = [
        (
            "",
            "[dependencies]\nx = { version = \"1\", optional = true }\n[build-dependencies]\nx = \"1\"\n",
            &[],
            &[],
            &[],
        ),
        ("a = []", OPTIONAL, &[], &[], &[]),
        ("default = []", OPTIONAL, &[], &["default"], &[]),
        (
            "default = [\"a\"]\na = [\"b\"]\nb = [\"a\"]",
            OPTIONAL,
            &[],
            &["a", "b", "default"],
            &[],
        ),
        (
            "default = [\"a\"]\na = [\"b\"]\nb = []",
            OPTIONAL,
            &["--no-default-features"],
            &[],
            &[],
        ),
        (
            "default = [\"a\"]\na = [\"b\"]\nb = []",
            OPTIONAL,
            &["--no-default-features", "--feature", "a"],
            &["a", "b"],
            &[],
        ),
        (
            "default = [\"a\"]\na = []",
            OPTIONAL,
            &["--no-default-features", "--feature", "default"],
            &["a", "default"],
            &[],
        ),
        (
            "default = [\"a-b\"]\na-b = []\na_b = []",
            OPTIONAL,
            &[],
            &["a-b", "default"],
            &[],
        ),
        (
            "default = [\"x\"]",
            OPTIONAL,
            &[],
            &["default", "x"],
            &["x"],
        ),
        ("default = [\"dep:x\"]", OPTIONAL, &[], &["default"], &["x"]),
        (
            "default = [\"x/f\"]",
            OPTIONAL,
            &[],
            &["default", "x"],
            &["x"],
        ),
        (
            "default = [\"x/f\"]\nother = [\"dep:x\"]",
            OPTIONAL,
            &[],
            &["default"],
            &["x"],
        ),
        (
            "default = [\"x/f\"]\nx = [\"dep:x\", \"dep:y-z\"]",
            OPTIONAL,
            &[],
            &["default", "x"],
            &["x", "y_z"],
        ),
        ("default = [\"x?/f\"]", OPTIONAL, &[], &["default"], &[]),
        ("", OPTIONAL, &["--feature", "x/f"], &["x"], &["x"]),
        ("", OPTIONAL, &["--feature", "x?/f"], &[], &[]),
        ("", OPTIONAL, &["--feature", "y-z"], &["y-z"], &["y_z"]),
        (
            "default = [\"x/f\"]\nx = [\"dep:y-z\"]",
            "[dependencies]\nx = \"1\"\ny-z = { version = \"1\", optional = true }\n",
            &[],
            &["default"],
            &["x"],
        ),
        (
            "default = [\"x\"]",
            OTHER_TARGET,
            &[],
            &["default", "x"],
            &[],
        ),
        ("default = [\"x/f\"]", OTHER_TARGET, &[], &["default"], &[]),
        (
            "default = [\"a\"]\na = []",
            "[target.'cfg(feature = \"a\")'.dependencies]\nx = \"1\"\n",
            &[],
            &["a", "default"],
            &[],
        ),
        (
            "",
            "[target.'cfg(not(feature = \"a\"))'.dependencies]\nx = \"1\"\n",
            &["--cfg", "feature=\"a\""],
            &[],
            &["x"],
        ),
    ];
    for (features, dependencies, options, expected_features, expected_crates) in cases {
        // Arrange
        let fixture = TempFixture::new("effective-features");
        fixture.write_manifest(&format!("[features]\n{features}\n{dependencies}"));
        fixture.write("src/main.rs", "use x;\nuse y_z;\nfn main() {}\n");
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(&run_check_with(&fixture, "bin", "json", options), 0);

        // Assert
        let case = format!("{features} | {dependencies} | {options:?}");
        assert_eq!(
            report["analysis_context"]["effective_features"],
            serde_json::json!(expected_features),
            "{case}"
        );
        let crates = dependency_targets(&report)
            .into_iter()
            .map(|(_, target, _)| target)
            .collect::<Vec<_>>();
        assert_eq!(crates, expected_crates, "{case}");
    }
}

#[test]
fn should_source_enabled_by_default_features_is_observed() {
    // Arrange
    let fixture = TempFixture::new("default-feature-source");
    fixture.write_manifest("[features]\ndefault = [\"a\"]\na = [\"b\"]\nb = []\n");
    fixture.write(
        "src/main.rs",
        "mod dep { pub fn run() {} }\n#[cfg(feature = \"b\")]\nmod on { fn f() { crate::dep::run(); } }\n#[cfg(not(feature = \"b\"))]\nmod off { fn f() { crate::dep::run(); } }\nfn main() {}\n",
    );
    fixture.write("policy.yaml", "rules: []\n");
    let cases: [(&[&str], &str, &[&str]); 4] = [
        (&[], "false", &["crate::on"]),
        (&["--no-default-features"], "true", &["crate::off"]),
        (
            &["--no-default-features", "--cfg", "feature=\"b\""],
            "true",
            &["crate::on"],
        ),
        (
            &[
                "--no-default-features",
                "--analysis-profile",
                "source-union",
            ],
            "true",
            &["crate::off", "crate::on"],
        ),
    ];

    for (options, no_default_features, sources) in cases {
        // Act
        let report = completed_json(&run_check_with(&fixture, "bin", "json", options), 0);
        let text = completed_text(&run_check_with(&fixture, "bin", "text", options), 0);

        // Assert
        let observed = dependency_targets(&report)
            .into_iter()
            .map(|(source, _, _)| source)
            .collect::<Vec<_>>();
        assert_eq!(observed, sources, "{options:?}");
        assert_eq!(
            report["analysis_context"]["no_default_features"].to_string(),
            no_default_features
        );
        let effective = if no_default_features == "false" {
            "\n  - a\n  - b\n  - default"
        } else {
            ""
        };
        assert!(
            text.contains(&format!(
                "\nno_default_features: {no_default_features}\neffective_features:{effective}\ncfg:"
            )),
            "{text}"
        );
    }
}

#[test]
fn should_raw_identifier_modules_are_read_from_files_without_the_prefix() {
    // Arrange
    let fixture = TempFixture::new("raw-module-file");
    fixture.write(
        "src/main.rs",
        "mod r#async;\nmod r#type;\nmod r#in { pub mod r#dyn; }\nfn main() {}\n",
    );
    fixture.write("src/async.rs", "mod inner;\n");
    fixture.write("src/async/inner.rs", "use crate::r#in::r#dyn;\n");
    fixture.write("src/type/mod.rs", "");
    fixture.write("src/in/dyn.rs", "");
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(
        dependency_targets(&report),
        [(
            "crate::r#async::inner",
            "crate::r#in::r#dyn",
            "internal-module"
        )]
    );
}

#[test]
fn should_inline_nested_and_declared_external_dependencies_are_observed() {
    // Arrange
    let fixture = TempFixture::new("module-shapes");
    fixture.write_manifest("[dependencies]\nserde-json = \"1\"\n");
    fixture.write("src/main.rs", "mod outer;\nuse serde_json;\nfn main() {}\n");
    fixture.write("src/outer.rs", "pub mod child;\npub mod inline { pub mod nested; use super::child::Thing as Alias; pub fn make() -> Alias { super::child::Thing } }\n");
    fixture.write("src/outer/child.rs", "pub struct Thing;\n");
    fixture.write("src/outer/inline/nested.rs", "pub struct Nested;\n");

    // Act
    let report = completed_json(
        &run_check_with(&fixture, "bin", "json", &["--include", "crate::**"]),
        0,
    );

    // Assert
    for module in [
        "crate",
        "crate::outer::inline",
        "crate::outer::child",
        "crate::outer::inline::nested",
    ] {
        assert!(array_contains(&report["modules"], "id", module));
    }
    assert!(
        report["module_declarations"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| {
                item["parent"] == "crate::outer::inline"
                    && item["child"] == "crate::outer::inline::nested"
            }))
    );
    assert!(dependency_exists(
        &report,
        "crate",
        "serde_json",
        "import",
        "external-crate"
    ));
    assert!(dependency_target_exists(
        &report,
        "crate::outer::inline",
        "crate::outer::child"
    ));
}

#[test]
fn should_leading_colon_selects_the_external_crate_namespace() {
    // Arrange
    let fixture = TempFixture::new("absolute-external");
    fixture.write_manifest("[dependencies]\nserde = \"1\"\n");
    fixture.write(
        "src/main.rs",
        "mod serde;\nuse ::serde::Serialize;\nfn main() {}\n",
    );
    fixture.write("src/serde.rs", "pub struct Local;\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate",
        "serde",
        "import",
        "external-crate"
    ));
    assert!(!dependency_target_exists(&report, "crate", "crate::serde"));
}

#[test]
fn should_declared_item_kinds_support_complete_path_resolution() {
    // Arrange
    let fixture = policy_sensitive_fixture("declared-items");
    fixture.write(
        "src/main.rs",
        "mod domain;\nfn consume(_: crate::domain::Model) {}\nfn main() {}\n",
    );
    fixture.write(
        "src/domain.rs",
        "pub const VALUE: usize = 1;\npub enum Choice { One }\nextern crate core as core_alias;\npub fn make() {}\nmacro_rules! named { () => {} }\npub mod nested {}\npub static STATE: usize = 1;\npub struct Model;\npub trait Contract {}\npub trait Alias = Contract;\npub type Identifier = usize;\npub union Number { value: usize }\nuse core::fmt::{self, Debug as DebugAlias, *};\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate",
        "crate::domain",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_dev_dependency_is_available_to_test_target() {
    // Arrange
    let fixture = TempFixture::new("test-target-dependencies");
    fixture.write_manifest("[dev-dependencies]\ntest-only = \"1\"\n");
    fixture.write("tests/contract.rs", "use test_only;\nfn contract() {}\n");

    // Act
    let report = completed_json(&run_check_with(&fixture, "test:contract", "json", &[]), 0);

    // Assert
    assert_eq!(
        report["analysis_context"]["compilation_target"],
        "test:contract"
    );
    assert!(dependency_exists(
        &report,
        "crate",
        "test_only",
        "import",
        "external-crate"
    ));
}

#[test]
fn should_default_features_expand_optional_dependencies_for_test_targets() {
    // Arrange
    let fixture = TempFixture::new("default-feature-test-dependencies");
    fixture.write_manifest(
        "[dependencies]\noptional-dep = { version = \"1\", optional = true }\n[features]\ndefault = [\"dep:optional-dep\", \"named\"]\nnamed = [\"optional-dep\"]\n[target.x86_64-unknown-linux-gnu.dev-dependencies]\ntarget-test-only = \"1\"\n",
    );
    fixture.write(
        "tests/contract.rs",
        "use optional_dep;\nuse target_test_only;\nfn contract() {}\n",
    );

    // Act
    let report = completed_json(&run_check_with(&fixture, "test:contract", "json", &[]), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate",
        "optional_dep",
        "import",
        "external-crate"
    ));
    assert!(dependency_exists(
        &report,
        "crate",
        "target_test_only",
        "import",
        "external-crate"
    ));
}

#[test]
fn should_exact_target_dependency_is_active_for_the_selected_triple() {
    // Arrange
    let fixture = TempFixture::new("exact-target-dependency");
    fixture.write_manifest("[target.x86_64-unknown-linux-gnu.dependencies]\ntarget-only = \"1\"\n");
    fixture.write("src/main.rs", "use target_only;\nfn main() {}\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(
        report["analysis_context"]["target_triple"],
        "x86_64-unknown-linux-gnu"
    );
    assert!(dependency_exists(
        &report,
        "crate",
        "target_only",
        "import",
        "external-crate"
    ));
}

#[test]
fn should_serde_function_path_observes_explicit_internal_dependency() {
    // Arrange
    let fixture = TempFixture::new("serde-explicit-internal-function-path");
    fixture.write(
        "src/main.rs",
        "mod forbidden;\nstruct Model {\n    #[serde(deserialize_with = \"crate::forbidden::decode\")]\n    value: usize,\n}\nfn main() {}\n",
    );
    fixture.write("src/forbidden.rs", "pub fn decode() -> usize { 1 }\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-serde-helper\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let dependency = report["dependencies"]
        .as_array()
        .and_then(|dependencies| {
            dependencies.iter().find(|dependency| {
                dependency["source"] == "crate"
                    && dependency["target"] == "crate::forbidden"
                    && dependency["kind"] == "path-reference"
                    && dependency["target_scope"] == "internal-module"
            })
        })
        .expect("serde helper dependency");
    assert_eq!(dependency["evidence"]["line"], 3);
    assert_eq!(report["violations"][0]["rule_id"], "forbid-serde-helper");
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_source_union_does_not_observe_serde_function_path_dependency() {
    // Arrange
    let fixture = TempFixture::new("source-union-serde-function-path");
    fixture.write(
        "src/main.rs",
        "mod forbidden;\nstruct Model {\n    #[serde(deserialize_with = \"crate::forbidden::decode\")]\n    value: usize,\n}\nfn main() {}\n",
    );
    fixture.write("src/forbidden.rs", "pub fn decode() -> usize { 1 }\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-serde-helper\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
    );

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(report["decision"], "conformant");
    assert!(!dependency_exists(
        &report,
        "crate",
        "crate::forbidden",
        "path-reference",
        "internal-module"
    ));
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_exact_policy_runtime_item_macro_observes_generated_dependencies() {
    // Arrange
    let crate_path_fixture = runtime_item_macro_fixture(
        "exact-policy-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );
    let invocation = |path: &str| {
        format!(
            "{path}! {{\n    slot = SLOT,\n    agnostic_fn = agnostic,\n    contextual_fn = contextual,\n    agnostic_for_fn = agnostic_for,\n    contextual_for_fn = contextual_for,\n    source_view_resolver = crate::forbidden::resolve,\n    language = \"fixture\",\n    provider = \"fixture-provider\",\n    agnostic_provider = crate::foundation::plugin::policy_only::no_language_agnostic_snapshot_extractor,\n    contextual_provider = crate::foundation::plugin::policy_only::no_contextual_snapshot_materializer\n}}\n",
        )
    };
    let self_path_fixture = runtime_item_macro_fixture(
        "exact-self-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );
    self_path_fixture.write(
        "src/foundation/plugin.rs",
        "pub(crate) mod contextual_snapshot_materializer;\npub(crate) mod language_agnostic_snapshot_extractor;\npub(crate) mod policy_only;\npub(crate) mod provider;\npub(crate) mod runtime;\npub(crate) mod self_runtime;\n",
    );
    self_path_fixture.write(
        "src/foundation/plugin/self_runtime.rs",
        &format!(
            "{}\n{}",
            exact_runtime_macro_definitions(),
            invocation("self::declare_builtin_language_runtime")
        ),
    );
    self_path_fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-generated-runtime-dependency\n    kind: forbidden\n    severity: error\n    from: [crate::foundation::plugin::self_runtime]\n    to: [crate::forbidden]\n",
    );
    let super_path_fixture = runtime_item_macro_fixture(
        "exact-super-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );
    super_path_fixture.write(
        "src/foundation/plugin.rs",
        "pub(crate) mod contextual_snapshot_materializer;\npub(crate) mod language_agnostic_snapshot_extractor;\npub(crate) mod policy_only;\npub(crate) mod provider;\npub(crate) mod runtime;\npub(crate) mod runtime_support;\n",
    );
    super_path_fixture.write(
        "src/foundation/plugin/runtime_support.rs",
        &format!(
            "{}\npub(crate) mod nested;\n",
            exact_runtime_macro_definitions()
        ),
    );
    super_path_fixture.write(
        "src/foundation/plugin/runtime_support/nested.rs",
        &invocation("super::declare_builtin_language_runtime"),
    );
    super_path_fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-generated-runtime-dependency\n    kind: forbidden\n    severity: error\n    from: [crate::foundation::plugin::runtime_support::nested]\n    to: [crate::forbidden]\n",
    );
    let local_path_fixture = runtime_item_macro_fixture(
        "exact-local-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );
    local_path_fixture.write(
        "src/foundation/plugin.rs",
        "pub(crate) mod contextual_snapshot_materializer;\npub(crate) mod language_agnostic_snapshot_extractor;\npub(crate) mod local_runtime;\npub(crate) mod policy_only;\npub(crate) mod provider;\npub(crate) mod runtime;\n",
    );
    local_path_fixture.write(
        "src/foundation/plugin/local_runtime.rs",
        &format!(
            "{}\n{}",
            exact_runtime_macro_definitions(),
            invocation("declare_builtin_language_runtime")
        ),
    );
    local_path_fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-generated-runtime-dependency\n    kind: forbidden\n    severity: error\n    from: [crate::foundation::plugin::local_runtime]\n    to: [crate::forbidden]\n",
    );
    let imported_path_fixture = runtime_item_macro_fixture(
        "exact-imported-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );
    imported_path_fixture.write(
        "src/foundation/plugin.rs",
        "pub(crate) mod contextual_snapshot_materializer;\npub(crate) mod imported_runtime;\npub(crate) mod language_agnostic_snapshot_extractor;\npub(crate) mod policy_only;\npub(crate) mod provider;\npub(crate) mod runtime;\n",
    );
    imported_path_fixture.write(
        "src/foundation/plugin/imported_runtime.rs",
        &format!(
            "use super::policy_only::declare_builtin_language_runtime;\n{}",
            invocation("declare_builtin_language_runtime")
        ),
    );
    imported_path_fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-generated-runtime-dependency\n    kind: forbidden\n    severity: error\n    from: [crate::foundation::plugin::imported_runtime]\n    to: [crate::forbidden]\n",
    );
    let fixtures = [
        (crate_path_fixture, "crate::foundation::plugin::runtime"),
        (self_path_fixture, "crate::foundation::plugin::self_runtime"),
        (
            super_path_fixture,
            "crate::foundation::plugin::runtime_support::nested",
        ),
        (
            local_path_fixture,
            "crate::foundation::plugin::local_runtime",
        ),
        (
            imported_path_fixture,
            "crate::foundation::plugin::imported_runtime",
        ),
    ];

    // Act
    let reports = fixtures
        .iter()
        .map(|(fixture, source)| (completed_json(&run_check(fixture, "json"), 1), *source))
        .collect::<Vec<_>>();

    // Assert
    for (report, source) in reports {
        assert!(dependency_exists(
            &report,
            source,
            "crate::forbidden",
            "path-reference",
            "internal-module"
        ));
        assert!(dependency_exists(
            &report,
            source,
            "crate::foundation::plugin::provider",
            "path-reference",
            "internal-module"
        ));
        if source == "crate::foundation::plugin::runtime" {
            assert!(
                report["dependencies"]
                    .as_array()
                    .is_some_and(|dependencies| {
                        dependencies.iter().any(|dependency| {
                            dependency["source"] == source
                                && dependency["target"] == "crate::forbidden"
                                && dependency["evidence"]["line"] == 7
                                && dependency["evidence"]["column"] == 28
                        })
                    })
            );
        }
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
        assert_eq!(
            report["violations"][0]["rule_id"],
            "forbid-generated-runtime-dependency"
        );
    }
}

#[test]
fn should_multi_arm_runtime_item_macro_observes_generated_dependencies() {
    // Arrange
    let fixture = runtime_item_macro_fixture(
        "multi-arm-runtime-item-macro",
        "macro_rules! declare_runtime {\n    (@observer) => { None };\n    (@observer $observer:path) => { Some($observer) };\n    (\n        slot = $slot:ident,\n        language = $language:literal\n        $(, declaration_observer = $declaration_observer:path)?\n    ) => {\n        pub(crate) const LANGUAGE: &str = $language;\n        pub(crate) const $slot: crate::foundation::plugin::provider::LanguagePluginProviderSlot =\n            crate::foundation::plugin::provider::LanguagePluginProviderSlot {\n                declaration_observer: crate::foundation::plugin::policy_only::declare_runtime!(@observer $($declaration_observer)?),\n                language: LANGUAGE,\n            };\n        inventory::submit! {\n            $slot\n        }\n    };\n}\npub(crate) use declare_runtime;\n",
    );
    fixture.write(
        "src/foundation/plugin/runtime.rs",
        "use crate::foundation::plugin::policy_only::declare_runtime;\n\ndeclare_runtime! {\n    slot = SLOT,\n    language = \"fixture\",\n    declaration_observer = crate::forbidden::resolve\n}\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let source = "crate::foundation::plugin::runtime";
    assert!(dependency_exists(
        &report,
        source,
        "crate::forbidden",
        "path-reference",
        "internal-module"
    ));
    assert!(dependency_exists(
        &report,
        source,
        "crate::foundation::plugin::provider",
        "path-reference",
        "internal-module"
    ));
    assert_eq!(
        report["violations"][0]["rule_id"],
        "forbid-generated-runtime-dependency"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_expansion_follow_rustc_rule_and_reexport_selection() {
    // Arrange
    let sources = [
        (
            "forwarded-literal-fragment-is-opaque",
            "mod forbidden { pub fn hit() -> usize { 1 } }\nmacro_rules! inner {\n    (0) => { 0usize };\n    ($n:literal) => { crate::forbidden::hit() };\n}\nmacro_rules! outer {\n    ($n:literal) => { fn generated() -> usize { inner!($n) } };\n}\nouter!(0);\nfn main() {}\n",
        ),
        (
            "renamed-macro-reexport-in-same-module",
            "mod forbidden { pub fn hit() {} }\nmacro_rules! actual {\n    () => { fn generated() { crate::forbidden::hit(); } };\n}\nmacro_rules! exposed {\n    () => { fn generated() {} };\n}\npub(crate) use actual as exposed;\nself::exposed!();\nfn main() {}\n",
        ),
        (
            "renamed-macro-reexport",
            "mod forbidden { pub fn hit() {} }\nmod definitions {\n    macro_rules! actual {\n        () => { fn generated() { crate::forbidden::hit(); } };\n    }\n    macro_rules! exposed {\n        () => { fn generated() {} };\n    }\n    pub(crate) use actual as exposed;\n}\ncrate::definitions::exposed!();\nfn main() {}\n",
        ),
    ];
    let fixtures = sources.map(|(name, source)| {
        let fixture = TempFixture::new(name);
        fixture.write("src/main.rs", source);
        fixture.write(
            "policy.yaml",
            "rules:\n  - id: forbid-generated-dependency\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
        );
        fixture
    });

    // Act
    let reports = fixtures
        .iter()
        .map(|fixture| completed_json(&run_check(fixture, "json"), 1))
        .collect::<Vec<_>>();

    // Assert
    for report in reports {
        assert_eq!(
            report["violations"][0]["rule_id"],
            "forbid-generated-dependency"
        );
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_source_union_does_not_expand_exact_runtime_item_macro() {
    // Arrange
    let fixture = runtime_item_macro_fixture(
        "source-union-runtime-item-macro",
        exact_runtime_macro_definitions(),
    );

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        report["analysis_context"]["analysis_profile"],
        "source-union"
    );
    assert_eq!(report["decision"], "conformant");
    for target in ["crate::forbidden", "crate::foundation::plugin::provider"] {
        assert!(
            !report["dependencies"]
                .as_array()
                .expect("dependencies array")
                .iter()
                .any(
                    |dependency| dependency["source"] == "crate::foundation::plugin::runtime"
                        && dependency["target"] == target
                )
        );
    }
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_module_local_pattern_item_macro_observes_generated_dependencies() {
    // Arrange
    let fixture = TempFixture::new("module-local-pattern-item-macro");
    fixture.write(
        "src/main.rs",
        "mod forbidden;\nmacro_rules! catalog {\n    ($($key:ident => $path:literal),+ $(,)?) => {\n        enum Text { $($key),+ }\n        impl Text {\n            fn path(self) -> &'static str { match self { $(Self::$key => $path),+ } }\n            fn decode(self) -> usize { crate::forbidden::decode() }\n        }\n    };\n}\ncatalog! { Hello => \"/hello\", Bye => \"/bye\", }\nfn main() { let _ = (Text::Hello.path(), Text::Bye.decode()); }\n",
    );
    fixture.write("src/forbidden.rs", "pub fn decode() -> usize { 1 }\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-generated-dependency\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let dependency = report["dependencies"]
        .as_array()
        .and_then(|dependencies| {
            dependencies.iter().find(|dependency| {
                dependency["source"] == "crate"
                    && dependency["target"] == "crate::forbidden"
                    && dependency["kind"] == "path-reference"
                    && dependency["target_scope"] == "internal-module"
            })
        })
        .expect("macro-generated dependency");
    assert_eq!(dependency["evidence"]["line"], 7);
    assert_eq!(
        report["violations"][0]["rule_id"],
        "forbid-generated-dependency"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_thread_local_declarations_observe_type_and_initializer_dependencies() {
    // Arrange
    let fixture = TempFixture::new("thread-local-declarations");
    fixture.write(
        "src/main.rs",
        "mod forbidden;\nuse std::cell::Cell;\nthread_local! {\n    static COUNT: Cell<usize> = const { Cell::new(0) };\n    static LIMIT: crate::forbidden::Limit = const { crate::forbidden::Limit };\n}\nfn main() { let _ = COUNT.with(Cell::get); LIMIT.with(|_| ()); }\n",
    );
    fixture.write("src/forbidden.rs", "pub struct Limit;\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-thread-local-dependency\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let dependency = report["dependencies"]
        .as_array()
        .and_then(|dependencies| {
            dependencies.iter().find(|dependency| {
                dependency["source"] == "crate"
                    && dependency["target"] == "crate::forbidden"
                    && dependency["kind"] == "path-reference"
                    && dependency["target_scope"] == "internal-module"
            })
        })
        .expect("thread-local dependency");
    assert_eq!(dependency["evidence"]["line"], 5);
    assert_eq!(
        report["violations"][0]["rule_id"],
        "forbid-thread-local-dependency"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_qualified_std_thread_local_observes_declaration_dependencies() {
    // Arrange
    let fixture = TempFixture::new("qualified-std-thread-local");
    fixture.write(
        "src/main.rs",
        "mod forbidden;\nstd::thread_local! { static LIMIT: crate::forbidden::Limit = const { crate::forbidden::Limit }; }\n::std::thread_local! { static COUNT: u8 = 0; }\nfn main() { LIMIT.with(|_| ()); COUNT.with(|_| ()); }\n",
    );
    fixture.write("src/forbidden.rs", "pub struct Limit;\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-thread-local-dependency\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: [crate::forbidden]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    assert_eq!(
        report["violations"][0]["rule_id"],
        "forbid-thread-local-dependency"
    );
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_observe_workspace_member_with_project_relative_evidence() {
    for virtual_root in [false, true] {
        // Arrange
        let fixture = TempFixture::new(if virtual_root {
            "virtual-member"
        } else {
            "root-member"
        });
        if virtual_root {
            fixture.write(
                "Cargo.toml",
                "[workspace]\nmembers=[\"crates/engine\"]\nresolver=\"3\"\n",
            );
        } else {
            fixture.write_manifest("[workspace]\nmembers=[\"crates/engine\"]\nresolver=\"3\"\n");
        }
        fixture.write(
            "crates/engine/Cargo.toml",
            "[package]\nname=\"member-engine\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
        );
        fixture.write(
            "crates/engine/src/lib.rs",
            "mod domain;\npub fn run() -> domain::Value { domain::Value }\n",
        );
        fixture.write("crates/engine/src/domain.rs", "pub struct Value;\n");

        // Act
        let output = run_custom(
            &fixture,
            "member-engine",
            "lib",
            "x86_64-unknown-linux-gnu",
            &["--format", "json"],
        );
        let report = completed_json(&output, 0);

        // Assert
        assert_eq!(report["decision"], "conformant");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
        assert!(dependency_exists(
            &report,
            "crate",
            "crate::domain",
            "path-reference",
            "internal-module"
        ));
        let evidence = &report["dependencies"][0]["evidence"]["path"];
        assert_eq!(evidence, "crates/engine/src/lib.rs");

        // Act
        let relative = Command::new(env!("CARGO_BIN_EXE_a3-rust-cruiser"))
            .current_dir(fixture.path())
            .args([
                "check",
                ".",
                "--policy",
                "policy.yaml",
                "--package",
                "member-engine",
                "--target",
                "lib",
                "--target-triple",
                "x86_64-unknown-linux-gnu",
                "--format",
                "json",
            ])
            .output()
            .expect("binary should run from workspace");

        // Assert
        assert_eq!(completed_json(&relative, 0), report);

        // Act
        let unknown_member = run_custom(
            &fixture,
            "unknown-member",
            "lib",
            "x86_64-unknown-linux-gnu",
            &[],
        );

        // Assert
        assert_execution_failure(&unknown_member, "missing or ambiguous");

        // Act
        let unknown_target = run_custom(
            &fixture,
            "member-engine",
            "bin:unknown",
            "x86_64-unknown-linux-gnu",
            &[],
        );

        // Assert
        assert_execution_failure(&unknown_target, "target not found");
    }
}

#[test]
fn should_glob_type_rooting_a_path_beside_same_module_value_is_observed() {
    // Arrange
    let fixture = TempFixture::new("glob-type-beside-same-module-value");
    fixture.write(
        "src/main.rs",
        "mod other;\nuse other::*;\nfn Warning() {}\nfn main() { let _ = Warning::is_default; }\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Warning;\nimpl Warning { pub fn is_default() -> bool { true } }\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate",
        "crate::other",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_glob_type_rooting_a_path_beside_value_alias_is_observed() {
    // Arrange
    let fixture = TempFixture::new("glob-type-beside-value-alias");
    fixture.write(
        "src/main.rs",
        "mod other;\nuse other::*;\nuse self::local_fn as Warning;\nfn local_fn() {}\nfn main() { let _ = Warning::is_default; }\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Warning;\nimpl Warning { pub fn is_default() -> bool { true } }\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &report,
        "crate",
        "crate::other",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_same_module_type_beside_glob_type_keeps_local_resolution() {
    // Arrange
    let fixture = TempFixture::new("same-module-type-beside-glob-type");
    fixture.write(
        "src/main.rs",
        "mod other;\nuse other::*;\nstruct Warning;\nimpl Warning { fn is_default() -> bool { true } }\nfn main() { let _ = Warning::is_default; }\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Warning;\nimpl Warning { pub fn is_default() -> bool { true } }\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(!dependency_exists(
        &report,
        "crate",
        "crate::other",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_value_reexport_alias_does_not_root_a_path_beside_an_external_glob() {
    for reexport in [
        "pub use crate::origin::io;\n",
        "pub use super::origin::io;\n",
        "mod inner { pub fn io() {} }\npub use inner::io;\n",
    ] {
        // Arrange
        let fixture = TempFixture::new("value-reexport-alias-beside-external-glob");
        fixture.write(
            "src/main.rs",
            "mod origin;\nmod reexp;\nmod user;\nfn main() { user::run(); }\n",
        );
        fixture.write("src/origin.rs", "pub fn io() {}\n");
        fixture.write("src/reexp.rs", reexport);
        fixture.write(
            "src/user.rs",
            "use crate::reexp::io;\nuse std::*;\npub fn run() { io(); let _ = io::stdout(); }\n",
        );
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert!(dependency_exists(
            &report,
            "crate::user",
            "crate::reexp",
            "import",
            "internal-module"
        ));
        assert!(dependency_exists(
            &report,
            "crate::user",
            "std",
            "path-reference",
            "external-crate"
        ));
        assert!(!dependency_exists(
            &report,
            "crate::user",
            "crate::reexp",
            "path-reference",
            "internal-module"
        ));
    }
}

#[test]
fn should_reexport_alias_of_an_uncertain_namespace_keeps_its_target() {
    let cases = [
        // `inner` is a re-exported module, so `io` there is the type and not `facade::io`.
        (
            "pub(crate) use crate::origin as inner;\npub fn io() {}\n",
            "pub use crate::facade::inner::io;\n",
        ),
        // The same with the re-export named after the module that declares it.
        (
            "pub(crate) use crate::origin as facade;\npub fn io() {}\n",
            "pub use crate::facade::facade::io;\n",
        ),
        // The two cfg branches re-export a value and a type under the same name.
        (
            "pub fn io() {}\n",
            "#[cfg(unix)]\npub use crate::facade::io;\n#[cfg(not(unix))]\npub use crate::origin::io;\n",
        ),
        // One file declares a type and a function under the same name in different cfg branches.
        (
            "#[cfg(unix)]\n#[allow(non_camel_case_types)]\npub struct io {}\n#[cfg(not(unix))]\npub fn io() {}\n",
            "pub use crate::facade::io;\n",
        ),
        // One name is a module in one cfg branch and a re-exported module in the other.
        (
            "#[cfg(unix)]\npub(crate) use crate::origin as inner;\n#[cfg(not(unix))]\npub(crate) mod inner { pub fn io() {} }\n",
            "pub use crate::facade::inner::io;\n",
        ),
        // One cfg branch re-exports a module with a value and a glob supplies one with a type.
        (
            "pub mod values { pub fn io() {} }\n#[cfg(unix)]\npub(crate) use self::values as inner;\n#[cfg(not(unix))]\npub use crate::reexp::hidden::*;\n",
            "pub use crate::facade::inner::io;\npub mod hidden { pub mod inner { #[allow(non_camel_case_types)]\npub struct io; impl io { pub fn stdout() {} } } }\n",
        ),
    ];

    for (facade, reexport) in cases {
        // Arrange
        let fixture = TempFixture::new("uncertain-reexport-namespace");
        fixture.write(
            "src/main.rs",
            "mod facade;\nmod origin;\nmod reexp;\nmod user;\nfn main() {}\n",
        );
        fixture.write("src/facade.rs", facade);
        fixture.write(
            "src/origin.rs",
            "#[allow(non_camel_case_types)]\npub struct io;\nimpl io { pub fn stdout() {} }\n",
        );
        fixture.write("src/reexp.rs", reexport);
        fixture.write(
            "src/user.rs",
            "use crate::reexp::io;\nuse std::*;\npub fn run() { io::stdout(); }\n",
        );
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(
            &run_check_with(
                &fixture,
                "bin",
                "json",
                &["--analysis-profile", "source-union"],
            ),
            0,
        );

        // Assert
        assert!(dependency_exists(
            &report,
            "crate::user",
            "crate::reexp",
            "path-reference",
            "internal-module"
        ));
    }
}

#[test]
fn should_child_modules_of_a_crate_root_are_read_beside_it() {
    // Arrange
    let fixture = TempFixture::new("crate-root-children");
    fixture.write_manifest("[lib]\npath = \"src/entry.rs\"\n");
    for root in ["src/entry", "src/bin/tool", "examples/demo"] {
        fixture.write(&format!("{root}.rs"), "mod helper;\nfn main() {}\n");
        let directory = root.rsplit_once('/').expect("root directory").0;
        fixture.write(&format!("{directory}/helper.rs"), "use std::fmt;\n");
        // rustc never reads this one, although its place fits a file that is not a crate root.
        fixture.write(&format!("{root}/helper.rs"), "use core::fmt;\n");
    }

    for target in ["lib", "bin:tool", "example:demo"] {
        // Act
        let report = completed_json(&run_check_with(&fixture, target, "json", &[]), 0);

        // Assert
        assert_eq!(
            dependency_targets(&report),
            [("crate::helper", "std", "external-crate")]
        );
    }
}

#[test]
fn should_child_modules_of_a_module_named_like_a_crate_root_are_read_below_it() {
    // Arrange
    let fixture = TempFixture::new("module-named-main");
    fixture.write("src/main.rs", "mod outer;\nfn main() {}\n");
    fixture.write("src/outer/mod.rs", "mod main;\nmod lib;\n");
    for name in ["main", "lib"] {
        fixture.write(&format!("src/outer/{name}.rs"), "mod deep;\n");
        fixture.write(&format!("src/outer/{name}/deep.rs"), "use std::fmt;\n");
    }
    fixture.write("src/outer/deep.rs", "use core::fmt;\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(
        dependency_targets(&report),
        [
            ("crate::outer::lib::deep", "std", "external-crate"),
            ("crate::outer::main::deep", "std", "external-crate"),
        ]
    );
}

#[test]
fn should_paths_through_extern_crate_items_depend_on_the_external_crate() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "",
            "use crate::runtime_std::process;",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "",
            "use crate::runtime_std;",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "",
            "fn run() { super::runtime_std::process::exit(0) }",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "fn run() { crate::runtime_std::process::exit(0) }",
            "",
            vec![("crate", "runtime_std", external)],
        ),
        (
            "",
            "extern crate core as inner;\nfn run() { self::inner::mem::drop(1) }",
            vec![("crate::user", "inner", external)],
        ),
        (
            "mod facade { pub extern crate core as inner; }",
            "fn run() { crate::facade::inner::mem::drop(1) }",
            vec![
                ("crate::user", "crate::facade", internal),
                ("crate::user", "inner", external),
            ],
        ),
        (
            "extern crate self as me;\nmod api { pub struct Thing; }",
            "fn run(_: crate::me::api::Thing) {}",
            vec![("crate::user", "crate::api", internal)],
        ),
        (
            "fn runtime_std() {}",
            "fn run() { crate::runtime_std() }",
            vec![("crate::user", "crate", internal)],
        ),
        (
            "mod facade { pub extern crate self as me; }\nmod api { pub struct Thing; }",
            "fn run(_: crate::facade::me::api::Thing) {}",
            vec![
                ("crate::user", "crate::api", internal),
                ("crate::user", "crate::facade", internal),
            ],
        ),
        (
            "mod facade { pub extern crate self as me; pub fn me() {} }",
            "fn run() { crate::facade::me() }",
            vec![("crate::user", "crate::facade", internal)],
        ),
        (
            "struct Item;",
            "fn run(_: crate::Item) {}",
            vec![("crate::user", "crate", internal)],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("extern-crate-items");
        fixture.write(
            "src/main.rs",
            &format!("extern crate std as runtime_std;\nmod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_source_union_observes_both_an_extern_crate_and_a_use_of_one_name() {
    // Arrange
    let fixture = TempFixture::new("extern-crate-or-use");
    fixture.write(
        "src/main.rs",
        "#[cfg(unix)]\nextern crate std as imp;\n#[cfg(not(unix))]\nuse crate::local as imp;\nmod local;\nmod user;\nfn main() {}\n",
    );
    fixture.write("src/local.rs", "pub mod fmt { pub struct Error; }\n");
    fixture.write("src/user.rs", "fn run(_: crate::imp::fmt::Error) {}\n");

    // Act
    let report = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        0,
    );

    // Assert
    assert_eq!(
        dependency_targets(&report),
        [
            ("crate", "crate::local", "internal-module"),
            ("crate::user", "crate", "internal-module"),
            ("crate::user", "imp", "external-crate"),
        ]
    );
}

#[test]
fn should_root_extern_crate_names_be_usable_from_every_module() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "",
            "fn run() { runtime_std::process::exit(0) }",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "",
            "fn run() { ::runtime_std::process::exit(0) }",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "",
            "use runtime_std::process;",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "",
            "use runtime_std as renamed;",
            vec![("crate::user", "runtime_std", external)],
        ),
        (
            "mod nested { pub extern crate std as inner; }\nmod other { pub mod inner {} }",
            "use crate::nested::inner;\nuse crate::other::*;\nfn run() { inner::process::exit(0) }",
            vec![
                ("crate::user", "crate::nested", internal),
                ("crate::user", "crate::nested", internal),
                ("crate::user", "crate::other", internal),
                ("crate::user", "inner", external),
                ("crate::user", "inner", external),
            ],
        ),
        (
            "extern crate self as me;\nmod api { pub struct Thing; }",
            "extern crate core as me;\nfn run(_: ::me::api::Thing) {}",
            vec![("crate::user", "crate::api", internal)],
        ),
        (
            "extern crate self as core;\nmod api { pub struct Thing; }",
            "fn run(_: core::api::Thing, _: ::core::api::Thing) {}",
            vec![
                ("crate::user", "crate::api", internal),
                ("crate::user", "crate::api", internal),
            ],
        ),
        (
            "extern crate self as me;\nmod api { pub struct Thing; }",
            "fn run(_: ::me::api::Thing) {}",
            vec![("crate::user", "crate::api", internal)],
        ),
        (
            "",
            "mod runtime_std { pub fn run() {} }\nfn run() { runtime_std::run() }",
            vec![("crate::user", "crate::user::runtime_std", internal)],
        ),
        (
            "mod other { pub fn run() {} }",
            "use crate::other as runtime_std;\nfn run() { runtime_std::run() }",
            vec![
                ("crate::user", "crate::other", internal),
                ("crate::user", "crate::other", internal),
            ],
        ),
        (
            "",
            "enum runtime_std { A }\nfn run() { let _ = runtime_std::A; }",
            vec![],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("root-extern-crate-names");
        fixture.write(
            "src/main.rs",
            &format!("extern crate std as runtime_std;\nmod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_nested_extern_crate_names_stay_out_of_other_modules() {
    // Arrange
    let fixture = TempFixture::new("nested-extern-crate-name");
    fixture.write(
        "src/main.rs",
        "mod nested { extern crate std as inner; }\nmod user;\nfn main() {}\n",
    );
    fixture.write("src/user.rs", "fn run() { inner::process::exit(0) }\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(dependency_targets(&report), []);
    assert_eq!(
        report["analysis_issues"][0]["reason"],
        "unable to resolve path inner::process::exit"
    );
}

#[test]
fn should_source_union_observes_both_an_extern_crate_and_an_item_of_one_name() {
    let internal = "internal-module";
    let external = "external-crate";
    let module = "mod imp { pub mod mem { pub fn drop(_: i32) {} } }";
    let cases = [
        (
            module,
            "",
            "fn run() { crate::imp::mem::drop(1) }",
            vec![
                ("crate::user", "crate::imp::mem", internal),
                ("crate::user", "imp", external),
            ],
        ),
        (
            module,
            "",
            "fn run() { imp::mem::drop(1) }",
            vec![("crate::user", "imp", external)],
        ),
        (
            module,
            "fn run() { imp::mem::drop(1) }",
            "",
            vec![
                ("crate", "crate::imp::mem", internal),
                ("crate", "imp", external),
            ],
        ),
        (
            "struct imp {}",
            "",
            "use crate::imp;",
            vec![
                ("crate::user", "crate", internal),
                ("crate::user", "imp", external),
            ],
        ),
        (
            "use crate::local as imp;",
            "mod local { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { imp::mem::drop(1) }",
            "",
            vec![
                ("crate", "crate::local", internal),
                ("crate", "crate::local::mem", internal),
                ("crate", "imp", external),
            ],
        ),
        (
            "use crate::local as imp;",
            "mod local {}\nuse imp as picked;",
            "",
            vec![
                ("crate", "crate::local", internal),
                ("crate", "crate::local", internal),
                ("crate", "imp", external),
            ],
        ),
        (
            "extern crate self as imp;",
            "mod mem { pub fn drop(_: i32) {} }",
            "fn run() { ::imp::mem::drop(1) }",
            vec![
                ("crate::user", "crate::mem", internal),
                ("crate::user", "imp", external),
            ],
        ),
        (
            "extern crate self as imp;",
            "mod mem { pub fn drop(_: i32) {} }",
            "fn run() { crate::imp::mem::drop(1) }",
            vec![
                ("crate::user", "crate::mem", internal),
                ("crate::user", "imp", external),
            ],
        ),
        (
            "struct imp {}",
            "use imp as picked;",
            "",
            vec![("crate", "imp", external)],
        ),
        (
            "fn imp() {}",
            "",
            "use crate::imp as picked;",
            vec![
                ("crate::user", "crate", internal),
                ("crate::user", "imp", external),
            ],
        ),
        (
            "struct unrelated;",
            "mod local { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { use crate::local as imp; imp::mem::drop(1) }",
            "",
            vec![
                ("crate", "crate::local", internal),
                ("crate", "crate::local::mem", internal),
            ],
        ),
    ];

    for (other_branch, root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("extern-crate-or-item");
        fixture.write(
            "src/main.rs",
            &format!(
                "#[cfg(unix)]\nextern crate core as imp;\n#[cfg(not(unix))]\n{other_branch}\n{root_items}\nmod user;\nfn main() {{}}\n"
            ),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(
            &run_check_with(
                &fixture,
                "bin",
                "json",
                &["--analysis-profile", "source-union"],
            ),
            0,
        );

        // Assert
        assert_eq!(
            dependency_targets(&report),
            expected,
            "{other_branch} {root_items} {user}"
        );
    }
}

#[test]
fn should_crate_names_take_precedence_over_root_modules_out_of_scope() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "mod imp { pub mod mem { pub fn drop(_: i32) {} } }",
            "extern crate core as imp;\nfn run() { imp::mem::drop(1) }",
            vec![("crate::user", "imp", external)],
        ),
        (
            "mod core { pub mod mem { pub fn drop(_: i32) {} } }",
            "fn run() { core::mem::drop(1) }",
            vec![("crate::user", "core", external)],
        ),
        (
            "mod core { pub mod mem { pub fn drop(_: i32) {} } }",
            "use core::mem;",
            vec![("crate::user", "core", external)],
        ),
        (
            "mod core { pub mod mem { pub fn drop(_: i32) {} } }",
            "use super::*;\nuse std::fmt::*;\nfn run() { core::mem::drop(1) }",
            vec![
                ("crate::user", "crate", internal),
                ("crate::user", "crate::core::mem", internal),
                ("crate::user", "std", external),
            ],
        ),
        (
            "mod core { pub mod mem { pub fn drop(_: i32) {} } }",
            "use std::fmt::*;\nfn run() { core::mem::drop(1) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "std", external),
            ],
        ),
        (
            "mod imp { pub fn run() {} }",
            "enum imp { A }\nfn run() { let _ = imp::A; }",
            vec![],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("crate-name-shadowing");
        fixture.write(
            "src/main.rs",
            &format!("mod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_globs_and_self_imports_read_only_the_type_namespace() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "extern crate core as imp;\nfn imp() {}",
            "use crate::imp::*;",
            vec![("crate::user", "imp", external)],
        ),
        (
            "",
            "macro_rules! imp { () => {} }\nmod imp { pub fn run() {} }\nuse imp::*;",
            vec![("crate::user", "crate::user::imp", internal)],
        ),
        (
            "mod api { pub mod inner { pub fn run() {} } }",
            "use crate::api::{self as renamed};\nfn run() { renamed::inner::run() }",
            vec![
                ("crate::user", "crate::api", internal),
                ("crate::user", "crate::api::inner", internal),
            ],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("type-namespace-imports");
        fixture.write(
            "src/main.rs",
            &format!("mod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_globs_hide_a_crate_only_when_they_bind_its_name() {
    let internal = "internal-module";
    let external = "external-crate";
    let origin = "use core::mem;\npub use std as library;\npub use core::cmp::Ordering;\npub enum Color { Red }\npub mod io { pub fn a() {} pub mod core { pub fn z() {} } }";
    let cases = [
        // An enum.
        (
            "use crate::origin::Color::*;\nuse std::fmt;\nfn run(_: &dyn fmt::Debug) { let _ = Red; std::process::abort() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "std", external),
                ("crate::user", "std", external),
                ("crate::user", "std", external),
            ],
        ),
        // An enum named through an alias.
        (
            "use crate::origin::Color;\nuse Color::*;\nfn run() { let _ = Red; std::process::abort() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "std", external),
            ],
        ),
        // An enum of the importing module.
        (
            "enum Color { Red }\nuse Color::*;\nfn run() { let _ = Red; std::process::abort() }",
            vec![("crate::user", "std", external)],
        ),
        // A module named through an alias, which binds the name of one crate.
        (
            "use crate::origin::io;\nuse io::*;\nfn run() { a(); core::z(); std::process::abort() }",
            vec![
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "crate::origin::io::core", internal),
                ("crate::user", "std", external),
            ],
        ),
        // A private import of the glob's module is not brought in beside the same name here.
        (
            "use crate::origin::*;\nuse core::mem;\nfn run() { mem::forget(0) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "core", external),
                ("crate::user", "crate::origin", internal),
            ],
        ),
        // A module that a public glob re-exports may bind the name or not.
        (
            "use crate::facade::io;\nuse io::*;\nfn run() { core::z() }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::facade", internal),
                ("crate::user", "crate::facade", internal),
                ("crate::user", "crate::facade", internal),
            ],
        ),
        // The crate root named through an alias of the crate itself.
        (
            "use this::*;\nfn run() { alloc::z() }",
            vec![
                ("crate::user", "crate", internal),
                ("crate::user", "crate::alloc", internal),
            ],
        ),
        // The same alias read from the extern prelude.
        (
            "use ::this::*;\nfn run() { alloc::z() }",
            vec![
                ("crate::user", "crate", internal),
                ("crate::user", "crate::alloc", internal),
            ],
        ),
        // A module re-exported through a local name equal to that of a crate.
        (
            "use crate::renamed::io::*;\nfn run() { core::z() }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::renamed", internal),
                ("crate::user", "crate::renamed", internal),
            ],
        ),
        // A module visible only within the parent of the glob's module.
        (
            "use crate::scoped::*;\nfn run() { core::z() }",
            vec![
                ("crate::user", "crate::scoped", internal),
                ("crate::user", "crate::scoped::core", internal),
            ],
        ),
        // A module restricted to a scope that does not hold the importing module.
        (
            "use crate::scoped::closed::*;\nfn run() { core::mem::forget(0) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::scoped::closed", internal),
            ],
        ),
        // An enum in one cfg branch and a module from a public glob in another.
        (
            "use crate::branched::io::*;\nfn run() { core::z() }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::branched", internal),
                ("crate::user", "crate::branched", internal),
            ],
        ),
        // A function that a single-segment import reads beside the crate.
        (
            "pub use crate::called::*;\nuse core as call;\nfn run() { call() }",
            vec![
                ("crate::user", "crate::called", internal),
                ("crate::user", "crate::called", internal),
            ],
        ),
        // An enum of another crate, re-exported here.
        (
            "use crate::origin::Ordering::*;\nfn run() { let _ = Less; std::process::abort() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "std", external),
            ],
        ),
        // A module of another crate, re-exported here, which may hold the name.
        (
            "use crate::origin::library::*;\nfn run() { alloc::dealloc() }",
            vec![
                ("crate::user", "alloc", external),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
            ],
        ),
        // A crate imported by its own name.
        (
            "use crate::origin::Color::*;\nuse core;\nfn run() { let _ = Red; core::mem::forget(0) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "core", external),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
            ],
        ),
    ];

    for (user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("glob-beside-crate-name");
        fixture.write(
            "src/main.rs",
            "extern crate self as this;\npub mod alloc { pub fn z() {} }\nmod facade { pub use crate::origin::*; }\nmod renamed { use crate::origin as core; pub use core::io; }\nmod branched { #[cfg(windows)] pub enum io { A } #[cfg(not(windows))] pub use crate::origin::*; }\nmod scoped { pub(super) mod core { pub fn z() {} } pub mod closed { pub(super) mod core {} } }\nmod called { pub fn core() {} }\nmod origin;\nmod user;\nfn main() {}\n",
        );
        fixture.write("src/origin.rs", origin);
        fixture.write("src/user.rs", user);

        for profile in ["compilation", "source-union"] {
            // Act
            let output = run_check_with(&fixture, "bin", "json", &["--analysis-profile", profile]);
            let report = completed_json(&output, 0);

            // Assert
            let mut targets = dependency_targets(&report);
            targets.retain(|(source, _, _)| *source == "crate::user");
            targets.sort_unstable();
            assert_eq!(targets, expected, "{profile}: {user}");
            assert_eq!(
                report["analysis_issues"],
                serde_json::json!([]),
                "{profile}: {user}"
            );
        }
    }
}

#[test]
fn should_source_union_keep_a_module_that_an_enum_of_another_branch_names() {
    // Arrange
    let fixture = TempFixture::new("glob-of-enum-or-module");
    fixture.write(
        "src/main.rs",
        "mod deep { pub mod source { pub mod io { pub mod core { pub fn z() {} } } } }\nmod middle { #[cfg(windows)] pub enum source { V } #[cfg(not(windows))] pub use crate::deep::*; }\nmod twice { #[cfg(windows)] pub enum io { V } #[cfg(not(windows))] pub use crate::middle::source::*; }\nmod user;\nfn main() {}\n",
    );
    fixture.write(
        "src/user.rs",
        "use crate::twice::io::*;\nfn run() { core::z() }",
    );

    // Act
    let output = run_check_with(
        &fixture,
        "bin",
        "json",
        &["--analysis-profile", "source-union"],
    );
    let report = completed_json(&output, 0);

    // Assert
    let mut targets = dependency_targets(&report);
    targets.retain(|(source, _, _)| *source == "crate::user");
    targets.sort_unstable();
    assert_eq!(
        targets,
        [
            ("crate::user", "core", "external-crate"),
            ("crate::user", "crate::twice", "internal-module"),
            ("crate::user", "crate::twice", "internal-module"),
        ]
    );
}

#[test]
fn should_names_from_a_glob_rooted_by_another_glob_resolve_in_both_profiles() {
    let internal = "internal-module";
    let external = "external-crate";
    let origin = "pub mod io { mod std {} pub mod leaf { pub fn b() {} } pub fn a() {} }\npub enum Color { Red }\nmod core {}";
    let cases = [
        // A module.
        (
            "use crate::origin::*;\nuse io::*;\nfn run() { a() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "crate::origin::io", internal),
            ],
        ),
        // A chain of globs, written in reverse.
        (
            "use leaf::*;\nuse io::*;\nuse crate::origin::*;\nfn run() { b() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "crate::origin::io::leaf", internal),
                ("crate::user", "crate::origin::io::leaf", internal),
            ],
        ),
        // An enum.
        (
            "use crate::origin::*;\nuse Color::*;\nfn run() { let _ = Red; }",
            vec![("crate::user", "crate::origin", internal); 3],
        ),
        // The glob of an enum does not hide a crate.
        (
            "use crate::origin::*;\nuse Color::*;\nfn run() { let _ = Red; std::process::abort() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin", internal),
                ("crate::user", "std", external),
            ],
        ),
        // Neither does a private module of the module it leads to.
        (
            "use crate::origin::*;\nuse io::*;\nfn run() { std::process::abort() }",
            vec![
                ("crate::user", "crate::origin", internal),
                ("crate::user", "crate::origin::io", internal),
                ("crate::user", "std", external),
            ],
        ),
        // A private module of the glob's module does not hide the crate of the same name.
        (
            "use crate::origin::*;\nuse core::mem::*;\nfn run() { forget(0) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "core", external),
                ("crate::user", "crate::origin", internal),
            ],
        ),
    ];

    for (user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("glob-rooted-by-glob");
        fixture.write("src/main.rs", "mod origin;\nmod user;\nfn main() {}\n");
        fixture.write("src/origin.rs", origin);
        fixture.write("src/user.rs", user);

        for profile in ["compilation", "source-union"] {
            // Act
            let output = run_check_with(&fixture, "bin", "json", &["--analysis-profile", profile]);
            let report = completed_json(&output, 0);

            // Assert
            let mut targets = dependency_targets(&report);
            targets.sort_unstable();
            assert_eq!(targets, expected, "{profile} {user}");
            assert_eq!(report["analysis_issues"], serde_json::json!([]), "{user}");
        }
    }
}

#[test]
fn should_path_reference_through_a_glob_rooted_by_another_glob_violate_a_forbidden_rule() {
    // Arrange
    let fixture = TempFixture::new("forbidden-glob-rooted-by-glob");
    fixture.write(
        "src/main.rs",
        "mod hidden;\nmod origin;\nmod user;\nmod value;\nfn main() {}\n",
    );
    // Neither a function nor a private module provides the root.
    fixture.write("src/value.rs", "pub fn io() {}\n");
    fixture.write("src/hidden.rs", "mod io { pub fn a() {} }\n");
    fixture.write("src/origin.rs", "pub mod io { pub fn a() {} }\n");
    fixture.write(
        "src/user.rs",
        "use crate::hidden::*;\nuse crate::value::*;\nuse crate::origin::*;\nuse io::*;\nfn run() { a() }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-io\n    kind: forbidden\n    severity: error\n    from: [crate::user]\n    to: [crate::hidden::io, crate::origin::io, crate::value]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let violations = report["violations"].as_array().expect("violations array");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["target"], "crate::origin::io");
}

#[test]
fn should_glob_beside_a_crate_root_module_of_the_same_name_not_root_another_glob() {
    // Arrange
    let fixture = TempFixture::new("glob-beside-crate-root-module");
    fixture.write(
        "src/main.rs",
        "mod inner;\nmod origin;\nmod user;\nfn main() {}\n",
    );
    fixture.write("src/inner.rs", "pub mod io { pub fn a() {} }\n");
    fixture.write(
        "src/origin.rs",
        "pub mod inner { pub mod io { pub fn a() {} } }\n",
    );
    fixture.write(
        "src/user.rs",
        "use crate::origin::*;\nuse inner::*;\nuse io::*;\nfn run() { a() }\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(!dependency_exists(
        &report,
        "crate::user",
        "crate::inner::io",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_block_scopes_hide_only_the_names_of_their_namespace() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "",
            "fn run() { mod core { pub mod x { pub mod z { pub fn id() {} } } } use core::x as y; use y::z; z::id() }",
            vec![],
        ),
        (
            "mod other { pub fn id() {} }",
            "use crate::other::id;\nfn run() { mod core { pub fn id() {} } use core::id; id() }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "mod other { pub fn id() {} }",
            "use crate::other::*;\nfn run() { #[cfg(any())] let id = 1; id() }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } }",
            "use crate::other::*;\nfn run() { let id = id(); let _ = id; }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } }",
            "use crate::other::*;\nfn run() { for id in id() { let _ = id; } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } }",
            "use crate::other::*;\nfn run() { if let Some(id) = id() { let _ = id; } else { id(); } }",
            vec![("crate::user", "crate::other", internal); 3],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } }",
            "use crate::other::*;\nfn run() { while let Some(id) = id() { let _ = id; } id(); }",
            vec![("crate::user", "crate::other", internal); 3],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } }",
            "use crate::other::*;\nfn run() { if let Some(id) = id() && let Some(_) = Some(id) { let _ = id; } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nfn run() { while let Some(id) = Some(1) { fn inner() { id(); } let _ = id; } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nfn run() { let Item = 1; let _: Item = 2; }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nfn run(x: Option<i32>) { let _ = matches!(x, Some(id) if id > 0); }",
            vec![("crate::user", "crate::other", internal); 1],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nfn run(x: i32) { match x { #[cfg(any())] 0 => (), _ => { id(); } } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nstruct Pair { b: Option<i32> }\nfn run() { let _ = Pair { #[cfg(any())] a: 0, b: id() };  }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() -> Option<i32> { None } pub type Item = i32; }",
            "use crate::other::*;\nstruct Pair { b: i32 }\nfn run(x: Pair) { let Pair { #[cfg(any())] a, b } = x; let _ = b; id(); }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn id() {} }",
            "use crate::other::*;\nstruct Pair { b: u8 }\nfn run(x: Option<Pair>) { while let Some(Pair { #[cfg(any())] id, b: _ }) = x { id(); } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub fn run() {} }",
            "fn check() { macro_rules! emit { ($x:expr) => { $x }; }\n#[cfg(any())] macro_rules! emit { ($x:expr) => { () }; }\nemit!(crate::other::run()); }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "mod other { pub fn run() {} }",
            "fn check() { macro_rules! wrap { ($x:expr) => { matches!($x, ()) }; }\nlet _ = wrap!(crate::other::run());\nmacro_rules! matches { ($x:expr, $p:pat) => { false }; } }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "mod other { pub fn value() -> u8 { 1 } }",
            "fn check() -> Result<(), String> { macro_rules! require { ($a:expr, $e:expr, $l:literal) => { if $a != $e { return Err(format!(\"{} must be {}\", $l, $e)); } }; }\nrequire!(crate::other::value(), 1, \"value\");\nfn format() {}\nOk(()) }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "mod other { pub fn run() {} }",
            "#[allow(unused_macros)]\nmacro_rules! emit { ($x:expr) => { $x }; }\nmacro_rules! emit { ($x:expr) => { $x }; }\nfn check() { emit!(crate::other::run()); }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "mod other { pub fn id() {} }",
            "use crate::other::*;\nstruct Pair { b: u8 }\nfn run(x: Pair) { match x { Pair { #[cfg(any())] a, b: _ } => id() } }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "mod other { pub struct Sized<const N: usize>; }",
            "use crate::other::*;\nfn run() { const SIZE: usize = 1; let _: crate::other::Sized<SIZE>; }",
            vec![("crate::user", "crate::other", internal); 2],
        ),
        (
            "",
            "struct Item;\nimpl Item { fn first<core>(_: core) {} fn second() { core::mem::drop(1) } }",
            vec![("crate::user", "core", external)],
        ),
        (
            "mod other { pub trait Mark {} }",
            "fn run<F: for<T: crate::other::Mark> Fn()>() {}",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "",
            "fn run() { { mod core {} } core::mem::drop(1) }",
            vec![("crate::user", "core", external)],
        ),
        (
            "",
            "fn run() { mod core { pub fn id() {} } use core::id; id() }",
            vec![],
        ),
        (
            "",
            "fn run() { mod core { pub mod x { pub fn id() {} } } use core::x as y; use y::id; id(); y::id() }",
            vec![],
        ),
        (
            "",
            "fn run() { enum Kind { A } use Kind::A; let _ = A; }",
            vec![],
        ),
        (
            "",
            "fn run() { enum Kind { A } use Kind::*; let _ = A; }",
            vec![],
        ),
        (
            "mod other { pub struct Item; }",
            "fn run() { mod core { pub fn id() {} } use {core::id, crate::other::Item}; id(); let _ = Item; }",
            vec![("crate::user", "crate::other", internal)],
        ),
        (
            "",
            "fn run() { mod core { pub fn id() {} } fn nested() { use core::id; id() } nested() }",
            vec![],
        ),
        (
            "",
            "fn run() { mod core {} use ::core::mem; }",
            vec![("crate::user", "core", external)],
        ),
        (
            "",
            "fn run() { fn core() {} use core::mem; }",
            vec![("crate::user", "core", external)],
        ),
        (
            "mod conf { pub fn load() -> i32 { 1 } pub fn more() {} }",
            "use crate::conf;\nfn run() { let conf = conf::load(); conf::more(); }",
            vec![
                ("crate::user", "crate::conf", internal),
                ("crate::user", "crate::conf", internal),
                ("crate::user", "crate::conf", internal),
            ],
        ),
        (
            "",
            "fn run(core: i32) { core::mem::drop(core) }",
            vec![("crate::user", "core", external)],
        ),
        (
            "trait Make { fn make(); }",
            "fn run<core: crate::Make>() { core::make() }",
            vec![("crate::user", "crate", internal)],
        ),
        (
            "trait Make { fn make(); }",
            "struct Item;\nimpl Item { fn run<core: crate::Make>() { core::make() } }",
            vec![("crate::user", "crate", internal)],
        ),
        (
            "trait Make { fn make(); }",
            "trait Run { fn run<core: crate::Make>() { core::make() } }",
            vec![("crate::user", "crate", internal)],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("crate-name-shadowing");
        fixture.write(
            "src/main.rs",
            &format!("mod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_source_union_reaches_the_crate_behind_a_conditional_name() {
    let internal = "internal-module";
    let external = "external-crate";
    let cases = [
        (
            "",
            "#[cfg_attr(unix, cfg(windows))]\nmod core { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { core::mem::drop(1) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::user::core::mem", internal),
            ],
        ),
        (
            "",
            "fn run() { #[cfg(windows)] mod core { pub mod mem { pub fn drop(_: i32) {} } } core::mem::drop(1) }",
            vec![("crate::user", "core", external)],
        ),
        (
            "extern crate core as imp;",
            "fn run() { #[cfg(windows)] mod imp { pub mod mem { pub fn drop(_: i32) {} } } imp::mem::drop(1) }",
            vec![("crate::user", "imp", external)],
        ),
        (
            "",
            "fn run() { #[cfg(windows)] enum Kind { A } #[cfg(windows)] { use Kind::A; let _ = A; } }",
            vec![],
        ),
        (
            "",
            "#[cfg(windows)]\nmod core { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { core::mem::drop(1) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::user::core::mem", internal),
            ],
        ),
        (
            "",
            "#[cfg(windows)]\nmod core { pub mod mem { pub fn drop(_: i32) {} } }\nuse core::mem;",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::user::core::mem", internal),
            ],
        ),
        (
            "mod local { pub mod mem { pub fn drop(_: i32) {} } }",
            "#[cfg(windows)]\nuse crate::local as core;\nfn run() { core::mem::drop(1) }",
            vec![
                ("crate::user", "core", external),
                ("crate::user", "crate::local", internal),
                ("crate::user", "crate::local::mem", internal),
            ],
        ),
        (
            "mod local { pub mod mem { pub fn drop(_: i32) {} } }",
            "#[cfg(windows)]\nmod core {}\nfn run() { use crate::local as core; core::mem::drop(1) }",
            vec![
                ("crate::user", "crate::local", internal),
                ("crate::user", "crate::local::mem", internal),
            ],
        ),
        (
            "",
            "#[cfg(windows)]\nenum core { A }\nfn run() { core::mem::drop(1) }",
            vec![("crate::user", "core", external)],
        ),
        (
            "",
            "#[cfg(windows)]\nmod core { pub mod mem { pub fn drop(_: i32) {} } }\n#[cfg(not(windows))]\nmod core { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { core::mem::drop(1) }",
            vec![("crate::user", "crate::user::core::mem", internal)],
        ),
        (
            "",
            "mod core { pub mod mem { pub fn drop(_: i32) {} } }\nfn run() { core::mem::drop(1) }",
            vec![("crate::user", "crate::user::core::mem", internal)],
        ),
    ];

    for (root_items, user, expected) in cases {
        // Arrange
        let fixture = TempFixture::new("crate-name-shadowing");
        fixture.write(
            "src/main.rs",
            &format!("mod user;\n{root_items}\nfn main() {{}}\n"),
        );
        fixture.write("src/user.rs", user);

        // Act
        let report = completed_json(
            &run_check_with(
                &fixture,
                "bin",
                "json",
                &["--analysis-profile", "source-union"],
            ),
            0,
        );

        // Assert
        assert_eq!(dependency_targets(&report), expected, "{root_items} {user}");
        assert_eq!(report["analysis_issues"], serde_json::json!([]));
    }
}

#[test]
fn should_direct_import_through_a_reexported_module_keeps_its_target() {
    let cases = [
        (
            "src/user.rs",
            "mod user;\n",
            "super::facade::inner::io",
            "crate::user",
        ),
        ("src/main.rs", "", "facade::inner::io", "crate"),
        (
            "src/user.rs",
            "mod user;\n",
            "crate::facade as f;\nuse f::inner::io",
            "crate::user",
        ),
        (
            "src/user.rs",
            "mod user;\nextern crate self as k;\n",
            "crate::value::k;\nuse k::facade::inner::io",
            "crate::user",
        ),
    ];

    for (importer, user_module, import, source) in cases {
        // Arrange
        let fixture = TempFixture::new("direct-import-through-reexported-module");
        let body = format!("use {import};\nuse std::*;\npub fn run() {{ io::stdout(); }}\n");
        let mut main = format!("mod facade;\nmod origin;\nmod value;\n{user_module}");
        fixture.write("src/value.rs", "pub fn k() {}\n");
        if importer == "src/main.rs" {
            main.push_str(&body);
        } else {
            fixture.write(importer, &body);
        }
        main.push_str("fn main() {}\n");
        fixture.write("src/main.rs", &main);
        fixture.write(
            "src/facade.rs",
            "pub(crate) use crate::origin as inner;\npub fn io() {}\n",
        );
        fixture.write(
            "src/origin.rs",
            "#[allow(non_camel_case_types)]\npub struct io;\nimpl io { pub fn stdout() {} }\n",
        );
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert!(
            dependency_exists(
                &report,
                source,
                "crate::facade",
                "path-reference",
                "internal-module"
            ),
            "{import}: {}",
            report["dependencies"]
        );
        assert!(!dependency_exists(
            &report,
            source,
            "std",
            "path-reference",
            "external-crate"
        ));
    }
}

#[test]
fn should_type_reexport_alias_wins_over_an_internal_glob() {
    // Arrange
    let fixture = TempFixture::new("type-reexport-beside-internal-glob");
    fixture.write(
        "src/main.rs",
        "mod origin;\nmod other;\nmod reexp;\nmod user;\nfn main() {}\n",
    );
    fixture.write(
        "src/origin.rs",
        "pub struct Api;\nimpl Api { pub fn make() {} }\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Api;\nimpl Api { pub fn make() {} }\n",
    );
    fixture.write("src/reexp.rs", "pub use crate::origin::Api;\n");
    fixture.write(
        "src/user.rs",
        "use crate::reexp::Api;\nuse crate::other::*;\npub fn run() { Api::make(); }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-other\n    kind: forbidden\n    severity: error\n    from: [crate::user]\n    to: [crate::other]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(report["analysis_issues"], serde_json::json!([]));
    assert_eq!(report["decision"], "conformant");
    assert!(dependency_exists(
        &report,
        "crate::user",
        "crate::reexp",
        "path-reference",
        "internal-module"
    ));
}

#[test]
fn should_type_reexport_beside_a_value_in_another_cfg_branch_stays_ambiguous() {
    // Arrange
    let fixture = TempFixture::new("cfg-mixed-type-reexport");
    fixture.write(
        "src/main.rs",
        "mod origin;\nmod other;\nmod reexp;\nmod user;\nfn main() {}\n",
    );
    fixture.write(
        "src/origin.rs",
        "#[cfg(unix)]\npub struct Api {}\n#[cfg(not(unix))]\n#[allow(non_snake_case)]\npub fn Api() {}\n#[cfg(unix)]\nimpl Api { pub fn make() {} }\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Api;\nimpl Api { pub fn make() {} }\n",
    );
    fixture.write("src/reexp.rs", "pub use crate::origin::Api;\n");
    fixture.write(
        "src/user.rs",
        "use crate::reexp::Api;\nuse crate::other::*;\npub fn run() { Api::make(); }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-other\n    kind: forbidden\n    severity: error\n    from: [crate::user]\n    to: [crate::other]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let source_union = completed_json(
        &run_check_with(
            &fixture,
            "bin",
            "json",
            &["--analysis-profile", "source-union"],
        ),
        1,
    );
    // The inactive function does not make the type uncertain in a compilation.
    let compilation = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    // Without `unix`, the name is only a function there and the glob provides the type.
    assert!(dependency_exists(
        &source_union,
        "crate::user",
        "crate::other",
        "path-reference",
        "internal-module"
    ));
    assert_eq!(compilation["analysis_issues"], serde_json::json!([]));
}

#[test]
fn should_value_generated_by_an_item_macro_keeps_a_type_reexport_ambiguous() {
    // Arrange
    let fixture = TempFixture::new("macro-value-beside-uncertain-type");
    fixture.write(
        "src/main.rs",
        "mod origin;\nmod other;\nmod reexp;\nmod user;\nfn main() {}\n",
    );
    fixture.write(
        "src/origin.rs",
        "#[cfg(version(\"999.0\"))]\npub struct Api {}\nmacro_rules! value { () => { pub fn Api() {} }; }\nvalue!();\n",
    );
    fixture.write(
        "src/other.rs",
        "pub struct Api;\nimpl Api { pub fn make() {} }\n",
    );
    fixture.write("src/reexp.rs", "pub use crate::origin::Api;\n");
    fixture.write(
        "src/user.rs",
        "use crate::reexp::Api;\nuse crate::other::*;\npub fn run() { Api::make(); }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbid-other\n    kind: forbidden\n    severity: error\n    from: [crate::user]\n    to: [crate::other]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let output = run_check(&fixture, "json");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON report");

    // Assert
    assert!(
        report["analysis_issues"]
            .as_array()
            .expect("analysis issues")
            .iter()
            .any(|issue| issue.to_string().contains("crate::other")
                || issue.to_string().contains("forbid-other")),
        "{}",
        report["analysis_issues"]
    );
}

#[test]
fn should_value_imported_through_reexported_modules_does_not_root_a_path() {
    for import in [
        "crate::facade::inner::io",
        "crate::facade::outer::io",
        "super::facade::inner::io",
    ] {
        // Arrange
        let fixture = TempFixture::new("value-through-reexported-module");
        fixture.write(
            "src/main.rs",
            "mod facade;\nmod origin;\nmod user;\nfn main() {}\n",
        );
        fixture.write(
            "src/facade.rs",
            "pub(crate) use crate::origin as inner;\npub(crate) use self::inner as outer;\n",
        );
        fixture.write("src/origin.rs", "pub fn io() {}\n");
        fixture.write(
            "src/user.rs",
            &format!("use {import};\nuse std::*;\npub fn run() {{ let _ = io::stdout(); }}\n"),
        );
        fixture.write("policy.yaml", "rules: []\n");

        // Act
        let report = completed_json(&run_check(&fixture, "json"), 0);

        // Assert
        assert!(
            dependency_exists(
                &report,
                "crate::user",
                "std",
                "path-reference",
                "external-crate"
            ),
            "{import}: {}",
            report["dependencies"]
        );
        assert!(!dependency_exists(
            &report,
            "crate::user",
            "crate::facade",
            "path-reference",
            "internal-module"
        ));
    }
}

#[test]
fn should_include_and_exclude_select_modules_and_edges() {
    // Arrange
    let fixture = TempFixture::new("include-exclude-selection");
    fixture.write_manifest("[dependencies]\nserde_json = \"1\"\n");
    fixture.write(
        "src/main.rs",
        "mod app;\nmod dropped;\nmod kept;\nfn main() {}\n",
    );
    fixture.write(
        "src/app.rs",
        "use crate::dropped::D;\nuse crate::kept::K;\nuse serde_json::Value;\n",
    );
    fixture.write("src/dropped.rs", "pub struct D;\n");
    fixture.write("src/kept.rs", "pub struct K;\n");
    let args = [
        "--include",
        "crate::app",
        "--include",
        "crate::dropped",
        "--exclude",
        "crate::dropped",
    ];

    // Act
    let report = completed_json(&run_check_with(&fixture, "bin", "json", &args), 0);

    // Assert
    assert_eq!(report["modules"], serde_json::json!([{"id": "crate::app"}]));
    assert_eq!(
        report["excluded_scopes"],
        serde_json::json!(["crate::dropped"])
    );
    assert_eq!(report["dependencies"].as_array().map(Vec::len), Some(1));
    assert!(dependency_exists(
        &report,
        "crate::app",
        "serde_json",
        "import",
        "external-crate"
    ));
}

#[test]
fn should_cfg_option_activates_the_guarded_dependency() {
    // Arrange
    let fixture = TempFixture::new("cfg-option");
    fixture.write("src/main.rs", "mod app;\nmod target;\nfn main() {}\n");
    fixture.write("src/app.rs", "#[cfg(custom_flag)]\nuse crate::target::T;\n");
    fixture.write("src/target.rs", "pub struct T;\n");

    // Act
    let inactive = completed_json(&run_check(&fixture, "json"), 0);
    let active = completed_json(
        &run_check_with(&fixture, "bin", "json", &["--cfg", "custom_flag"]),
        0,
    );

    // Assert
    assert_eq!(inactive["dependencies"], serde_json::json!([]));
    assert_eq!(
        active["analysis_context"]["cfg"],
        serde_json::json!(["custom_flag"])
    );
    assert!(dependency_exists(
        &active,
        "crate::app",
        "crate::target",
        "import",
        "internal-module"
    ));
}

#[test]
fn should_module_declaration_is_not_a_dependency_edge() {
    // Arrange
    let fixture = TempFixture::new("declaration-only");
    fixture.write("src/main.rs", "mod child;\nfn main() {}\n");
    fixture.write("src/child.rs", "pub fn run() {}\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(report["dependencies"], serde_json::json!([]));
    assert_eq!(report["module_declarations"][0]["parent"], "crate");
    assert_eq!(report["module_declarations"][0]["child"], "crate::child");
}

#[test]
fn should_use_alias_wins_over_an_external_glob_for_a_path_root() {
    // Arrange
    let fixture = TempFixture::new("alias-beside-external-glob");
    fixture.write_manifest("[dependencies]\nserde_json = \"1\"\n");
    fixture.write("src/main.rs", "mod app;\nmod internal;\nfn main() {}\n");
    fixture.write(
        "src/app.rs",
        "use crate::internal as shared;\nuse serde_json::*;\npub fn run() { shared::run(); }\n",
    );
    fixture.write("src/internal.rs", "pub fn run() {}\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    let path_targets: Vec<&str> = report["dependencies"]
        .as_array()
        .expect("dependencies array")
        .iter()
        .filter(|edge| edge["kind"] == "path-reference")
        .map(|edge| edge["target"].as_str().expect("target"))
        .collect();

    // Assert
    assert_eq!(path_targets, ["crate::internal"]);

    // Arrange
    fixture.write(
        "src/app.rs",
        "use serde_json::*;\npub fn run() { shared::run(); }\n",
    );

    // Act
    let glob_only = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert!(dependency_exists(
        &glob_only,
        "crate::app",
        "serde_json",
        "path-reference",
        "external-crate"
    ));
}

#[test]
fn should_unselected_cargo_dependencies_are_not_external_edges() {
    // Arrange
    let fixture = TempFixture::new("unselected-dependencies");
    fixture.write_manifest(
        "[dependencies]\noptional-dep = { version = \"1\", optional = true }\n[target.aarch64-apple-darwin.dependencies]\nother-target = \"1\"\n",
    );
    fixture.write(
        "src/main.rs",
        "use optional_dep;\nuse other_target;\nfn main() {}\n",
    );

    // Act
    let unselected = json_report(&run_check(&fixture, "json"), 0);
    let selected = completed_json(
        &run_custom(
            &fixture,
            fixture.package(),
            &fixture.target(),
            "aarch64-apple-darwin",
            &["--feature", "optional-dep", "--format", "json"],
        ),
        0,
    );

    // Assert
    assert_eq!(unselected["dependencies"], serde_json::json!([]));
    for target in ["optional_dep", "other_target"] {
        assert!(dependency_exists(
            &selected,
            "crate",
            target,
            "import",
            "external-crate"
        ));
    }
}

#[test]
// flow_id: dependency-edge-position-and-kind-order
fn should_dependency_edges_report_positions_and_kinds_in_canonical_order() {
    // Arrange
    let fixture = dependency_fixture("edge-position-order", "infrastructure");
    fixture.write(
        "src/application.rs",
        "pub use crate::infrastructure::run;\npub fn call() {\n    let _ = \"é漢😀\"; crate::infrastructure::run();\n}\n",
    );
    fixture.write("src/infrastructure.rs", "pub fn run() {}\n");
    fixture.write("policy.yaml", "rules: []\n");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    let edges = report["dependencies"]
        .as_array()
        .expect("dependencies array")
        .iter()
        .filter(|edge| edge["source"] == "crate::application")
        .map(|edge| {
            (
                edge["kind"].as_str(),
                edge["evidence"]["line"].as_u64(),
                edge["evidence"]["column"].as_u64(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        edges,
        [
            (Some("path-reference"), Some(3), Some(20)),
            // Evidence of a `use` edge is the start of the whole declaration.
            (Some("re-export"), Some(1), Some(1)),
        ]
    );
}

#[test]
// flow_id: item-macro-expansion-depth-boundary
fn should_item_macro_chain_resolve_up_to_the_recursion_limit() {
    // Arrange
    let chain = |length: usize| {
        let mut source = String::from("mod target;\n");
        for index in 1..length {
            source.push_str(&format!(
                "macro_rules! step_{index} {{ () => {{ step_{}! {{}} }}; }}\n",
                index + 1
            ));
        }
        source.push_str(&format!(
            "macro_rules! step_{length} {{ () => {{ use crate::target::Thing; }}; }}\nstep_1! {{}}\nfn main() {{}}\n"
        ));
        let fixture = TempFixture::new(&format!("macro-depth-{length}"));
        fixture.write("src/main.rs", &source);
        fixture.write("src/target.rs", "pub struct Thing;\n");
        fixture.write("policy.yaml", "rules: []\n");
        fixture
    };

    // Act
    let at_limit = completed_json(&run_check(&chain(128), "json"), 0);
    let over_limit = json_report(&run_check(&chain(129), "json"), 0);

    // Assert
    assert!(dependency_exists(
        &at_limit,
        "crate",
        "crate::target",
        "import",
        "internal-module"
    ));
    assert_eq!(at_limit["analysis_issues"], serde_json::json!([]));
    assert!(!dependency_exists(
        &over_limit,
        "crate",
        "crate::target",
        "import",
        "internal-module"
    ));
    assert_ne!(over_limit["analysis_issues"], serde_json::json!([]));
}
