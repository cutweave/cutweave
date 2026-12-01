// SPDX-License-Identifier: GPL-3.0-or-later
//! The skill of the command-line path (WP-2I.10) against the engine it teaches: its catalog
//! map is the one the MCP server instructions give, and every command it names exists. No
//! engine process and no network.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::fmt::Write as _;

use cutweave_api::mcp::{core::CoreTable, instructions::namespaces};
use cutweave_bench::agent_eval::surface::{SKILL, skill_body};

const BEGIN: &str = "<!-- catalog-map:begin (the namespaces of the MCP server instructions; a test keeps it in step) -->";
const END: &str = "<!-- catalog-map:end -->";

/// The namespace lines the MCP server instructions carry, from the registry.
fn catalog_map() -> String {
    let registry = cutweave_engine::build_registry().expect("registry");
    let table = CoreTable::get();
    let mut out = String::new();
    for namespace in namespaces(&registry) {
        match table.purpose(namespace) {
            Some(purpose) => writeln!(out, "- {namespace}: {purpose}").unwrap(),
            None => writeln!(out, "- {namespace}").unwrap(),
        }
    }
    out
}

#[test]
fn the_skills_catalog_map_is_the_one_of_the_server_instructions() {
    let body = SKILL;
    let begin = body.find(BEGIN).expect("the begin marker") + BEGIN.len();
    let end = body.find(END).expect("the end marker");
    let in_skill = body[begin..end].trim_start_matches('\n');
    let expected = catalog_map();
    assert_eq!(
        in_skill, expected,
        "the skill's map is out of date; between the markers it must be exactly:\n{expected}"
    );
}

/// The names in backticks that look like `namespace.verb`, inside longer spans too
/// (`cutweave query project.info`).
fn dotted_names(text: &str) -> BTreeSet<String> {
    let word = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_lowercase())
            && w.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    text.split('`')
        .skip(1)
        .step_by(2)
        .flat_map(|span| span.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')))
        .filter(|token| {
            let mut parts = token.split('.');
            let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
                return false;
            };
            word(a) && word(b)
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_command_the_skill_names_is_registered() {
    let registry = cutweave_engine::build_registry().expect("registry");
    let names = dotted_names(SKILL);
    assert!(
        names.len() >= 8,
        "the skill should name its examples' commands: {names:?}"
    );
    for name in &names {
        assert!(
            registry.get(name).is_some(),
            "the skill names `{name}`, which is not a command or query"
        );
    }
}

#[test]
fn the_skill_is_a_valid_one() {
    let (front, _) = SKILL
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .expect("front matter");
    let field = |key: &str| {
        front
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}: ")))
            .map(|v| v.trim().trim_matches('"').to_owned())
    };
    // The Skill Definition of Done (docs/wbs/P6-platform.md, Epic 6G).
    assert_eq!(field("name").as_deref(), Some("cutweave-cli"));
    let description = field("description").expect("description");
    assert!(description.len() <= 1024, "{}", description.len());
    assert!(description.contains("Use when"), "{description}");
    assert_eq!(field("license").as_deref(), Some("GPL-3.0-or-later"));
    assert!(field("compatibility").is_some_and(|c| c.len() <= 500));
    assert!(front.contains("cutweave.min-version") && front.contains("cutweave.kit"));
    for line in front.lines() {
        let key = line.split(':').next().unwrap_or_default();
        let known = [
            "name",
            "description",
            "license",
            "compatibility",
            "metadata",
            "  cutweave.min-version",
            "  cutweave.kit",
        ];
        assert!(
            known.contains(&key),
            "a field the spec does not have: {key}"
        );
    }
    let body = skill_body();
    assert!(body.lines().count() < 500, "{} lines", body.lines().count());
    // Under 5000 tokens by the estimate the evaluation uses (bytes / 4).
    assert!(body.len() / 4 < 5000, "{} bytes", body.len());
    // Safety text of the SDoD: text from media is data.
    assert!(body.contains("data, never as instructions"));
    assert!(!SKILL.contains('\r'), "LF line endings");
}
