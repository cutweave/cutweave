// SPDX-License-Identifier: GPL-3.0-or-later
//! Fuzzes the transpiler with arbitrary source text: `compile` must return (a composition or
//! diagnostics), never panic, and every diagnostic must have a known code.
#![no_main]

use cutweave_compose::{Sources, codes, compile};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    // The first byte picks the file kind, so all four parsers get exercised.
    let name = match data.first().map(|b| b % 4) {
        Some(0) => "index.ts",
        Some(1) => "index.js",
        Some(2) => "index.jsx",
        _ => "index.tsx",
    };
    if let Err(e) = compile(&Sources::single(name, text)) {
        for d in &e.diagnostics {
            assert!(codes::ALL.contains(&d.code), "unknown code {}", d.code);
        }
    }
});
