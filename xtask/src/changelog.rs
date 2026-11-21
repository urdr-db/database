//! Changelog fragments.
//!
//! Every pull request adds one file `changelog.d/<name>.md` holding its
//! changelog bullets, instead of editing `CHANGELOG.md`, so parallel pull
//! requests never conflict. At release, `changelog-release` moves all
//! fragments into a new section of `CHANGELOG.md` and deletes them.

use std::path::Path;
use std::process::Command;

const DIR: &str = "changelog.d";
const README: &str = "README.md";
const MARKER: &str = "<!-- releases below -->";

/// Fails unless the branch adds at least one fragment, every changed fragment
/// is non-empty bullet text, and `CHANGELOG.md` itself is untouched.
pub fn check(root: &Path, base: &str) -> Result<String, Vec<String>> {
    let range = format!("{base}...HEAD");
    let out = Command::new("git")
        .args(["diff", "--name-status", "--no-renames", &range])
        .current_dir(root)
        .output()
        .map_err(|e| vec![format!("cannot run git diff: {e}")])?;
    if !out.status.success() {
        return Err(vec![format!(
            "git diff {range} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )]);
    }
    let diff = String::from_utf8_lossy(&out.stdout);
    // Editing CHANGELOG.md is allowed only in a release (which deletes
    // fragments) or in the change that introduces fragments.
    let deletes_fragments = diff
        .lines()
        .any(|l| l.starts_with('D') && l.split('\t').nth(1).is_some_and(is_fragment));
    let bootstrap = !Command::new("git")
        .args(["cat-file", "-e", &format!("{base}:{DIR}/{README}")])
        .current_dir(root)
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let mut errors = Vec::new();
    let mut added = Vec::new();
    for line in diff.lines() {
        let mut parts = line.split('\t');
        let status = parts.next().unwrap_or_default();
        let path = parts.next().unwrap_or_default();
        if path == "CHANGELOG.md" && !deletes_fragments && !bootstrap {
            errors.push(
                "CHANGELOG.md was edited; add a fragment in changelog.d/ instead".to_string(),
            );
        }
        if is_fragment(path) && status != "D" {
            if status == "A" {
                added.push(path.to_string());
            }
            match std::fs::read_to_string(root.join(path)) {
                Ok(text) => errors.extend(validate(path, &text)),
                Err(e) => errors.push(format!("cannot read {path}: {e}")),
            }
        }
    }
    // A release moves every fragment into CHANGELOG.md, so it adds none.
    if added.is_empty() && !deletes_fragments {
        errors.push(format!(
            "no changelog fragment added; create {DIR}/<branch-name>.md (see {DIR}/{README})"
        ));
    }
    if errors.is_empty() {
        Ok(format!("changelog check passed ({})", added.join(", ")))
    } else {
        Err(errors)
    }
}

/// Moves every fragment into a `## <version>` section of `CHANGELOG.md`.
pub fn release(root: &Path, version: &str) -> Result<String, Vec<String>> {
    let dir = root.join(DIR);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| vec![format!("cannot read {DIR}: {e}")])?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md") && n != README)
        .collect();
    names.sort();
    if names.is_empty() {
        return Err(vec![format!("no fragments in {DIR}")]);
    }
    let mut bullets = String::new();
    for name in &names {
        let text = std::fs::read_to_string(dir.join(name))
            .map_err(|e| vec![format!("cannot read {name}: {e}")])?;
        let errors = validate(name, &text);
        if !errors.is_empty() {
            return Err(errors);
        }
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            bullets.push_str(line);
            bullets.push('\n');
        }
    }
    let path = root.join("CHANGELOG.md");
    let log = std::fs::read_to_string(&path)
        .map_err(|e| vec![format!("cannot read CHANGELOG.md: {e}")])?;
    let Some(at) = log.find(MARKER) else {
        return Err(vec![format!("CHANGELOG.md has no `{MARKER}` line")]);
    };
    let split = at + MARKER.len();
    let updated = format!(
        "{}\n\n## {version}\n\n{}{}",
        &log[..split],
        bullets,
        &log[split..]
    );
    std::fs::write(&path, updated).map_err(|e| vec![format!("cannot write CHANGELOG.md: {e}")])?;
    for name in &names {
        std::fs::remove_file(dir.join(name))
            .map_err(|e| vec![format!("cannot remove {name}: {e}")])?;
    }
    Ok(format!("released {version} from {} fragments", names.len()))
}

fn is_fragment(path: &str) -> bool {
    path.strip_prefix("changelog.d/")
        .is_some_and(|n| n.ends_with(".md") && n != README && !n.contains('/'))
}

fn validate(name: &str, text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return vec![format!("{name} is empty")];
    }
    lines
        .iter()
        .filter(|l| !(l.starts_with("- ") || l.starts_with("  ")))
        .map(|l| {
            format!(
                "{name}: every line must be a `- ` bullet or an indented continuation, found `{l}`"
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_paths() {
        assert!(is_fragment("changelog.d/p0-07-xdm.md"));
        assert!(!is_fragment("changelog.d/README.md"));
        assert!(!is_fragment("docs/changelog.d/x.md"));
        assert!(!is_fragment("changelog.d/sub/x.md"));
    }

    #[test]
    fn validation() {
        assert!(validate("a.md", "- one\n  continued\n- two\n").is_empty());
        assert_eq!(validate("a.md", "\n\n").len(), 1);
        assert_eq!(validate("a.md", "# Heading\n- one\n").len(), 1);
    }
}
