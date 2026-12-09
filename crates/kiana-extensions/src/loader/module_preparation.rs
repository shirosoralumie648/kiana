use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use kiana_ext_api::{ExtensionCapabilities, ExtensionCapability, check_capability};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

use super::super::resolver::{ModuleResolver, ResolutionKind, ResolverOptions};
use super::super::transpile::module_path;
use super::{ExtensionLoader, LoaderConfig, PreparedModule, version_query};

#[derive(Debug, Default)]
pub(super) struct ModuleReadPolicy {
    granted: Option<ExtensionCapabilities>,
    roots: HashMap<String, PathBuf>,
}

impl ModuleReadPolicy {
    pub(super) fn is_restricted(&self) -> bool {
        self.granted.is_some()
    }

    pub(super) fn restrict(&mut self, granted: ExtensionCapabilities) {
        self.granted = Some(granted);
    }

    pub(super) fn allow_entry(&mut self, name: &str) -> Result<(), String> {
        if self.granted.is_some() {
            let path = Path::new(module_path(name));
            let canonical = path.canonicalize().map_err(|_| {
                format!(
                    "Cannot find module '{}'\nRequire stack:\n- {}",
                    path.display(),
                    super::loader_require_stack_path()
                )
            })?;
            let root = path
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .filter(|parent| canonical.starts_with(parent))
                .ok_or_else(|| {
                    format!(
                        "Extension entry is outside its directory: {}",
                        path.display()
                    )
                })?;
            self.roots.insert(name.to_owned(), root);
        }
        Ok(())
    }

    pub(super) fn allow_dependency(&mut self, base: &str, name: &str) -> bool {
        let Some(granted) = &self.granted else {
            return true;
        };
        let path = Path::new(module_path(name));
        if !path.is_absolute() {
            return true;
        }
        let Ok(path) = path.canonicalize() else {
            return false;
        };
        let root = self.roots.get(base);
        if !root.is_some_and(|root| path.starts_with(root))
            && check_capability(granted, ExtensionCapability::FsRead(&path)).is_err()
        {
            return false;
        }
        if let Some(root) = root.cloned() {
            self.roots.entry(name.to_owned()).or_insert(root);
        }
        true
    }
}

pub(super) struct PreparedGraph {
    pub(super) entry: PreparedModule,
    pub(super) dependencies: HashMap<String, PreparedModule>,
}

pub(super) fn prepare_graph(
    config: LoaderConfig,
    entry: String,
    granted: Option<ExtensionCapabilities>,
) -> Result<PreparedGraph, String> {
    let mut access = ModuleReadPolicy::default();
    if let Some(granted) = granted {
        access.restrict(granted);
        access.allow_entry(&entry)?;
    }
    let loader = ExtensionLoader::new(config);
    let resolver = ModuleResolver::new(ResolverOptions {
        extension_dir: None,
        virtual_fs: config.virtual_fs,
    });
    let main = loader.prepare_entry(&entry)?;
    let mut visited = HashSet::from([module_path(&entry).to_string()]);
    let mut dependencies = HashMap::new();
    let mut pending = static_imports(&main);
    while let Some((base, specifier)) = pending.pop() {
        let Ok(name) = resolver.resolve_specifier(&base, &specifier, ResolutionKind::Import) else {
            // QuickJS's real link step supplies the regular error and import attributes.
            continue;
        };
        if !Path::new(&name).is_absolute() || !visited.insert(name.clone()) {
            continue;
        }
        let name = match (
            config.strict_nocache || access.is_restricted(),
            version_query(&entry),
        ) {
            (true, Some(query)) => format!("{name}?{query}"),
            _ => name,
        };
        if !access.allow_dependency(&base, &name) {
            continue;
        }
        if let Ok(module) = loader.prepare_entry(&name) {
            pending.extend(static_imports(&module));
            dependencies.insert(name, module);
        }
    }
    Ok(PreparedGraph {
        entry: main,
        dependencies,
    })
}

fn static_imports(module: &PreparedModule) -> Vec<(String, String)> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, module.source(), SourceType::mjs()).parse();
    parsed
        .module_record
        .requested_modules
        .keys()
        .map(|specifier| (module.name().to_owned(), specifier.to_string()))
        .collect()
}
