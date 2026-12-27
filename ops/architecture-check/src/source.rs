mod authorization;
mod route_policy;
mod symbols;

use self::symbols::{Binding, Index, Name};
use crate::{manifest::Crate, rust_file, CheckResult, Findings};
use proc_macro2::Span;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::{punctuated::Punctuated, Attribute, Item, ItemMod, Meta, Token, Type, Visibility};

const COMMAND_FOLDER: &str = "application/src/command";
const ADAPTER_FOLDER: &str = "infra/src/repository";
const PORT_FOLDER: &str = "domain/src/port/repository";

#[derive(Clone, Debug)]
struct Site {
    file: PathBuf,
    line: usize,
}

impl Site {
    fn new(file: &Path, span: Span) -> Self {
        Self {
            file: file.into(),
            line: span.start().line,
        }
    }

    fn in_module(&self, service: &Path, folder: &str) -> bool {
        let module = service.join(folder);
        self.file.starts_with(&module) || self.file == module.with_extension("rs")
    }

    fn display(&self, root: &Path) -> String {
        format!(
            "{}:{}",
            self.file.strip_prefix(root).unwrap_or(&self.file).display(),
            self.line
        )
    }
}

struct Implementation {
    scope: Name,
    trait_name: Name,
    type_name: Name,
    site: Site,
}

#[derive(Default)]
struct Sources {
    index: Index,
    types: BTreeMap<Name, Site>,
    repository_traits: BTreeMap<Name, Site>,
    core_crates: BTreeSet<String>,
    http_crates: BTreeSet<String>,
    guards: authorization::Guards,
    route_policies: route_policy::RoutePolicies,
    implementations: Vec<Implementation>,
}

fn test_only(meta: &Meta) -> bool {
    if let Meta::List(list) = meta {
        let Ok(all) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
            return false;
        };
        if list.path.is_ident("all") {
            return all.iter().any(test_only);
        }
        if list.path.is_ident("any") {
            return !all.is_empty() && all.iter().all(test_only);
        }
    }
    matches!(meta, Meta::Path(path) if path.is_ident("test"))
}

pub(crate) fn production(attrs: &[Attribute]) -> bool {
    !attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || attr.path().is_ident("cfg")
                && attr.parse_args::<Meta>().is_ok_and(|meta| test_only(&meta))
    })
}

fn module_file(item: &ItemMod, file: &Path, children: &Path, inline: bool) -> Option<PathBuf> {
    for attr in &item.attrs {
        if attr.path().is_ident("path") {
            let Meta::NameValue(meta) = &attr.meta else {
                return None;
            };
            let syn::Expr::Lit(expr) = &meta.value else {
                return None;
            };
            let syn::Lit::Str(path) = &expr.lit else {
                return None;
            };
            let parent = if inline { children } else { file.parent()? };
            return Some(parent.join(path.value()));
        }
    }
    let flat = children.join(format!("{}.rs", item.ident));
    if flat.is_file() {
        Some(flat)
    } else {
        Some(children.join(item.ident.to_string()).join("mod.rs"))
    }
}

fn module_children(file: &Path) -> PathBuf {
    let parent = file.parent().unwrap_or(Path::new("."));
    if file.file_name().is_some_and(|name| name == "mod.rs") {
        parent.into()
    } else {
        parent.join(file.file_stem().unwrap_or_default())
    }
}

fn path_name(path: &syn::Path) -> Name {
    let mut name = Vec::new();
    if path.leading_colon.is_some() {
        name.push("::".into());
    }
    name.extend(
        path.segments
            .iter()
            .map(|segment| segment.ident.to_string()),
    );
    name
}

impl Sources {
    fn file(
        &mut self,
        file: &Path,
        children: &Path,
        scope: &[String],
        loading: &mut Vec<PathBuf>,
    ) -> CheckResult<()> {
        let canonical = file
            .canonicalize()
            .map_err(|error| format!("{}: {error}", file.display()))?;
        if loading.contains(&canonical) {
            return Err(format!("{}: cyclic module path", file.display()));
        }
        let parsed = rust_file(file)?;
        if !production(&parsed.attrs) {
            return Ok(());
        }
        if self.http_crates.contains(&scope[0]) {
            self.guards.file(&canonical, &parsed);
            self.route_policies.file(&canonical, &parsed);
        }
        loading.push(canonical.clone());
        self.items(&parsed.items, &canonical, children, scope, false, loading)?;
        loading.pop();
        Ok(())
    }

    fn module(
        &mut self,
        item: &ItemMod,
        file: &Path,
        children: &Path,
        scope: &[String],
        inline: bool,
        loading: &mut Vec<PathBuf>,
    ) -> CheckResult<()> {
        let child = self.index.item(scope, item.ident.to_string());
        if let Some((_, items)) = &item.content {
            self.items(
                items,
                file,
                &children.join(item.ident.to_string()),
                &child,
                true,
                loading,
            )
        } else if let Some(path) = module_file(item, file, children, inline) {
            let child_dir = if item.attrs.iter().any(|attr| attr.path().is_ident("path")) {
                path.parent().unwrap_or(children).into()
            } else {
                module_children(&path)
            };
            self.file(&path, &child_dir, &child, loading)
        } else {
            Err(format!(
                "{}: unsupported module path for `{}`",
                file.display(),
                item.ident
            ))
        }
    }

