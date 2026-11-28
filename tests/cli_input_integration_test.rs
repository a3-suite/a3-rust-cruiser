// integration_id: logical-module-boundary-cli-input

//! Supplemental evidence for CLI input handling.
//!
//! The launched process reads the attribution file and inspects the observed source paths on
//! disk, including symbolic links, so a test double cannot stand in for the filesystem. Each
//! test owns a temporary project and removes it on drop.
//! The retired option and informational alias tests launch the process to observe the exit code
//! and output that users receive.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

static FIXTURE_COUNTER: AtomicUsize = AtomicUsize::new(0);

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

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_a3-rust-cruiser"))
        .args(arguments)
        .output()
        .expect("binary should run")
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
