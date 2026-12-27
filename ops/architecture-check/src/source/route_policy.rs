use super::production;
use crate::{relative, Findings};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{
    punctuated::Punctuated,
    visit::{self, Visit},
    Arm, Expr, ExprAssign, ExprBlock, ExprCall, ExprClosure, ExprForLoop, ExprIf, ExprLoop,
    ExprMacro, ExprMatch, ExprMethodCall, ExprWhile, GenericArgument, ImplItemFn, ItemConst,
    ItemFn, ItemMod, Lit, Local, Pat, PathArguments, ReturnType, Stmt, Token, Type,
};

struct PublicAllowEntry {
    file: &'static str,
    path: &'static str,
    methods: &'static [&'static str],
    reason: &'static str,
}

struct MutationAllowEntry {
    file: &'static str,
    path: &'static str,
    methods: &'static [&'static str],
    reason: &'static str,
}

/// Public or handler-authenticated `RouteBuilder` endpoints explicitly audited
/// under `.agents/skills/aiforall-security-rules/SKILL.md`.
/// Matched strictly by `(file, path, HTTP verb)` and self-pruning.
const AUDITED_PUBLIC_ROUTES: &[PublicAllowEntry] = &[
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/.well-known/jwks.json",
        methods: &["GET"],
        reason: "Public OIDC/JWKS key discovery document",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/verify",
        methods: &["POST"],
        reason: "Unauthenticated email verification consumes single-use signed token via POST body",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/resend-verification",
        methods: &["POST"],
        reason: "Unauthenticated resend flow guarded by auth rate limiter and generic response",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/username/check",
        methods: &["GET"],
        reason: "Pre-signup username availability check guarded by auth rate limiter",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/password/reset-request",
        methods: &["POST"],
        reason: "Unauthenticated password reset initiation guarded by auth rate limiter",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/password/reset-validate",
        methods: &["POST"],
        reason: "Unauthenticated reset token check consumes single-use token under rate limit",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/password/reset-confirm",
        methods: &["POST"],
        reason: "Unauthenticated password reset completion requires valid single-use reset token",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/{provider_name}/callback",
        methods: &["GET"],
        reason: "OAuth provider callback validates HMAC-signed OAuthState nonce and PKCE",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/{provider_name}/test-callback",
        methods: &["GET"],
        reason: "OAuth test callback validates HMAC-signed OAuthState and test profile gate",
    },
    PublicAllowEntry {
        file: "services/IAMRusty/http/src/lib.rs",
        path: "/api/auth/{provider_name}/signup-callback",
        methods: &["GET"],
        reason: "OAuth signup callback validates HMAC-signed OAuthState nonce and PKCE",
    },
    PublicAllowEntry {
        file: "services/Lazaret/http/src/lib.rs",
        path: "/session",
        methods: &["POST"],
        reason: "Lazaret workload session minting verifies mTLS client certificate inside handler",
    },
    PublicAllowEntry {
        file: "services/Lazaret/http/src/lib.rs",
        path: "/invoke",
        methods: &["POST"],
        reason: "Lazaret capability invocation verifies workload session JWT and grant inside handler",
    },
    PublicAllowEntry {
        file: "services/WorkConnect/http/src/lib.rs",
        path: "/metrics",
        methods: &["GET"],
        reason: "Prometheus telemetry scrape endpoint with no tenant secrets and private_response header",
    },
];

