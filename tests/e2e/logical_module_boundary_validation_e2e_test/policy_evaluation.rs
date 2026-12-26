// contract_id: contract.logical-module-boundary.policy-evaluation
// flow_id: logical-module-boundary-policy-evaluation

use std::collections::BTreeSet;

use super::*;

#[test]
fn should_forbidden_rule_overrides_matching_allowed_rule() {
    // Arrange
    let fixture = dependency_fixture("forbidden-precedence", "infrastructure");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbidden-first\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n    dependency_kinds: [import]\n  - id: forbidden-second\n    kind: forbidden\n    severity: warning\n    from: [crate::application]\n    to: [crate::infrastructure]\n    dependency_kinds: [import]\n  - id: allowed-same\n    kind: allowed\n    severity: warning\n    from: [crate::application]\n    to: [crate::infrastructure]\n    dependency_kinds: [import]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let violations = report["violations"].as_array().expect("violations array");

    // Assert
    assert_eq!(violations.len(), 2);
    for violation in violations {
        assert_eq!(violation["kind"], "forbidden");
        assert_eq!(violation["source"], "crate::application");
        assert_eq!(violation["target"], "crate::infrastructure");
        assert_eq!(violation["dependency_kind"], "import");
        assert_eq!(violation["evidence"]["path"], "src/application.rs");
        assert_eq!(violation["evidence"]["line"], 1);
        assert_eq!(violation["evidence"]["column"], 1);
    }
    assert_eq!(violations[1]["rule_id"], "forbidden-second");
    assert_eq!(violations[1]["severity"], "warning");
    assert_eq!(violations[0]["rule_id"], "forbidden-first");
    assert_eq!(violations[0]["severity"], "error");
}

#[test]
fn should_forbidden_match_suppress_not_allowed_violation() {
    // Arrange
    let fixture = dependency_fixture("forbidden-outside-allowed", "infrastructure");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbidden-infrastructure\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n  - id: allowed-domain\n    kind: allowed\n    severity: error\n    from: [crate::application]\n    to: [crate::domain]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let violations = report["violations"].as_array().expect("violations array");

    // Assert
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["kind"], "forbidden");
    assert_eq!(violations[0]["rule_id"], "forbidden-infrastructure");
}

#[test]
fn should_applicable_allowed_rules_use_target_union() {
    // Arrange
    let fixture = dependency_fixture("allowed-union", "domain");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: allowed-shared\n    kind: allowed\n    severity: warning\n    from: [crate::application]\n    to: [crate::shared]\n  - id: allowed-domain\n    kind: allowed\n    severity: warning\n    from: [crate::application]\n    to: [crate::domain]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 0);

    // Assert
    assert_eq!(report["violations"], serde_json::json!([]));
}

#[test]
fn should_unmatched_applicable_allowed_rules_produce_violation() {
    // Arrange
    let fixture = dependency_fixture("allowed-rejection", "infrastructure");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: allowed-domain\n    kind: allowed\n    severity: error\n    from: [crate::application]\n    to: [crate::domain]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let violation = &report["violations"][0];

    // Assert
    assert_eq!(violation["kind"], "not-allowed");
    assert_eq!(violation["rule_id"], "allowed-domain");
    assert_eq!(violation["severity"], "error");
    assert_eq!(violation["source"], "crate::application");
    assert_eq!(violation["target"], "crate::infrastructure");
    assert_eq!(violation["dependency_kind"], "import");
    assert_eq!(violation["evidence"]["path"], "src/application.rs");
    assert_eq!(violation["evidence"]["line"], 1);
    assert_eq!(violation["evidence"]["column"], 1);
}

