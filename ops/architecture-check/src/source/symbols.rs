use std::collections::{BTreeMap, BTreeSet};
use syn::UseTree;

pub type Name = Vec<String>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Binding {
    Item,
    Alias(Name),
}

#[derive(Default)]
struct Module {
    bindings: BTreeMap<String, BTreeSet<Binding>>,
    globs: Vec<Name>,
}

#[derive(Default)]
pub struct Index {
    modules: BTreeMap<Name, Module>,
    pub externs: BTreeMap<String, BTreeMap<String, String>>,
}

impl Index {
    pub fn bind(&mut self, scope: &[String], name: String, binding: Binding) {
        self.modules
            .entry(scope.to_vec())
            .or_default()
            .bindings
            .entry(name)
            .or_default()
            .insert(binding);
    }

    pub fn item(&mut self, scope: &[String], name: String) -> Name {
        self.bind(scope, name.clone(), Binding::Item);
        let mut path = scope.to_vec();
        path.push(name);
        path
    }

    pub fn import(&mut self, scope: &[String], tree: &UseTree, absolute: bool) {
        let mut prefix = if absolute {
            vec!["::".into()]
        } else {
            Vec::new()
        };
        self.import_tree(scope, tree, &mut prefix);
    }

    fn import_tree(&mut self, scope: &[String], tree: &UseTree, prefix: &mut Name) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.import_tree(scope, &path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) if name.ident == "self" => {
                if let Some(local) = prefix.last() {
                    self.bind(scope, local.clone(), Binding::Alias(prefix.clone()));
                }
            }
            UseTree::Name(name) => {
                let local = name.ident.to_string();
                let mut path = prefix.clone();
                path.push(local.clone());
                self.bind(scope, local, Binding::Alias(path));
            }
            UseTree::Rename(rename) => {
                let mut path = prefix.clone();
                if rename.ident != "self" {
                    path.push(rename.ident.to_string());
                }
                self.bind(scope, rename.rename.to_string(), Binding::Alias(path));
            }
            UseTree::Glob(_) => self
                .modules
                .entry(scope.to_vec())
                .or_default()
                .globs
                .push(prefix.clone()),
            UseTree::Group(group) => {
                for tree in &group.items {
                    self.import_tree(scope, tree, prefix);
                }
            }
        }
    }

    pub fn resolve(&self, scope: &[String], path: &[String]) -> Option<Name> {
        // Bound cyclic re-exports and glob chains without guessing at unresolved names.
        self.lookup(scope, path, &mut 128)
    }

    fn lookup(&self, scope: &[String], path: &[String], budget: &mut usize) -> Option<Name> {
        *budget = budget.checked_sub(1)?;
        let (segment, rest) = path.split_first()?;
        match segment.as_str() {
            "::" => {
                let (dependency, tail) = rest.split_first()?;
                self.external(scope, dependency, tail, budget)
            }
            "crate" => self.follow(&scope[..1], rest, budget),
            "self" => self.follow(scope, rest, budget),
            "super" => {
                let parents = path.iter().take_while(|part| *part == "super").count();
                let depth = scope.len().checked_sub(parents)?;
                (depth > 0).then(|| self.follow(&scope[..depth], &path[parents..], budget))?
            }
            _ if self
                .modules
                .get(scope)
                .is_some_and(|module| module.bindings.contains_key(segment)) =>
            {
                self.follow(scope, path, budget)
            }
            _ => self
                .external(scope, segment, rest, budget)
                .or_else(|| self.follow(scope, path, budget)),
        }
    }

    fn external(
        &self,
        scope: &[String],
        first: &str,
        rest: &[String],
        budget: &mut usize,
    ) -> Option<Name> {
        let library = self.externs.get(scope.first()?)?.get(first)?;
        self.follow(std::slice::from_ref(library), rest, budget)
    }

    fn follow(&self, prefix: &[String], path: &[String], budget: &mut usize) -> Option<Name> {
        *budget = budget.checked_sub(1)?;
        if prefix
            .first()
            .is_some_and(|name| name == "rustycog_framework" || name == "rustycog_command")
        {
            return Some(prefix.iter().chain(path).cloned().collect());
        }
        let Some((segment, rest)) = path.split_first() else {
            return Some(prefix.to_vec());
        };
        let module = self.modules.get(prefix)?;
        if let Some(bindings) = module.bindings.get(segment) {
            if bindings.len() != 1 {
                return None;
            }
            return match bindings.first()? {
                Binding::Item => {
                    let mut qualified = prefix.to_vec();
                    qualified.push(segment.clone());
                    self.follow(&qualified, rest, budget)
                }
                Binding::Alias(alias) => {
                    // `use dependency::{self, ...}` binds the extern's own name.
                    let target = if alias.first() == Some(segment) {
                        self.external(prefix, segment, &alias[1..], budget)?
                    } else {
                        self.lookup(prefix, alias, budget)?
                    };
                    self.follow(&target, rest, budget)
                }
            };
        }
        let mut matches = BTreeSet::new();
        for glob in &module.globs {
            if let Some(namespace) = self.lookup(prefix, glob, budget) {
                if let Some(resolved) = self.follow(&namespace, path, budget) {
                    matches.insert(resolved);
                }
            }
        }
        (matches.len() == 1 && *budget > 0)
            .then(|| matches.pop_first())
            .flatten()
    }
}
