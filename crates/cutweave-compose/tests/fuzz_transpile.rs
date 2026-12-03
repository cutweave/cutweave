// SPDX-License-Identifier: GPL-3.0-or-later
//! The transpiler fuzz target's property on stable: arbitrary text and mutations of a real
//! composition never panic `compile`, every diagnostic has a known code and, when it has a
//! position, a 1-based one inside the file. (`fuzz/` holds the cargo-fuzz target for longer runs.)
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use cutweave_compose::{Sources, codes, compile};
use proptest::prelude::*;

fn check(name: &str, text: &str) {
    if let Err(e) = compile(&Sources::single(name, text)) {
        assert_ne!(e.diagnostics.len(), 0, "an error has diagnostics");
        let lines = u32::try_from(text.lines().count().max(1)).unwrap_or(u32::MAX);
        for d in &e.diagnostics {
            assert!(codes::ALL.contains(&d.code), "unknown code {}", d.code);
            if let Some(line) = d.line {
                assert!(
                    line >= 1 && line <= lines + 1,
                    "line {line} of {lines}: {d}"
                );
                assert!(d.col.is_some_and(|c| c >= 1), "{d}");
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_text_never_panics(text in "\\PC{0,300}") {
        check("index.tsx", &text);
    }

    #[test]
    fn mutations_of_a_real_composition_never_panic(
        at in 0usize..6000,
        cut in 0usize..40,
        insert in prop::sample::select(vec![
            "", "<", "{", "}", ")", "(", "/*", "`", "\"", "=>", "import(\"x\")", "eval", "<Rect", "</Group>",
            "\u{1F600}", "\\u{", "?.", "...", "as any", "satisfies", "export default", "@dec", "#priv",
        ]),
    ) {
        let src = common::TITLE_CARD;
        let mut start = at.min(src.len());
        while !src.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (start + cut).min(src.len());
        while !src.is_char_boundary(end) {
            end -= 1;
        }
        let mutated = format!("{}{insert}{}", &src[..start], &src[end..]);
        check("index.tsx", &mutated);
    }
}

#[test]
fn the_fixture_compositions_compile() {
    for (name, src) in [
        ("lower-third", common::LOWER_THIRD),
        ("title-card", common::TITLE_CARD),
        ("animated-200", common::ANIMATED_200),
        ("typical-200", common::TYPICAL_200),
    ] {
        let c =
            compile(&Sources::single("index.tsx", src)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(c.warnings().is_empty(), "{name}: {:?}", c.warnings());
    }
}

/// WBS 3B.03: transpiling a 200-line TSX takes under 50 ms (the bench measures it properly;
/// this catches a gross regression in any build). The title card is 200 lines.
#[test]
fn a_200_line_tsx_transpiles_takes_under_50_ms() {
    assert_eq!(common::TITLE_CARD.lines().count(), 200);
    let sources = Sources::single("index.tsx", common::TITLE_CARD);
    compile(&sources).expect("warm-up");
    let best = (0..5)
        .map(|_| {
            let start = std::time::Instant::now();
            compile(&sources).expect("compiles");
            start.elapsed()
        })
        .min()
        .expect("runs");
    assert!(best < std::time::Duration::from_millis(50), "{best:?}");
}
