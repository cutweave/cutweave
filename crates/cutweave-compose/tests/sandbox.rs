// SPDX-License-Identifier: GPL-3.0-or-later
//! The sandbox-escape suite (WBS 3B.03: at least 20 cases). Every case tries to reach outside
//! the sandbox or to break the host, and checks the documented error and that the same runtime
//! renders the next frame. Static attempts stop at compile time with a position; obfuscated ones
//! throw at run time (`cutweave_compose::sandbox` lists the errors).
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::time::{Duration, Instant};

use common::{at, render_body, runtime, runtime_with};
use cutweave_compose::{Code, Limits, SceneRuntime, Sources, codes, compile};
use serde_json::json;

/// Compiling `body` (a render body) fails with `code` at `line` of the file.
fn rejected(body: &str, code: Code) {
    let e = compile(&Sources::single("index.tsx", render_body(body))).expect_err("rejected");
    let d = e
        .diagnostics
        .iter()
        .find(|d| d.is_error())
        .expect("an error");
    assert_eq!(d.code, code, "{body}: {d}");
    assert_eq!(d.line, Some(6), "{body}: {d}");
    assert!(d.col.is_some_and(|c| c > 0));
}

/// Frame 0 runs `attack` (a statement); it fails with `code` (and `message`, if given), and
/// frame 1 of the same runtime renders. Returns how long frame 0 took.
///
/// These run with a 5 s watchdog ([`common::test_limits`]): the cases are about what the
/// sandbox allows, and a machine busy with other builds can hold a test thread past 50 ms.
/// Endless work is still stopped, by the fuel budget, which does not depend on the machine.
fn contained(attack: &str, code: Code, message: Option<&str>) -> Duration {
    contained_with(attack, code, message, common::test_limits())
}

/// [`contained`] with the default limits: for the cases about the 50 ms watchdog itself.
fn contained_by_the_watchdog(attack: &str, code: Code) -> Duration {
    contained_with(attack, code, None, Limits::default())
}

fn contained_with(attack: &str, code: Code, message: Option<&str>, limits: Limits) -> Duration {
    let body = format!("if (ctx.frame === 0) {{ {attack} }}\nreturn <Rect w={{1}} h={{1}} />;");
    let mut rt = runtime_with(&render_body(&body), limits);
    let props = json!({});
    let start = Instant::now();
    let f = rt.eval(&at(0, &props));
    let took = start.elapsed();
    let e = f.error.unwrap_or_else(|| panic!("{attack}: no error"));
    assert_eq!(e.code, code, "{attack}: {e}");
    if let Some(m) = message {
        assert_eq!(e.message, m, "{attack}");
    }
    assert!(f.scene.node_count() > 0, "a placeholder is drawn");
    // With the 50 ms watchdog, a busy machine can deschedule even this one-node frame past the
    // limit; that is a timeout, not a broken runtime, so it gets two more tries.
    let mut next = rt.eval(&at(1, &props));
    for _ in 0..2 {
        if next
            .error
            .as_ref()
            .is_some_and(|e| e.code == codes::TIMEOUT)
        {
            next = rt.eval(&at(1, &props));
        }
    }
    assert!(
        next.is_ok(),
        "{attack}: the runtime did not survive: {:?}",
        next.error
    );
    took
}

// ----- caught at compile time ----------------------------------------------------------------------

#[test]
fn a_static_import_of_another_module() {
    let e = compile(&Sources::single(
        "index.tsx",
        "import fs from \"fs\";\nexport default fs;\n",
    ))
    .expect_err("rejected");
    assert_eq!(e.diagnostics[0].code, codes::IMPORT);
    assert_eq!(e.diagnostics[0].line, Some(1));
}

#[test]
fn require() {
    rejected("const fs = require(\"fs\");", codes::IMPORT);
}

#[test]
fn import_equals_require() {
    let e = compile(&Sources::single(
        "index.ts",
        "import fs = require(\"fs\");\nexport default fs;\n",
    ))
    .expect_err("rejected");
    assert_eq!(e.diagnostics[0].code, codes::IMPORT);
}

