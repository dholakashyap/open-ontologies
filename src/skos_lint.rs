// SPDX-FileCopyrightText: 2026 Fabio Rovai
// SPDX-License-Identifier: MIT

//! The SKOS part of `lint`.
//!
//! The other lint rules read classes and properties. A SKOS vocabulary has
//! neither, so a thesaurus with real faults was reported as having none (#637).
//!
//! | Rule | Severity | Basis |
//! |------|----------|-------|
//! | `skos_repeated_pref_label` | warning | S14: one `prefLabel` per language |
//! | `skos_label_overlap` | warning | S13: the three label properties are disjoint |
//! | `skos_related_ancestor` | warning | S27: `related` is disjoint with `broaderTransitive` |
//! | `skos_broader_loop` | warning | convention: SKOS allows it, a hierarchy does not |
//! | `skos_missing_label` | warning | convention: a concept needs a name |
//! | `skos_synonym_is_pref_label` | info | convention: one word leads to one concept |

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use oxigraph::model::{NamedNodeRef, NamedOrBlankNode, Term};
use oxigraph::store::Store;

const SKOS: &str = "http://www.w3.org/2004/02/skos/core#";
const SKOS_XL: &str = "http://www.w3.org/2008/05/skos-xl#";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";

/// A loop can run through a whole vocabulary; the message names this many.
const MAX_NAMED: usize = 5;

/// The issues found, and how many concepts were looked at.
pub struct SkosReport {
    pub issues: Vec<serde_json::Value>,
    pub concepts: usize,
}

/// Concept -> concepts one step away.
type Links = BTreeMap<String, BTreeSet<String>>;
/// (concept, label) pairs, the label written as in Turtle with its language.
type Labels = BTreeSet<(String, String)>;

/// Check every SKOS concept and label in `store`.
pub fn check(store: &Store) -> anyhow::Result<SkosReport> {
    let mut concepts: BTreeSet<String> = BTreeSet::new();
    for (subject, object) in pairs(store, RDF_TYPE)? {
        if matches!(&object, Term::NamedNode(n) if n.as_str() == format!("{SKOS}Concept")) {
            concepts.insert(subject);
        }
    }

    let broader = broader_links(store)?;
    let pref = labels(store, "prefLabel")?;
    let alt = labels(store, "altLabel")?;
    let hidden = labels(store, "hiddenLabel")?;

    let mut issues = Vec::new();
    repeated_pref_labels(&pref, &mut issues);
    overlapping_labels(&pref, &alt, &hidden, &mut issues);
    related_ancestors(store, &broader, &mut issues)?;
    broader_loops(&broader, &mut issues);
    missing_labels(store, &concepts, &pref, &mut issues)?;
    synonyms_of_others(&concepts, &pref, &alt, &mut issues);

    Ok(SkosReport { issues, concepts: concepts.len() })
}

fn issue(severity: &str, rule: &str, entity: &str, message: String) -> serde_json::Value {
    serde_json::json!({
        "severity": severity,
        "type": rule,
        "entity": entity,
        "message": message,
    })
}

/// The named subjects of `predicate` with their objects. A blank node has no
/// name that a reader could look up, so it is left out, as in the other rules.
fn pairs(store: &Store, predicate: &str) -> anyhow::Result<Vec<(String, Term)>> {
    let mut out = Vec::new();
    for quad in store.quads_for_pattern(None, Some(NamedNodeRef::new(predicate)?), None, None) {
        let quad = quad?;
        if let NamedOrBlankNode::NamedNode(subject) = quad.subject {
            out.push((subject.to_string(), quad.object));
        }
    }
    Ok(out)
}

fn links(store: &Store, property: &str) -> anyhow::Result<Vec<(String, String)>> {
    Ok(pairs(store, &format!("{SKOS}{property}"))?
        .into_iter()
        .filter_map(|(subject, object)| match object {
            Term::NamedNode(n) => Some((subject, n.to_string())),
            _ => None,
        })
        .collect())
}