/// Mutating tenant `RouteBuilder` routes whose authorization is intentionally
/// enforced inside the command (verb-scoped and self-pruning).
const AUDITED_COMMAND_AUTHZ_MUTATIONS: &[MutationAllowEntry] = &[
    MutationAllowEntry {
        file: "services/Hive/http/src/handlers/custody.rs",
        path: "/api/organizations/{organization_id}/protection",
        methods: &["GET", "POST"],
        reason: "Command enforces uncached OpenFGA and writer-grant authorization during provider recovery",
    },
    MutationAllowEntry {
        file: "services/Hive/http/src/handlers/directory.rs",
        path: "/api/organizations/{organization_id}/directory-provisioning",
        methods: &["GET", "POST"],
        reason: "Handler enforces fresh uncached OpenFGA admin and writer-grant authorization",
    },
    MutationAllowEntry {
        file: "services/Manifesto/http/src/lib.rs",
        path: "/api/projects/{project_id}/join",
        methods: &["POST"],
        reason: "Join command enforces project visibility and membership eligibility directly",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthMode {
    Required,
    Optional,
}

#[derive(Debug)]
struct RouteEntry {
    file: PathBuf,
    line: usize,
    path: String,
    methods: BTreeSet<&'static str>,
    is_mutating: bool,
    auth_mode: Option<AuthMode>,
    has_peer_guard: bool,
    permission: Option<&'static str>,
}

#[derive(Debug)]
struct SplitModifierFinding {
    file: PathBuf,
    line: usize,
    rule: &'static str,
    detail: &'static str,
}

#[derive(Default)]
pub struct RoutePolicies {
    routes: Vec<RouteEntry>,
    split_findings: Vec<SplitModifierFinding>,
}

impl RoutePolicies {
    pub fn file(&mut self, file: &Path, parsed: &syn::File) {
        let mut const_strs = BTreeMap::new();
        ConstCollector {
            consts: &mut const_strs,
        }
        .visit_file(parsed);
        FileVisitor {
            file,
            const_strs: &const_strs,
            routes: &mut self.routes,
            split_findings: &mut self.split_findings,
        }
        .visit_file(parsed);
    }

    pub fn check(&self, root: &Path, findings: &mut Findings) {
        let mut matched_public = BTreeSet::new();
        let mut matched_mutations = BTreeSet::new();

        for split in &self.split_findings {
            let rel = relative(root, &split.file)
                .to_string_lossy()
                .replace('\\', "/");
            findings.push(format!(
                "{}:{}: {}: {}",
                rel, split.line, split.rule, split.detail
            ));
        }

        for entry in &self.routes {
            let rel = relative(root, &entry.file)
                .to_string_lossy()
                .replace('\\', "/");
            check_auth_posture(entry, &rel, &mut matched_public, findings);
            check_tenant_mutation(entry, &rel, &mut matched_mutations, findings);
        }

        if root.join("ops/architecture-check/Cargo.toml").is_file() {
            for (idx, allow) in AUDITED_PUBLIC_ROUTES.iter().enumerate() {
                if !matched_public.contains(&idx) {
                    findings.push(format!(
                        "{}: ARCH013: stale `AUDITED_PUBLIC_ROUTES` exemption for `{}` {:?} (`{}`) no longer matches any route; remove it.",
                        allow.file, allow.path, allow.methods, allow.reason
                    ));
                }
            }
            for (idx, allow) in AUDITED_COMMAND_AUTHZ_MUTATIONS.iter().enumerate() {
                if !matched_mutations.contains(&idx) {
                    findings.push(format!(
                        "{}: ARCH014: stale `AUDITED_COMMAND_AUTHZ_MUTATIONS` exemption for `{}` {:?} (`{}`) no longer matches any route; remove it.",
                        allow.file, allow.path, allow.methods, allow.reason
                    ));
                }
            }
        }
    }
}

fn check_auth_posture(
    entry: &RouteEntry,
    rel: &str,
    matched_public: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    if let Some(idx) = AUDITED_PUBLIC_ROUTES.iter().position(|allow| {
        allow.file == rel
            && allow.path == entry.path
            && !entry.methods.is_empty()
            && entry.methods.iter().all(|m| allow.methods.contains(m))
    }) {
        matched_public.insert(idx);
        return;
    }
    if entry.auth_mode.is_some() || entry.has_peer_guard {
        return;
    }
    findings.push(format!(
        "{}:{}: ARCH013: RouteBuilder route `{}` {:?} has no explicit auth posture (`.authenticated()`, `.might_be_authenticated()`, or mTLS peer guard) and is not in AUDITED_PUBLIC_ROUTES (see `.agents/skills/aiforall-security-rules/SKILL.md`).",
        rel, entry.line, entry.path, entry.methods
    ));
}

fn is_tenant_path(path: &str) -> bool {
    path.contains("{organization_id}")
        || path.contains("{project_id}")
        || path.contains("{org_id}")
        || path.contains("/organizations/{")
        || path.contains("/projects/{")
}

fn check_tenant_mutation(
    entry: &RouteEntry,
    rel: &str,
    matched_mutations: &mut BTreeSet<usize>,
    findings: &mut Findings,
) {
    if !entry.is_mutating || entry.path.starts_with("/internal/") {
        return;
    }
    if entry.permission == Some("Read") {
        findings.push(format!(
            "{}:{}: ARCH014: mutating route `{}` cannot use `Permission::Read`; require Write, Admin, or Owner (see `.agents/skills/aiforall-security-rules/SKILL.md`).",
            rel, entry.line, entry.path
        ));
        return;
    }
    if !is_tenant_path(&entry.path) {
        return;
    }
    if let Some(idx) = AUDITED_COMMAND_AUTHZ_MUTATIONS.iter().position(|allow| {
        allow.file == rel
            && allow.path == entry.path
            && !entry.methods.is_empty()
            && entry.methods.iter().all(|m| allow.methods.contains(m))
    }) {
        matched_mutations.insert(idx);
        if entry.auth_mode != Some(AuthMode::Required) {
            findings.push(format!(
                "{}:{}: ARCH014: audited mutating tenant route `{}` must require `.authenticated()`.",
                rel, entry.line, entry.path
            ));
        }
        return;
    }
    if entry.auth_mode != Some(AuthMode::Required) || entry.permission.is_none() {
        findings.push(format!(
            "{}:{}: ARCH014: mutating tenant route `{}` {:?} must declare `.authenticated()` and `.with_permission_on*(Permission::Write|Admin|Owner, ...)` (see `.agents/skills/aiforall-security-rules/SKILL.md`).",
            rel, entry.line, entry.path, entry.methods
        ));
    }
}

struct ConstCollector<'a> {
    consts: &'a mut BTreeMap<String, String>,
}

impl<'ast> Visit<'ast> for ConstCollector<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_const(&mut self, item: &'ast ItemConst) {
        if production(&item.attrs) {
            if let Expr::Lit(lit) = item.expr.as_ref() {
                if let Lit::Str(val) = &lit.lit {
                    self.consts.insert(item.ident.to_string(), val.value());
                }
            }
        }
    }
}

