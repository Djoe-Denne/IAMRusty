use crate::{manifest, relative, rust_file, CheckResult, Findings};
use std::path::Path;
use syn::{
    visit::{self, Visit},
    Expr, ImplItem, Item, Lit, Member, Pat, Stmt, Type,
};

struct Profile {
    descriptor: &'static str,
    producer: Option<(&'static str, &'static str)>,
    openfga: bool,
}

fn profile(service: &Path) -> Option<Profile> {
    let (descriptor, producer, openfga) = match service.file_name()?.to_str()? {
        "Hive" => (
            "HiveTestDescriptor",
            Some(("HiveSqsTestDescriptor", "HIVE")),
            true,
        ),
        "IAMRusty" => (
            "IAMRustyTestDescriptor",
            Some(("IamSqsTestDescriptor", "IAM")),
            false,
        ),
        "Manifesto" => (
            "ManifestoTestDescriptor",
            Some(("ManifestoSqsTestDescriptor", "MANIFESTO")),
            true,
        ),
        "Telegraph" => ("TelegraphTestDescriptor", None, true),
        _ => return None,
    };
    Some(Profile {
        descriptor,
        producer,
        openfga,
    })
}

fn descriptor<'a>(file: &'a syn::File, name: &str) -> Option<&'a syn::ItemImpl> {
    file.items.iter().find_map(|item| {
        let Item::Impl(item) = item else { return None };
        let (_, trait_path, _) = item.trait_.as_ref()?;
        let Type::Path(ty) = item.self_ty.as_ref() else {
            return None;
        };
        (trait_path.segments.last()?.ident == "ServiceTestDescriptor" && ty.path.is_ident(name))
            .then_some(item)
    })
}

fn literal_flag(item: &syn::ItemImpl, name: &str) -> Option<bool> {
    let function = item.items.iter().find_map(|item| match item {
        ImplItem::Fn(function) if function.sig.ident == name => Some(function),
        _ => None,
    })?;
    let Stmt::Expr(Expr::Lit(value), None) = function.block.stmts.last()? else {
        return None;
    };
    let Lit::Bool(value) = &value.lit else {
        return None;
    };
    Some(value.value)
}

fn flags(
    root: &Path,
    path: &Path,
    parsed: &syn::File,
    name: &str,
    expected: &[(&str, bool)],
    findings: &mut Findings,
) {
    let location = relative(root, path).display();
    let Some(item) = descriptor(parsed, name) else {
        findings.push(format!(
            "{location}: ARCH006: missing `{name}` fixture descriptor (ADRs 0200–0202)."
        ));
        return;
    };
    for (flag, value) in expected {
        if literal_flag(item, flag) != Some(*value) {
            findings.push(format!("{location}: ARCH006: `{name}::{flag}` must declare `{value}` for this test profile (ADRs 0200–0202)."));
        }
    }
}

#[derive(Default)]
struct QueueOverrides {
    env: Vec<(String, Option<String>)>,
    iam_browser: bool,
}

fn iam_browser_opt_in(call: &syn::ExprCall, helper: &syn::Path) -> bool {
    let mut names = helper.segments.iter().rev();
    if !names
        .next()
        .is_some_and(|part| part.ident == "setup_test_server_browser_tls_with_queue")
        || !names.next().is_some_and(|part| part.ident == "browser_tls")
    {
        return false;
    }

    let Some(Expr::Call(descriptor)) = call.args.first() else {
        return false;
    };
    if !matches!(
        (descriptor.func.as_ref(), descriptor.args.first()),
        (Expr::Path(constructor), Some(Expr::Path(descriptor)))
            if constructor.path.segments.last().is_some_and(|part| part.ident == "new")
                && descriptor.path.is_ident("IamSqsTestDescriptor")
    ) {
        return false;
    }

    let Some(Expr::Closure(configure)) = call.args.iter().nth(1) else {
        return false;
    };
    let Some(Pat::Ident(config)) = configure.inputs.first() else {
        return false;
    };
    let Expr::Block(body) = configure.body.as_ref() else {
        return false;
    };
    let [Stmt::Local(binding), Stmt::Expr(Expr::Assign(assign), _)] = body.block.stmts.as_slice()
    else {
        return false;
    };
    let Pat::TupleStruct(pattern) = &binding.pat else {
        return false;
    };
    let Some(Pat::Ident(sqs)) = pattern.elems.first() else {
        return false;
    };
    let Some(Expr::Reference(initializer)) = binding.init.as_ref().map(|init| init.expr.as_ref())
    else {
        return false;
    };
    let Expr::Field(queue) = initializer.expr.as_ref() else {
        return false;
    };
    let Expr::Field(enabled) = assign.left.as_ref() else {
        return false;
    };
    let field_of = |field: &syn::ExprField, member: &str, base: &syn::Ident| {
        matches!(&field.member, Member::Named(name) if name == member)
            && matches!(field.base.as_ref(), Expr::Path(path) if path.path.is_ident(base))
    };
    pattern
        .path
        .segments
        .last()
        .is_some_and(|part| part.ident == "Sqs")
        && initializer.mutability.is_some()
        && field_of(queue, "queue", &config.ident)
        && field_of(enabled, "enabled", &sqs.ident)
        && matches!(assign.right.as_ref(), Expr::Lit(value) if matches!(&value.lit, Lit::Bool(value) if value.value))
}

