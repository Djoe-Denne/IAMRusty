use crate::{entries, relative, rust_file, CheckResult, Findings};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use syn::{punctuated::Punctuated, Expr, ImplItem, Item, Stmt, Token};

fn migration_id(name: &str) -> Option<(&str, &str)> {
    let (date, rest) = name.strip_prefix('m')?.split_once('_')?;
    let (sequence, title) = rest.split_once('_')?;
    if date.len() == 8
        && sequence.len() == 6
        && !title.is_empty()
        && date
            .bytes()
            .chain(sequence.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        Some((date, sequence))
    } else {
        None
    }
}

fn migrations(items: &[Item]) -> Option<Vec<String>> {
    let function = items.iter().find_map(|item| {
        let Item::Impl(item) = item else { return None };
        let (_, trait_path, _) = item.trait_.as_ref()?;
        if trait_path.segments.last()?.ident != "MigratorTrait" {
            return None;
        }
        item.items.iter().find_map(|item| match item {
            ImplItem::Fn(function) if function.sig.ident == "migrations" => Some(function),
            _ => None,
        })
    })?;
    let Stmt::Expr(Expr::Macro(list), None) = function.block.stmts.last()? else {
        return None;
    };
    if !list.mac.path.is_ident("vec") {
        return None;
    }
    let args = list
        .mac
        .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
        .ok()?;
    args.into_iter()
        .map(|arg| {
            let Expr::Call(call) = arg else { return None };
            let Expr::Path(constructor) = call.func.as_ref() else {
                return None;
            };
            let mut path = constructor.path.segments.iter().rev();
            if path.next()?.ident != "new" || path.next()?.ident != "Box" || call.args.len() != 1 {
                return None;
            }
            let Expr::Path(ty) = call.args.first()? else {
                return None;
            };
            let mut path = ty.path.segments.iter().rev();
            if path.next()?.ident != "Migration" {
                return None;
            }
            Some(path.next()?.ident.to_string())
        })
        .collect()
}

pub fn check(root: &Path, entry: &Path, findings: &mut Findings) -> CheckResult<()> {
    let directory = entry
        .parent()
        .ok_or_else(|| format!("{} has no parent", entry.display()))?;
    let mut files = BTreeSet::new();
    for file in entries(directory)? {
        let path = file.path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
                if migration_id(name).is_some() {
                    files.insert(name.to_owned());
                }
            }
        }
    }
    let parsed = rust_file(entry)?;
    let modules: Vec<_> = parsed
        .items
        .iter()
        .filter_map(|item| {
            let Item::Mod(module) = item else { return None };
            let name = module.ident.to_string();
            migration_id(&name).is_some().then_some(name)
        })
        .collect();
    let location = relative(root, entry).display();
    let Some(registered) = migrations(&parsed.items) else {
        findings.push(format!("{location}: ARCH008: expected `MigratorTrait::migrations` to return an explicit `vec![Box::new(module::Migration), …]`."));
        return Ok(());
    };
    let mut ids = BTreeMap::new();
    for file in &files {
        let id = migration_id(file).expect("only numbered migration files are collected");
        if let Some(previous) = ids.insert(id, file) {
            findings.push(format!(
                "{location}: ARCH008: `{previous}` and `{file}` use the same migration identifier."
            ));
        }
        let declared = modules.iter().filter(|module| *module == file).count();
        let count = registered
            .iter()
            .filter(|migration| *migration == file)
            .count();
        if declared != 1 || count != 1 {
            findings.push(format!("{location}: ARCH008: `{file}.rs` must be declared and registered once (found {declared} declaration(s), {count} registration(s))."));
        }
    }
    for name in modules
        .iter()
        .chain(&registered)
        .filter(|name| !files.contains(*name))
    {
        findings.push(format!("{location}: ARCH008: `{name}` has no convention-named migration file in this directory."));
    }
    if !registered.is_sorted() {
        findings.push(format!(
            "{location}: ARCH008: register migrations in ascending identifier order."
        ));
    }
    Ok(())
}
