// integration_id: logical-module-boundary-cli-input

//! Supplemental evidence for CLI input handling.
//!
//! The launched process reads the attribution file and inspects the observed source paths on
//! disk, including symbolic links, so a test double cannot stand in for the filesystem. Each
//! test owns a temporary project and removes it on drop.
//! The attribution outcome tests launch the process because they read observed source files and
//! observe the report that users receive.
//! The retired option and informational alias tests launch the process to observe the exit code
//! and output that users receive.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static FIXTURE_COUNTER: AtomicUsize = AtomicUsize::new(0);
const USING_PROVIDER: &str =
    "mod provider;\nuse crate::provider::Provider;\nfn main() { let _ = Provider; }\n";
const PROVIDER_ENTRY: &str = "  - observed_file_path: src/provider.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: provider\n";

#[test]
fn should_reject_duplicate_attribution() {
    // Arrange
    let fixture = TempFixture::with_sources("duplicate-attribution");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace(
            "observed_file_path: src/provider.rs",
            "observed_file_path: src/main.rs",
        ),
    );

    // Act
    let output = fixture.check();

    // Assert
    assert_rejected(
        &output,
        "duplicate normalized attribution file: src/main.rs",
    );
}

#[test]
fn should_reject_a_missing_observed_path() {
    // Arrange
    let fixture = TempFixture::with_sources("missing-path");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace("src/provider.rs", "src/missing.rs"),
    );

    // Act
    let output = fixture.check();

    // Assert
    assert_rejected(&output, "observed file path is unavailable: src/missing.rs");
}

#[test]
fn should_reject_a_root_escaping_observed_path() {
    // Arrange
    let fixture = TempFixture::with_sources("escaped-path");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace("src/provider.rs", "../provider.rs"),
    );

    // Act
    let output = fixture.check();

    // Assert
    assert_rejected(
        &output,
        "observed file path must be normalized below the project root: ../provider.rs",
    );
}

#[cfg(unix)]
#[test]
fn should_reject_an_observed_path_with_a_symlink_component() {
    // Arrange
    let fixture = TempFixture::with_sources("symlink");
    std::os::unix::fs::symlink(
        fixture.root.join("src/provider.rs"),
        fixture.root.join("src/linked.rs"),
    )
    .expect("source symlink");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace("src/provider.rs", "src/linked.rs"),
    );

    // Act
    let output = fixture.check();

    // Assert
    assert_rejected(
        &output,
        "observed file path contains a symlink: src/linked.rs",
    );
}

#[test]
fn should_reject_retired_sdd_options_as_unknown() {
    for option in [
        "--logical-structure",
        "--projection",
        "--directory-structure",
    ] {
        // Arrange
        let arguments = ["check", ".", option, "retired.sdd.yml"];

        // Act
        let output = run(&arguments);

        // Assert
        assert_rejected(&output, &format!("unknown option: {option}"));
    }
}

#[test]
fn should_support_informational_aliases() {
    for alias in ["-h", "-V"] {
        // Arrange
        let arguments = [alias];

        // Act
        let output = run(&arguments);

        // Assert
        assert_eq!(output.status.code(), Some(0), "{alias}");
        assert!(!output.stdout.is_empty(), "{alias}");
    }
}

#[test]
fn should_accept_an_attribution_for_a_file_outside_the_module_tree() {
    // Arrange
    let fixture = TempFixture::with_sources("unused-file");
    fixture.write("src/unused.rs", "pub fn unused() {}\n");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace(
            "component_dependencies: []",
            "  - observed_file_path: src/unused.rs\n    canonical_scope: fixture\n    component_id: unused\n    element_id: unused\ncomponent_dependencies: []",
        ),
    );

    // Act
    let output = fixture.check();

    // Assert
    assert_eq!(report(&output, 0)["decision"], "conformant");
}

#[test]
fn should_report_every_module_as_unresolved_for_an_empty_file_table() {
    // Arrange
    let fixture = TempFixture::with_sources("empty-file-table");
    let content = attribution();
    let start = content.find("file_attributions:").expect("file table");
    let end = content.find("component_dependencies:").expect("next field");
    fixture.write(
        "attribution.sdd.yml",
        &format!(
            "{}file_attributions: []\n{}",
            &content[..start],
            &content[end..]
        ),
    );

    // Act
    let output = fixture.check();

    // Assert
    let report = report(&output, 2);
    let coverage = &report["normalized_sdd_coverage"];
    assert_eq!(coverage["covered_modules"], serde_json::json!([]));
    let unresolved = coverage["unresolved_modules"]
        .as_array()
        .expect("unresolved modules");
    let ids: Vec<_> = unresolved.iter().map(|m| &m["module_id"]).collect();
    assert_eq!(ids, ["crate", "crate::provider"]);
}

