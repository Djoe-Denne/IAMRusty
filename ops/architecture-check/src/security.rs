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

/// ARCH009: Production services, runtimes, and workers must bind HTTP/TLS via
/// `security_invariants::{serve_hardened_router,start_hardened_router_owned}`
/// (never raw `rustycog::http::{serve_router,start_router_owned}`).
fn check_no_raw_serve_router(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    for dir in ["services", "runtime", "workers"] {
        walk_files(&root.join(dir), &mut files)?;
    }
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        if !rel.ends_with(".rs") || rel.contains("/tests/") || !rel.contains("/src/") {
            continue;
        }
        for (idx, line) in read(&path)?.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[cfg(test)]") {
                break;
            }
            let code = line.split("//").next().unwrap_or("");
            if code.contains("rustycog::http::serve_router(")
                || code.contains("rustycog::http::start_router_owned(")
            {
                findings.push(format!(
                    "{}:{}: ARCH009: raw `rustycog::http::{{serve_router,start_router_owned}}` bypasses compiled anti-dual-bind TLS invariants; use `security_invariants::{{serve_hardened_router,start_hardened_router_owned}}`.",
                    rel,
                    idx + 1
                ));
            }
        }
    }
    Ok(())
}

/// ARCH010: Forbid hand-rolled `fn is_hardened_runtime` copies in workspace Rust crates
/// (including `runtime/`) so fail-open `RUN_ENV` checks cannot drift away from
/// `security_invariants::is_hardened_runtime`.
fn check_no_duplicate_hardened_runtime(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    for dir in ["services", "runtime", "workers", "crates"] {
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
        let source = read(&path)?;
        let mut prod_code = String::new();
        for (idx, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[cfg(test)]") {
                break;
            }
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
            let code = line.split("//").next().unwrap_or("");
            prod_code.push_str(code);
            prod_code.push(' ');
        }
        let compact: String = prod_code.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.contains("is_ok_and(|") && compact.contains("is_hardened_runtime(") {
            for segment in compact.split("is_ok_and(|").skip(1) {
                let window = segment.get(..160).unwrap_or(segment);
                if window.contains("is_hardened_runtime(") {
                    findings.push(format!(
                        "{rel}: ARCH010: fail-open `.is_ok_and(...)` wrapper around `is_hardened_runtime` evaluates false when `RUN_ENV` is unset; call `security_invariants::is_hardened_process_env()` directly."
                    ));
                    break;
                }
            }
        }
    }
    Ok(())
}

/// ARCH011: Verify security artifacts are wired into active manifests or CI workflows
/// (no orphan policies/configs), `ops/deploy/security` is composed into an external
/// overlay, and Kyverno workflow subjects refer to real signing+attesting workflows.
fn check_no_orphan_security_artifacts(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut wiring_corpus = String::new();
    let mut external_kust_corpus = String::new();
    let mut wiring_files = Vec::new();
    walk_files(&root.join("ops/deploy"), &mut wiring_files)?;
    walk_files(&root.join(".github/workflows"), &mut wiring_files)?;
    for path in &wiring_files {
        let rel = relative(root, path).to_string_lossy().replace('\\', "/");
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("");
        let is_wiring = name == "kustomization.yaml"
            || name.ends_with(".yml")
            || rel.contains("ops/deploy/charts/");
        if is_wiring {
            let content = read(path)?;
            wiring_corpus.push_str(&content);
            wiring_corpus.push('\n');
            if name == "kustomization.yaml" && !rel.starts_with("ops/deploy/security/") {
                external_kust_corpus.push_str(&content);
                external_kust_corpus.push('\n');
            }
        }
    }

    let sec_kust = root.join("ops/deploy/security/kustomization.yaml");
    if sec_kust.is_file() && !external_kust_corpus.contains("/security") {
        findings.push(
            "ops/deploy/security/kustomization.yaml: ARCH011: security baseline overlay is not composed by any external deployment overlay."
                .to_string(),
        );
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
        check_kyverno_workflow_subjects(root, &kyverno, findings)?;
    }

    Ok(())
}