#[test]
fn should_circular_rule_is_independent_from_allowed_rules() {
    // Arrange
    let fixture = circular_fixture("circular-independent");

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let violations = report["violations"].as_array().expect("violations array");

    // Assert
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["kind"], "circular");
    assert_eq!(violations[0]["rule_id"], "no-cycle");
    assert_eq!(violations[0]["severity"], "error");
    assert_eq!(violations[0]["source"], "crate::application");
    assert_eq!(violations[0]["target"], "crate::domain");
    assert_eq!(violations[0]["dependency_kind"], "import");
    assert_eq!(violations[0]["evidence"]["path"], "src/application.rs");
    assert_eq!(violations[0]["evidence"]["line"], 1);
    assert_eq!(violations[0]["evidence"]["column"], 1);
    let cycle_path = violations[0]["cycle_path"]
        .as_array()
        .expect("cycle path array");
    assert_eq!(
        cycle_path,
        &["crate::application", "crate::domain", "crate::application"]
    );

    // Arrange
    // A two-module cycle reads the same reversed, so the direction needs three modules.
    let ring = TempFixture::new("three-module-cycle");
    ring.write("src/main.rs", "mod a;\nmod b;\nmod c;\nfn main() {}\n");
    ring.write("src/a.rs", "use crate::b::B;\npub struct A;\n");
    ring.write("src/b.rs", "use crate::c::C;\npub struct B;\n");
    ring.write("src/c.rs", "use crate::a::A;\npub struct C;\n");
    ring.write(
        "policy.yaml",
        "rules:\n  - id: no-ring\n    kind: circular\n    severity: error\n    modules: ['crate::*']\n",
    );

    // Act
    let ring_report = completed_json(&run_check(&ring, "json"), 1);

    // Assert
    assert_eq!(
        ring_report["violations"][0]["cycle_path"],
        serde_json::json!(["crate::a", "crate::b", "crate::c", "crate::a"])
    );
}

