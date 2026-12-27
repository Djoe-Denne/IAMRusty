use crate::{entries, read, relative, CheckResult, Findings};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    path::{Path, PathBuf},
};

struct InfraAllow {
    file: &'static str,
    rule: &'static str,
    value: Option<&'static str>,
    reason: &'static str,
}

/// Explicitly audited Kubernetes/Kind/Compose manifest exceptions.
/// Every entry is self-pruning against `ops/architecture-check/Cargo.toml` and
/// value-scoped whenever a specific image/token is exempted.
const AUDITED_INFRA_YAML_ALLOWLIST: &[InfraAllow] = &[
    InfraAllow {
        file: "docker-compose.yml",
        rule: "imageLatest",
        value: Some("local/build-artifacts:latest"),
        reason: "Local-only multi-stage build-artifacts target built locally",
    },
    InfraAllow {
        file: "ops/deploy/kind/cluster-local-full.yaml",
        rule: "hostPort",
        value: None,
        reason: "Kind node cluster configuration (`kind: Cluster`), not a Kubernetes workload pod",
    },
    InfraAllow {
        file: "ops/deploy/third-party/calico/base/calico.yaml",
        rule: "privileged",
        value: None,
        reason: "Calico CNI node DaemonSet requires privileged net-admin capabilities",
    },
    InfraAllow {
        file: "ops/deploy/third-party/calico/base/calico.yaml",
        rule: "hostNetwork",
        value: None,
        reason: "Calico CNI node DaemonSet manages host network interfaces",
    },
];

fn walk_yaml(dir: &Path, out: &mut Vec<PathBuf>) -> CheckResult<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in entries(dir)? {
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if kind.is_dir() {
            walk_yaml(&path, out)?;
        } else if kind.is_file() && is_yaml_path(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn is_yaml_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
}

fn collect_compose_files(dir: &Path, out: &mut Vec<PathBuf>) -> CheckResult<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in entries(dir)? {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with("compose.") || name.starts_with("docker-compose."))
            && is_yaml_path(&path)
        {
            out.push(path);
        }
    }
    Ok(())
}

/// ARCH016: Enforce local Kubernetes / Compose / Kustomize manifest security
/// invariants under `ops/deploy/` and Compose files without external binaries.
fn check_deploy_yaml_policies(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    walk_yaml(&root.join("ops/deploy"), &mut files)?;
    collect_compose_files(root, &mut files)?;
    let services_dir = root.join("services");
    if services_dir.is_dir() {
        for item in entries(&services_dir)? {
            if item.path().is_dir() {
                collect_compose_files(&item.path(), &mut files)?;
            }
        }
    }

    let mut matched = BTreeSet::new();
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        let text = read(&path)?;
        scan_deploy_file(&rel, &text, &mut matched, findings);
    }

    if root.join("ops/architecture-check/Cargo.toml").is_file() {
        for (idx, allow) in AUDITED_INFRA_YAML_ALLOWLIST.iter().enumerate() {
            if !matched.contains(&idx) {
                findings.push(format!(
                    "{}: ARCH016: stale allowlist exemption for `{}` (`{}`) no longer matches; remove it.",
                    allow.file, allow.rule, allow.reason
                ));
            }
        }
    }
    Ok(())
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_yaml(s: &str) -> &str {
    s.trim()
        .trim_end_matches(',')
        .trim()
        .trim_matches(['"', '\''])
}

fn is_block_scalar_indicator(val: &str) -> bool {
    let t = val.trim();
    let Some(first) = t.chars().next() else {
        return false;
    };
    if !matches!(first, '|' | '>') {
        return false;
    }
    t[1..].chars().all(|c| matches!(c, '-' | '+' | '0'..='9'))
}

/// Extract all `(key, value)` pairs on a YAML line across block mappings,
/// quoted keys, list items, and arbitrarily nested flow sequences/mappings
/// (`[{ k: v }, { k2: { k3: v3 } }]`).
fn extract_line_kv_pairs(trimmed: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let item = trimmed
        .strip_prefix('-')
        .map(str::trim_start)
        .unwrap_or(trimmed);
    if item.starts_with(['{', '[']) {
        extract_flow_kv(item, &mut pairs);
        return pairs;
    }
    if let Some((raw_k, raw_v)) = split_yaml_kv(item) {
        let key = unquote_yaml(raw_k).to_owned();
        let val = raw_v.trim().trim_end_matches(',').trim().to_owned();
        if val.starts_with(['{', '[']) {
            pairs.push((key, val.clone()));
            extract_flow_kv(&val, &mut pairs);
        } else {
            pairs.push((key, clean_flow_scalar(&val).to_owned()));
        }
    }
    pairs
}