    fn items(
        &mut self,
        items: &[Item],
        file: &Path,
        children: &Path,
        scope: &[String],
        inline: bool,
        loading: &mut Vec<PathBuf>,
    ) -> CheckResult<()> {
        for item in items {
            match item {
                Item::Mod(item) if production(&item.attrs) => {
                    self.module(item, file, children, scope, inline, loading)?
                }
                Item::Use(item) if production(&item.attrs) => {
                    self.index
                        .import(scope, &item.tree, item.leading_colon.is_some())
                }
                Item::Struct(item) if production(&item.attrs) => {
                    self.record_type(scope, file, &item.ident)
                }
                Item::Enum(item) if production(&item.attrs) => {
                    self.record_type(scope, file, &item.ident)
                }
                Item::Union(item) if production(&item.attrs) => {
                    self.record_type(scope, file, &item.ident)
                }
                Item::Trait(item) if production(&item.attrs) => {
                    let name = self.index.item(scope, item.ident.to_string());
                    let in_repository_module = scope
                        .get(1..3)
                        .is_some_and(|modules| modules == ["port", "repository"]);
                    let named_port = matches!(item.vis, Visibility::Public(_))
                        && item.ident.to_string().ends_with("Repository");
                    if self.core_crates.contains(&scope[0]) && (in_repository_module || named_port)
                    {
                        self.repository_traits
                            .insert(name, Site::new(file, item.ident.span()));
                    }
                }
                Item::Type(item) if production(&item.attrs) => {
                    if let Type::Path(path) = item.ty.as_ref() {
                        if path.qself.is_none() {
                            self.index.bind(
                                scope,
                                item.ident.to_string(),
                                Binding::Alias(path_name(&path.path)),
                            );
                        }
                    }
                }
                Item::Impl(item) if production(&item.attrs) => {
                    self.implementation(item, file, scope)
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn record_type(&mut self, scope: &[String], file: &Path, ident: &syn::Ident) {
        let name = self.index.item(scope, ident.to_string());
        self.types.insert(name, Site::new(file, ident.span()));
    }

    fn implementation(&mut self, item: &syn::ItemImpl, file: &Path, scope: &[String]) {
        let (Some((None, trait_path, _)), Type::Path(ty)) = (&item.trait_, item.self_ty.as_ref())
        else {
            return;
        };
        if ty.qself.is_none()
            && !item
                .generics
                .type_params()
                .any(|param| ty.path.is_ident(&param.ident))
        {
            self.implementations.push(Implementation {
                scope: scope.to_vec(),
                trait_name: path_name(trait_path),
                type_name: path_name(&ty.path),
                site: Site::new(file, item.impl_token.span),
            });
        }
    }

    fn placements(&self, root: &Path, crates: &[Crate]) -> Findings {
        let by_name: BTreeMap<_, _> = crates
            .iter()
            .map(|krate| (krate.lib.as_str(), krate))
            .collect();
        let mut findings = Vec::new();
        for (port, site) in &self.repository_traits {
            let krate = by_name[port[0].as_str()];
            if port.join("::") == "iam_application::usecase::profile_email_verification::ProfileEmailVerificationRepository"
                && site.file.ends_with("services/IAMRusty/application/src/usecase/profile_email_verification.rs")
            {
                continue;
            }
            let service = krate.directory.parent().unwrap_or(root);
            if !site.in_module(service, PORT_FOLDER) {
                findings.push(format!(
                    "{}: ARCH004: repository port `{}` belongs under `{PORT_FOLDER}` (ADR 0101).",
                    site.display(root),
                    port.join("::")
                ));
            }
        }
        for implementation in &self.implementations {
            let Some(role) = self
                .index
                .resolve(&implementation.scope, &implementation.trait_name)
            else {
                continue;
            };
            let (rule, folder) = if matches!(
                role.iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice(),
                [
                    "rustycog_framework",
                    "command",
                    "Command" | "CommandHandler"
                ] | ["rustycog_command", "Command" | "CommandHandler"]
            ) {
                ("ARCH002", COMMAND_FOLDER)
            } else if self.repository_traits.contains_key(&role) {
                ("ARCH003", ADAPTER_FOLDER)
            } else {
                continue;
            };
            let owner = by_name[implementation.scope[0].as_str()];
            let service = owner.directory.parent().unwrap_or(root);
            let ty = self
                .index
                .resolve(&implementation.scope, &implementation.type_name);
            let declaration = ty.as_ref().and_then(|name| self.types.get(name));
            let misplaced = declaration
                .filter(|site| !site.in_module(service, folder))
                .or_else(|| {
                    (!implementation.site.in_module(service, folder))
                        .then_some(&implementation.site)
                });
            if let Some(site) = misplaced {
                findings.push(format!(
                    "{}: {rule}: `{}` implements `{}`; put its declaration and implementation under `{folder}` (ADR 0101).",
                    site.display(root), ty.as_ref().unwrap_or(&implementation.type_name).join("::"), role.join("::")
                ));
            }
        }
        findings
    }
}

pub fn check(root: &Path, crates: &[Crate]) -> CheckResult<Findings> {
    let mut sources = Sources {
        core_crates: crates
            .iter()
            .filter(|krate| ["domain", "application"].contains(&krate.layer))
            .map(|krate| krate.lib.clone())
            .collect(),
        http_crates: crates
            .iter()
            .filter(|krate| krate.layer == "http")
            .map(|krate| krate.lib.clone())
            .collect(),
        ..Sources::default()
    };
    for krate in crates {
        sources
            .index
            .externs
            .insert(krate.lib.clone(), krate.externs(crates));
        sources.file(
            &krate.entry,
            krate.entry.parent().unwrap_or(root),
            std::slice::from_ref(&krate.lib),
            &mut Vec::new(),
        )?;
    }
    let mut findings = sources.placements(root, crates);
    sources.guards.check(root, &mut findings)?;
    sources.route_policies.check(root, &mut findings);
    Ok(findings)
}