struct FileVisitor<'a> {
    file: &'a Path,
    const_strs: &'a BTreeMap<String, String>,
    routes: &'a mut Vec<RouteEntry>,
    split_findings: &'a mut Vec<SplitModifierFinding>,
}

impl<'ast> Visit<'ast> for FileVisitor<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        if production(&item.attrs) && sig_or_block_uses_route_builder(&item.sig, &item.block) {
            let mut visitor = ScopedChainVisitor {
                file: self.file,
                const_strs: self.const_strs,
                bindings: ScopeBindings::default(),
                routes: self.routes,
                split_findings: self.split_findings,
            };
            visitor.visit_block(&item.block);
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        if production(&item.attrs) && sig_or_block_uses_route_builder(&item.sig, &item.block) {
            let mut visitor = ScopedChainVisitor {
                file: self.file,
                const_strs: self.const_strs,
                bindings: ScopeBindings::default(),
                routes: self.routes,
                split_findings: self.split_findings,
            };
            visitor.visit_block(&item.block);
        }
    }
}

fn sig_or_block_uses_route_builder(sig: &syn::Signature, block: &syn::Block) -> bool {
    let sig_mentions = sig.inputs.iter().any(|arg| match arg {
        syn::FnArg::Typed(pt) => type_mentions_ident(&pt.ty, "RouteBuilder"),
        syn::FnArg::Receiver(_) => false,
    }) || matches!(&sig.output, ReturnType::Type(_, ty) if type_mentions_ident(ty, "RouteBuilder"));
    if sig_mentions {
        return true;
    }
    let mut finder = RouteBuilderNewFinder(false);
    finder.visit_block(block);
    finder.0
}

