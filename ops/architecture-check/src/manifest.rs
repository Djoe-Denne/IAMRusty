use crate::{read, CheckResult, Findings};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use toml::{Table, Value};

pub fn parse(path: &Path) -> CheckResult<Table> {
    read(path)?
        .parse::<Table>()
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[derive(Debug)]
struct Dependency {
    alias: String,
    package: String,
    kind: &'static str,
    target: Option<String>,
}

pub struct Crate {
    pub directory: PathBuf,
    pub layer: &'static str,
    pub package: String,
    pub lib: String,
    pub entry: PathBuf,
    dependencies: Vec<Dependency>,
}

impl Crate {
    pub fn read(directory: PathBuf, layer: &'static str, workspace: &Table) -> CheckResult<Self> {
        let path = directory.join("Cargo.toml");
        let manifest = parse(&path)?;
        let package = manifest
            .get("package")
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}: missing package.name", path.display()))?;
        let lib = manifest.get("lib");
        let lib_name = lib
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(package);
        let entry = lib
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("src/lib.rs");
        Ok(Self {
            entry: directory.join(entry),
            directory,
            layer,
            package: package.into(),
            lib: lib_name.replace('-', "_"),
            dependencies: dependencies(&manifest, workspace)?,
        })
    }

    pub fn externs(&self, crates: &[Self]) -> BTreeMap<String, String> {
        self.dependencies
            .iter()
            .filter(|dep| dep.kind == "dependencies")
            .map(|dep| {
                let lib = crates
                    .iter()
                    .find(|krate| krate.package == dep.package)
                    .map_or_else(|| dep.package.replace('-', "_"), |krate| krate.lib.clone());
                (dep.alias.replace('-', "_"), lib)
            })
            .collect()
    }
}

fn dependencies(manifest: &Table, workspace: &Table) -> CheckResult<Vec<Dependency>> {
    let inherited = workspace
        .get("workspace")
        .and_then(|value| value.get("dependencies"));
    let mut scopes = vec![(None, manifest)];
    if let Some(targets) = manifest.get("target").and_then(Value::as_table) {
        scopes.extend(
            targets
                .iter()
                .filter_map(|(name, value)| Some((Some(name.clone()), value.as_table()?))),
        );
    }
    let mut dependencies = Vec::new();
    for (target, scope) in scopes {
        for kind in ["dependencies", "build-dependencies"] {
            let Some(entries) = scope.get(kind).and_then(Value::as_table) else {
                continue;
            };
            for (alias, spec) in entries {
                let spec = if spec.get("workspace").and_then(Value::as_bool) == Some(true) {
                    inherited
                        .and_then(|value| value.get(alias))
                        .ok_or_else(|| format!("missing workspace dependency `{alias}`"))?
                } else {
                    spec
                };
                let package = spec.get("package").and_then(Value::as_str).unwrap_or(alias);
                dependencies.push(Dependency {
                    alias: alias.clone(),
                    package: package.into(),
                    kind,
                    target: target.clone(),
                });
            }
        }
    }
    Ok(dependencies)
}

pub fn check(root: &Path, crates: &[Crate]) -> Findings {
    let by_name: BTreeMap<_, _> = crates
        .iter()
        .map(|krate| (krate.package.as_str(), krate))
        .collect();
    let mut findings = Vec::new();
    for krate in crates {
        for dep in &krate.dependencies {
            let fix = if krate.layer == "domain"
                && ["axum", "sea-orm", "reqwest"].contains(&dep.package.as_str())
            {
                Some("Keep transport and persistence dependencies in adapters, behind a domain port (ADR 0101).")
            } else if let Some(other) = by_name.get(dep.package.as_str()) {
                if krate.directory.parent() != other.directory.parent() {
                    Some("Use a published contract and a service-owned port; compose the adapter at the service boundary (ADR 0104).")
                } else if krate.layer == "domain"
                    || krate.layer == "application"
                        && !["domain", "configuration"].contains(&other.layer)
                {
                    Some("Point dependencies inward; put adapter wiring in `setup` (ADRs 0100 and 0101).")
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(fix) = fix {
                let path = krate
                    .directory
                    .strip_prefix(root)
                    .unwrap_or(&krate.directory)
                    .join("Cargo.toml");
                let target = dep
                    .target
                    .as_ref()
                    .map_or_else(String::new, |target| format!(" for {target}"));
                findings.push(format!(
                    "{}: ARCH001: `{}` declares `{}` as `{}` in {}{target}. {fix}",
                    path.display(),
                    krate.package,
                    dep.package,
                    dep.alias,
                    dep.kind
                ));
            }
        }
    }
    findings
}
