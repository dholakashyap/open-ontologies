// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT

//! `lint` read classes and properties only, so a SKOS vocabulary with real
//! faults was reported as having 0 issues, and nothing said that no rule had
//! looked at it (#637).

use open_ontologies::ontology::OntologyService;
use open_ontologies::state::StateDb;
use serde_json::Value;

fn lint(body: &str) -> Value {
    let ttl = format!(
        "@prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix owl: <http://www.w3.org/2002/07/owl#> .\n\
         @prefix e: <https://example.org/> .\n{body}"
    );
    serde_json::from_str(&OntologyService::lint(&ttl).unwrap()).unwrap()
}

/// The (rule, last part of the IRI) of every issue, sorted.
fn found(report: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let entity = i["entity"].as_str().unwrap().trim_end_matches('>');
            (
                i["type"].as_str().unwrap().to_string(),
                entity.rsplit('/').next().unwrap().to_string(),
            )
        })
        .collect();
    out.sort();
    out
}

fn expect(body: &str, want: &[(&str, &str)]) {
    let report = lint(body);
    let want: Vec<(String, String)> =
        want.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(found(&report), want, "{report:#}");
}

#[test]
fn the_vocabulary_of_the_issue_is_not_reported_as_clean() {
    let body = r#"
        e:a a skos:Concept ; skos:prefLabel "Apples"@en, "Pears"@en ; skos:broader e:b ; skos:related e:b .
        e:b a skos:Concept ; skos:broader e:a .
    "#;
    expect(
        body,
        &[
            ("skos_broader_loop", "a"),
            ("skos_missing_label", "b"),
            ("skos_related_ancestor", "a"),
            ("skos_related_ancestor", "b"),
            ("skos_repeated_pref_label", "a"),
        ],
    );
    assert_eq!(lint(body)["skos_concepts_examined"], 2);
}

#[test]
fn the_report_says_what_it_examined() {
    let report = lint("e:x e:y e:z .");
    for key in ["issue_count", "classes_examined", "properties_examined", "skos_concepts_examined"] {
        assert_eq!(report[key], 0, "{key}");
    }
    let report = lint(
        r#"e:A a owl:Class, rdfs:Class . e:B a rdfs:Class . [] a owl:Class .
           e:p a owl:ObjectProperty . e:q a owl:DatatypeProperty . e:c a skos:Concept ."#,
    );
    assert_eq!(report["classes_examined"], 2, "once each, and only what has a name");
    assert_eq!(report["properties_examined"], 2);
    assert_eq!(report["skos_concepts_examined"], 1);
}

#[test]
fn a_sound_vocabulary_has_no_issues() {
    expect(
        r#"
        e:fruit a skos:Concept ; skos:prefLabel "Fruit"@en, "Obst"@de, "fruit" ; skos:narrower e:apple, e:pear .
        e:apple a skos:Concept ; skos:prefLabel "Apple"@en ; skos:altLabel "Apfel"@de ; skos:broader e:fruit ; skos:related e:pear .
        e:pear a skos:Concept ; skos:prefLabel "Pear"@en ; skos:broader e:fruit ; skos:altLabel "Apple"@fr .
        e:other a skos:Concept ; rdfs:label "Named with rdfs:label" .
        "#,
        &[],
    );
}

#[test]
fn a_language_is_the_same_in_any_case_and_no_language_is_its_own() {
    expect(
        r#"e:a a skos:Concept ; skos:prefLabel "One"@en-GB, "Two"@en-gb .
           e:b a skos:Concept ; skos:prefLabel "One", "Two" .
           e:c a skos:Concept ; skos:prefLabel "a \"quoted\"@en", "b"@en ."#,
        &[("skos_repeated_pref_label", "a"), ("skos_repeated_pref_label", "b")],
    );
}

#[test]
fn one_label_in_two_label_properties() {
    expect(
        r#"e:a a skos:Concept ; skos:prefLabel "A"@en ; skos:altLabel "A"@en, "B"@en ; skos:hiddenLabel "B"@en ."#,
        &[("skos_label_overlap", "a"), ("skos_label_overlap", "a")],
    );
}

#[test]
fn an_ancestor_is_found_through_narrower_and_from_either_side_of_related() {
    expect(
        r#"e:top a skos:Concept ; skos:prefLabel "Top"@en ; skos:narrower e:mid ; skos:related e:low .
           e:mid a skos:Concept ; skos:prefLabel "Mid"@en .
           e:low a skos:Concept ; skos:prefLabel "Low"@en ; skos:broader e:mid ."#,
        &[("skos_related_ancestor", "low")],
    );
}

#[test]
fn a_loop_is_one_issue_and_what_hangs_below_it_is_none() {
    let body = r#"
        e:a skos:broader e:b . e:b skos:broader e:c . e:c skos:broader e:a .
        e:below skos:broader e:a . e:own skos:broader e:own .
    "#;
    expect(body, &[("skos_broader_loop", "a"), ("skos_broader_loop", "own")]);
    let report = lint(body);
    let text = report["issues"][0]["message"].as_str().unwrap();
    assert!(text.contains("3 concepts"), "{text}");
}

#[test]
fn a_very_deep_hierarchy_does_not_overflow_the_stack() {
    let mut body = String::new();
    for i in 0..50_000 {
        body.push_str(&format!("e:c{i} skos:broader e:c{} .\n", i + 1));
    }
    expect(&body, &[]);
}

#[test]
fn a_synonym_that_is_the_preferred_label_of_another_concept() {
    expect(
        r#"e:car a skos:Concept ; skos:prefLabel "Car"@en ; skos:altLabel "Automobile"@en .
           e:auto a skos:Concept ; skos:prefLabel "Automobile"@en ."#,
        &[("skos_synonym_is_pref_label", "car")],
    );
}

#[test]
fn feedback_waives_a_skos_rule_like_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let db = StateDb::open(&dir.path().join("state.db")).unwrap();
    let ttl = "<https://example.org/a> a <http://www.w3.org/2004/02/skos/core#Concept> .";
    for _ in 0..3 {
        open_ontologies::feedback::record_tool_feedback(
            &db, "lint", "skos_missing_label", "<https://example.org/a>", false,
        )
        .unwrap();
    }
    let report: Value =
        serde_json::from_str(&OntologyService::lint_with_feedback(ttl, Some(&db)).unwrap()).unwrap();
    assert_eq!(report["issue_count"], 0);
    assert_eq!(report["suppressed_count"], 1);
}