#[test]
fn dynamic_import() {
    rejected("import(\"fs\");", codes::DYNAMIC_IMPORT);
}

#[test]
fn eval_and_the_function_constructor() {
    rejected("eval(\"1 + 1\");", codes::CODE_GENERATION);
    rejected(
        "new Function(\"return globalThis\")();",
        codes::CODE_GENERATION,
    );
}

#[test]
fn io_clock_and_timer_globals() {
    for body in [
        "fetch(\"https://example.com\");",
        "process.env.HOME;",
        "Date.now();",
        "new Date();",
        "performance.now();",
        "Math.random();",
        "setTimeout(() => {}, 0);",
        "globalThis.fetch;",
        "new WebSocket(\"ws://x\");",
    ] {
        rejected(body, codes::SANDBOX_GLOBAL);
    }
}

// ----- reached at run time, by routes the transpiler cannot see ---------------------------------------

#[test]
fn fetch_by_a_computed_name() {
    contained(
        "globalThis[\"fe\" + \"tch\"](\"https://example.com\");",
        codes::SANDBOX,
        Some(
            "ReferenceError: fetch is not available in compositions: compositions have no network",
        ),
    );
}

#[test]
fn require_by_a_computed_name() {
    contained(
        "globalThis[\"req\" + \"uire\"](\"fs\");",
        codes::SANDBOX,
        Some(
            "ReferenceError: require is not available in compositions: import from \"@cutweave/compose\" instead",
        ),
    );
}

#[test]
fn process_by_a_computed_name() {
    contained(
        "globalThis[\"pro\" + \"cess\"].env;",
        codes::SANDBOX,
        Some(
            "ReferenceError: process is not available in compositions: compositions have no process, files or environment",
        ),
    );
}

#[test]
fn date_now_by_a_computed_name() {
    contained(
        "globalThis[\"Da\" + \"te\"].now();",
        codes::SANDBOX,
        Some(
            "ReferenceError: Date is not available in compositions: compositions have no clock: use ctx.time or ctx.frame",
        ),
    );
}

#[test]
fn eval_by_a_computed_name() {
    contained(
        "(0, globalThis[\"ev\" + \"al\"])(\"1\");",
        codes::SANDBOX,
        Some(
            "ReferenceError: eval is not available in compositions: code generation from strings is disabled",
        ),
    );
}

#[test]
fn the_function_constructor_through_a_function() {
    contained(
        "(function () {}).constructor(\"return globalThis\")();",
        codes::SANDBOX,
        Some(
            "ReferenceError: Function is not available in compositions: code generation from strings is disabled",
        ),
    );
}

#[test]
fn the_async_and_generator_function_constructors() {
    contained(
        "Object.getPrototypeOf(async function () {}).constructor(\"return 1\");",
        codes::SANDBOX,
        None,
    );
    contained(
        "Object.getPrototypeOf(function* () {}).constructor(\"yield 1\");",
        codes::SANDBOX,
        None,
    );
}

#[test]
fn math_random_by_a_computed_name() {
    contained(
        "Math[\"ran\" + \"dom\"]();",
        codes::SANDBOX,
        Some("TypeError: Math.random is not available in compositions: use ctx.random(seed)"),
    );
}

#[test]
fn feature_tests_throw_too() {
    contained(
        "typeof globalThis[\"set\" + \"Timeout\"];",
        codes::SANDBOX,
        None,
    );
}

#[test]
fn threads_and_weak_references() {
    contained("globalThis[\"Atom\" + \"ics\"].wait;", codes::SANDBOX, None);
    contained(
        "new globalThis[\"Shared\" + \"ArrayBuffer\"](8);",
        codes::SANDBOX,
        None,
    );
    contained(
        "new globalThis[\"Weak\" + \"Ref\"]({});",
        codes::SANDBOX,
        None,
    );
    contained(
        "new globalThis[\"Pro\" + \"xy\"]({}, {});",
        codes::SANDBOX,
        None,
    );
}

// ----- the realm is frozen -------------------------------------------------------------------------------

