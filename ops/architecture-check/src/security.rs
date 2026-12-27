use crate::{entries, read, relative, rust_file, source::production, CheckResult, Findings};
use proc_macro2::TokenTree;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};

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

struct RlsAllowEntry {
    file: &'static str,
    reason: &'static str,
}

/// Audited files outside `crates/tenant-vault/` that execute raw transaction-local
/// `set_config('app.current_*', ..., true)` with explicit readback verification.
const AUDITED_RAW_RLS_SCOPE_FILES: &[RlsAllowEntry] = &[RlsAllowEntry {
    file: "services/Hive/infra/src/transaction/creation.rs",
    reason: "Uses transaction-local set_config(..., true) with explicit readback inside creation intent transaction",
}];

const RLS_ENFORCED_SETUPS: &[&str] = &[
    "services/Hive/setup/src/app.rs",
    "services/Manifesto/setup/src/app.rs",
    "services/Telegraph/setup/src/app.rs",
];

const HIVE_RLS_ENTITIES: &[&str] = &[
    "Organizations",
    "OrganizationMembers",
    "OrganizationInvitations",
    "ExternalLinks",
    "RolePermissions",
    "OrganizationRolePermissions",
    "organizations",
    "organization_members",
    "organization_invitations",
    "external_links",
    "role_permissions",
    "hive_custody",
    "hive_protected_records",
    "hive_project_preparations",
];

const MANIFESTO_RLS_ENTITIES: &[&str] = &[
    "Projects",
    "ProjectMembers",
    "ProjectComponents",
    "projects",
    "project_members",
    "project_components",
    "manifesto_custody_deliveries",
];

const TELEGRAPH_RLS_ENTITIES: &[&str] = &["Notifications", "notifications"];

/// Genuine RLS scope-installing call targets (never plain commit/rollback wrappers).
const RLS_SCOPE_CALL_HELPERS: &[&str] = &[
    "verify",
    "set_rls_setting",
    "set_org_scope",
    "begin_org_read_txn",
    "begin_project_read_txn",
    "begin_owner_read_txn",
    "begin_scoped_user_txn",
];

/// Genuine RLS scoped transaction type names.
const RLS_SCOPED_TXN_TYPES: &[&str] = &["ScopedTenantTxn", "ScopedUserTxn", "CustodyTxn"];

const DB_QUERY_METHODS: &[&str] = &[
    "find",
    "find_by_id",
    "insert",
    "update",
    "update_many",
    "delete",
    "delete_by_id",
    "delete_many",
    "from_sql_and_values",
    "from_string",
    "query_one",
    "query_all",
    "query_one_raw",
    "query_all_raw",
    "execute",
    "execute_unprepared",
];

/// ARCH015: Enforce tenant RLS connection-pool safety and startup `NOBYPASSRLS`
/// wiring across Hive, Manifesto, and Telegraph.
fn check_rls_safety(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    check_raw_rls_guc_writes(root, findings)?;
    check_setup_nobypassrls_wiring(root, findings)?;
    check_rls_repository_scoping(root, findings)?;
    Ok(())
}

fn check_raw_rls_guc_writes(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let mut files = Vec::new();
    for dir in ["services", "runtime", "workers", "crates"] {
        walk_files(&root.join(dir), &mut files)?;
    }
    let mut matched_allow = BTreeSet::new();
    for path in files {
        let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
        if !rel.ends_with(".rs")
            || rel.starts_with("crates/tenant-vault/")
            || rel.contains("/tests/")
            || rel.contains("/migration/")
            || rel.ends_with("/tests.rs")
        {
            continue;
        }
        let parsed = rust_file(&path)?;
        let mut lits = Vec::new();
        ProdStringCollector { out: &mut lits }.visit_file(&parsed);
        for (line_no, raw_str) in lits {
            inspect_rls_sql_literal(&rel, line_no, &raw_str, &mut matched_allow, findings);
        }
    }
    if root.join("ops/architecture-check/Cargo.toml").is_file() {
        for (idx, entry) in AUDITED_RAW_RLS_SCOPE_FILES.iter().enumerate() {
            if !matched_allow.contains(&idx) {
                findings.push(format!(
                    "{}: ARCH015: stale `AUDITED_RAW_RLS_SCOPE_FILES` entry (`{}`) no longer matches; remove it.",
                    entry.file, entry.reason
                ));
            }
        }
    }
    Ok(())
}

