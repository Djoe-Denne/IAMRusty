use super::production;
use crate::{read, relative, CheckResult, Findings};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{
    visit::{self, Visit},
    Expr, ExprMethodCall, ItemFn, ItemMod, Lit,
};

type Model = BTreeMap<String, BTreeSet<String>>;

struct Guard {
    file: PathBuf,
    line: usize,
    resource: String,
    relation: Option<&'static str>,
    parameter: Option<String>,
    route: Option<String>,
}

#[derive(Default)]
pub struct Guards(Vec<Guard>);

fn string(expr: &Expr) -> Option<String> {
    let Expr::Lit(expr) = expr else { return None };
    let Lit::Str(value) = &expr.lit else {
        return None;
    };
    Some(value.value())
}

fn route(call: &ExprMethodCall) -> Option<String> {
    let mut receiver = call.receiver.as_ref();
    while let Expr::MethodCall(call) = receiver {
        let name = call.method.to_string();
        if [
            "get", "post", "put", "patch", "delete", "head", "options", "route",
        ]
        .contains(&name.as_str())
        {
            return call.args.first().and_then(string);
        }
        if ["nest", "merge", "into_router"].contains(&name.as_str()) {
            break;
        }
        receiver = call.receiver.as_ref();
    }
    None
}

fn relation(expr: &Expr) -> Option<&'static str> {
    let Expr::Path(expr) = expr else { return None };
    let mut segments = expr.path.segments.iter().rev();
    let variant = segments.next()?.ident.to_string();
    if segments.next()?.ident != "Permission" {
        return None;
    }
    match variant.as_str() {
        "Read" => Some("read"),
        "Write" => Some("write"),
        "Admin" => Some("administer"),
        "Owner" => Some("own"),
        _ => None,
    }
}

struct Visitor<'a> {
    file: &'a Path,
    guards: &'a mut Vec<Guard>,
}

impl<'ast> Visit<'ast> for Visitor<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if production(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        if production(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let named = call.method == "with_permission_on_param";
        if named || call.method == "with_permission_on" {
            if let Some(resource) = call.args.iter().nth(1).and_then(string) {
                self.guards.push(Guard {
                    file: self.file.into(),
                    line: call.method.span().start().line,
                    resource,
                    relation: call.args.first().and_then(relation),
                    parameter: call.args.iter().nth(2).and_then(string),
                    route: named.then(|| route(call)).flatten(),
                });
            }
        }
        visit::visit_expr_method_call(self, call);
    }
}

fn model(path: &Path) -> CheckResult<Model> {
    let mut types = Model::new();
    let mut current = None;
    for line in read(path)?.lines() {
        let line = line.trim();
        if let Some(object) = line
            .strip_prefix("type ")
            .and_then(|value| value.split_whitespace().next())
        {
            current = Some(object.to_owned());
            types.entry(object.to_owned()).or_default();
        }
        if let Some((name, _)) = line
            .strip_prefix("define ")
            .and_then(|value| value.split_once(':'))
        {
            if let Some(relations) = current.as_ref().and_then(|ty| types.get_mut(ty)) {
                relations.insert(name.trim().to_owned());
            }
        }
    }
    Ok(types)
}

impl Guards {
    pub fn file(&mut self, file: &Path, parsed: &syn::File) {
        Visitor {
            file,
            guards: &mut self.0,
        }
        .visit_file(parsed);
    }

    pub fn check(&self, root: &Path, findings: &mut Findings) -> CheckResult<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let model = model(&root.join("ops/openfga/model.fga"))?;
        for guard in &self.0 {
            let location = relative(root, &guard.file).display();
            if let Some(relations) = model.get(&guard.resource) {
                if let Some(relation) = guard
                    .relation
                    .filter(|relation| !relations.contains(*relation))
                {
                    findings.push(format!("{location}:{}: ARCH007: OpenFGA type `{}` has no `{relation}` relation in `ops/openfga/model.fga`.", guard.line, guard.resource));
                }
            } else {
                findings.push(format!("{location}:{}: ARCH007: OpenFGA type `{}` is not defined in `ops/openfga/model.fga`.", guard.line, guard.resource));
            }
            if let (Some(route), Some(parameter)) = (&guard.route, &guard.parameter) {
                let expected = format!("{{{parameter}}}");
                let catch_all = format!("{{*{parameter}}}");
                if !route
                    .split('/')
                    .any(|part| part == expected || part == catch_all)
                {
                    findings.push(format!("{location}:{}: ARCH007: guard names `{parameter}` but `{route}` does not bind that route parameter.", guard.line));
                }
            }
        }
        Ok(())
    }
}