fn clean_flow_scalar(val: &str) -> &str {
    let mut s = val.trim();
    loop {
        let next = s.trim_end_matches([',', '}', ']']).trim();
        if next.len() == s.len() {
            break;
        }
        s = next;
    }
    s
}

fn extract_flow_kv(segment: &str, out: &mut Vec<(String, String)>) {
    let t = segment.trim().trim_end_matches(',').trim();
    if let Some(inner) = strip_outer_delims(t, '[', ']') {
        for part in split_top_level_commas(inner) {
            extract_flow_kv(part, out);
        }
        return;
    }
    if let Some(inner) = strip_outer_delims(t, '{', '}') {
        for part in split_top_level_commas(inner) {
            let p = part.trim();
            if let Some((k, v)) = split_yaml_kv(p) {
                let key = unquote_yaml(k).to_owned();
                let val = v.trim().trim_end_matches(',').trim().to_owned();
                if val.starts_with(['{', '[']) {
                    out.push((key, val.clone()));
                    extract_flow_kv(&val, out);
                } else {
                    out.push((key, clean_flow_scalar(&val).to_owned()));
                }
            }
        }
        return;
    }
    if let Some(pos) = t.find(['{', '[']) {
        extract_flow_kv(&t[pos..], out);
    }
}

fn strip_outer_delims(s: &str, open: char, close: char) -> Option<&str> {
    let rest = s.strip_prefix(open)?;
    let trimmed = rest.trim_end();
    Some(trimmed.strip_suffix(close).unwrap_or(trimmed))
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut in_s = false;
    let mut in_d = false;
    let mut start = 0_usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '\'' if !in_d => in_s = !in_s,
            '"' if !in_s => in_d = !in_d,
            '{' | '[' if !in_s && !in_d => depth += 1,
            '}' | ']' if !in_s && !in_d => depth = depth.saturating_sub(1),
            ',' if !in_s && !in_d && depth == 0 => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn split_yaml_kv(input: &str) -> Option<(&str, &str)> {
    let mut in_s = false;
    let mut in_d = false;
    for (idx, ch) in input.char_indices() {
        match ch {
            '\'' if !in_d => in_s = !in_s,
            '"' if !in_s => in_d = !in_d,
            ':' if !in_s && !in_d => {
                let rest = &input[idx + 1..];
                if rest.is_empty() || rest.starts_with([' ', '\t']) {
                    return Some((input[..idx].trim(), rest.trim()));
                }
            }
            _ => {}
        }
    }
    None
}

fn scan_deploy_file(rel: &str, text: &str, matched: &mut BTreeSet<usize>, findings: &mut Findings) {
    let all_lines: Vec<&str> = text.lines().collect();
    let mut doc_start = 0_usize;
    for idx in 0..=all_lines.len() {
        let is_sep = idx == all_lines.len() || strip_yaml_comment(all_lines[idx]).trim() == "---";
        if is_sep {
            if doc_start < idx {
                scan_deploy_doc(
                    rel,
                    &all_lines[doc_start..idx],
                    doc_start + 1,
                    matched,
                    findings,
                );
            }
            doc_start = idx + 1;
        }
    }
}

fn doc_is_configmap(lines: &[&str]) -> bool {
    lines.iter().any(|raw| {
        let trimmed = strip_yaml_comment(raw).trim();
        extract_line_kv_pairs(trimmed)
            .iter()
            .any(|(k, v)| k == "kind" && unquote_yaml(v).eq_ignore_ascii_case("ConfigMap"))
    })
}

fn scan_deploy_doc(
    rel: &str,
    lines: &[&str],
    base_line: usize,
    matched: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    let is_plain_cm = doc_is_configmap(lines);
    let mut in_configmap_gen = false;
    let mut configmap_indent = 0_usize;
    let mut in_cm_data = false;
    let mut cm_data_indent = 0_usize;
    let mut cm_child_indent: Option<usize> = None;

    for (idx, raw_line) in lines.iter().enumerate() {
        let line_no = base_line + idx;
        let trimmed = strip_yaml_comment(raw_line).trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        let pairs = extract_line_kv_pairs(trimmed);

        if pairs.iter().any(|(k, _)| k == "configMapGenerator") {
            in_configmap_gen = true;
            configmap_indent = indent;
        } else if in_configmap_gen && indent <= configmap_indent && !trimmed.starts_with('-') {
            in_configmap_gen = false;
        }

        if is_plain_cm
            && pairs
                .iter()
                .any(|(k, _)| matches!(k.as_str(), "data" | "binaryData"))
        {
            in_cm_data = true;
            cm_data_indent = indent;
            cm_child_indent = None;
        } else if in_cm_data && indent <= cm_data_indent {
            in_cm_data = false;
            cm_child_indent = None;
        }

        if in_cm_data && indent > cm_data_indent && cm_child_indent.is_none() {
            cm_child_indent = Some(indent);
        }

        let lower = trimmed.to_ascii_lowercase();
        let has_pem_block = lower.contains("-----begin") && lower.contains("private key");
        let has_gen_key_file =
            in_configmap_gen && (lower.contains(".pem") || lower.contains(".key"));
        let has_cm_data_key = in_cm_data
            && cm_child_indent.is_some_and(|ci| indent == ci)
            && pairs.iter().any(|(k, _)| {
                let kl = k.to_ascii_lowercase();
                kl.ends_with(".pem") || kl.ends_with(".key")
            });
        if (has_gen_key_file || has_cm_data_key || (is_plain_cm && has_pem_block))
            && !is_allowed(rel, "configMapKey", None, matched)
        {
            findings.push(format!(
                "{rel}:{line_no}: ARCH016: private/TLS key material in ConfigMap or `configMapGenerator`; use Kubernetes Secret / `secretGenerator` instead."
            ));
        }

        let ctx = DeployLineCtx {
            rel,
            line_no,
            indent,
            lines,
            idx,
        };
        check_deploy_kv_pairs(&ctx, &pairs, matched, findings);
    }
}

struct DeployLineCtx<'a> {
    rel: &'a str,
    line_no: usize,
    indent: usize,
    lines: &'a [&'a str],
    idx: usize,
}