fn labels(store: &Store, property: &str) -> anyhow::Result<Labels> {
    Ok(pairs(store, &format!("{SKOS}{property}"))?
        .into_iter()
        .filter_map(|(subject, object)| match object {
            Term::Literal(l) => Some((subject, l.to_string())),
            _ => None,
        })
        .collect())
}

/// Each concept's broader concepts, however the file says it: `narrower` is
/// the inverse of `broader`, and the transitive forms say the same of a pair.
fn broader_links(store: &Store) -> anyhow::Result<Links> {
    let mut up = Links::new();
    for property in ["broader", "broaderTransitive"] {
        for (child, parent) in links(store, property)? {
            up.entry(child).or_default().insert(parent);
        }
    }
    for property in ["narrower", "narrowerTransitive"] {
        for (parent, child) in links(store, property)? {
            up.entry(child).or_default().insert(parent);
        }
    }
    Ok(up)
}

/// Everything above `start`. It holds `start` itself only when there is a loop.
fn ancestors(up: &Links, start: &str) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut todo = vec![start.to_string()];
    while let Some(concept) = todo.pop() {
        for parent in up.get(&concept).into_iter().flatten() {
            if seen.insert(parent.clone()) {
                todo.push(parent.clone());
            }
        }
    }
    seen
}

/// The language tag of a label written as in Turtle, or "" without one.
fn language(label: &str) -> &str {
    match label.rsplit_once('"') {
        Some((_, rest)) => rest.strip_prefix('@').unwrap_or(""),
        None => "",
    }
}

fn repeated_pref_labels(pref: &Labels, issues: &mut Vec<serde_json::Value>) {
    let mut by_language: BTreeMap<(&str, String), Vec<&str>> = BTreeMap::new();
    for (concept, label) in pref {
        by_language
            .entry((concept, language(label).to_ascii_lowercase()))
            .or_default()
            .push(label);
    }
    for ((concept, language), found) in by_language {
        if found.len() > 1 {
            let which = if language.is_empty() {
                "without a language".to_string()
            } else {
                format!("in \"{language}\"")
            };
            issues.push(issue(
                "warning",
                "skos_repeated_pref_label",
                concept,
                format!("{concept} has {} skos:prefLabel {which}: {}", found.len(), some(&found)),
            ));
        }
    }
}

fn overlapping_labels(
    pref: &Labels,
    alt: &Labels,
    hidden: &Labels,
    issues: &mut Vec<serde_json::Value>,
) {
    for (one, other, first, second) in [
        ("prefLabel", "altLabel", pref, alt),
        ("prefLabel", "hiddenLabel", pref, hidden),
        ("altLabel", "hiddenLabel", alt, hidden),
    ] {
        for (concept, label) in first.intersection(second) {
            issues.push(issue(
                "warning",
                "skos_label_overlap",
                concept,
                format!("{concept} has {label} as skos:{one} and as skos:{other}"),
            ));
        }
    }
}

fn related_ancestors(
    store: &Store,
    up: &Links,
    issues: &mut Vec<serde_json::Value>,
) -> anyhow::Result<()> {
    let mut above: HashMap<String, HashSet<String>> = HashMap::new();
    let mut reported: BTreeSet<(String, String)> = BTreeSet::new();
    for (subject, object) in links(store, "related")? {
        // `related` is symmetric, so the ancestor can be on either side.
        for (concept, other) in [(&subject, &object), (&object, &subject)] {
            let over = above.entry(concept.clone()).or_insert_with(|| ancestors(up, concept));
            if over.contains(other) && reported.insert((concept.clone(), other.clone())) {
                issues.push(issue(
                    "warning",
                    "skos_related_ancestor",
                    concept,
                    format!("{concept} is skos:related to {other}, which is also above it in skos:broader"),
                ));
            }
        }
    }
    Ok(())
}

/// One issue per loop, on its first concept, and not one per concept in it.
fn broader_loops(up: &Links, issues: &mut Vec<serde_json::Value>) {
    for group in loops(up) {
        let names: Vec<&str> = group.iter().map(String::as_str).collect();
        let message = match names[..] {
            [only] => format!("{only} is skos:broader than itself"),
            _ => format!("skos:broader runs in a loop through {} concepts: {}", names.len(), some(&names)),
        };
        issues.push(issue("warning", "skos_broader_loop", names[0], message));
    }
}