fn type_mentions_ident(ty: &Type, target: &str) -> bool {
    match ty {
        Type::Path(tp) => tp.path.segments.iter().any(|seg| {
            seg.ident == target
                || match &seg.arguments {
                    PathArguments::AngleBracketed(ab) => ab.args.iter().any(|arg| match arg {
                        GenericArgument::Type(inner) => type_mentions_ident(inner, target),
                        _ => false,
                    }),
                    _ => false,
                }
        }),
        Type::Reference(tr) => type_mentions_ident(&tr.elem, target),
        Type::Tuple(tt) => tt.elems.iter().any(|el| type_mentions_ident(el, target)),
        Type::Group(tg) => type_mentions_ident(&tg.elem, target),
        Type::Paren(tp) => type_mentions_ident(&tp.elem, target),
        _ => false,
    }
}

struct RouteBuilderNewFinder(bool);

impl<'ast> Visit<'ast> for RouteBuilderNewFinder {
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(ep) = call.func.as_ref() {
            let names: Vec<_> = ep
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            if names.windows(2).any(|w| w == ["RouteBuilder", "new"]) {
                self.0 = true;
            }
        }
        visit::visit_expr_call(self, call);
    }
}

#[derive(Default, Clone)]
struct ScopeBindings {
    guarded_vars: BTreeSet<String>,
    var_verbs: BTreeMap<String, BTreeSet<&'static str>>,
}

impl ScopeBindings {
    fn invalidate_ident(&mut self, name: &str) {
        self.guarded_vars.remove(name);
        self.var_verbs.remove(name);
    }

    fn bind_ident_from_expr(&mut self, name: String, expr: &Expr) {
        if expr_is_sound_peer_guard(expr, &self.guarded_vars) {
            self.guarded_vars.insert(name.clone());
        } else {
            self.guarded_vars.remove(&name);
        }
        let verbs = collect_expr_verbs(expr, &self.var_verbs);
        if verbs.is_empty() {
            self.var_verbs.remove(&name);
        } else {
            self.var_verbs.insert(name, verbs);
        }
    }
}

struct ScopedChainVisitor<'a> {
    file: &'a Path,
    const_strs: &'a BTreeMap<String, String>,
    bindings: ScopeBindings,
    routes: &'a mut Vec<RouteEntry>,
    split_findings: &'a mut Vec<SplitModifierFinding>,
}

impl<'ast> Visit<'ast> for ScopedChainVisitor<'_> {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        if production(&item.attrs) {
            let saved = self.bindings.clone();
            self.bindings = ScopeBindings::default();
            self.visit_block(&item.block);
            self.bindings = saved;
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        if production(&item.attrs) {
            let saved = self.bindings.clone();
            self.bindings = ScopeBindings::default();
            self.visit_block(&item.block);
            self.bindings = saved;
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let saved = self.bindings.clone();
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        self.bindings = saved;
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if let Some(init) = &local.init {
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
            bind_pat_from_expr(&local.pat, &init.expr, &mut self.bindings);
        } else {
            invalidate_pat_idents(&local.pat, &mut self.bindings);
        }
    }

    fn visit_expr_assign(&mut self, assign: &'ast ExprAssign) {
        self.visit_expr(&assign.right);
        if let Expr::Path(ep) = assign.left.as_ref() {
            if let Some(id) = ep.path.get_ident() {
                self.bindings
                    .bind_ident_from_expr(id.to_string(), &assign.right);
            }
        }
        self.visit_expr(&assign.left);
    }

    fn visit_expr_if(&mut self, eif: &'ast ExprIf) {
        self.visit_expr(&eif.cond);
        let saved = self.bindings.clone();
        self.visit_block(&eif.then_branch);
        self.bindings = saved.clone();
        if let Some((_, eb)) = &eif.else_branch {
            self.visit_expr(eb);
        }
        self.bindings = saved;
    }

    fn visit_expr_block(&mut self, eb: &'ast ExprBlock) {
        self.visit_block(&eb.block);
    }

    fn visit_expr_closure(&mut self, cl: &'ast ExprClosure) {
        let saved = self.bindings.clone();
        for input in &cl.inputs {
            invalidate_pat_idents(input, &mut self.bindings);
        }
        self.visit_expr(&cl.body);
        self.bindings = saved;
    }

    fn visit_expr_for_loop(&mut self, fl: &'ast ExprForLoop) {
        self.visit_expr(&fl.expr);
        let saved = self.bindings.clone();
        invalidate_pat_idents(&fl.pat, &mut self.bindings);
        self.visit_block(&fl.body);
        self.bindings = saved;
    }

    fn visit_expr_while(&mut self, ew: &'ast ExprWhile) {
        self.visit_expr(&ew.cond);
        let saved = self.bindings.clone();
        self.visit_block(&ew.body);
        self.bindings = saved;
    }

    fn visit_expr_loop(&mut self, el: &'ast ExprLoop) {
        let saved = self.bindings.clone();
        self.visit_block(&el.body);
        self.bindings = saved;
    }

    fn visit_arm(&mut self, arm: &'ast Arm) {
        let saved = self.bindings.clone();
        invalidate_pat_idents(&arm.pat, &mut self.bindings);
        if let Some((_, guard)) = &arm.guard {
            self.visit_expr(guard);
        }
        self.visit_expr(&arm.body);
        self.bindings = saved;
    }

    fn visit_expr_method_call(&mut self, mc: &'ast ExprMethodCall) {
        let mut chain = Vec::new();
        let mut root_expr = mc.receiver.as_ref();
        chain.push(mc);
        while let Expr::MethodCall(inner) = root_expr {
            chain.push(inner);
            root_expr = inner.receiver.as_ref();
        }
        chain.reverse();
        if !is_router_new(root_expr) {
            extract_routes_from_chain(
                self.file,
                self.const_strs,
                &chain,
                &self.bindings,
                self.routes,
                self.split_findings,
            );
        }
        self.visit_expr(root_expr);
        for step in &chain {
            for arg in &step.args {
                self.visit_expr(arg);
            }
        }
    }
}

