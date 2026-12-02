use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proc_macro2::TokenStream;
use quote::quote;
use sha2::{Digest, Sha256};

use crate::RouterError;

#[doc = "An automatically declared component module under crate::_components."]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentFile {
    #[doc = "Rust module path relative to crate::_components."]
    pub namespace: Vec<String>,
    #[doc = "Absolute source path."]
    pub path: PathBuf,
}

pub(crate) fn components(dir: &Path, display: &str) -> Result<Vec<ComponentFile>, RouterError> {
    let folder = dir.join("_components");
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    let namespace = display
        .split('/')
        .skip(1)
        .map(identifier)
        .collect::<Result<Vec<_>, _>>()?;
    let mut found = Vec::new();
    collect_components(&folder, &namespace, &mut found)?;
    Ok(found)
}

fn identifier(name: &str) -> Result<String, RouterError> {
    let name = name
        .trim_matches(['[', ']', '(', ')'])
        .trim_start_matches('.')
        .replace('-', "_");
    if syn::parse_str::<syn::Ident>(&name).is_err() {
        return Err(RouterError::new(format!(
            "component namespace `{name}` is not a Rust identifier"
        )));
    }
    Ok(name)
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>, RouterError> {
    let metadata = std::fs::symlink_metadata(dir)
        .map_err(|error| RouterError::new(format!("cannot read {}: {error}", dir.display())))?;
    if metadata.file_type().is_symlink() {
        return Err(RouterError::new(format!(
            "{}: symlinks are not allowed in public/ or _components/",
            dir.display()
        )));
    }
    let mut entries = std::fs::read_dir(dir)
        .map_err(|e| RouterError::new(format!("cannot read {}: {e}", dir.display())))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| RouterError::new(format!("cannot read {}: {e}", dir.display())))?;
    entries.sort();
    Ok(entries)
}

fn collect_components(
    dir: &Path,
    namespace: &[String],
    found: &mut Vec<ComponentFile>,
) -> Result<(), RouterError> {
    for path in entries(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| RouterError::new(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(RouterError::new(format!(
                "{}: symlinks are not supported in _components",
                path.display()
            )));
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return Err(RouterError::new("component filenames must be UTF-8"));
        };
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            let mut nested = namespace.to_vec();
            nested.push(identifier(name)?);
            collect_components(&path, &nested, found)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let mut nested = namespace.to_vec();
            if name != "mod.rs" {
                nested.push(identifier(name.trim_end_matches(".rs"))?);
            }
            found.push(ComponentFile {
                namespace: nested,
                path,
            });
        }
    }
    Ok(())
}

#[derive(Default)]
struct Module {
    source: Option<PathBuf>,
    children: BTreeMap<String, Module>,
}

pub(crate) fn component_modules(files: &[ComponentFile]) -> Result<TokenStream, RouterError> {
    let mut root = Module::default();
    for file in files {
        let mut node = &mut root;
        for part in &file.namespace {
            node = node.children.entry(part.clone()).or_default();
        }
        if let Some(other) = node.source.replace(file.path.clone()) {
            return Err(RouterError::new(format!(
                "component module collision: {} and {}",
                other.display(),
                file.path.display()
            )));
        }
    }
    fn render(node: &Module) -> TokenStream {
        let source = node.source.as_ref().map(|p| {
            let path = p.to_string_lossy();
            quote! { #[path = #path] mod __cf_source; pub use __cf_source::*; }
        });
        let children = node.children.iter().map(|(name, child)| {
            let name = quote::format_ident!("{name}");
            let body = render(child);
            quote! { #[doc = "Automatically imported component module."] pub mod #name { #body } }
        });
        quote! { #source #(#children)* }
    }
    let body = render(&root);
    Ok(
        quote! { #[doc = "Modules discovered in app/**/_components, following the app folder hierarchy."] pub mod _components { #body } },
    )
}

pub(crate) fn assets(public: &Path) -> Result<TokenStream, RouterError> {
    let mut files = Vec::new();
    if public.is_dir() {
        collect_assets(public, public, &mut files)?;
    }
    Ok(quote! { &[#(#files),*] })
}

fn collect_assets(
    root: &Path,
    dir: &Path,
    found: &mut Vec<TokenStream>,
) -> Result<(), RouterError> {
    for path in entries(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| RouterError::new(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(RouterError::new(format!(
                "{}: symlinks are not allowed in public/",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| RouterError::new("public filenames must be UTF-8"))?;
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            collect_assets(root, &path, found)?;
        } else if meta.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|e| RouterError::new(e.to_string()))?;
            let url = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
            let bytes = std::fs::read(&path)
                .map_err(|e| RouterError::new(format!("cannot read {}: {e}", path.display())))?;
            let etag = format!("W/\"{:x}\"", Sha256::digest(&bytes));
            let source = path.to_string_lossy();
            found.push(quote! { ::coldforge::__private::StaticAsset { path: #url, bytes: include_bytes!(#source), etag: #etag } });
        }
    }
    Ok(())
}
