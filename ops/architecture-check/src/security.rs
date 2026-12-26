use crate::{entries, read, relative, CheckResult, Findings};
use std::path::{Path, PathBuf};

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> CheckResult<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in entries(dir)? {
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if kind.is_dir() {
            let name = entry.file_name();
            if name == "target" || name == ".git" || name == "node_modules" {
                continue;
            }
            walk_files(&path, out)?;
        } else if kind.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// ARCH009: Services must bind HTTP/TLS via `security_invariants::serve_hardened_router`
/// (or `start_workload_router_owned`), never raw `rustycog::http::serve_router`.
fn check_no_raw_serve_router(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    walk_files(&root.join("services"), &mut files)?;
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        if !rel.ends_with(".rs") || rel.contains("/tests/") || !rel.contains("/src/") {
            continue;
        }
        for (idx, line) in read(&path)?.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("rustycog::http::serve_router(") {
                findings.push(format!(
                    "{}:{}: ARCH009: raw `rustycog::http::serve_router` bypasses compiled anti-dual-bind TLS invariants; use `security_invariants::serve_hardened_router`.",
                    rel,
                    idx + 1
                ));
            }
        }
    }
    Ok(())
}

/// ARCH010: Forbid hand-rolled `fn is_hardened_runtime` copies in workspace Rust crates
/// so fail-open `RUN_ENV` checks cannot drift away from `security_invariants::is_hardened_runtime`.
fn check_no_duplicate_hardened_runtime(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    for dir in ["services", "workers", "crates"] {
        walk_files(&root.join(dir), &mut files)?;
    }
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        if !rel.ends_with(".rs")
            || rel.starts_with("crates/security-invariants/")
            || rel.contains("/tests/")
        {
            continue;
        }
        for (idx, line) in read(&path)?.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("fn is_hardened_runtime(")
                || trimmed.starts_with("pub fn is_hardened_runtime(")
                || trimmed.starts_with("pub(crate) fn is_hardened_runtime(")
            {
                findings.push(format!(
                    "{}:{}: ARCH010: duplicate `is_hardened_runtime` definition; reuse `security_invariants::is_hardened_runtime`.",
                    rel,
                    idx + 1
                ));
            }
        }
    }
    Ok(())
}

/// ARCH011: Verify security artifacts are wired into active manifests or CI workflows
/// (no orphan policies/configs) and Kyverno workflow subjects refer to real workflows.
fn check_no_orphan_security_artifacts(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut wiring_corpus = String::new();
    let mut wiring_files = Vec::new();
    walk_files(&root.join("ops/deploy"), &mut wiring_files)?;
    walk_files(&root.join(".github/workflows"), &mut wiring_files)?;
    for path in &wiring_files {
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("");
        let is_wiring = name == "kustomization.yaml"
            || name.ends_with(".yml")
            || path
                .to_string_lossy()
                .replace('\\', "/")
                .contains("ops/deploy/charts/");
        if is_wiring {
            wiring_corpus.push_str(&read(path)?);
            wiring_corpus.push('\n');
        }
    }

    let mut security_artifacts = Vec::new();
    for dir in ["ops/deploy/security", "ops/deploy/openbao"] {
        walk_files(&root.join(dir), &mut security_artifacts)?;
    }
    let kyverno = root.join("ops/deploy/production-images/kyverno-cosign-admission.yaml");
    if kyverno.is_file() {
        security_artifacts.push(kyverno.clone());
    }
    let deny = root.join("deny.toml");
    if deny.is_file() {
        security_artifacts.push(deny);
    }

    for artifact in security_artifacts {
        let Some(file_name) = artifact.file_name().and_then(std::ffi::OsStr::to_str) else {
            continue;
        };
        if file_name == "kustomization.yaml" {
            continue;
        }
        if !wiring_corpus.contains(file_name) {
            findings.push(format!(
                "{}: ARCH011: orphan security artifact `{file_name}` is not referenced by any Kustomization, Helm template, or GitHub Actions workflow.",
                relative(root, &artifact).display()
            ));
        }
    }

    if kyverno.is_file() {
        let text = read(&kyverno)?;
        for (idx, line) in text.lines().enumerate() {
            if let Some(rest) = line.split(".github/workflows/").nth(1) {
                let wf = rest.split(['@', '"', '\'', ' ']).next().unwrap_or("");
                if !wf.is_empty() && !root.join(".github/workflows").join(wf).is_file() {
                    findings.push(format!(
                        "{}:{}: ARCH011: Kyverno keyless subject references missing workflow `.github/workflows/{wf}`.",
                        relative(root, &kyverno).display(),
                        idx + 1
                    ));
                }
            }
        }
    }

    Ok(())
}

pub fn check(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    check_no_raw_serve_router(root, findings)?;
    check_no_duplicate_hardened_runtime(root, findings)?;
    check_no_orphan_security_artifacts(root, findings)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;
    use std::fs;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("oodhive-arch-sec-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn flags_raw_serve_router_duplicate_hardened_runtime_and_orphan_artifact() {
        let root = temp_root("neg");
        fs::create_dir_all(root.join("services/Demo/http/src")).unwrap();
        fs::write(
            root.join("services/Demo/http/src/lib.rs"),
            "pub fn f() { let _ = rustycog::http::serve_router(a, b); }\nfn is_hardened_runtime(e: Option<&str>) -> bool { false }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("ops/deploy/security")).unwrap();
        fs::write(root.join("ops/deploy/security/unwired.sql"), "SELECT 1;").unwrap();
        fs::create_dir_all(root.join("ops/deploy/production-images")).unwrap();
        fs::write(
            root.join("ops/deploy/production-images/kyverno-cosign-admission.yaml"),
            "subject: https://github.com/org/repo/.github/workflows/missing.yml@refs/heads/master\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&root, &mut findings).unwrap();
        assert!(
            findings.iter().any(|f| f.contains("ARCH009")),
            "{findings:?}"
        );
        assert!(
            findings.iter().any(|f| f.contains("ARCH010")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH011") && f.contains("unwired.sql")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH011") && f.contains("missing.yml")),
            "{findings:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