impl<'ast> Visit<'ast> for QueueOverrides {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let string = |expr: &Expr| match expr {
            Expr::Lit(expr) => match &expr.lit {
                Lit::Str(value) => Some(value.value()),
                _ => None,
            },
            _ => None,
        };
        if let Expr::Path(function) = call.func.as_ref() {
            let mut names = function.path.segments.iter().rev();
            if names.next().is_some_and(|p| p.ident == "set_var")
                && names.next().is_some_and(|p| p.ident == "env")
            {
                if let Some(key) = call
                    .args
                    .first()
                    .and_then(string)
                    .filter(|key| key.ends_with("_QUEUE__ENABLED"))
                {
                    self.env
                        .push((key, call.args.iter().nth(1).and_then(string)));
                }
            }
            self.iam_browser |= iam_browser_opt_in(call, &function.path);
        }
        visit::visit_expr_call(self, call);
    }
}

fn sqs_fixture(
    root: &Path,
    path: &Path,
    name: &str,
    prefix: &str,
    findings: &mut Findings,
) -> CheckResult<()> {
    let file = rust_file(path)?;
    flags(
        root,
        path,
        &file,
        name,
        &[("has_db", true), ("has_sqs", true)],
        findings,
    );
    let mut overrides = QueueOverrides::default();
    overrides.visit_file(&file);
    let key = format!("{prefix}_QUEUE__ENABLED");
    let (valid, requirement) = if prefix == "IAM" {
        (
            overrides.env.is_empty() && overrides.iam_browser,
            "enable SQS on the typed config passed to `browser_tls::setup_test_server_browser_tls_with_queue` without a process environment override".to_owned(),
        )
    } else {
        (
            overrides.env.as_slice() == [(key.clone(), Some("true".into()))],
            format!("opt in with `{key}=true`"),
        )
    };
    if !valid {
        findings.push(format!(
            "{}: ARCH006: the dedicated SQS fixture must {requirement} (ADR 0202).",
            relative(root, path).display()
        ));
    }
    Ok(())
}

pub fn check(root: &Path, service: &Path, findings: &mut Findings) -> CheckResult<()> {
    let Some(profile) = profile(service) else {
        return Ok(());
    };
    let config_file = service.join("config/test.toml");
    let config = manifest::parse(&config_file)?;
    let queue = profile.producer.is_none();
    let queue_enabled = config
        .get("queue")
        .and_then(|queue| queue.get("enabled"))
        .and_then(toml::Value::as_bool);
    if queue_enabled != Some(queue) {
        findings.push(format!(
            "{}: ARCH006: `[queue].enabled` must be `{queue}` for this HTTP integration profile; use the dedicated SQS fixture for producer routing (ADR 0202).",
            relative(root, &config_file).display()
        ));
    }
    let fga_ttl = config
        .get("openfga")
        .and_then(|fga| fga.get("cache_ttl_seconds"))
        .and_then(toml::Value::as_integer);
    if profile.openfga && fga_ttl != Some(0) {
        findings.push(format!(
            "{}: ARCH006: set `[openfga].cache_ttl_seconds = 0` so shared authorization fixtures observe grants and revocations (ADR 0201).",
            relative(root, &config_file).display()
        ));
    }
    let common = service.join("tests/common.rs");
    let parsed = rust_file(&common)?;
    flags(
        root,
        &common,
        &parsed,
        profile.descriptor,
        &[
            ("has_db", true),
            ("has_sqs", queue),
            ("has_openfga", profile.openfga),
        ],
        findings,
    );
    if let Some((name, prefix)) = profile.producer {
        let mut overrides = QueueOverrides::default();
        overrides.visit_file(&parsed);
        if overrides.env.iter().any(|(key, value)| {
            key == &format!("{prefix}_QUEUE__ENABLED") && value.as_deref() == Some("true")
        }) {
            findings.push(format!(
                "{}: ARCH006: keep `{prefix}_QUEUE__ENABLED=true` in the dedicated SQS fixture, outside the shared HTTP harness (ADR 0202).",
                relative(root, &common).display()
            ));
        }
        sqs_fixture(
            root,
            &service.join("tests/sqs_event_routing_tests.rs"),
            name,
            prefix,
            findings,
        )?;
    }
    Ok(())
}
