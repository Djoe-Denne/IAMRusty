mod deployment;
mod infra_policy;
mod manifest;
mod migration;
mod security;
mod source;
mod test_profiles;

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[cfg(test)]
mod tests;

type CheckResult<T> = Result<T, String>;
type Findings = Vec<String>;

const LAYERS: &[&str] = &[
    "domain",
    "application",
    "configuration",
    "http",
    "infra",
    "migration",
    "setup",
];

fn read(path: &Path) -> CheckResult<String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn relative<'a>(root: &Path, file: &'a Path) -> &'a Path {
    file.strip_prefix(root).unwrap_or(file)
}

fn rust_file(file: &Path) -> CheckResult<syn::File> {
    syn::parse_file(&read(file)?)
        .map_err(|error| format!("{}:{}: {error}", file.display(), error.span().start().line))
}

fn entries(directory: &Path) -> CheckResult<impl Iterator<Item = fs::DirEntry>> {
    fs::read_dir(directory)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map(Vec::into_iter)
        .map_err(|error| format!("{}: {error}", directory.display()))
}

fn check(root: &Path) -> CheckResult<(usize, Findings)> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", root.display()))?;
    let workspace = manifest::parse(&root.join("Cargo.toml"))?;
    let mut crates = Vec::new();
    let mut findings = Vec::new();
    for service in entries(&root.join("services"))? {
        let directory = service.path();
        if !directory.join("domain/Cargo.toml").is_file()
            || !directory.join("application/Cargo.toml").is_file()
        {
            continue;
        }
        test_profiles::check(&root, &directory, &mut findings)?;
        for layer in LAYERS {
            let directory = directory.join(layer);
            if directory.join("Cargo.toml").is_file() {
                crates.push(manifest::Crate::read(directory, layer, &workspace)?);
            }
        }
    }
    if crates.is_empty() {
        return Err("no hexagonal service crates found; run from the oodhive checkout".into());
    }
    crates.sort_by(|left, right| left.directory.cmp(&right.directory));
    findings.extend(manifest::check(&root, &crates));
    deployment::check(&root, &mut findings)?;
    infra_policy::check(&root, &mut findings)?;
    security::check(&root, &mut findings)?;
    for krate in crates.iter().filter(|krate| krate.layer == "migration") {
        migration::check(&root, &krate.entry, &mut findings)?;
    }
    findings.extend(source::check(&root, &crates)?);
    findings.sort_unstable();
    findings.dedup();
    Ok((crates.len(), findings))
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let root = args
        .next()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    if args.next().is_some() {
        eprintln!("Usage: oodhive-architecture-check [checkout-root]");
        return ExitCode::from(2);
    }
    match check(&root) {
        Ok((count, findings)) if findings.is_empty() => {
            println!("Architecture check passed ({count} service crates).");
            ExitCode::SUCCESS
        }
        Ok((_, findings)) => {
            for finding in findings {
                eprintln!("{finding}");
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("Architecture check could not complete: {error}");
            ExitCode::from(2)
        }
    }
}
