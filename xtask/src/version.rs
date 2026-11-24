//! `cargo xtask set-version <VERSION | patch | minor | major>`: sets the
//! release version everywhere a release checks it (docs/releasing.md):
//! the workspace `Cargo.toml` and `Cargo.lock`, the TypeScript client's
//! `package.json`, `package-lock.json` and `CLIENT_VERSION`, Urðr
//! Studio's `package.json` and `package-lock.json`, and the desktop app's
//! (`clients/desktop`) `package.json`, `package-lock.json`, `Cargo.toml`
//! and `Cargo.lock`.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// One place that holds the version: the file, and the exact text around
/// the version, with `{}` where the version goes. Each must occur exactly
/// as many times as given.
const PLACES: &[(&str, &str, usize)] = &[
    ("Cargo.toml", "\nversion = \"{}\"\n", 1),
    (
        "clients/typescript/package.json",
        "\n  \"version\": \"{}\",\n",
        1,
    ),
    (
        "clients/typescript/package-lock.json",
        "\"name\": \"@urdr/client\",\n  \"version\": \"{}\",",
        1,
    ),
    (
        "clients/typescript/package-lock.json",
        "\"name\": \"@urdr/client\",\n      \"version\": \"{}\",",
        1,
    ),
    (
        "clients/typescript/src/client.ts",
        "export const CLIENT_VERSION = \"{}\";",
        1,
    ),
    (
        "clients/studio/package.json",
        "\n  \"version\": \"{}\",\n",
        1,
    ),
    (
        "clients/studio/package-lock.json",
        "\"name\": \"@urdr/studio\",\n  \"version\": \"{}\",",
        1,
    ),
    (
        "clients/studio/package-lock.json",
        "\"name\": \"@urdr/studio\",\n      \"version\": \"{}\",",
        1,
    ),
    (
        "clients/studio/package-lock.json",
        "\"../typescript\": {\n      \"name\": \"@urdr/client\",\n      \"version\": \"{}\",",
        1,
    ),
    // The desktop app (ST-15) has its own Cargo workspace and lock file.
    (
        "clients/desktop/package.json",
        "\n  \"version\": \"{}\",\n",
        1,
    ),
    (
        "clients/desktop/package-lock.json",
        "\"name\": \"@urdr/studio-desktop\",\n  \"version\": \"{}\",",
        1,
    ),
    (
        "clients/desktop/package-lock.json",
        "\"name\": \"@urdr/studio-desktop\",\n      \"version\": \"{}\",",
        1,
    ),
    (
        "clients/desktop/src-tauri/Cargo.toml",
        "\nversion = \"{}\"\n",
        1,
    ),
    (
        "clients/desktop/src-tauri/Cargo.lock",
        "\nname = \"urdr-studio-desktop\"\nversion = \"{}\"\n",
        1,
    ),
];

/// Sets the version to `target`, an explicit version or `patch`, `minor`
/// or `major` from the current one, and returns the new version.
pub fn set(root: &Path, target: &str) -> Result<String, Vec<String>> {
    let current = current(root)?;
    let next = next(&current, target)?;
    if next == current {
        return Err(vec![format!("the version is already {current}")]);
    }
    // Check every place before changing any.
    let mut files: BTreeMap<&str, String> = BTreeMap::new();
    let mut errors = Vec::new();
    for (file, pattern, count) in PLACES {
        if !files.contains_key(file) {
            match std::fs::read_to_string(root.join(file)) {
                Ok(text) => {
                    files.insert(file, text);
                }
                Err(e) => {
                    errors.push(format!("cannot read {file}: {e}"));
                    continue;
                }
            }
        }
        let old = pattern.replace("{}", &current);
        let found = files[file].matches(&old).count();
        if found != *count {
            errors.push(format!(
                "{file}: expected {count} of `{}`, found {found}",
                old.trim()
            ));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for (file, mut text) in files {
        for (_, pattern, _) in PLACES.iter().filter(|(f, _, _)| *f == file) {
            text = text.replace(
                &pattern.replace("{}", &current),
                &pattern.replace("{}", &next),
            );
        }
        std::fs::write(root.join(file), text)
            .map_err(|e| vec![format!("cannot write {file}: {e}")])?;
    }
    // Cargo.lock: only the workspace's own crates change.
    let lock = root.join("Cargo.lock");
    let mut text =
        std::fs::read_to_string(&lock).map_err(|e| vec![format!("cannot read Cargo.lock: {e}")])?;
    for name in members(root)? {
        let old = format!("[[package]]\nname = \"{name}\"\nversion = \"{current}\"\n");
        if !text.contains(&old) {
            return Err(vec![format!("Cargo.lock has no {name} {current}")]);
        }
        text = text.replace(
            &old,
            &format!("[[package]]\nname = \"{name}\"\nversion = \"{next}\"\n"),
        );
    }
    std::fs::write(&lock, text).map_err(|e| vec![format!("cannot write Cargo.lock: {e}")])?;
    Ok(next)
}

/// The names of the workspace's crates that take the workspace version.
fn members(root: &Path) -> Result<Vec<String>, Vec<String>> {
    let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .map_err(|e| vec![format!("cannot run cargo metadata: {e}")])?;
    if !output.status.success() {
        return Err(vec![format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )]);
    }
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| vec![format!("cannot read cargo metadata: {e}")])?;
    Ok(meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str())
        .map(str::to_owned)
        .collect())
}