/// The groups of concepts that are all above each other (Tarjan's strongly
/// connected components), sorted. Written without recursion: a vocabulary is a
/// file somebody else wrote, and a deep one must not overflow the stack.
fn loops(up: &Links) -> Vec<Vec<String>> {
    let none = BTreeSet::new();
    let parents = |concept: &str| up.get(concept).unwrap_or(&none).iter();
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut low: HashMap<&str, usize> = HashMap::new();
    let mut open: Vec<&str> = Vec::new();
    let mut is_open: HashSet<&str> = HashSet::new();
    let mut found = Vec::new();

    for root in up.keys() {
        if index.contains_key(root.as_str()) {
            continue;
        }
        let mut path = vec![(root.as_str(), parents(root))];
        index.insert(root, index.len());
        low.insert(root, index[root.as_str()]);
        open.push(root);
        is_open.insert(root);
        while let Some((concept, rest)) = path.last_mut() {
            let concept = *concept;
            if let Some(parent) = rest.next() {
                if !index.contains_key(parent.as_str()) {
                    index.insert(parent, index.len());
                    low.insert(parent, index[parent.as_str()]);
                    open.push(parent);
                    is_open.insert(parent);
                    path.push((parent, parents(parent)));
                } else if is_open.contains(parent.as_str()) {
                    low.insert(concept, low[concept].min(index[parent.as_str()]));
                }
                continue;
            }
            path.pop();
            if let Some((child_of, _)) = path.last() {
                low.insert(child_of, low[child_of].min(low[concept]));
            }
            if low[concept] == index[concept] {
                let mut group = Vec::new();
                while let Some(member) = open.pop() {
                    is_open.remove(member);
                    group.push(member.to_string());
                    if member == concept {
                        break;
                    }
                }
                if group.len() > 1 || parents(concept).any(|parent| parent == concept) {
                    group.sort();
                    found.push(group);
                }
            }
        }
    }
    found.sort();
    found
}

fn missing_labels(
    store: &Store,
    concepts: &BTreeSet<String>,
    pref: &Labels,
    issues: &mut Vec<serde_json::Value>,
) -> anyhow::Result<()> {
    let mut named: HashSet<String> = pref.iter().map(|(concept, _)| concept.clone()).collect();
    for property in [RDFS_LABEL.to_string(), format!("{SKOS_XL}prefLabel")] {
        named.extend(pairs(store, &property)?.into_iter().map(|(subject, _)| subject));
    }
    for concept in concepts.iter().filter(|concept| !named.contains(*concept)) {
        issues.push(issue(
            "warning",
            "skos_missing_label",
            concept,
            format!("{concept} has no skos:prefLabel, skosxl:prefLabel or rdfs:label"),
        ));
    }
    Ok(())
}

fn synonyms_of_others(
    concepts: &BTreeSet<String>,
    pref: &Labels,
    alt: &Labels,
    issues: &mut Vec<serde_json::Value>,
) {
    let mut owners: HashMap<&str, Vec<&str>> = HashMap::new();
    for (concept, label) in pref.iter().filter(|(concept, _)| concepts.contains(concept)) {
        owners.entry(label).or_default().push(concept);
    }
    for (concept, label) in alt.iter().filter(|(concept, _)| concepts.contains(concept)) {
        let others: Vec<&str> = owners
            .get(label.as_str())
            .into_iter()
            .flatten()
            .copied()
            .filter(|owner| owner != concept)
            .collect();
        if !others.is_empty() {
            issues.push(issue(
                "info",
                "skos_synonym_is_pref_label",
                concept,
                format!("{concept} has skos:altLabel {label}, which is the skos:prefLabel of {}", some(&others)),
            ));
        }
    }
}

/// The first few of a list, and how many more there are.
fn some(names: &[&str]) -> String {
    let shown = names.iter().take(MAX_NAMED).copied().collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(MAX_NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