fn next_indented_scalar<'a>(lines: &[&'a str], idx: usize, key_indent: usize) -> Option<&'a str> {
    for raw in lines.iter().skip(idx + 1) {
        let cleaned = strip_yaml_comment(raw);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        return if indent > key_indent {
            Some(unquote_yaml(trimmed))
        } else {
            None
        };
    }
    None
}

fn resolve_yaml_scalar<'a>(
    raw_val: &'a str,
    lines: &[&'a str],
    idx: usize,
    indent: usize,
) -> &'a str {
    if raw_val.is_empty() || is_block_scalar_indicator(raw_val) {
        next_indented_scalar(lines, idx, indent).unwrap_or("")
    } else {
        unquote_yaml(raw_val)
    }
}

fn check_deploy_kv_pairs(
    ctx: &DeployLineCtx<'_>,
    pairs: &[(String, String)],
    matched: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    for (key, raw_val) in pairs {
        let effective = resolve_yaml_scalar(raw_val, ctx.lines, ctx.idx, ctx.indent);
        match key.as_str() {
            "hostPort" if !is_allowed(ctx.rel, "hostPort", None, matched) => {
                findings.push(format!(
                    "{}:{}: ARCH016: forbids `hostPort` exposure in deployment manifests (see `.agents/skills/aiforall-security-rules/SKILL.md`).",
                    ctx.rel, ctx.line_no
                ));
            }
            "privileged" | "hostNetwork" | "hostPID" | "hostIPC"
                if effective.eq_ignore_ascii_case("true")
                    && !is_allowed(ctx.rel, key, None, matched) =>
            {
                findings.push(format!(
                    "{}:{}: ARCH016: forbids `{key}: true` in deployment manifests (see `.agents/skills/aiforall-security-rules/SKILL.md`).",
                    ctx.rel, ctx.line_no
                ));
            }
            "image" => {
                let token = effective.split_whitespace().next().unwrap_or("");
                check_image_pinning(ctx.rel, ctx.line_no, token, matched, findings);
            }
            _ => {}
        }
    }
}

fn check_image_pinning(
    rel: &str,
    line_no: usize,
    token: &str,
    matched: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    if token.is_empty()
        || token.contains("{{")
        || token.contains("${")
        || token.starts_with('$')
        || token.contains('*')
        || token.starts_with(['{', '['])
    {
        return;
    }
    let lower = token.to_ascii_lowercase();
    let is_latest = lower.ends_with(":latest");
    let has_digest = lower.contains("@sha256:");
    let last_segment = token.rsplit('/').next().unwrap_or(token);
    let is_untagged = !has_digest && !last_segment.contains(':');
    if (is_latest || is_untagged) && !is_allowed(rel, "imageLatest", Some(token), matched) {
        findings.push(format!(
            "{rel}:{line_no}: ARCH016: unpinned or `:latest` container image (`{token}`); pin an explicit tag or `@sha256:...` digest."
        ));
    }
}

