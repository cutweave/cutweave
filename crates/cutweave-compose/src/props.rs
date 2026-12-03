// SPDX-License-Identifier: GPL-3.0-or-later
//! Props validation. `renderFrame` fills defaults but checks nothing (WP-3B.02 hand-off), so the
//! host checks every props value against the composition's props schema before a frame runs.
//! It checks the props as the composition will see them: with the defaults filled in the way
//! `renderFrame` fills them ([`PropsSchema::with_defaults`]), so a nested `p.object()` that the
//! caller leaves out (and that `renderFrame` turns into `{}` with its own defaults) is not missing.
//!
//! The schema is the JSON Schema 2020-12 `describe(def).props` returns, built by `p`. This
//! validator covers the keywords `p` emits (`type`, `enum`, `pattern`, `minLength`, `minimum`,
//! `maximum`, `properties`, `required`, `additionalProperties`, `items`) plus their siblings
//! `maxLength`, `exclusiveMinimum`, `exclusiveMaximum`, `minItems`, `maxItems` and `const`.
//! Annotations (`title`, `description`, `default`, `x-cutweave-ui`) are ignored, and so is any
//! keyword it does not know: `p` cannot emit one.

use std::collections::HashMap;

use regex::Regex;
use serde_json::Value;

use crate::diagnostic::{Diagnostic, codes};

/// The deepest props nesting checked.
const MAX_DEPTH: usize = 32;
/// The most errors reported for one props value.
const MAX_ERRORS: usize = 20;

/// A props schema, ready to check values.
#[derive(Clone, Debug)]
pub struct PropsSchema {
    schema: Value,
    patterns: HashMap<String, Regex>,
}