fn inspect_rls_sql_literal(
    rel: &str,
    line_no: usize,
    raw_str: &str,
    matched_allow: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    let norm = normalize_sql(raw_str);
    if !norm.contains("app.current_") {
        return;
    }
    let has_direct_set = norm.contains("set app.current_")
        || norm.contains("set session app.current_")
        || norm.contains("set local app.current_")
        || norm.contains("reset app.current_");
    if has_direct_set {
        findings.push(format!(
            "{rel}:{line_no}: ARCH015: direct SQL `SET`/`RESET app.current_*` risks pooled-connection tenant bleed or bypasses `tenant_vault` allowlist/readback."
        ));
        return;
    }
    for after_sc in norm.split("set_config").skip(1) {
        let trimmed = after_sc.trim_start();
        let Some(inside) = extract_balanced_parens(trimmed) else {
            continue;
        };
        if !inside.contains("app.current_") {
            continue;
        }
        let args = split_top_level_sql_args(inside);
        let third_arg = args.get(2).map(|s| s.trim()).unwrap_or("");
        if third_arg != "true" {
            findings.push(format!(
                "{rel}:{line_no}: ARCH015: non-local or dynamic `set_config('app.current_*', ...)` risks pooled-connection tenant bleed; use `tenant_vault` transaction-local helpers."
            ));
        } else if let Some(allow_idx) = AUDITED_RAW_RLS_SCOPE_FILES
            .iter()
            .position(|entry| entry.file == rel)
        {
            matched_allow.insert(allow_idx);
        } else {
            findings.push(format!(
                "{rel}:{line_no}: ARCH015: raw `set_config('app.current_*', ..., true)` outside `crates/tenant-vault/`; use `tenant_vault::set_rls_setting` or `ScopedTenantTxn` (see `.agents/skills/aiforall-security-rules/SKILL.md`)."
            ));
        }
    }
}

fn extract_balanced_parens(input: &str) -> Option<&str> {
    let rest = input.strip_prefix('(')?;
    let mut depth = 1_usize;
    let mut in_single = false;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '\'' => in_single = !in_single,
            '(' if !in_single => depth += 1,
            ')' if !in_single => {
                depth -= 1;
                if depth == 0 {
                    return Some(&rest[..idx]);
                }
            }
            _ => {}
        }
    }
    Some(rest)
}

fn split_top_level_sql_args(input: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let mut depth = 0_usize;
    let mut in_single = false;
    let mut start = 0_usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '\'' => in_single = !in_single,
            '(' if !in_single => depth += 1,
            ')' if !in_single => depth = depth.saturating_sub(1),
            ',' if !in_single && depth == 0 => {
                args.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    args.push(&input[start..]);
    args
}

fn normalize_sql(raw: &str) -> String {
    let unquoted = raw.replace('"', "");
    unquoted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

struct ProdStringCollector<'a> {
    out: &'a mut Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for ProdStringCollector<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if production(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if production(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if production(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }
    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        self.out.push((lit.span().start().line, lit.value()));
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        collect_stream_strings(mac.tokens.clone(), self.out);
    }
}

fn collect_stream_strings(stream: proc_macro2::TokenStream, out: &mut Vec<(usize, String)>) {
    for tt in stream {
        match tt {
            TokenTree::Group(g) => collect_stream_strings(g.stream(), out),
            TokenTree::Literal(lit) => {
                if let Ok(parsed) = syn::parse_str::<syn::LitStr>(&lit.to_string()) {
                    out.push((lit.span().start().line, parsed.value()));
                }
            }
            _ => {}
        }
    }
}

fn check_setup_nobypassrls_wiring(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    for rel in RLS_ENFORCED_SETUPS {
        let path = root.join(rel);
        if !path.is_file() {
            continue;
        }
        let parsed = rust_file(&path)?;
        let mut finder = ProdCallFinder {
            target: "enforce_process_postgres_role",
            found: false,
        };
        finder.visit_file(&parsed);
        if !finder.found {
            findings.push(format!(
                "{rel}: ARCH015: RLS-enforced service setup must invoke `tenant_vault::enforce_process_postgres_role(...)` (`HARDENED-008`)."
            ));
        }
    }
    Ok(())
}

