//! Repository maintenance tasks.
//!
//! `cargo xtask check-layers` enforces the rules in `layers.txt`:
//! 1. every `urdr-*` crate is listed with a layer;
//! 2. a crate depends only on `urdr-*` crates in its own or a lower layer
//!    (crates in the `test` layer may depend on anything);
//! 3. only crates marked `unsafe` may omit `#![forbid(unsafe_code)]`.
//!
//! `cargo xtask changelog-check <base-ref>` and
//! `cargo xtask changelog-release <version>` manage changelog fragments; see
//! `changelog.d/README.md`.
//!
//! `cargo xtask check-parity [<base-ref>]` checks that every field of the
//! wire protocol says, in `docs/parity/protocol-fields.txt`, which tools
//! offer it; see `parity.rs`.
//!
//! `cargo xtask set-version <VERSION | patch | minor | major>` sets the
//! release version in every file a release checks (docs/releasing.md).
#![forbid(unsafe_code)]

mod changelog;
mod parity;
mod version;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const TEST_LAYER: u32 = u32::MAX;

struct Entry {
    layer: u32,
    allow_unsafe: bool,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("check-layers") => check_layers().map(|()| "layer check passed".to_string()),
        Some("check-parity") => parity::check(&workspace_root(), args.get(1).map(String::as_str)),
        Some("changelog-check") => match args.get(1) {
            Some(base) => changelog::check(&workspace_root(), base),
            None => Err(vec!["usage: cargo xtask changelog-check <base-ref>".into()]),
        },
        Some("changelog-release") => match args.get(1) {
            Some(version) => changelog::release(&workspace_root(), version),
            None => Err(vec!["usage: cargo xtask changelog-release <version>".into()]),
        },
        Some("build-wasm") => match args.get(1) {
            Some(out) => build_wasm(&workspace_root(), Path::new(out)),
            None => Err(vec!["usage: cargo xtask build-wasm <out-dir>".into()]),
        },
        Some("set-version") => match args.get(1) {
            Some(target) => version::set(&workspace_root(), target),
            None => Err(vec![
                "usage: cargo xtask set-version <VERSION | patch | minor | major>".into(),
            ]),
        },
        _ => Err(vec![
            "usage: cargo xtask <check-layers | check-parity [<base-ref>] | changelog-check <base-ref> | changelog-release <version> | set-version <VERSION | patch | minor | major> | build-wasm <out-dir>>"
                .into(),
        ]),
    };
    match result {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(errors) => {
            for e in errors {
                eprintln!("error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

/// The `wasm-bindgen` version `urdr-validate-wasm` pins; the build tool
/// must be the same version.
const WASM_BINDGEN: &str = "0.2.130";

/// Builds `urdr-validate-wasm` for the browser into `out`: the module
/// `urdr_validate_wasm_bg.wasm` and its JavaScript glue, as Urðr Studio
/// loads them (decision `offline-validation`). Needs the
/// `wasm32-unknown-unknown` target and `wasm-bindgen-cli` of the pinned
/// version.
fn build_wasm(root: &Path, out: &Path) -> Result<String, Vec<String>> {
    let run = |cmd: &mut std::process::Command, what: &str| -> Result<(), Vec<String>> {
        let status = cmd
            .status()
            .map_err(|e| vec![format!("cannot run {what}: {e}")])?;
        if status.success() {
            Ok(())
        } else {
            Err(vec![format!("{what} failed ({status})")])
        }
    };
    let version = std::process::Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .map_err(|e| {
            vec![format!(
                "cannot run wasm-bindgen ({e}); install it with \
                 cargo install wasm-bindgen-cli --version {WASM_BINDGEN} --locked"
            )]
        })?;
    let version = String::from_utf8_lossy(&version.stdout);
    if !version.contains(WASM_BINDGEN) {
        return Err(vec![format!(
            "wasm-bindgen is {}, but the crate needs {WASM_BINDGEN}: \
             cargo install wasm-bindgen-cli --version {WASM_BINDGEN} --locked",
            version.trim()
        )]);
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    run(
        std::process::Command::new(&cargo).current_dir(root).args([
            "build",
            "-p",
            "urdr-validate-wasm",
            "--lib",
            "--target",
            "wasm32-unknown-unknown",
            "--profile",
            "wasm",
        ]),
        "cargo build",
    )?;
    let module = root.join("target/wasm32-unknown-unknown/wasm/urdr_validate_wasm.wasm");
    run(
        std::process::Command::new("wasm-bindgen")
            .arg(&module)
            .args([
                "--target",
                "web",
                "--no-typescript",
                "--remove-name-section",
                "--remove-producers-section",
                "--out-dir",
            ])
            .arg(out),
        "wasm-bindgen",
    )?;
    Ok(format!("wrote the validator module to {}", out.display()))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn read_layers(root: &Path) -> Result<BTreeMap<String, Entry>, Vec<String>> {
    let text = std::fs::read_to_string(root.join("layers.txt"))
        .map_err(|e| vec![format!("cannot read layers.txt: {e}")])?;
    let mut map = BTreeMap::new();
    let mut errors = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [name, layer, safety] = parts.as_slice() else {
            errors.push(format!(
                "layers.txt:{}: expected `crate layer safety`",
                n + 1
            ));
            continue;
        };
        let layer = if *layer == "test" {
            TEST_LAYER
        } else {
            match layer.parse() {
                Ok(l) => l,
                Err(_) => {
                    errors.push(format!("layers.txt:{}: bad layer `{layer}`", n + 1));
                    continue;
                }
            }
        };
        let allow_unsafe = match *safety {
            "safe" => false,
            "unsafe" => true,
            other => {
                errors.push(format!("layers.txt:{}: bad safety `{other}`", n + 1));
                continue;
            }
        };
        map.insert(
            (*name).to_string(),
            Entry {
                layer,
                allow_unsafe,
            },
        );
    }
    if errors.is_empty() {
        Ok(map)
    } else {
        Err(errors)
    }
}

fn check_layers() -> Result<(), Vec<String>> {
    let root = workspace_root();
    let layers = read_layers(&root)?;
    let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(&root)
        .output()
        .map_err(|e| vec![format!("cannot run cargo metadata: {e}")])?;
    if !output.status.success() {
        return Err(vec![String::from_utf8_lossy(&output.stderr).into_owned()]);
    }
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| vec![format!("cannot parse cargo metadata: {e}")])?;
    let packages = meta["packages"].as_array().cloned().unwrap_or_default();

    let mut errors = Vec::new();
    for pkg in &packages {
        let name = pkg["name"].as_str().unwrap_or_default();
        if !name.starts_with("urdr-") {
            continue;
        }
        let Some(entry) = layers.get(name) else {
            errors.push(format!("{name} is not listed in layers.txt"));
            continue;
        };
        for dep in pkg["dependencies"].as_array().into_iter().flatten() {
            let dep_name = dep["name"].as_str().unwrap_or_default();
            if !dep_name.starts_with("urdr-") || dep["kind"].as_str() == Some("dev") {
                continue;
            }
            match layers.get(dep_name) {
                None => errors.push(format!("{name} depends on unlisted crate {dep_name}")),
                Some(d) if d.layer > entry.layer => errors.push(format!(
                    "{name} (layer {}) must not depend on {dep_name} (layer {})",
                    show(entry.layer),
                    show(d.layer)
                )),
                Some(_) => {}
            }
        }
        if !entry.allow_unsafe {
            let manifest = pkg["manifest_path"].as_str().unwrap_or_default();
            let dir = Path::new(manifest).parent().unwrap_or(Path::new("."));
            for file in ["src/lib.rs", "src/main.rs"] {
                let path = dir.join(file);
                if let Ok(src) = std::fs::read_to_string(&path) {
                    if !src.contains("#![forbid(unsafe_code)]") {
                        errors.push(format!(
                            "{} must contain #![forbid(unsafe_code)] ({name} is not on the unsafe allowlist)",
                            path.display()
                        ));
                    }
                }
            }
        }
    }
    for name in layers.keys() {
        if !packages.iter().any(|p| p["name"].as_str() == Some(name)) {
            errors.push(format!(
                "layers.txt lists {name}, which is not a workspace member"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn show(layer: u32) -> String {
    if layer == TEST_LAYER {
        "test".into()
    } else {
        layer.to_string()
    }
}