/// Lists the cycle paths of one rule, after checking that each violation points at the first
/// dependency of its path.
fn cycle_paths(report: &serde_json::Value, rule_id: &str) -> BTreeSet<String> {
    let violations = report["violations"].as_array().expect("violations array");
    let of_rule = violations.iter().filter(|v| v["rule_id"] == rule_id);
    let paths = of_rule
        .map(|violation| {
            let path = violation["cycle_path"].as_array().expect("cycle path");
            assert_eq!(violation["kind"], "circular");
            assert_eq!(violation["source"], path[0]);
            assert_eq!(violation["target"], path[1]);
            let names = path.iter().map(|id| id.as_str().expect("module id"));
            names
                .map(|id| id.trim_start_matches("crate::"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>();
    let unique = paths.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(unique.len(), paths.len(), "{paths:?}");
    unique
}

#[test]
fn should_circular_rule_reports_the_shortest_cycle_of_each_dependency() {
    // Arrange
    let fixture = TempFixture::new("shortest-circular");
    fixture.write(
        "src/main.rs",
        "mod a;\nmod b;\nmod c;\nmod d;\nfn main() {}\n",
    );
    fixture.write("src/a.rs", "use crate::b::B;\npub struct A;\n");
    fixture.write(
        "src/b.rs",
        "use crate::c::C;\nuse crate::d::D;\npub struct B;\npub fn run() {}\n",
    );
    fixture.write(
        "src/c.rs",
        "use crate::a::A;\nuse crate::d::D;\npub struct C;\n",
    );
    fixture.write(
        "src/d.rs",
        "use crate::c::C;\npub struct D;\nfn f() { crate::b::run(); }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: all\n    kind: circular\n    severity: error\n    modules: ['crate::*']\n  - id: without-a\n    kind: circular\n    severity: error\n    modules: [crate::b, crate::c, crate::d]\n  - id: imports\n    kind: circular\n    severity: error\n    modules: ['crate::*']\n    dependency_kinds: [import]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    for (rule_id, expected) in [
        // `b c d b` is as short as `a b c a` for the dependency of b on c, but comes later by name.
        ("all", ["a b c a", "b d b", "c d c"]),
        ("without-a", ["b c d b", "b d b", "c d c"]),
        ("imports", ["a b c a", "a b d c a", "c d c"]),
    ] {
        assert_eq!(
            cycle_paths(&report, rule_id),
            expected.map(str::to_owned).into(),
            "{rule_id}"
        );
    }
}

#[test]
fn should_circular_rule_completes_for_densely_dependent_modules() {
    // The mutual graph has over 100,000 cycles, and the layered one, which has none, has more paths
    // than could ever be visited.
    let mutual_cycles = (0..9)
        .flat_map(|a| (a + 1..9).map(move |b| format!("m{a} m{b} m{a}")))
        .collect::<BTreeSet<_>>();
    let cases = [
        ("mutual", 9, true, 1, mutual_cycles),
        ("layered", 40, false, 0, BTreeSet::new()),
    ];
    for (label, count, is_mutual, exit_code, cycles) in cases {
        // Arrange
        let fixture = TempFixture::new(&format!("dense-{label}"));
        let modules = (0..count).map(|index| format!("mod m{index};\n"));
        fixture.write(
            "src/main.rs",
            &format!("{}fn main() {{}}\n", modules.collect::<String>()),
        );
        for source in 0..count {
            let uses = (0..count)
                .filter(|&target| source < target || (is_mutual && source > target))
                .map(|target| format!("use crate::m{target}::T as T{target};\n"))
                .collect::<String>();
            fixture.write(
                &format!("src/m{source}.rs"),
                &format!("{uses}pub struct T;\n"),
            );
        }
        fixture.write(
            "policy.yaml",
            "rules:\n  - id: no-cycle\n    kind: circular\n    severity: error\n    modules: ['crate::*']\n",
        );

        // Act
        let report = completed_json(&run_check(&fixture, "json"), exit_code);

        // Assert
        assert_eq!(cycle_paths(&report, "no-cycle"), cycles, "{label}");
    }
}

#[test]
fn should_text_report_projects_circular_cycle_path() {
    // Arrange
    let fixture = circular_fixture("text-circular-report");

    // Act
    let output = run_check(&fixture, "text");
    let payload = completed_text(&output, 1);

    // Assert
    assert!(payload.contains("violations:\n  - no-cycle circular"));
    assert!(
        payload.contains("cycle_path: crate::application -> crate::domain -> crate::application")
    );
}

#[test]
fn should_module_patterns_match_segments_in_from_and_to() {
    // Arrange
    let fixture = TempFixture::new("policy-pattern-from-to");
    fixture.write("src/main.rs", "mod app;\nmod infra;\nfn main() {}\n");
    fixture.write(
        "src/app/mod.rs",
        "pub mod deep;\nuse crate::infra::Root;\nuse crate::infra::db::Db;\n",
    );
    fixture.write("src/app/deep.rs", "use crate::infra::db::Db;\n");
    fixture.write("src/infra/mod.rs", "pub mod db;\npub struct Root;\n");
    fixture.write("src/infra/db.rs", "pub struct Db;\n");
    let rules = [
        ("literal", "crate::app", "crate::infra"),
        ("literal-prefix", "crate::ap", "crate::**"),
        ("single-from", "crate::*", "crate::infra::db"),
        ("single-to", "crate::app", "crate::*"),
        ("single-nested", "crate::app::*", "crate::infra::db"),
        ("multi-from", "crate::app::**", "crate::infra::db"),
        ("multi-two", "crate::**", "crate::infra::db"),
        ("multi-to", "crate::app", "crate::**::infra::**"),
    ];
    let policy: String = rules
        .iter()
        .map(|(id, from, to)| {
            format!(
                "  - id: {id}\n    kind: forbidden\n    severity: error\n    from: ['{from}']\n    to: ['{to}']\n"
            )
        })
        .collect();
    fixture.write("policy.yaml", &format!("rules:\n{policy}"));

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    assert_eq!(
        violating_edges(&report),
        expected_edges(&[
            ("literal", "crate::app", "crate::infra"),
            ("single-from", "crate::app", "crate::infra::db"),
            ("single-to", "crate::app", "crate::infra"),
            ("single-nested", "crate::app::deep", "crate::infra::db"),
            ("multi-from", "crate::app", "crate::infra::db"),
            ("multi-from", "crate::app::deep", "crate::infra::db"),
            ("multi-two", "crate::app", "crate::infra::db"),
            ("multi-two", "crate::app::deep", "crate::infra::db"),
            ("multi-to", "crate::app", "crate::infra"),
            ("multi-to", "crate::app", "crate::infra::db"),
        ])
    );
}

#[test]
fn should_module_patterns_match_segments_in_circular_modules() {
    // Arrange
    let fixture = TempFixture::new("policy-pattern-circular");
    fixture.write(
        "src/main.rs",
        "mod left;\nmod right;\nmod nest;\nfn main() {}\n",
    );
    fixture.write("src/left.rs", "use crate::right::R;\npub struct L;\n");
    fixture.write("src/right.rs", "use crate::left::L;\npub struct R;\n");
    fixture.write("src/nest/mod.rs", "pub mod a;\npub mod b;\n");
    fixture.write("src/nest/a.rs", "use crate::nest::b::B;\npub struct A;\n");
    fixture.write("src/nest/b.rs", "use crate::nest::a::A;\npub struct B;\n");
    let rules = [
        ("literal", "'crate::left', 'crate::right'"),
        ("literal-prefix", "'crate::lef', 'crate::right'"),
        ("single", "'crate::*'"),
        ("multi", "'crate::nest::**'"),
    ];
    let policy: String = rules
        .iter()
        .map(|(id, modules)| {
            format!(
                "  - id: {id}\n    kind: circular\n    severity: error\n    modules: [{modules}]\n"
            )
        })
        .collect();
    fixture.write("policy.yaml", &format!("rules:\n{policy}"));

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let cycles: BTreeSet<(String, bool)> = violating_edges(&report)
        .into_iter()
        .map(|(rule, source, _)| (rule, source.starts_with("crate::nest::")))
        .collect();

    // Assert
    assert_eq!(
        cycles,
        [("literal", false), ("single", false), ("multi", true),]
            .into_iter()
            .map(|(rule, nested)| (rule.to_owned(), nested))
            .collect()
    );
}

#[test]
fn should_to_patterns_match_external_crates_by_their_source_name() {
    // Arrange
    let fixture = TempFixture::new("policy-external-crates");
    fixture.write_manifest(
        "[dependencies]\nre-named = { version = \"1\", package = \"serde_json\" }\n",
    );
    fixture.write(
        "src/main.rs",
        "extern crate std as runtime_std;\nuse re_named::Value;\nuse core as aliased;\nfn main() { crate::runtime_std::process::exit(0); }\n",
    );
    let rules: String = [
        ("literal-extern-alias", "runtime_std"),
        ("literal-renamed", "re_named"),
        ("hyphenated-name", "re-named"),
        ("original-extern-name", "std"),
        ("original-package-name", "serde_json"),
        ("use-alias", "aliased"),
        ("original-use-name", "core"),
        ("single-wildcard", "*"),
        ("two-segments", "*::*"),
        ("multi-wildcard", "re_named::**"),
    ]
    .iter()
    .map(|(id, to)| {
        format!(
            "  - id: {id}\n    kind: forbidden\n    severity: error\n    from: [crate]\n    to: ['{to}']\n"
        )
    })
    .collect();
    fixture.write("policy.yaml", &format!("rules:\n{rules}"));

    // Act
    let forbidden = completed_json(&run_check(&fixture, "json"), 1);
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: allowed\n    kind: allowed\n    severity: error\n    from: [crate]\n    to: [runtime_std, re_named]\n",
    );
    let allowed = completed_json(&run_check(&fixture, "json"), 1);
    let matches = |report: &serde_json::Value| -> Vec<(String, String)> {
        let mut matches: Vec<_> = report["violations"]
            .as_array()
            .expect("violations array")
            .iter()
            .map(|violation| {
                (
                    violation["rule_id"].as_str().expect("rule ID").to_owned(),
                    violation["target"].as_str().expect("target").to_owned(),
                )
            })
            .collect();
        matches.sort();
        matches
    };

    // Assert
    assert_eq!(
        matches(&forbidden),
        [
            ("literal-extern-alias", "runtime_std"),
            ("literal-renamed", "re_named"),
            ("multi-wildcard", "re_named"),
            ("original-use-name", "core"),
            ("single-wildcard", "core"),
            ("single-wildcard", "re_named"),
            ("single-wildcard", "runtime_std"),
        ]
        .map(|(rule, target)| (rule.to_owned(), target.to_owned()))
    );
    assert_eq!(
        matches(&allowed),
        [("allowed".to_owned(), "core".to_owned())]
    );
}

#[test]
fn should_rule_dependency_kinds_select_the_dependencies() {
    // Arrange
    let fixture = TempFixture::new("policy-dependency-kinds");
    fixture.write(
        "src/main.rs",
        "mod app;\nmod imported;\nmod exported;\nmod referenced;\nfn main() {}\n",
    );
    fixture.write(
        "src/app.rs",
        "use crate::imported::I;\npub use crate::exported::E;\npub fn run() { crate::referenced::call(); }\n",
    );
    fixture.write("src/imported.rs", "use crate::app::run;\npub struct I;\n");
    fixture.write("src/exported.rs", "pub struct E;\n");
    fixture.write("src/referenced.rs", "pub fn call() {}\n");
    let forbidden: String = [
        ("import-only", "    dependency_kinds: [import]\n"),
        ("re-export-only", "    dependency_kinds: [re-export]\n"),
        ("path-only", "    dependency_kinds: [path-reference]\n"),
        ("every-kind", ""),
    ]
    .iter()
    .map(|(id, kinds)| {
        format!(
            "  - id: {id}\n    kind: forbidden\n    severity: error\n    from: [crate::app]\n    to: ['crate::*']\n{kinds}"
        )
    })
    .collect();
    let others = "  - id: import-cycle\n    kind: circular\n    severity: error\n    modules: [crate::app, crate::imported]\n    dependency_kinds: [import]\n  - id: re-export-cycle\n    kind: circular\n    severity: error\n    modules: [crate::app, crate::imported]\n    dependency_kinds: [re-export]\n";
    fixture.write("policy.yaml", &format!("rules:\n{forbidden}{others}"));

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let kinds: BTreeSet<(String, String)> = report["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .map(|violation| {
            (
                violation["rule_id"].as_str().expect("rule ID").to_owned(),
                violation["dependency_kind"]
                    .as_str()
                    .expect("dependency kind")
                    .to_owned(),
            )
        })
        .collect();

    // Assert
    assert_eq!(
        kinds,
        [
            ("import-only", "import"),
            ("re-export-only", "re-export"),
            ("path-only", "path-reference"),
            ("every-kind", "import"),
            ("every-kind", "re-export"),
            ("every-kind", "path-reference"),
            ("import-cycle", "import"),
        ]
        .into_iter()
        .map(|(rule, kind)| (rule.to_owned(), kind.to_owned()))
        .collect()
    );

    // Arrange
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: allowed-import-only\n    kind: allowed\n    severity: error\n    from: [crate::app]\n    to: [crate]\n    dependency_kinds: [import]\n",
    );

    // Act
    let allowed_report = completed_json(&run_check(&fixture, "json"), 1);
    let allowed_kinds: BTreeSet<&str> = allowed_report["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .filter_map(|violation| violation["dependency_kind"].as_str())
        .collect();

    // Assert
    assert_eq!(allowed_kinds, BTreeSet::from(["import"]));
}

#[test]
fn should_circular_violation_report_a_dependency_of_a_specified_kind() {
    // Arrange
    let fixture = TempFixture::new("policy-circular-reported-kind");
    fixture.write("src/main.rs", "mod left;\nmod right;\nfn main() {}\n");
    fixture.write(
        "src/left.rs",
        "use crate::right::R;\npub fn call() { crate::right::call() }\n",
    );
    fixture.write(
        "src/right.rs",
        "pub struct R;\npub fn call() { crate::left::call() }\n",
    );
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: path-cycle\n    kind: circular\n    severity: error\n    modules: [crate::left, crate::right]\n    dependency_kinds: [path-reference]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);
    let violations = report["violations"].as_array().expect("violations array");

    // Assert
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["dependency_kind"], "path-reference");
    assert_eq!(violations[0]["evidence"]["path"], "src/left.rs");
    assert_eq!(violations[0]["evidence"]["line"], 2);
}