struct ProdCallFinder {
    target: &'static str,
    found: bool,
}

impl<'ast> Visit<'ast> for ProdCallFinder {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if production(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if production(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if production(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(ep) = call.func.as_ref() {
            if ep
                .path
                .segments
                .last()
                .is_some_and(|seg| seg.ident == self.target)
            {
                self.found = true;
            }
        }
        visit::visit_expr_call(self, call);
    }
}

fn check_rls_repository_scoping(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    let service_dirs: &[(&str, &[&str])] = &[
        ("services/Hive/infra/src/repository", HIVE_RLS_ENTITIES),
        ("services/Hive/infra/src/custody", HIVE_RLS_ENTITIES),
        (
            "services/Manifesto/infra/src/repository",
            MANIFESTO_RLS_ENTITIES,
        ),
        (
            "services/Telegraph/infra/src/repository",
            TELEGRAPH_RLS_ENTITIES,
        ),
    ];
    for (dir_rel, entities) in service_dirs {
        let mut files = Vec::new();
        walk_files(&root.join(dir_rel), &mut files)?;
        for path in files {
            let rel = relative(root, &path).to_string_lossy().replace('\\', "/");
            if !rel.ends_with(".rs")
                || rel.contains("/entity/")
                || rel.contains("/tests/")
                || rel.ends_with("/tests.rs")
            {
                continue;
            }
            let parsed = rust_file(&path)?;
            let mut inspector = RepoRlsInspector {
                entities,
                imported_rls_entity: false,
                touches_rls_entity: false,
                executes_db_query: false,
                has_scope_helper: false,
            };
            inspector.visit_file(&parsed);
            if inspector.touches_rls_entity
                && inspector.executes_db_query
                && !inspector.has_scope_helper
            {
                findings.push(format!(
                    "{rel}: ARCH015: repository queries an RLS-guarded entity without invoking any real `tenant_vault` or scoped RLS transaction helper (see `.agents/skills/aiforall-security-rules/SKILL.md`)."
                ));
            }
        }
    }
    Ok(())
}

struct RepoRlsInspector<'a> {
    entities: &'a [&'static str],
    imported_rls_entity: bool,
    touches_rls_entity: bool,
    executes_db_query: bool,
    has_scope_helper: bool,
}

impl RepoRlsInspector<'_> {
    fn inspect_sql_str(&mut self, raw: &str) {
        let norm = normalize_sql(raw);
        let looks_sql = norm.contains("select ")
            || norm.contains("insert ")
            || norm.contains("update ")
            || norm.contains("delete ")
            || norm.contains("from ")
            || norm.contains("join ");
        if !looks_sql {
            return;
        }
        for ent in self.entities {
            if ent.chars().all(|c| c.is_ascii_lowercase() || c == '_') && norm.contains(ent) {
                self.touches_rls_entity = true;
                self.executes_db_query = true;
            }
        }
    }
}

fn use_tree_mentions_entity(tree: &syn::UseTree, entities: &[&str]) -> bool {
    match tree {
        syn::UseTree::Path(p) => {
            entities.contains(&p.ident.to_string().as_str())
                || use_tree_mentions_entity(&p.tree, entities)
        }
        syn::UseTree::Name(n) => entities.contains(&n.ident.to_string().as_str()),
        syn::UseTree::Rename(r) => entities.contains(&r.ident.to_string().as_str()),
        syn::UseTree::Group(g) => g
            .items
            .iter()
            .any(|item| use_tree_mentions_entity(item, entities)),
        syn::UseTree::Glob(_) => false,
    }
}