fn invalidate_pat_idents(pat: &Pat, bindings: &mut ScopeBindings) {
    struct PatCleaner<'a>(&'a mut ScopeBindings);
    impl<'ast> Visit<'ast> for PatCleaner<'_> {
        fn visit_pat_ident(&mut self, pi: &'ast syn::PatIdent) {
            self.0.invalidate_ident(&pi.ident.to_string());
        }
    }
    PatCleaner(bindings).visit_pat(pat);
}

fn bind_pat_from_expr(pat: &Pat, expr: &Expr, bindings: &mut ScopeBindings) {
    match (pat, expr) {
        (Pat::Type(pt), _) => bind_pat_from_expr(&pt.pat, expr, bindings),
        (Pat::Tuple(pt), Expr::Tuple(et)) if pt.elems.len() == et.elems.len() => {
            for (p, e) in pt.elems.iter().zip(&et.elems) {
                bind_pat_from_expr(p, e, bindings);
            }
        }
        (Pat::Tuple(pt), Expr::If(eif)) => bind_tuple_if(pt, eif, bindings),
        (Pat::Ident(pi), _) => bindings.bind_ident_from_expr(pi.ident.to_string(), expr),
        _ => invalidate_pat_idents(pat, bindings),
    }
}

fn bind_tuple_if(pt: &syn::PatTuple, eif: &ExprIf, bindings: &mut ScopeBindings) {
    let then_tuple = block_tail_tuple(&eif.then_branch);
    let else_tuple = eif
        .else_branch
        .as_ref()
        .and_then(|(_, e)| expr_tail_tuple(e));
    let is_peer_opt = is_optional_peer_cond(&eif.cond);

    for (idx, pat_elem) in pt.elems.iter().enumerate() {
        let Pat::Ident(pi) = pat_elem else {
            invalidate_pat_idents(pat_elem, bindings);
            continue;
        };
        let name = pi.ident.to_string();
        let then_e = then_tuple.and_then(|t| t.elems.iter().nth(idx));
        let else_e = else_tuple.and_then(|t| t.elems.iter().nth(idx));
        let then_g = then_e.is_some_and(|e| expr_is_sound_peer_guard(e, &bindings.guarded_vars));
        let else_g = else_e.is_some_and(|e| expr_is_sound_peer_guard(e, &bindings.guarded_vars));
        if (then_g && else_g) || (is_peer_opt && then_g) {
            bindings.guarded_vars.insert(name.clone());
        } else {
            bindings.guarded_vars.remove(&name);
        }
        let mut verbs = BTreeSet::new();
        if let Some(e) = then_e {
            verbs.extend(collect_expr_verbs(e, &bindings.var_verbs));
        }
        if let Some(e) = else_e {
            verbs.extend(collect_expr_verbs(e, &bindings.var_verbs));
        }
        if verbs.is_empty() {
            bindings.var_verbs.remove(&name);
        } else {
            bindings.var_verbs.insert(name, verbs);
        }
    }
}