fn violating_edges(report: &serde_json::Value) -> BTreeSet<(String, String, String)> {
    report["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .map(|violation| {
            let field = |name: &str| violation[name].as_str().expect(name).to_owned();
            (field("rule_id"), field("source"), field("target"))
        })
        .collect()
}

fn expected_edges(edges: &[(&str, &str, &str)]) -> BTreeSet<(String, String, String)> {
    edges
        .iter()
        .map(|(rule, source, target)| {
            (
                (*rule).to_owned(),
                (*source).to_owned(),
                (*target).to_owned(),
            )
        })
        .collect()
}

#[test]
fn should_warning_only_violation_is_non_conformant() {
    // Arrange
    let fixture = dependency_fixture("warning-only", "infrastructure");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: warned\n    kind: forbidden\n    severity: warning\n    from: [crate::application]\n    to: [crate::infrastructure]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    assert_eq!(report["decision"], "non-conformant");
    assert_eq!(report["violations"][0]["severity"], "warning");
}

#[test]
fn should_allowed_union_miss_reports_applicable_rule_ids() {
    // Arrange
    let fixture = dependency_fixture("union-miss", "infrastructure");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: allowed-shared\n    kind: allowed\n    severity: error\n    from: [crate::application]\n    to: [crate::shared]\n  - id: allowed-domain\n    kind: allowed\n    severity: error\n    from: [crate::application]\n    to: [crate::domain]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    let edges = violating_edges(&report);
    for violation in report["violations"].as_array().expect("violations array") {
        assert_eq!(violation["kind"], "not-allowed");
    }
    assert!(!edges.is_empty());
    for (rule_id, source, target) in edges {
        assert!(matches!(
            rule_id.as_str(),
            "allowed-shared" | "allowed-domain"
        ));
        assert_eq!(source, "crate::application");
        assert_eq!(target, "crate::infrastructure");
    }
}