fn check_kyverno_workflow_subjects(
    root: &Path,
    kyverno: &Path,
    findings: &mut Findings,
) -> CheckResult<()> {
    let text = read(kyverno)?;
    for (idx, line) in text.lines().enumerate() {
        let normalized = line.replace("\\\\.", ".").replace("\\.", ".");
        let Some(rest) = normalized.split(".github/workflows/").nth(1) else {
            continue;
        };
        let wf = rest.split(['@', '"', '\'', ' ', '$']).next().unwrap_or("");
        if wf.is_empty() {
            continue;
        }
        let wf_path = root.join(".github/workflows").join(wf);
        if !wf_path.is_file() {
            findings.push(format!(
                "{}:{}: ARCH011: Kyverno keyless subject references missing workflow `.github/workflows/{wf}`.",
                relative(root, kyverno).display(),
                idx + 1
            ));
            continue;
        }
        let wf_text = read(&wf_path)?;
        for required in ["id-token: write", "cosign sign", "cosign attest"] {
            if !wf_text.contains(required) {
                findings.push(format!(
                    "{}:{}: ARCH011: Kyverno subject workflow `.github/workflows/{wf}` is missing `{required}`.",
                    relative(root, kyverno).display(),
                    idx + 1
                ));
            }
        }
    }
    Ok(())
}

/// ARCH012: Every production service, runtime, or worker binary entrypoint must
/// explicitly enforce `RUN_ENV` at startup (`require_run_env`).
fn check_binaries_require_run_env(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    for dir in ["services", "runtime", "workers"] {
        walk_files(&root.join(dir), &mut files)?;
    }
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        if rel.contains("/tests/") || rel.contains("/migration/") || rel.contains("/examples/") {
            continue;
        }
        let is_binary_entry =
            rel.ends_with("/src/main.rs") || (rel.contains("/src/bin/") && rel.ends_with(".rs"));
        if !is_binary_entry {
            continue;
        }
        let source = read(&path)?;
        let prod = source.split("#[cfg(test)]").next().unwrap_or(&source);
        if !prod.contains("require_run_env") {
            findings.push(format!(
                "{rel}: ARCH012: binary entrypoint must enforce explicit RUN_ENV via `require_run_env`."
            ));
        }
    }
    Ok(())
}

pub fn check(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    check_no_raw_serve_router(root, findings)?;
    check_no_duplicate_hardened_runtime(root, findings)?;
    check_no_orphan_security_artifacts(root, findings)?;
    check_binaries_require_run_env(root, findings)?;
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
    fn flags_raw_serve_or_start_router_duplicate_hardened_runtime_and_orphan_artifact() {
        let root = temp_root("neg");
        fs::create_dir_all(root.join("services/Demo/http/src")).unwrap();
        fs::write(
            root.join("services/Demo/http/src/lib.rs"),
            "pub fn f() { let _ = rustycog::http::serve_router(a, b); }\npub fn g() { let _ = rustycog::http::start_router_owned(a, b); }\npub fn h() -> bool { std::env::var(\"RUN_ENV\").is_ok_and(|e| security_invariants::is_hardened_runtime(Some(&e))) }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("runtime/web/src")).unwrap();
        fs::write(
            root.join("runtime/web/src/main.rs"),
            "fn is_hardened_runtime(e: Option<&str>) -> bool { false }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("ops/deploy/security")).unwrap();
        fs::write(
            root.join("ops/deploy/security/kustomization.yaml"),
            "resources: []\n",
        )
        .unwrap();
        fs::write(root.join("ops/deploy/security/unwired.sql"), "SELECT 1;").unwrap();
        fs::create_dir_all(root.join("ops/deploy/production-images")).unwrap();
        fs::write(
            root.join("ops/deploy/production-images/kyverno-cosign-admission.yaml"),
            "subject: https://github.com/org/repo/.github/workflows/nosign.yml@refs/heads/master\n",
        )
        .unwrap();
        fs::create_dir_all(root.join(".github/workflows")).unwrap();
        fs::write(root.join(".github/workflows/nosign.yml"), "name: NoSign\n").unwrap();

        let mut findings = Vec::new();
        check(&root, &mut findings).unwrap();
        assert_eq!(
            findings.iter().filter(|f| f.contains("ARCH009")).count(),
            2,
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH010") && f.contains("runtime/web")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH010") && f.contains("is_ok_and")),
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
                .any(|f| f.contains("ARCH011") && f.contains("not composed by any external")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH011") && f.contains("cosign sign")),
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.contains("ARCH012") && f.contains("runtime/web/src/main.rs")),
            "{findings:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