fn block_tail_tuple(block: &syn::Block) -> Option<&syn::ExprTuple> {
    let Some(Stmt::Expr(expr, None)) = block.stmts.last() else {
        return None;
    };
    expr_tail_tuple(expr)
}

fn expr_tail_tuple(expr: &Expr) -> Option<&syn::ExprTuple> {
    match expr {
        Expr::Tuple(t) => Some(t),
        Expr::Block(b) => block_tail_tuple(&b.block),
        _ => None,
    }
}

fn is_optional_peer_cond(cond: &Expr) -> bool {
    match cond {
        Expr::Let(el) => expr_mentions_peer_ident(&el.expr),
        Expr::MethodCall(mc) if mc.method == "is_some" => expr_mentions_peer_ident(&mc.receiver),
        _ => false,
    }
}

fn expr_mentions_peer_ident(expr: &Expr) -> bool {
    struct Finder(bool);
    impl<'ast> Visit<'ast> for Finder {
        fn visit_ident(&mut self, i: &'ast syn::Ident) {
            let lower = i.to_string().to_ascii_lowercase();
            if lower == "peers" || lower == "peer" || lower.ends_with("_peers") {
                self.0 = true;
            }
        }
    }
    let mut f = Finder(false);
    f.visit_expr(expr);
    f.0
}

fn expr_is_sound_peer_guard(expr: &Expr, guarded_vars: &BTreeSet<String>) -> bool {
    match expr {
        Expr::Block(b) => b.block.stmts.last().is_some_and(|s| match s {
            Stmt::Expr(e, None) => expr_is_sound_peer_guard(e, guarded_vars),
            _ => false,
        }),
        Expr::If(eif) => {
            let then_ok = eif.then_branch.stmts.last().is_some_and(|s| match s {
                Stmt::Expr(e, None) => expr_is_sound_peer_guard(e, guarded_vars),
                _ => false,
            });
            if is_optional_peer_cond(&eif.cond) && then_ok {
                return true;
            }
            let else_ok = eif
                .else_branch
                .as_ref()
                .is_some_and(|(_, e)| expr_is_sound_peer_guard(e, guarded_vars));
            then_ok && else_ok
        }
        Expr::Match(ExprMatch { arms, .. }) => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| expr_is_sound_peer_guard(&arm.body, guarded_vars))
        }
        Expr::Path(ep) => ep
            .path
            .get_ident()
            .is_some_and(|id| guarded_vars.contains(&id.to_string())),
        _ => expr_has_peer_guard(expr),
    }
}

fn is_router_new(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Path(ep) = call.func.as_ref() else {
        return false;
    };
    let names: Vec<_> = ep
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    names.windows(2).any(|w| w == ["Router", "new"])
}

fn extract_routes_from_chain(
    file: &Path,
    const_strs: &BTreeMap<String, String>,
    chain: &[&ExprMethodCall],
    bindings: &ScopeBindings,
    routes: &mut Vec<RouteEntry>,
    split_findings: &mut Vec<SplitModifierFinding>,
) {
    let mut current: Option<RouteEntry> = None;
    for step in chain {
        let method = step.method.to_string();
        if is_route_registration(&method, step.args.len()) {
            if let Some(done) = current.take() {
                routes.push(done);
            }
            let path = route_path_label(&step.args[0], const_strs);
            let methods = route_methods(&method, &step.args[1], &bindings.var_verbs);
            let is_mutating = methods
                .iter()
                .any(|m| matches!(*m, "POST" | "PUT" | "PATCH" | "DELETE" | "ANY" | "UNKNOWN"));
            let has_peer_guard = expr_is_sound_peer_guard(&step.args[1], &bindings.guarded_vars);
            current = Some(RouteEntry {
                file: file.into(),
                line: step.method.span().start().line,
                path,
                methods,
                is_mutating,
                auth_mode: None,
                has_peer_guard,
                permission: None,
            });
            continue;
        }
        if matches!(method.as_str(), "nest" | "merge" | "into_router") {
            if let Some(done) = current.take() {
                routes.push(done);
            }
            continue;
        }
        if let Some(entry) = current.as_mut() {
            apply_modifier(entry, &method, step);
        } else {
            check_orphaned_modifier(file, &method, step, split_findings);
        }
    }
    if let Some(done) = current {
        routes.push(done);
    }
}