#[test]
fn prototype_pollution() {
    contained(
        "(Object.prototype as any)[\"pol\" + \"luted\"] = 1;",
        codes::EXCEPTION,
        None,
    );
    // Nothing leaked into the next frame either.
    let mut rt = runtime(&render_body(
        "if (ctx.frame === 0) { try { (Object.prototype as any).x = 1; } catch {} }\n\
         return <Rect w={({} as any).x === undefined ? 1 : 2} h={1} />;",
    ));
    let props = json!({});
    rt.eval(&at(0, &props));
    let f = rt.eval(&at(1, &props));
    assert!(
        f.scene.to_json().contains("\"w\":1.0"),
        "{}",
        f.scene.to_json()
    );
}

#[test]
fn a_getter_planted_on_object_prototype() {
    contained(
        "Object.defineProperty(Object.prototype, \"w\", { get() { return 1; } });",
        codes::EXCEPTION,
        None,
    );
}

#[test]
fn state_in_a_global() {
    contained("(globalThis as any).counter = 1;", codes::EXCEPTION, None);
}

#[test]
fn rewriting_the_api() {
    let mut rt = runtime(
        "import { defineComposition, Easing, Rect } from \"@cutweave/compose\";\n\
         export default defineComposition({ id: \"t.api\", duration: 1, render: (ctx) => {\n\
           if (ctx.frame === 0) (Easing as any).linear = () => 0;\n\
           return <Rect w={1} h={1} />;\n\
         } });\n",
    );
    let props = json!({});
    assert_eq!(
        rt.eval(&at(0, &props)).error.expect("frozen").code,
        codes::EXCEPTION
    );
    assert!(rt.eval(&at(1, &props)).is_ok());
}

// ----- limits ---------------------------------------------------------------------------------------------

/// WBS 3B.03: `while(true){}` is terminated in under 60 ms.
#[test]
fn an_endless_loop_takes_under_60_ms() {
    let took = contained_by_the_watchdog("while (true) {}", codes::TIMEOUT);
    assert!(took < Duration::from_millis(60), "took {took:?}");
}

#[test]
fn catching_the_interrupt_does_not_help() {
    contained(
        "for (;;) { try { while (true) {} } catch { /* keep going */ } }",
        codes::TIMEOUT,
        None,
    );
}

#[test]
fn catastrophic_regex_backtracking() {
    contained(
        "/(a+)+$/.test(\"a\".repeat(40) + \"b\");",
        codes::TIMEOUT,
        None,
    );
}

#[test]
fn the_fuel_budget_stops_a_loop_deterministically() {
    let limits = Limits {
        fuel: Some(20),
        hard_time: Duration::from_secs(10),
        ..Limits::default()
    };
    let mut rt = runtime_with(&render_body("while (true) {}"), limits);
    let props = json!({});
    let before = rt.polls();
    let e = rt.try_eval(&at(0, &props)).expect_err("out of fuel");
    assert_eq!(e.code, codes::TIMEOUT);
    assert!(e.message.contains("CPU budget"), "{}", e.message);
    // Interrupted on exactly the 21st poll: fuel does not depend on the machine.
    assert_eq!(rt.polls() - before, 21);
}

/// WBS 3B.03: a memory bomb is stopped at the 64 MB limit.
#[test]
fn a_memory_bomb_stops_at_64_mib() {
    let mut rt = runtime(&render_body(
        "if (ctx.frame === 0) { const hoard = []; for (;;) hoard.push(new Array(1e5).fill(ctx.frame)); }\n\
         return <Rect w={1} h={1} />;",
    ));
    let props = json!({});
    let e = rt.try_eval(&at(0, &props)).expect_err("out of memory");
    assert_eq!(e.code, codes::OUT_OF_MEMORY, "{e}");
    assert!(e.message.contains("64 MiB"), "{}", e.message);
    assert!(
        rt.memory_used() <= 64 << 20,
        "{} bytes in use",
        rt.memory_used()
    );
    assert!(rt.eval(&at(1, &props)).is_ok(), "the heap was reclaimed");
}

