//! `cargo xtask check-parity [<base-ref>]`: every field of the wire
//! protocol is listed in `docs/parity/protocol-fields.txt`, saying for
//! each tool whether it offers the field (decision `tool-parity-check`).
//!
//! A line of the list is `Message.field` followed by either `audited`
//! (a field that the 25 Nov 2026 feature-parity audit covered) or one
//! `tool=state` for each of `shell`, `rust`, `ts`, `studio` and `http`,
//! where state is `yes`, `n/a` (the tool is not meant to have it) or `gap`
//! (it should, and does not yet). The check fails when the protocol has
//! a field the list lacks, the list names a field the protocol no longer
//! has, a line is malformed, or, with a base ref, a line that the base
//! did not have says `audited`: a new field needs its own answer per
//! tool.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

const PROTO: &str = "spec/protocol/proto/urdr/ratatoskr/v1/ratatoskr.proto";
pub const LIST: &str = "docs/parity/protocol-fields.txt";
const TOOLS: [&str; 5] = ["shell", "rust", "ts", "studio", "http"];
const STATES: [&str; 3] = ["yes", "n/a", "gap"];

pub fn check(root: &Path, base: Option<&str>) -> Result<String, Vec<String>> {
    let proto = std::fs::read_to_string(root.join(PROTO))
        .map_err(|e| vec![format!("cannot read {PROTO}: {e}")])?;
    let fields = proto_fields(&proto);
    let list = std::fs::read_to_string(root.join(LIST))
        .map_err(|e| vec![format!("cannot read {LIST}: {e}")])?;
    let mut errors = Vec::new();
    let entries = parse_list(&list, &mut errors);
    // Without a base, or when the base has no list yet (the pull request
    // that adds it), every `audited` line stands.
    let base_lines = match base {
        Some(base) => lines_at(root, base)?,
        None => None,
    };
    for (name, (line, value)) in &entries {
        if !fields.contains(name) {
            errors.push(format!(
                "{LIST}:{line}: {name} is not a field of the protocol (any more); remove its line"
            ));
        }
        if let (Some(base), Entry::Audited) = (&base_lines, value) {
            if !base.contains(name) {
                errors.push(format!(
                    "{LIST}:{line}: {name} is new, so `audited` does not cover it; say for each tool \
                     whether it offers it: shell= rust= ts= studio= http=, each yes, n/a or gap"
                ));
            }
        }
    }
    for f in &fields {
        if !entries.contains_key(f) {
            errors.push(format!(
                "{f} is a protocol field missing from {LIST}: add `{f} shell=… rust=… ts=… studio=… http=…`, \
                 each yes, n/a or gap, and close the gaps (CLAUDE.md, \"Every tool gets the feature\")"
            ));
        }
    }
    if errors.is_empty() {
        let gaps = entries
            .values()
            .filter(|(_, v)| matches!(v, Entry::Tools(t) if t.values().any(|s| s == "gap")))
            .count();
        Ok(format!(
            "parity check passed: {} protocol fields listed, {gaps} with a known gap",
            fields.len()
        ))
    } else {
        Err(errors)
    }
}

#[derive(Debug, PartialEq)]
enum Entry {
    Audited,
    Tools(BTreeMap<String, String>),
}

/// The names listed at `base`, or `None` when the list did not exist there.
fn lines_at(root: &Path, base: &str) -> Result<Option<BTreeSet<String>>, Vec<String>> {
    let out = Command::new("git")
        .args(["show", &format!("{base}:{LIST}")])
        .current_dir(root)
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| vec![format!("cannot run git show: {e}")])?;
    if !out.status.success() {
        return Ok(None);
    }
    let mut ignored = Vec::new();
    Ok(Some(
        parse_list(&String::from_utf8_lossy(&out.stdout), &mut ignored)
            .into_keys()
            .collect(),
    ))
}

fn parse_list(text: &str, errors: &mut Vec<String>) -> BTreeMap<String, (usize, Entry)> {
    let mut entries = BTreeMap::new();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let content = raw.split('#').next().unwrap_or("").trim();
        if content.is_empty() {
            continue;
        }
        let mut words = content.split_whitespace();
        let name = words.next().unwrap_or_default().to_owned();
        if !name.contains('.') {
            errors.push(format!("{LIST}:{line}: `{name}` should read Message.field"));
            continue;
        }
        let rest: Vec<&str> = words.collect();
        let entry = if rest == ["audited"] {
            Entry::Audited
        } else {
            let mut tools = BTreeMap::new();
            for w in &rest {
                match w.split_once('=') {
                    Some((tool, state)) if TOOLS.contains(&tool) && STATES.contains(&state) => {
                        if tools.insert(tool.to_owned(), state.to_owned()).is_some() {
                            errors.push(format!("{LIST}:{line}: {tool} is given twice"));
                        }
                    }
                    _ => errors.push(format!(
                        "{LIST}:{line}: `{w}` should be tool=state, tool one of {}, state one of {}",
                        TOOLS.join(", "),
                        STATES.join(", ")
                    )),
                }
            }
            for tool in TOOLS {
                if !tools.contains_key(tool) {
                    errors.push(format!("{LIST}:{line}: {name} says nothing for {tool}"));
                }
            }
            Entry::Tools(tools)
        };
        if entries.insert(name.clone(), (line, entry)).is_some() {
            errors.push(format!("{LIST}:{line}: {name} is listed twice"));
        }
    }
    entries
}