fn check_orphaned_modifier(
    file: &Path,
    method: &str,
    step: &ExprMethodCall,
    split_findings: &mut Vec<SplitModifierFinding>,
) {
    if method == "might_be_authenticated" {
        split_findings.push(SplitModifierFinding {
            file: file.into(),
            line: step.method.span().start().line,
            rule: "ARCH013",
            detail: "split-statement `.might_be_authenticated()` outside a route chain can downgrade a prior `.authenticated()` route; attach auth modifiers directly to the route registration chain.",
        });
    } else if matches!(method, "with_permission_on" | "with_permission_on_param")
        && step.args.first().and_then(permission_variant) == Some("Read")
    {
        split_findings.push(SplitModifierFinding {
            file: file.into(),
            line: step.method.span().start().line,
            rule: "ARCH014",
            detail: "split-statement `Permission::Read` guard outside a route chain; attach permission modifiers directly to the route registration chain.",
        });
    }
}

fn is_route_registration(method: &str, arg_count: usize) -> bool {
    arg_count == 2
        && matches!(
            method,
            "get" | "post" | "put" | "patch" | "delete" | "route"
        )
}

fn apply_modifier(entry: &mut RouteEntry, method: &str, step: &ExprMethodCall) {
    match method {
        "authenticated" => entry.auth_mode = Some(AuthMode::Required),
        "might_be_authenticated" => entry.auth_mode = Some(AuthMode::Optional),
        "require_peer_san" => entry.has_peer_guard = true,
        "with_permission_on" | "with_permission_on_param" => {
            if let Some(perm) = step.args.first().and_then(permission_variant) {
                entry.permission = Some(perm);
            }
        }
        _ => {}
    }
}

fn route_path_label(expr: &Expr, const_strs: &BTreeMap<String, String>) -> String {
    match expr {
        Expr::Reference(er) => route_path_label(&er.expr, const_strs),
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(s) => s.value(),
            _ => "<non-str-path>".into(),
        },
        Expr::Path(ep) => {
            if let Some(ident) = ep.path.get_ident() {
                if let Some(resolved) = const_strs.get(&ident.to_string()) {
                    return resolved.clone();
                }
            }
            ep.path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::")
        }
        Expr::Macro(ExprMacro { mac, .. }) => {
            let name = mac
                .path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            if name == "format" {
                resolve_format_macro(mac, const_strs)
            } else if name == "concat" {
                resolve_concat_macro(mac, const_strs)
            } else {
                "<dynamic-path>".into()
            }
        }
        _ => "<dynamic-path>".into(),
    }
}

fn resolve_concat_macro(mac: &syn::Macro, const_strs: &BTreeMap<String, String>) -> String {
    let Ok(args) = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) else {
        return "<dynamic-path>".into();
    };
    args.iter()
        .map(|arg| route_path_label(arg, const_strs))
        .collect::<String>()
}

fn resolve_format_macro(mac: &syn::Macro, const_strs: &BTreeMap<String, String>) -> String {
    let Ok(args) = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) else {
        return "<dynamic-path>".into();
    };
    let mut iter = args.iter();
    let Some(first) = iter.next() else {
        return "<dynamic-path>".into();
    };
    let mut template = route_path_label(first, const_strs);
    let mut positional = Vec::new();
    let mut named = BTreeMap::new();
    for arg in iter {
        if let Expr::Assign(assign) = arg {
            if let Expr::Path(lhs) = assign.left.as_ref() {
                if let Some(id) = lhs.path.get_ident() {
                    named.insert(id.to_string(), route_path_label(&assign.right, const_strs));
                    continue;
                }
            }
        }
        positional.push(route_path_label(arg, const_strs));
    }
    for (k, v) in named {
        template = template.replace(&format!("{{{k}}}"), &v);
    }
    for (k, v) in const_strs {
        template = template.replace(&format!("{{{k}}}"), v);
    }
    for val in positional {
        if let Some(pos) = template.find("{}") {
            template.replace_range(pos..pos + 2, &val);
        }
    }
    template
}

