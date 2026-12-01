// SPDX-License-Identifier: GPL-3.0-or-later
//! The one shell line the command-line surface understands (WP-2I.10): words, POSIX quoting,
//! and nothing else.
//!
//! The evaluation gives a model a `bash` tool that runs `cutweave` and nothing else on the
//! machine. A line is split into words the way a POSIX shell would (single quotes literal,
//! double quotes with `\"`, `\\`, `\$` and `` \` `` escapes, a backslash outside quotes), and
//! a line that needs more than that (a pipe, a redirect, `;`, `&&`, `$VAR`, a subshell, a
//! glob) is refused with a message, not run. The same splitter reads a recorded call back to
//! tell which command it made ([`Invocation`]), so the measures of a session on this surface
//! count the same things as on MCP.

use serde_json::Value;

/// Splits a command line into words, or says what in it a plain `cutweave` call has no use
/// for.
pub fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    // A pair of quotes makes a word even when nothing is inside.
    let mut started = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err("unterminated single quote".to_owned()),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(e @ ('"' | '\\' | '$' | '`')) => word.push(e),
                            Some('\n') => {}
                            Some(other) => {
                                word.push('\\');
                                word.push(other);
                            }
                            None => return Err("unterminated double quote".to_owned()),
                        },
                        Some('$' | '`') => return Err(unsupported("$ or `")),
                        Some(c) => word.push(c),
                        None => return Err("unterminated double quote".to_owned()),
                    }
                }
            }
            '\\' => {
                started = true;
                match chars.next() {
                    Some('\n') | None => {}
                    Some(other) => word.push(other),
                }
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '*' | '?' | '[' | '{' | '~' => {
                // `{` and `~` start something only at the start of a word; JSON always
                // arrives inside quotes, so a bare one is a mistake worth saying.
                return Err(unsupported(&c.to_string()));
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn unsupported(what: &str) -> String {
    format!(
        "this shell runs one `cutweave ...` command with quoted arguments; `{what}` outside \
         quotes is not supported (no pipes, redirects, variables, globs or command chaining)"
    )
}

/// Options of `cutweave` that take no value.
const SWITCHES: [&str; 6] = [
    "--headless",
    "--save",
    "--json",
    "--dev-stub-media",
    "--help",
    "-h",
];

/// What one `cutweave` call asked for, read from its words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Invocation {
    /// The subcommand (`exec`, `query`, `describe`, `commands`, ...).
    pub sub: String,
    /// The command or query it names: the one of `describe` and `query`.
    pub name: Option<String>,
    /// The commands of an `exec`'s steps, in order.
    pub steps: Vec<String>,
}

/// The steps of an `exec` request: one `{"cmd": ...}`, an array of steps, or
/// `{"steps": [...]}`.
fn steps_of(request: &Value) -> Vec<String> {
    let list: Vec<&Value> = match request {
        Value::Array(steps) => steps.iter().collect(),
        Value::Object(map) => match map.get("steps").and_then(Value::as_array) {
            Some(steps) => steps.iter().collect(),
            None => vec![request],
        },
        _ => Vec::new(),
    };
    list.iter()
        .filter_map(|step| step["cmd"].as_str().map(str::to_owned))
        .collect()
}

impl Invocation {
    /// Reads the words of a line; `None` when the line is not a `cutweave` call.
    #[must_use]
    pub fn of(line: &str) -> Option<Invocation> {
        let words = split_words(line).ok()?;
        let mut words = words.iter().map(String::as_str);
        if words.next()? != "cutweave" {
            return None;
        }
        // Options come before or after the positional words; a word that starts with `-`
        // takes a value unless it is one of `SWITCHES`.
        let mut positional = Vec::new();
        while let Some(word) = words.next() {
            if word.starts_with('-') && word.len() > 1 {
                if !SWITCHES.contains(&word) && !word.contains('=') {
                    words.next();
                }
            } else {
                positional.push(word);
            }
        }
        let mut positional = positional.into_iter();
        let sub = positional.next()?.to_owned();
        let first = positional.next();
        let mut call = Invocation {
            sub,
            ..Invocation::default()
        };
        match call.sub.as_str() {
            "exec" => {
                if let Some(request) = first.and_then(|text| serde_json::from_str(text).ok()) {
                    call.steps = steps_of(&request);
                }
            }
            "query" | "describe" => call.name = first.map(str::to_owned),
            _ => {}
        }
        Some(call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        split_words(line).unwrap()
    }

    #[test]
    fn a_line_is_split_like_a_posix_shell_would() {
        assert_eq!(
            words(r#"cutweave exec '{"cmd": "clip.split", "args": {"at": "10s"}}'"#),
            [
                "cutweave",
                "exec",
                r#"{"cmd": "clip.split", "args": {"at": "10s"}}"#
            ]
        );
        assert_eq!(
            words(r#"echo "a \"b\" c" d\ e ''"#),
            ["echo", "a \"b\" c", "d e", ""]
        );
        // Quotes may touch each other and the words around them.
        assert_eq!(words(r#"x'a b'"c d"e"#), ["xa bc de"]);
        assert_eq!(
            words("  cutweave   describe  clip.split "),
            ["cutweave", "describe", "clip.split"]
        );
        assert_eq!(words("").len(), 0);
    }

    #[test]
    fn what_a_plain_call_has_no_use_for_is_refused_with_a_reason() {
        for line in [
            "cutweave query timeline.get | head",
            "cutweave exec '{}' > out.json",
            "cutweave exec '{}' && cutweave query project.info",
            "cutweave query item.get \"$ID\"",
            "cutweave exec {\"cmd\":\"clip.split\"}",
            "cat *.json",
        ] {
            let why = split_words(line).unwrap_err();
            assert!(why.contains("not supported"), "{line}: {why}");
        }
        assert!(
            split_words("cutweave exec '{")
                .unwrap_err()
                .contains("unterminated")
        );
        // Inside single quotes everything is literal, including the characters above.
        assert_eq!(words("echo '| > $x'"), ["echo", "| > $x"]);
    }

    #[test]
    fn an_invocation_names_the_command_it_runs() {
        let one = Invocation::of(
            r#"cutweave exec '{"cmd":"clip.split","args":{"item":"itm_1","at":"10s"}}'"#,
        )
        .unwrap();
        assert_eq!(
            (one.sub.as_str(), one.steps, one.name),
            ("exec", vec!["clip.split".to_owned()], None)
        );
        let batch = Invocation::of(
            r#"cutweave exec --expected-rev 4 '[{"cmd":"clip.split","args":{}},{"cmd":"clip.trim","args":{}}]'"#,
        )
        .unwrap();
        assert_eq!(batch.steps, ["clip.split", "clip.trim"]);
        let wrapped =
            Invocation::of(r#"cutweave exec '{"steps":[{"cmd":"edit.undo","args":{}}]}'"#).unwrap();
        assert_eq!(wrapped.steps, ["edit.undo"]);
        let query =
            Invocation::of(r#"cutweave query timeline.get '{"depth":2}' --headless"#).unwrap();
        assert_eq!(
            (query.sub.as_str(), query.name.as_deref()),
            ("query", Some("timeline.get"))
        );
        let describe = Invocation::of("cutweave --run-dir x describe clip.trim").unwrap();
        assert_eq!(
            (describe.sub.as_str(), describe.name.as_deref()),
            ("describe", Some("clip.trim"))
        );
        assert_eq!(
            Invocation::of("cutweave commands --json").unwrap().sub,
            "commands"
        );
        assert!(Invocation::of("ls -la").is_none());
        assert_eq!(
            Invocation::of("cutweave exec 'not json'").unwrap().steps,
            Vec::<String>::new()
        );
        assert!(Invocation::of("cutweave").is_none());
    }
}