/// The workspace version in `Cargo.toml`'s `[workspace.package]`.
fn current(root: &Path) -> Result<String, Vec<String>> {
    let text = std::fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|e| vec![format!("cannot read Cargo.toml: {e}")])?;
    let section = text
        .split("[workspace.package]")
        .nth(1)
        .ok_or_else(|| vec!["Cargo.toml has no [workspace.package]".to_string()])?;
    section
        .lines()
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix("version = \""))
        .and_then(|v| v.strip_suffix('"'))
        .map(str::to_owned)
        .ok_or_else(|| vec!["[workspace.package] has no version".to_string()])
}

/// The version after `current` for `target`: `patch`, `minor` or `major`,
/// or an explicit version such as `0.4.0` or `0.4.0-alpha.1`. A bump of a
/// pre-release finishes it: `patch` of `0.4.0-alpha.1` is `0.4.0`.
pub fn next(current: &str, target: &str) -> Result<String, Vec<String>> {
    let (major, minor, patch, pre) = parse(current)
        .ok_or_else(|| vec![format!("the current version {current} is not X.Y.Z")])?;
    Ok(match target {
        "patch" if pre => format!("{major}.{minor}.{patch}"),
        "patch" => format!("{major}.{minor}.{}", patch + 1),
        "minor" if pre && patch == 0 => format!("{major}.{minor}.0"),
        "minor" => format!("{major}.{}.0", minor + 1),
        "major" if pre && patch == 0 && minor == 0 => format!("{major}.0.0"),
        "major" => format!("{}.0.0", major + 1),
        explicit if parse(explicit).is_some() => explicit.to_owned(),
        other => {
            return Err(vec![format!(
                "`{other}` is not patch, minor, major or a version such as 0.4.0"
            )]);
        }
    })
}

/// `X.Y.Z` or `X.Y.Z-PRE`, with whether there is a pre-release part.
fn parse(v: &str) -> Option<(u64, u64, u64, bool)> {
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => {
            let ok = !pre.is_empty()
                && pre.split('.').all(|p| {
                    !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                });
            if !ok {
                return None;
            }
            (core, true)
        }
        None => (v, false),
    };
    let mut parts = core.split('.');
    let mut num = || -> Option<u64> {
        let p = parts.next()?;
        if p.is_empty()
            || (p.len() > 1 && p.starts_with('0'))
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        p.parse().ok()
    };
    let (a, b, c) = (num()?, num()?, num()?);
    if parts.next().is_some() {
        return None;
    }
    Some((a, b, c, pre))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::next;

    #[test]
    fn bumps() {
        assert_eq!(next("0.3.1", "patch").unwrap(), "0.3.2");
        assert_eq!(next("0.3.1", "minor").unwrap(), "0.4.0");
        assert_eq!(next("0.3.1", "major").unwrap(), "1.0.0");
        assert_eq!(next("0.4.0-alpha.1", "patch").unwrap(), "0.4.0");
        assert_eq!(next("0.4.0-alpha.1", "minor").unwrap(), "0.4.0");
        assert_eq!(next("0.4.1-alpha.1", "minor").unwrap(), "0.5.0");
        assert_eq!(next("1.0.0-rc.1", "major").unwrap(), "1.0.0");
    }

    #[test]
    fn explicit_versions() {
        assert_eq!(next("0.3.1", "0.4.0").unwrap(), "0.4.0");
        assert_eq!(next("0.3.1", "0.4.0-alpha.1").unwrap(), "0.4.0-alpha.1");
        for bad in [
            "",
            "v0.4.0",
            "0.4",
            "0.4.0.1",
            "0.04.0",
            "0.4.0-",
            "0.4.0-a..b",
            "next",
        ] {
            assert!(next("0.3.1", bad).is_err(), "{bad}");
        }
    }
}