impl<'ast> Visit<'ast> for RepoRlsInspector<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if production(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if production(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if production(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if production(&item.attrs) && use_tree_mentions_entity(&item.tree, self.entities) {
            self.imported_rls_entity = true;
        }
    }
    fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
        if path
            .path
            .segments
            .iter()
            .any(|seg| RLS_SCOPED_TXN_TYPES.contains(&seg.ident.to_string().as_str()))
        {
            self.has_scope_helper = true;
        }
        visit::visit_type_path(self, path);
    }
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(ep) = call.func.as_ref() {
            let segs: Vec<String> = ep
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            if let Some(last) = segs.last() {
                let is_cap_verify = last == "verify"
                    && segs
                        .iter()
                        .any(|s| matches!(s.as_str(), "VerifiedTenantCap" | "VerifiedUserCap"));
                let is_direct_helper =
                    last != "verify" && RLS_SCOPE_CALL_HELPERS.contains(&last.as_str());
                if is_cap_verify || is_direct_helper {
                    self.has_scope_helper = true;
                }
            }
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        let is_qualified = path.path.segments.len() >= 2;
        for seg in &path.path.segments {
            let name = seg.ident.to_string();
            if is_qualified && self.entities.contains(&name.as_str()) {
                self.touches_rls_entity = true;
            }
            if is_qualified && self.imported_rls_entity && name == "Entity" {
                self.touches_rls_entity = true;
            }
            if is_qualified && DB_QUERY_METHODS.contains(&name.as_str()) {
                self.executes_db_query = true;
            }
        }
        visit::visit_expr_path(self, path);
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if DB_QUERY_METHODS.contains(&name.as_str()) {
            self.executes_db_query = true;
        }
        visit::visit_expr_method_call(self, call);
    }
    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        self.inspect_sql_str(&lit.value());
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let mut strs = Vec::new();
        collect_stream_strings(mac.tokens.clone(), &mut strs);
        for (_, s) in strs {
            self.inspect_sql_str(&s);
        }
    }
}

pub fn check(root: &Path, findings: &mut Findings) -> CheckResult<()> {
    check_no_raw_serve_router(root, findings)?;
    check_no_duplicate_hardened_runtime(root, findings)?;
    check_no_orphan_security_artifacts(root, findings)?;
    check_binaries_require_run_env(root, findings)?;
    check_rls_safety(root, findings)?;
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

    #[test]
    fn arch015_flags_session_rls_guc_missing_setup_guard_and_unscoped_repo() {
        let root = temp_root("rls");
        fs::create_dir_all(root.join("services/Hive/setup/src")).unwrap();
        fs::write(
            root.join("services/Hive/setup/src/app.rs"),
            "#[cfg(all(test, feature = \"x\"))] fn t() { tenant_vault::enforce_process_postgres_role(); }\npub fn init() { let _ = tenant_vault::enforce_process_postgres_role; }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("services/Hive/infra/src/repository")).unwrap();
        fs::write(
            root.join("services/Hive/infra/src/repository/bad_org_repo.rs"),
            "#[cfg(test)] mod early {}\nuse crate::entity::organizations::Entity;\npub fn f() {\n    // TODO: tenant_vault finish_plain_txn\n    let _ = tenant_vault::set_org_scope;\n    let _ = Entity::find();\n    let _ = \"SELECT\\n  id\\nFROM\\n  organizations\";\n    let _ = \"SET SESSION app.current_org_id = 'x'\";\n    let _ = \"SELECT set_config('statement_timeout', '5000', true), set_config('app.current_org_id', COALESCE($1, 'a'), false)\";\n    let _ = \"SELECT set_config('app.current_org_id', $1, true)\";\n}\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("services/Telegraph/infra/src/repository")).unwrap();
        fs::write(
            root.join("services/Telegraph/infra/src/repository/bad_notif.rs"),
            "pub fn f() { let _ = Notifications::find(); }\n",
        )
        .unwrap();
        fs::write(
            root.join("services/Hive/infra/src/repository/good_org_repo.rs"),
            "pub fn g() { let _ = Organizations::find(); tenant_vault::set_org_scope(); }\n",
        )
        .unwrap();

        let mut findings = Vec::new();
        check(&root, &mut findings).unwrap();
        for expected in [
            "enforce_process_postgres_role",
            "direct SQL `SET`/`RESET",
            "non-local or dynamic `set_config",
            "raw `set_config",
            "bad_org_repo.rs",
            "bad_notif.rs",
        ] {
            assert!(
                findings
                    .iter()
                    .any(|f| f.contains("ARCH015") && f.contains(expected)),
                "missing `{expected}` in {findings:?}"
            );
        }
        assert!(
            !findings.iter().any(|f| f.contains("good_org_repo.rs")),
            "scoped repo must pass: {findings:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