#[test]
fn should_report_one_analysis_issue_for_one_unresolved_module() {
    // Arrange
    let fixture = TempFixture::with_sources("one-unresolved");
    fixture.write("src/main.rs", USING_PROVIDER);
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace(PROVIDER_ENTRY, ""),
    );

    // Act
    let output = fixture.check();

    // Assert
    let report = report(&output, 2);
    assert_eq!(report["analysis_issues"].as_array().map(Vec::len), Some(1));
}

#[test]
fn should_report_one_violation_for_one_undeclared_scope_edge() {
    // Arrange
    let fixture = TempFixture::with_sources("undeclared-scope-edge");
    fixture.write("src/main.rs", USING_PROVIDER);
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace(
            PROVIDER_ENTRY,
            "  - observed_file_path: src/provider.rs\n    canonical_scope: other\n    component_id: provider\n    element_id: provider\n",
        ),
    );

    // Act
    let output = fixture.check();

    // Assert
    let report = report(&output, 1);
    assert_eq!(report["violations"].as_array().map(Vec::len), Some(1));
}

#[test]
fn should_accept_an_attribution_for_a_nested_source_file() {
    // Arrange
    let fixture = TempFixture::with_sources("nested-source");
    fs::create_dir_all(fixture.root.join("src/application"))
        .expect("nested directory should be created");
    fixture.write(
        "src/main.rs",
        "mod application;\nmod provider;\nfn main() {}\n",
    );
    fixture.write("src/application/mod.rs", "pub mod service;\n");
    fixture.write("src/application/service.rs", "pub fn run() {}\n");
    fixture.write(
        "attribution.sdd.yml",
        &attribution().replace(
            "component_dependencies: []",
            "  - observed_file_path: src/application/mod.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: module\n  - observed_file_path: src/application/service.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: service\ncomponent_dependencies: []",
        ),
    );

    // Act
    let output = fixture.check();

    // Assert
    let report = report(&output, 0);
    assert!(
        report["normalized_sdd_coverage"]["covered_modules"]
            .as_array()
            .is_some_and(|modules| modules.contains(&"crate::application::service".into()))
    );
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_a3-rust-cruiser"))
        .args(arguments)
        .output()
        .expect("binary should run")
}

fn report(output: &Output, exit_code: i32) -> serde_json::Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(exit_code), "{stderr}");
    serde_json::from_slice(&output.stdout).expect("JSON report")
}

fn assert_rejected(output: &Output, reason: &str) {
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(reason), "{stderr}");
}

fn attribution() -> String {
    "version: 1\nname: resolved-implementation-attribution\nsource_provenance:\n  producer: owner-resolved-current-family\n  artifacts:\n    - dsl_name: logical-structure\n      version: 2\n      artifact_identity:\n        axes:\n          scope_path: fixture\n      sha256: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n    - dsl_name: projection\n      version: 2\n      artifact_identity:\n        axes:\n          scope_path: fixture\n      sha256: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n    - dsl_name: physical-structure\n      version: 1\n      artifact_identity:\n        axes: {}\n      sha256: cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\nfile_attributions:\n  - observed_file_path: src/main.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: main\n  - observed_file_path: src/provider.rs\n    canonical_scope: fixture\n    component_id: application\n    element_id: provider\ncomponent_dependencies: []\nscope_dependencies: []\n"
        .to_owned()
}

struct TempFixture {
    root: PathBuf,
}

impl TempFixture {
    fn with_sources(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "a3-rust-cruiser-cli-input-{label}-{}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("src")).expect("fixture directory should be created");
        let fixture = Self { root };
        fixture.write(
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        fixture.write("src/main.rs", "mod provider;\nfn main() {}\n");
        fixture.write("src/provider.rs", "pub struct Provider;\n");
        fixture
    }

    fn check(&self) -> Output {
        let attribution = self.root.join("attribution.sdd.yml");
        run(&[
            "check",
            self.root.to_str().expect("fixture path is UTF-8"),
            "--resolved-implementation-attribution",
            attribution.to_str().expect("attribution path is UTF-8"),
            "--package",
            "fixture",
            "--target",
            "bin:fixture",
            "--target-triple",
            "x86_64-unknown-linux-gnu",
            "--format",
            "json",
        ])
    }

    fn write(&self, path: &str, content: &str) {
        fs::write(self.root.join(path), content).expect("fixture file should be written");
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