/// Every field of every message, as `Message.field`, nested messages as
/// `Outer.Inner.field`. Enum values are not fields.
pub fn proto_fields(proto: &str) -> BTreeSet<String> {
    enum Block {
        Message(String),
        Enum,
        Other,
    }
    let mut stack: Vec<Block> = Vec::new();
    let mut fields = BTreeSet::new();
    for raw in proto.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        // A block opened and closed on one line, such as `enum M { A = 0; }`,
        // holds no field of an enclosing message.
        if line.contains('{') && line.ends_with('}') {
            continue;
        }
        if line.ends_with('{') {
            let block = match words.as_slice() {
                ["message", name, ..] => {
                    let outer = stack.iter().rev().find_map(|b| match b {
                        Block::Message(m) => Some(m.clone()),
                        _ => None,
                    });
                    Block::Message(match outer {
                        Some(o) => format!("{o}.{name}"),
                        None => (*name).to_owned(),
                    })
                }
                ["enum", ..] => Block::Enum,
                _ => Block::Other,
            };
            stack.push(block);
            continue;
        }
        if line.starts_with('}') {
            stack.pop();
            continue;
        }
        if matches!(stack.last(), Some(Block::Enum) | None) {
            continue;
        }
        let message = stack.iter().rev().find_map(|b| match b {
            Block::Message(m) => Some(m),
            _ => None,
        });
        let Some(message) = message else { continue };
        if matches!(words.first(), Some(&("reserved" | "option"))) {
            continue;
        }
        // `[repeated|optional] type name = n;` or `map<k, v> name = n;`
        if let Some(eq) = words.iter().position(|w| *w == "=") {
            if eq >= 1 {
                fields.insert(format!("{message}.{}", words[eq - 1]));
            }
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fields_of_messages_not_enum_values() {
        let proto = r#"
syntax = "proto3";
enum Kind {
  KIND_UNSPECIFIED = 0; // not a field
}
message Execute {
  string query = 1;
  repeated Variable variables = 4;
  map<string, string> options = 5;
  reserved 9;
  oneof value {
    string text = 6;
  }
  message Inner {
    bool on = 1;
  }
  enum Mode { MODE_A = 0; }
}
"#;
        let f: Vec<String> = proto_fields(proto).into_iter().collect();
        assert_eq!(
            f,
            [
                "Execute.Inner.on",
                "Execute.options",
                "Execute.query",
                "Execute.text",
                "Execute.variables"
            ]
        );
    }

    #[test]
    fn parses_lines_and_reports_mistakes() {
        let mut errors = Vec::new();
        let e = parse_list(
            "# comment\nExecute.query audited\nA.b shell=yes rust=yes ts=gap studio=n/a http=yes\nA.c shell=maybe\n",
            &mut errors,
        );
        assert_eq!(e["Execute.query"].1, Entry::Audited);
        assert!(matches!(&e["A.b"].1, Entry::Tools(t) if t["ts"] == "gap"));
        assert!(
            errors.iter().any(|m| m.contains("`shell=maybe`")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|m| m.contains("says nothing for rust")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_field_missing_from_the_list_fails() {
        let root = std::env::temp_dir().join(format!("urdr-parity-{}", std::process::id()));
        let proto = root.join(PROTO);
        let list = root.join(LIST);
        for p in [&proto, &list] {
            std::fs::create_dir_all(p.parent().expect("has a parent")).expect("temp dir");
        }
        std::fs::write(&proto, "message A {\n  string b = 1;\n  bool c = 2;\n}\n").expect("write");
        std::fs::write(&list, "A.b audited\nA.gone audited\n").expect("write");
        let errors = check(&root, None).expect_err("must fail");
        assert!(
            errors
                .iter()
                .any(|e| e.starts_with("A.c is a protocol field missing")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("A.gone is not a field")),
            "{errors:?}"
        );
        std::fs::write(
            &list,
            "A.b audited\nA.c shell=yes rust=yes ts=yes studio=gap http=n/a\n",
        )
        .expect("write");
        assert!(
            check(&root, None)
                .expect("passes")
                .contains("1 with a known gap")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_repository_list_matches_the_protocol() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        if let Err(errors) = check(&root, None) {
            panic!("{}", errors.join("\n"));
        }
    }
}