fn is_allowed(rel: &str, rule: &str, value: Option<&str>, matched: &mut BTreeSet<usize>) -> bool {
    if let Some(idx) = AUDITED_INFRA_YAML_ALLOWLIST.iter().position(|allow| {
        allow.file == rel
            && allow.rule == rule
            && match allow.value {
                Some(expected) => value.is_some_and(|v| v == expected),
                None => true,
            }
    }) {
        matched.insert(idx);
        true
    } else {
        false
    }
}

/// ARCH017: Enforce GitHub Actions supply-chain invariants locally (< 0.1s)
/// across `.github/workflows/` and `.github/actions/`: explicit top-level
/// `permissions:`, no `permissions: write-all` at workflow or job level, no
/// `pull_request_target` in any YAML syntax, and SHA/digest pinning on all
/// external and `docker://` `uses:` references.
fn check_github_workflows(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut workflows = Vec::new();
    walk_yaml(&root.join(".github/workflows"), &mut workflows)?;
    for path in workflows {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        let text = read(&path)?;
        scan_actions_yaml(&rel, &text, true, findings);
    }

    let mut composite = Vec::new();
    walk_yaml(&root.join(".github/actions"), &mut composite)?;
    for path in composite {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        let text = read(&path)?;
        scan_actions_yaml(&rel, &text, false, findings);
    }
    Ok(())
}

struct WorkflowScanState {
    has_top_permissions: bool,
    in_on_block: bool,
    on_indent: usize,
}

fn scan_actions_yaml(rel: &str, text: &str, is_workflow: bool, findings: &mut Findings) {
    let lines: Vec<&str> = text.lines().collect();
    let mut state = WorkflowScanState {
        has_top_permissions: false,
        in_on_block: false,
        on_indent: 0,
    };

    for (idx, raw_line) in lines.iter().enumerate() {
        let trimmed = strip_yaml_comment(raw_line).trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        let pairs = extract_line_kv_pairs(trimmed);
        let ctx = DeployLineCtx {
            rel,
            line_no: idx + 1,
            indent,
            lines: &lines,
            idx,
        };
        if is_workflow {
            check_workflow_line(&ctx, trimmed, &pairs, &mut state, findings);
        }
        check_uses_pins(&ctx, &pairs, findings);
    }

    if is_workflow && !state.has_top_permissions {
        findings.push(format!(
            "{rel}:1: ARCH017: workflow must declare an explicit top-level `permissions:` block (e.g. `permissions: {{}}`)."
        ));
    }
}

fn check_workflow_line(
    ctx: &DeployLineCtx<'_>,
    trimmed: &str,
    pairs: &[(String, String)],
    state: &mut WorkflowScanState,
    findings: &mut Findings,
) {
    if ctx.indent == 0 && pairs.iter().any(|(k, _)| k == "on") {
        state.in_on_block = true;
        state.on_indent = ctx.indent;
    } else if state.in_on_block && ctx.indent <= state.on_indent && !trimmed.starts_with(['-', '['])
    {
        state.in_on_block = false;
    }
    for (k, v) in pairs {
        if k != "permissions" {
            continue;
        }
        if ctx.indent == 0 {
            state.has_top_permissions = true;
        }
        let eff = resolve_yaml_scalar(v, ctx.lines, ctx.idx, ctx.indent);
        if eff.eq_ignore_ascii_case("write-all") {
            findings.push(format!(
                "{}:{}: ARCH017: `permissions: write-all` violates least privilege; declare minimal explicit permissions.",
                ctx.rel, ctx.line_no
            ));
        }
    }
    if line_mentions_pull_request_target(trimmed, pairs, state.in_on_block) {
        findings.push(format!(
            "{}:{}: ARCH017: `pull_request_target` trigger is forbidden without explicit security governance approval.",
            ctx.rel, ctx.line_no
        ));
    }
}

fn check_uses_pins(ctx: &DeployLineCtx<'_>, pairs: &[(String, String)], findings: &mut Findings) {
    for (k, v) in pairs {
        if k != "uses" {
            continue;
        }
        let effective = resolve_yaml_scalar(v, ctx.lines, ctx.idx, ctx.indent);
        let reference = effective.split_whitespace().next().unwrap_or("");
        if is_unpinned_action_ref(reference) {
            findings.push(format!(
                "{}:{}: ARCH017: GitHub Action `{reference}` must be pinned to a full 40-hex commit SHA (or `@sha256:<64-hex>` for `docker://`).",
                ctx.rel, ctx.line_no
            ));
        }
    }
}

