use crate::{entries, read, relative, CheckResult, Findings};
use std::{ffi::OsStr, path::Path};

const LEGACY: &str = "RUST_ENVIRONMENT";

fn unquote(value: &str) -> &str {
    value.trim().trim_matches(['"', '\''])
}

fn legacy_declaration(line: &str) -> bool {
    let line = line.split('#').next().unwrap_or("").trim();
    let item = line.strip_prefix('-').map(str::trim).unwrap_or(line);
    if let Some((key, value)) = item.split_once(':') {
        let key = unquote(key.trim_start_matches('{'));
        if key == LEGACY {
            return true;
        }
        if key == "name" && unquote(value.split([',', '}']).next().unwrap_or("")) == LEGACY {
            return true;
        }
    }
    line.starts_with('-')
        && unquote(item)
            .split('=')
            .next()
            .is_some_and(|key| key.trim() == LEGACY)
}

fn check_file(root: &Path, path: &Path, findings: &mut Findings) -> CheckResult<()> {
    for (index, line) in read(path)?.lines().enumerate() {
        if legacy_declaration(line) {
            findings.push(format!(
                "{}:{}: ARCH005: `{LEGACY}` does not select a RustyCog profile; use `RUN_ENV` (ADR 0500).",
                relative(root, path).display(),
                index + 1
            ));
        }
    }
    Ok(())
}

fn yaml(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| matches!(ext, "yaml" | "yml"))
}

fn compose_files(root: &Path, directory: &Path, findings: &mut Findings) -> CheckResult<()> {
    for item in entries(directory)? {
        let path = item.path();
        let name = item.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with("compose.") || name.starts_with("docker-compose.")) && yaml(&path) {
            check_file(root, &path, findings)?;
        }
    }
    Ok(())
}

fn deployment_files(root: &Path, directory: &Path, findings: &mut Findings) -> CheckResult<()> {
    for item in entries(directory)? {
        let path = item.path();
        let kind = item
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if kind.is_dir() {
            deployment_files(root, &path, findings)?;
        } else if kind.is_file() && yaml(&path) {
            check_file(root, &path, findings)?;
        }
    }
    Ok(())
}

pub fn check(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    compose_files(root, root, findings)?;
    for item in entries(&root.join("services"))? {
        if item.path().is_dir() {
            compose_files(root, &item.path(), findings)?;
        }
    }
    let deployment = root.join("ops/deploy");
    if deployment.is_dir() {
        deployment_files(root, &deployment, findings)?;
    }
    Ok(())
}