fn permission_variant(expr: &Expr) -> Option<&'static str> {
    let Expr::Path(ep) = expr else {
        return None;
    };
    let mut segs = ep.path.segments.iter().rev();
    let variant = segs.next()?.ident.to_string();
    if segs.next()?.ident != "Permission" {
        return None;
    }
    match variant.as_str() {
        "Read" => Some("Read"),
        "Write" => Some("Write"),
        "Admin" => Some("Admin"),
        "Owner" => Some("Owner"),
        _ => None,
    }
}

fn route_methods(
    method: &str,
    handler_expr: &Expr,
    var_verbs: &BTreeMap<String, BTreeSet<&'static str>>,
) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    match method {
        "get" => {
            out.insert("GET");
            return out;
        }
        "post" => {
            out.insert("POST");
            return out;
        }
        "put" => {
            out.insert("PUT");
            return out;
        }
        "patch" => {
            out.insert("PATCH");
            return out;
        }
        "delete" => {
            out.insert("DELETE");
            return out;
        }
        _ => {}
    }
    out = collect_expr_verbs(handler_expr, var_verbs);
    if out.is_empty() {
        out.insert("UNKNOWN");
    }
    out
}

fn collect_expr_verbs(
    expr: &Expr,
    var_verbs: &BTreeMap<String, BTreeSet<&'static str>>,
) -> BTreeSet<&'static str> {
    struct VerbFinder<'a> {
        var_verbs: &'a BTreeMap<String, BTreeSet<&'static str>>,
        verbs: BTreeSet<&'static str>,
    }
    impl<'ast> Visit<'ast> for VerbFinder<'_> {
        fn visit_expr_path(&mut self, ep: &'ast syn::ExprPath) {
            if let Some(id) = ep.path.get_ident() {
                if let Some(known) = self.var_verbs.get(&id.to_string()) {
                    self.verbs.extend(known.iter().copied());
                }
            }
            visit::visit_expr_path(self, ep);
        }
        fn visit_expr_call(&mut self, call: &'ast ExprCall) {
            if let Expr::Path(ep) = call.func.as_ref() {
                if let Some(v) = ep
                    .path
                    .segments
                    .last()
                    .and_then(|s| verb_name(&s.ident.to_string()))
                {
                    self.verbs.insert(v);
                }
            }
            visit::visit_expr_call(self, call);
        }
        fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
            if let Some(v) = verb_name(&call.method.to_string()) {
                self.verbs.insert(v);
            }
            visit::visit_expr_method_call(self, call);
        }
    }
    let mut finder = VerbFinder {
        var_verbs,
        verbs: BTreeSet::new(),
    };
    finder.visit_expr(expr);
    finder.verbs
}

fn verb_name(ident: &str) -> Option<&'static str> {
    match ident {
        "get" => Some("GET"),
        "post" => Some("POST"),
        "put" => Some("PUT"),
        "patch" => Some("PATCH"),
        "delete" => Some("DELETE"),
        "head" => Some("HEAD"),
        "options" => Some("OPTIONS"),
        "any" => Some("ANY"),
        _ => None,
    }
}

fn expr_has_peer_guard(expr: &Expr) -> bool {
    struct Finder(bool);
    impl<'ast> Visit<'ast> for Finder {
        fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
            if path.path.segments.iter().any(|seg| {
                matches!(
                    seg.ident.to_string().as_str(),
                    "PeerSanGuard" | "peer_guard" | "authenticate_runtime_origin"
                )
            }) {
                self.0 = true;
            }
            visit::visit_expr_path(self, path);
        }
        fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
            if call.method == "require_peer_san" {
                self.0 = true;
            }
            visit::visit_expr_method_call(self, call);
        }
    }
    let mut f = Finder(false);
    f.visit_expr(expr);
    f.0
}