fn line_mentions_pull_request_target(
    trimmed: &str,
    pairs: &[(String, String)],
    in_on_block: bool,
) -> bool {
    if pairs.iter().any(|(k, v)| {
        k == "pull_request_target" || (k == "on" && contains_event_token(v, "pull_request_target"))
    }) {
        return true;
    }
    if in_on_block && contains_event_token(trimmed, "pull_request_target") {
        return true;
    }
    let item = trimmed
        .strip_prefix('-')
        .map(str::trim_start)
        .unwrap_or(trimmed);
    unquote_yaml(item) == "pull_request_target"
}

fn contains_event_token(raw: &str, target: &str) -> bool {
    raw.split([',', '[', ']', '{', '}', ' ', '\t'])
        .map(unquote_yaml)
        .any(|tok| tok == target)
}

fn is_unpinned_action_ref(reference: &str) -> bool {
    if reference.is_empty() {
        return true;
    }
    if reference.starts_with("./") || reference.starts_with("${{") {
        return false;
    }
    if let Some(rest) = reference.strip_prefix("docker://") {
        let Some((_, digest)) = rest.rsplit_once("@sha256:") else {
            return true;
        };
        return !(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let Some((_, version)) = reference.rsplit_once('@') else {
        return true;
    };
    !(version.len() == 40 && version.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn check(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    check_deploy_yaml_policies(root, findings)?;
    check_github_workflows(root, findings)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;
    use std::fs;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("oodhive-arch-infra-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn arch016_catches_flow_sequences_block_scalars_compose_narrowing_and_reordered_configmap() {
        let root = temp_root("arch016");
        fs::create_dir_all(root.join("ops/deploy/apps")).unwrap();
        fs::write(
            root.join("ops/deploy/apps/bad.yaml"),
            "data:\n    tls.KEY: \"-----BEGIN OPENSSH PRIVATE KEY-----\"\nkind: ConfigMap\n---\nspec:\n  \"hostNetwork\": >-\n    true\n  ports: [{ containerPort: 80 }, { containerPort: 8080, hostPort: 8080 }]\n  containers: [{ image: nginx, securityContext: { privileged: true, } }]\n",
        )
        .unwrap();
        fs::write(
            root.join("docker-compose.yml"),
            "services:\n  build:\n    image: local/build-artifacts:latest\n  rogue:\n    image: alpine:latest\n",
        )
        .unwrap();

        let mut findings = Vec::new();
        check(&root, &mut findings).unwrap();
        for needle in [
            "ConfigMap",
            "hostNetwork",
            "hostPort",
            "nginx",
            "privileged",
            "alpine:latest",
        ] {
            assert!(
                findings.iter().any(|f| f.contains(needle)),
                "missing `{needle}` in {findings:?}"
            );
        }
        assert!(
            !findings
                .iter()
                .any(|f| f.contains("local/build-artifacts:latest")),
            "narrow audited compose image should pass: {findings:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn arch017_catches_job_write_all_flow_sequences_multiline_prt_docker_and_composite() {
        let root = temp_root("arch017");
        fs::create_dir_all(root.join(".github/workflows")).unwrap();
        fs::write(
            root.join(".github/workflows/bad.yml"),
            "permissions: {}\non:\n  [\n    push,\n    pull_request_target,\n  ]\njobs:\n  a:\n    permissions: >-\n      write-all\n    steps: [{ run: echo hi }, { uses: actions/checkout@v4 }]\n  b:\n    steps:\n      - uses: docker://alpine:latest\n      - uses:\n          actions/setup-node@v4\n",
        )
        .unwrap();
        fs::create_dir_all(root.join(".github/actions/custom")).unwrap();
        fs::write(
            root.join(".github/actions/custom/action.yml"),
            "runs:\n  using: composite\n  steps:\n    - uses: actions/cache@v4\n",
        )
        .unwrap();
        fs::write(
            root.join(".github/workflows/good.yml"),
            "permissions: {}\non:\n  push:\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1\n      - uses: docker://alpine@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n      - uses: ./local/action\n",
        )
        .unwrap();

        let mut findings = Vec::new();
        check(&root, &mut findings).unwrap();
        for needle in [
            "write-all",
            "pull_request_target",
            "actions/checkout@v4",
            "docker://alpine:latest",
            "actions/setup-node@v4",
            "actions/cache@v4",
        ] {
            assert!(
                findings.iter().any(|f| f.contains(needle)),
                "missing `{needle}` in {findings:?}"
            );
        }
        assert!(
            !findings.iter().any(|f| f.contains("good.yml")),
            "{findings:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