#[test]
fn should_violation_evidence_points_at_the_observed_position_inside_a_line() {
    // Arrange
    let fixture = dependency_fixture("evidence-position", "infrastructure");
    fixture.write(
        "src/application.rs",
        "pub fn run() {\n    let _ = \"abc\"; crate::infrastructure::run();\n}\n",
    );
    fixture.write("src/infrastructure.rs", "pub fn run() {}\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbidden-infrastructure\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    assert_eq!(report["violations"][0]["evidence"]["line"], 2);
    assert_eq!(report["violations"][0]["evidence"]["column"], 20);
}

#[test]
fn should_violation_column_counts_unicode_scalar_values() {
    // Arrange
    let fixture = dependency_fixture("unicode-column", "infrastructure");
    fixture.write(
        "src/application.rs",
        "pub fn run() {\n    let _ = \"é漢😀\"; crate::infrastructure::run();\n}\n",
    );
    fixture.write("src/infrastructure.rs", "pub fn run() {}\n");
    fixture.write(
        "policy.yaml",
        "rules:\n  - id: forbidden-infrastructure\n    kind: forbidden\n    severity: error\n    from: [crate::application]\n    to: [crate::infrastructure]\n",
    );

    // Act
    let report = completed_json(&run_check(&fixture, "json"), 1);

    // Assert
    assert_eq!(report["violations"][0]["evidence"]["line"], 2);
    assert_eq!(report["violations"][0]["evidence"]["column"], 20);
}