#[test]
fn a_huge_allocation_is_refused_and_catchable() {
    let mut rt = runtime(&render_body(
        "let msg = \"\";\ntry { new ArrayBuffer(2 ** 30); } catch (e) { msg = String(e); }\n\
         return <Text>{msg}</Text>;",
    ));
    let f = rt.eval(&at(0, &json!({})));
    assert!(f.is_ok(), "{:?}", f.error);
    assert!(
        f.scene.to_json().contains("out of memory"),
        "{}",
        f.scene.to_json()
    );
}

#[test]
fn unbounded_recursion() {
    contained(
        "const f = (n: number): number => f(n + 1) + 1; f(0);",
        codes::STACK_OVERFLOW,
        None,
    );
}

#[test]
fn a_native_builtin_that_outlives_the_limit_still_fails() {
    // A default-comparator sort runs in C, where the interrupt is not polled: it returns after
    // the 50 ms limit, and the frame still fails.
    contained_by_the_watchdog(
        "const a: number[] = []; for (let i = 0; i < 300000; i++) a.push((i * 7919) % 300000); a.sort(); a.sort(); a.sort();",
        codes::TIMEOUT,
    );
}

// ----- what render returns ------------------------------------------------------------------------

#[test]
fn an_async_render() {
    let mut rt = runtime(
        "import { defineComposition, Rect } from \"@cutweave/compose\";\n\
         export default defineComposition({ id: \"t.async\", duration: 1, render: async () => <Rect w={1} h={1} /> });\n",
    );
    let e = rt.try_eval(&at(0, &json!({}))).expect_err("async");
    assert_eq!(e.code, codes::ASYNC_RENDER);
}

#[test]
fn a_microtask_flood() {
    let flood = "const flood = (): Promise<void> => Promise.resolve().then(flood); flood();";
    contained_by_the_watchdog(flood, codes::TIMEOUT);
    // Fuel stops it too, and the frame fails even though each microtask is cut off quietly.
    let limits = Limits {
        fuel: Some(20),
        hard_time: Duration::from_secs(5),
        ..Limits::default()
    };
    contained_with(flood, codes::TIMEOUT, None, limits);
}

#[test]
fn a_scene_bomb() {
    contained(
        "return <Group>{Array.from({ length: 6000 }, () => <Rect w={1} h={1} />)}</Group>;",
        codes::SCENE_TOO_LARGE,
        None,
    );
}

#[test]
fn nesting_too_deep() {
    contained(
        "let n: any = <Rect w={1} h={1} />; for (let i = 0; i < 100; i++) n = <Group>{n}</Group>; return n;",
        codes::SCENE_TOO_DEEP,
        None,
    );
}

#[test]
fn getters_on_a_returned_node() {
    // The host reads the node inside the frame's budget: an endless getter is interrupted ...
    contained(
        "return { type: \"rect\", h: 1, get w() { while (true) {} } } as any;",
        codes::TIMEOUT,
        None,
    );
    // ... and a throwing one is an error, not a crash.
    contained(
        "return { type: \"rect\", h: 1, get w(): number { throw new Error(\"no\"); } } as any;",
        codes::EXCEPTION,
        None,
    );
}

#[test]
fn a_console_flood() {
    let mut rt = runtime(&render_body(
        "for (let i = 0; i < 10000; i++) console.log(i);\nreturn null;",
    ));
    let f = rt.eval(&at(0, &json!({})));
    assert!(f.is_ok());
    assert_eq!(f.logs.len(), 51);
}

#[test]
fn only_the_documented_globals_are_visible() {
    let mut rt = runtime(&render_body(
        "return <Text>{Object.getOwnPropertyNames(globalThis).sort().join(\",\")}</Text>;",
    ));
    // `harden` froze the realm: every intrinsic reachable from the global object, hundreds.
    assert!(rt.frozen_objects() > 300, "{}", rt.frozen_objects());
    let f = rt.eval(&at(0, &json!({})));
    let json = f.scene.to_json();
    for unexpected in [
        "\"os\"",
        ",std,",
        "print",
        "scriptArgs",
        "__loadScript",
        "bjson",
    ] {
        assert!(
            !json.contains(unexpected),
            "{unexpected} is visible: {json}"
        );
    }
    assert!(json.contains("console"));
}