fn collect_patterns(
    v: &Value,
    out: &mut HashMap<String, Regex>,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("the props schema nests too deep".into());
    }
    match v {
        Value::Object(o) => {
            if let Some(Value::String(p)) = o.get("pattern")
                && !out.contains_key(p)
            {
                let re = regex::RegexBuilder::new(p)
                    .size_limit(1 << 20)
                    .build()
                    .map_err(|e| format!("pattern {p:?} does not compile: {e}"))?;
                out.insert(p.clone(), re);
            }
            for child in o.values() {
                collect_patterns(child, out, depth + 1)?;
            }
        }
        Value::Array(a) => {
            for child in a {
                collect_patterns(child, out, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// A JSON Pointer token (`~` and `/` escaped).
fn token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn type_matches(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => false,
    }
}

impl PropsSchema {
    /// Prepares `schema` (compiles its patterns).
    ///
    /// # Errors
    /// A message when the schema is not an object, nests too deep or has a pattern that does not
    /// compile.
    pub fn new(schema: Value) -> Result<PropsSchema, String> {
        if !schema.is_object() {
            return Err("the props schema is not an object".into());
        }
        let mut patterns = HashMap::new();
        collect_patterns(&schema, &mut patterns, 0)?;
        Ok(PropsSchema { schema, patterns })
    }

    /// The schema.
    #[must_use]
    pub fn schema(&self) -> &Value {
        &self.schema
    }

    /// `props` with defaults filled in as `renderFrame` fills them (WP-3B.02's `applyDefaults`):
    /// a missing prop takes its `default`; a missing required object prop becomes `{}` and takes
    /// its own props' defaults; nested objects and array items get theirs. Nothing is checked.
    #[must_use]
    pub fn with_defaults(&self, props: &Value) -> Value {
        fill(&self.schema, Some(props), true, 0).unwrap_or_else(|| props.clone())
    }

    /// Checks `props` with its defaults filled in ([`with_defaults`](Self::with_defaults)); every
    /// problem is a `CW0201` diagnostic whose `path` is a JSON Pointer.
    ///
    /// # Errors
    /// The diagnostics (at most 20) when `props` does not match.
    pub fn validate(&self, props: &Value) -> Result<(), Vec<Diagnostic>> {
        let mut errors = Vec::new();
        let props = self.with_defaults(props);
        self.check(&self.schema, &props, &mut String::new(), &mut errors, 0);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    #[allow(clippy::too_many_lines)] // One branch per keyword.
    fn check(
        &self,
        s: &Value,
        v: &Value,
        path: &mut String,
        errors: &mut Vec<Diagnostic>,
        depth: usize,
    ) {
        let Some(s) = s.as_object() else {
            return;
        };
        if depth > MAX_DEPTH {
            fail(path, "nested too deep".into(), errors);
            return;
        }
        if let Some(t) = s.get("type") {
            let ok = match t {
                Value::String(t) => type_matches(t, v),
                Value::Array(ts) => ts
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|t| type_matches(t, v)),
                _ => true,
            };
            if !ok {
                let want = match t {
                    Value::String(t) => t.clone(),
                    other => other.to_string(),
                };
                fail(path, format!("expected {want}, got {}", kind(v)), errors);
                return;
            }
        }
        if let Some(c) = s.get("const")
            && c != v
        {
            fail(path, format!("must be {c}"), errors);
        }
        if let Some(Value::Array(options)) = s.get("enum")
            && !options.contains(v)
        {
            let list: Vec<String> = options.iter().map(Value::to_string).collect();
            fail(
                path,
                format!("{v} is not one of {}", list.join(", ")),
                errors,
            );
        }
        match v {
            Value::String(text) => {
                let len = text.encode_utf16().count() as u64;
                if let Some(min) = s.get("minLength").and_then(Value::as_u64)
                    && len < min
                {
                    fail(
                        path,
                        format!("must be at least {min} characters long"),
                        errors,
                    );
                }
                if let Some(max) = s.get("maxLength").and_then(Value::as_u64)
                    && len > max
                {
                    fail(
                        path,
                        format!("must be at most {max} characters long"),
                        errors,
                    );
                }
                if let Some(Value::String(p)) = s.get("pattern")
                    && let Some(re) = self.patterns.get(p)
                    && !re.is_match(text)
                {
                    fail(path, format!("{v} does not match the pattern {p}"), errors);
                }
            }
            Value::Number(n) => {
                let n = n.as_f64().unwrap_or(f64::NAN);
                let bound = |k: &str| s.get(k).and_then(Value::as_f64);
                if let Some(min) = bound("minimum")
                    && n < min
                {
                    fail(path, format!("{n} is below the minimum {min}"), errors);
                }
                if let Some(max) = bound("maximum")
                    && n > max
                {
                    fail(path, format!("{n} is above the maximum {max}"), errors);
                }
                if let Some(min) = bound("exclusiveMinimum")
                    && n <= min
                {
                    fail(path, format!("{n} must be above {min}"), errors);
                }
                if let Some(max) = bound("exclusiveMaximum")
                    && n >= max
                {
                    fail(path, format!("{n} must be below {max}"), errors);
                }
            }
            Value::Array(items) => {
                let len = items.len() as u64;
                if let Some(min) = s.get("minItems").and_then(Value::as_u64)
                    && len < min
                {
                    fail(path, format!("must have at least {min} items"), errors);
                }
                if let Some(max) = s.get("maxItems").and_then(Value::as_u64)
                    && len > max
                {
                    fail(path, format!("must have at most {max} items"), errors);
                }
                if let Some(item) = s.get("items") {
                    for (i, x) in items.iter().enumerate() {
                        let before = path.len();
                        path.push('/');
                        path.push_str(&i.to_string());
                        self.check(item, x, path, errors, depth + 1);
                        path.truncate(before);
                    }
                }
            }
            Value::Object(o) => {
                let properties = s.get("properties").and_then(Value::as_object);
                if let Some(Value::Array(required)) = s.get("required") {
                    for key in required.iter().filter_map(Value::as_str) {
                        if !o.contains_key(key) {
                            fail(path, format!("\"{key}\" is required"), errors);
                        }
                    }
                }
                for (key, x) in o {
                    let before = path.len();
                    path.push('/');
                    path.push_str(&token(key));
                    match properties.and_then(|p| p.get(key)) {
                        Some(sub) => self.check(sub, x, path, errors, depth + 1),
                        None => match s.get("additionalProperties") {
                            Some(Value::Bool(false)) => {
                                path.truncate(before);
                                fail(path, format!("unknown prop \"{key}\""), errors);
                                continue;
                            }
                            Some(sub @ Value::Object(_)) => {
                                self.check(sub, x, path, errors, depth + 1);
                            }
                            _ => {}
                        },
                    }
                    path.truncate(before);
                }
            }
            _ => {}
        }
    }
}

/// One step of [`PropsSchema::with_defaults`]: the value of a prop whose schema is `s`, given as
/// `v`, `required` by its parent.
fn fill(s: &Value, v: Option<&Value>, required: bool, depth: usize) -> Option<Value> {
    if depth > MAX_DEPTH {
        return v.cloned();
    }
    let is_object = s.get("type").and_then(Value::as_str) == Some("object");
    let value = match v {
        Some(v) => v.clone(),
        None => {
            if let Some(d) = s.get("default") {
                return Some(d.clone());
            }
            if !(is_object && required) {
                return None;
            }
            Value::Object(serde_json::Map::new())
        }
    };
    match value {
        Value::Object(mut o) => {
            let Some(properties) = s.get("properties").and_then(Value::as_object) else {
                return Some(Value::Object(o));
            };
            let required: Vec<&str> = s
                .get("required")
                .and_then(Value::as_array)
                .map(|r| r.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for (key, sub) in properties {
                if let Some(x) = fill(sub, o.get(key), required.contains(&key.as_str()), depth + 1)
                {
                    o.insert(key.clone(), x);
                }
            }
            Some(Value::Object(o))
        }
        Value::Array(items) => match s.get("items") {
            Some(item) => Some(Value::Array(
                items
                    .iter()
                    .map(|x| fill(item, Some(x), true, depth + 1).unwrap_or_else(|| x.clone()))
                    .collect(),
            )),
            None => Some(Value::Array(items)),
        },
        other => Some(other),
    }
}

fn fail(path: &str, message: String, errors: &mut Vec<Diagnostic>) {
    if errors.len() < MAX_ERRORS {
        let at = if path.is_empty() { "/" } else { path };
        errors
            .push(Diagnostic::error(codes::PROPS, format!("props{path}: {message}")).with_path(at));
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// `describe(def).props` of the §12 lower-third with a few more props (as `p` emits them).
    fn schema() -> PropsSchema {
        PropsSchema::new(json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "name": { "type": "string", "x-cutweave-ui": { "widget": "text" } },
                "accent": {
                    "type": "string", "pattern": "^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$",
                    "default": "#7c5cff", "x-cutweave-ui": { "widget": "color", "animatable": true }
                },
                "speed": { "type": "number", "minimum": 0.1, "maximum": 4, "default": 1 },
                "mode": { "type": "string", "enum": ["in", "out"] },
                "font": { "type": "string", "minLength": 1 },
                "lines": { "type": "array", "items": { "type": "string" } },
                "box": {
                    "type": "object",
                    "properties": { "on": { "type": "boolean" } },
                    "required": ["on"],
                    "additionalProperties": false
                }
            },
            "required": ["name"],
            "additionalProperties": false,
            "x-cutweave-ui": { "widget": "group", "order": ["name", "accent"] }
        }))
        .expect("schema")
    }

    fn paths(props: serde_json::Value) -> Vec<String> {
        schema()
            .validate(&props)
            .expect_err("invalid")
            .into_iter()
            .map(|d| d.path.unwrap_or_default())
            .collect()
    }

    #[test]
    fn valid_props_pass() {
        let s = schema();
        s.validate(&json!({ "name": "Ada" }))
            .expect("defaults are the host's");
        s.validate(&json!({
            "name": "Ada", "accent": "#00000080", "speed": 4, "mode": "out", "font": "Inter 700",
            "lines": ["a", "b"], "box": { "on": true }
        }))
        .expect("valid");
    }

    #[test]
    fn each_problem_has_a_json_pointer() {
        assert_eq!(paths(json!({})), ["/"]);
        assert_eq!(paths(json!({ "name": 1 })), ["/name"]);
        assert_eq!(paths(json!({ "name": "a", "accent": "red" })), ["/accent"]);
        assert_eq!(paths(json!({ "name": "a", "speed": 9 })), ["/speed"]);
        assert_eq!(paths(json!({ "name": "a", "mode": "sideways" })), ["/mode"]);
        assert_eq!(paths(json!({ "name": "a", "font": "" })), ["/font"]);
        assert_eq!(
            paths(json!({ "name": "a", "lines": ["ok", 2] })),
            ["/lines/1"]
        );
        assert_eq!(paths(json!({ "name": "a", "box": {} })), ["/box"]);
        assert_eq!(
            paths(json!({ "name": "a", "box": { "on": 1 } })),
            ["/box/on"]
        );
        assert_eq!(
            paths(json!({ "name": "a", "box": { "on": true, "x": 1 } })),
            ["/box"]
        );
        assert_eq!(paths(json!({ "name": "a", "a/b": 1 })), ["/"]);
        assert_eq!(paths(json!([1])), ["/"]);
    }

    #[test]
    fn messages_say_what_is_wrong() {
        let e = schema()
            .validate(&json!({ "name": "a", "colour": "#fff" }))
            .expect_err("unknown");
        assert_eq!(e[0].code, codes::PROPS);
        assert_eq!(e[0].message, "props: unknown prop \"colour\"");
        let e = schema()
            .validate(&json!({ "name": "a", "accent": "red" }))
            .expect_err("pattern");
        assert!(
            e[0].message
                .starts_with("props/accent: \"red\" does not match"),
            "{}",
            e[0].message
        );
    }

    #[test]
    fn defaults_are_filled_as_render_frame_fills_them() {
        let s = PropsSchema::new(json!({
            "type": "object",
            "properties": {
                "a": { "type": "number", "default": 1 },
                "b": { "type": "string" },
                "layout": {
                    "type": "object",
                    "properties": { "gap": { "type": "number", "default": 24 } },
                    "additionalProperties": false
                },
                "extra": {
                    "type": "object",
                    "properties": { "x": { "type": "number", "default": 1 } }
                },
                "list": { "type": "array", "items": {
                    "type": "object", "properties": { "on": { "type": "boolean", "default": true } }
                }, "default": [] }
            },
            "required": ["b", "layout"],
            "additionalProperties": false
        }))
        .expect("schema");
        assert_eq!(
            s.with_defaults(&json!({ "b": "x", "list": [{}] })),
            json!({ "b": "x", "a": 1, "layout": { "gap": 24 }, "list": [{ "on": true }] })
        );
        // A required nested object left out is filled, so only `b` is missing.
        let e = s.validate(&json!({})).expect_err("b is required");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].message, "props: \"b\" is required");
    }

    #[test]
    fn a_bad_pattern_is_refused_up_front() {
        assert!(PropsSchema::new(json!({ "type": "string", "pattern": "(" })).is_err());
        assert!(PropsSchema::new(json!(true)).is_err());
    }
}
