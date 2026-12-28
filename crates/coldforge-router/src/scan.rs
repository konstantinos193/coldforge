//! Walks `app/` and turns folders and files into routes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::RouterError;

/// One URL segment, from one folder name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// `rooms`: matches exactly.
    Static(String),
    /// `[id]`: matches one segment.
    Param(String),
    /// `[...slug]`: matches one or more segments.
    CatchAll(String),
    /// `[[...slug]]`: matches zero or more segments.
    OptionalCatchAll(String),
}

impl Segment {
    /// The parameter name, for dynamic segments.
    #[must_use]
    pub fn param(&self) -> Option<&str> {
        match self {
            Segment::Static(_) => None,
            Segment::Param(name) | Segment::CatchAll(name) | Segment::OptionalCatchAll(name) => {
                Some(name)
            }
        }
    }

    /// Whether this segment matches several URL segments.
    #[must_use]
    pub fn is_catch_all(&self) -> bool {
        matches!(self, Segment::CatchAll(_) | Segment::OptionalCatchAll(_))
    }

    /// The folder name this segment came from.
    #[must_use]
    pub fn folder(&self) -> String {
        match self {
            Segment::Static(name) => name.clone(),
            Segment::Param(name) => format!("[{name}]"),
            Segment::CatchAll(name) => format!("[...{name}]"),
            Segment::OptionalCatchAll(name) => format!("[[...{name}]]"),
        }
    }
}

/// A source file the generated code pulls in as a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// Absolute path, used in `#[path]`.
    pub path: PathBuf,
    /// Path for messages, like `app/rooms/[id]/page.rs`.
    pub display: String,
}

/// A page: `page.rs` and the layouts above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRoute {
    /// URL segments from the root.
    pub segments: Vec<Segment>,
    /// Layout modules from the outermost in, as indices into [`App::modules`].
    pub layouts: Vec<usize>,
    /// The page module, an index into [`App::modules`].
    pub module: usize,
    /// Name of its `Route` variant.
    pub variant: String,
    /// Rust type of each parameter field, in URL order.
    pub param_types: Vec<String>,
    /// Where each layout, then the page, falls back to when it fails.
    pub fallbacks: Vec<Fallbacks>,
    /// The nearest `loading.rs`, in its folder or above.
    pub loading: Option<Loading>,
    /// The nearest `guard.rs`, in its folder or above: an index into [`App::guards`].
    pub guard: Option<usize>,
}

/// A `guard.rs`: runs before anything in its folder and below answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guard {
    /// Its module, an index into [`App::modules`].
    pub module: usize,
    /// The guard above it, which runs first: an index into [`App::guards`].
    pub parent: Option<usize>,
    /// URL segments of its folder.
    pub segments: Vec<Segment>,
    /// The layouts strictly above its folder, outermost first. What it refuses renders inside
    /// them, and never inside its own folder's.
    pub layouts: Vec<usize>,
    /// Where each of those layouts, then the guard, falls back to when it fails.
    pub fallbacks: Vec<Fallbacks>,
}

/// A `loading.rs`: shown where the page goes while the page is still rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loading {
    /// Its module, an index into [`App::modules`].
    pub module: usize,
    /// How many of the page's layouts it renders inside: those of its folder and above. The
    /// rest render with the page.
    pub layouts: usize,
}

/// What a folder takes from the folders above it.
#[derive(Debug, Clone, Copy, Default)]
struct Above {
    /// The nearest boundaries.
    fallbacks: Fallbacks,
    /// The nearest `loading.rs`.
    loading: Option<Loading>,
    /// The nearest `guard.rs`.
    guard: Option<usize>,
}

/// Which file a [`Boundary`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryKind {
    /// `not_found.rs`: shown for a `404`, and for URLs that match no route.
    NotFound,
    /// `error.rs`: shown for any other `4xx` or `5xx`.
    Error,
}

/// A `not_found.rs` or `error.rs`: a page shown in place of one that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary {
    /// Which file it is.
    pub kind: BoundaryKind,
    /// URL segments of its folder.
    pub segments: Vec<Segment>,
    /// The layouts it renders inside (its folder's and above), outermost first.
    pub layouts: Vec<usize>,
    /// Where each of those layouts falls back to when it fails.
    pub layout_fallbacks: Vec<Fallbacks>,
    /// Its module, an index into [`App::modules`].
    pub module: usize,
    /// The nearest `guard.rs`: an index into [`App::guards`].
    pub guard: Option<usize>,
}

/// The nearest boundaries for one layout or page, as indices into [`App::boundaries`].
///
/// A page's are in its own folder or above. A layout's are strictly above its folder, since a
/// boundary renders inside the layout of its own folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fallbacks {
    /// The nearest `not_found.rs`.
    pub not_found: Option<usize>,
    /// The nearest `error.rs`.
    pub error: Option<usize>,
}

/// A plain handler: `route.rs` with `get`, `post` and friends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerRoute {
    /// URL segments from the root.
    pub segments: Vec<Segment>,
    /// The handler module, an index into [`App::modules`].
    pub module: usize,
    /// HTTP methods it defines, lower case, like `get`.
    pub methods: Vec<String>,
    /// Methods that only exist under a `#[cfg(...)]`, with the condition, like
    /// `("get", "feature = \"admin\"")`. The router mounts them under the same condition.
    pub conditions: Vec<(String, String)>,
    /// The nearest `guard.rs`: an index into [`App::guards`].
    pub guard: Option<usize>,
}

impl HandlerRoute {
    /// The `#[cfg]` condition `method` is compiled under, or `None` when it always is.
    #[must_use]
    pub fn condition(&self, method: &str) -> Option<&str> {
        self.conditions
            .iter()
            .find(|(name, _)| name == method)
            .map(|(_, condition)| condition.as_str())
    }
}

/// A server action: a function marked `#[action]` in `page.rs`, `layout.rs`, `route.rs` or
/// `actions.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRoute {
    /// The module it is in, an index into [`App::modules`].
    pub module: usize,
    /// The function name, as written (a raw identifier keeps its `r#`).
    pub name: String,
    /// The nearest `guard.rs` to the file it is in: an index into [`App::guards`].
    pub guard: Option<usize>,
}

/// Everything found in `app/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    /// Every layout, page, handler and actions file.
    pub modules: Vec<SourceFile>,
    /// Pages, in folder order.
    pub pages: Vec<PageRoute>,
    /// Handlers, in folder order.
    pub handlers: Vec<HandlerRoute>,
    /// Actions, in folder order, then in file order.
    pub actions: Vec<ActionRoute>,
    #[doc = "Metadata functions as (module index, async, extractor count)."]
    pub metadata: Vec<(usize, bool, usize)>,
    #[doc = "Root middleware module, if app/middleware.rs exists."]
    pub middleware: Option<usize>,
    #[doc = "Automatically imported files from _components folders."]
    pub components: Vec<crate::conventions::ComponentFile>,
    /// Every `not_found.rs` and `error.rs`, parents before children.
    pub boundaries: Vec<Boundary>,
    /// Every `loading.rs`: its folder's URL segments and its module, parents before children.
    pub loadings: Vec<(Vec<Segment>, usize)>,
    /// Every `guard.rs`, parents before children.
    pub guards: Vec<Guard>,
}

impl App {
    /// The stable route table: pages, handlers, action endpoints, the `not_found.rs` and
    /// `error.rs` boundaries, the `loading.rs` and the `guard.rs` files, each with its source file.
    ///
    /// A boundary's, loading file's or guard's row names its kind in the method column and covers its
    /// folder's URL and everything below it, written as `/rooms/*`.
    #[must_use]
    pub fn route_table(&self) -> String {
        let mut rows = Vec::new();
        for page in &self.pages {
            for path in Self::axum_paths(&page.segments) {
                rows.push((
                    path,
                    "GET, HEAD".to_owned(),
                    self.modules[page.module].display.as_str(),
                ));
            }
        }
        for handler in &self.handlers {
            let methods: Vec<String> = handler
                .methods
                .iter()
                .map(|method| match handler.condition(method) {
                    Some(condition) => {
                        format!("{} [cfg({condition})]", method.to_ascii_uppercase())
                    }
                    None => method.to_ascii_uppercase(),
                })
                .collect();
            for path in Self::axum_paths(&handler.segments) {
                rows.push((
                    path,
                    methods.join(", "),
                    self.modules[handler.module].display.as_str(),
                ));
            }
        }
        for action in &self.actions {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            let name = action.name.trim_start_matches("r#");
            for byte in b"coldforge-action:".iter().chain(name.as_bytes()) {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            rows.push((
                format!("/_cf/action/{hash:016x}"),
                "POST".to_owned(),
                self.modules[action.module].display.as_str(),
            ));
        }
        let below = |segments: &[Segment]| {
            let folder = Self::axum_paths(segments).pop().unwrap_or_default();
            format!("{}/*", folder.trim_end_matches('/'))
        };
        for boundary in &self.boundaries {
            let kind = match boundary.kind {
                BoundaryKind::NotFound => "not_found",
                BoundaryKind::Error => "error",
            };
            rows.push((
                below(&boundary.segments),
                kind.to_owned(),
                self.modules[boundary.module].display.as_str(),
            ));
        }
        for (segments, module) in &self.loadings {
            rows.push((
                below(segments),
                "loading".to_owned(),
                self.modules[*module].display.as_str(),
            ));
        }
        for guard in &self.guards {
            rows.push((
                below(&guard.segments),
                "guard".to_owned(),
                self.modules[guard.module].display.as_str(),
            ));
        }
        rows.sort();
        let mut table = String::from("METHOD  PATH  SOURCE\n");
        for (path, method, source) in rows {
            table.push_str(&format!("{method}  {path}  {source}\n"));
        }
        table
    }

    /// The Axum paths a page or handler is mounted on.
    #[must_use]
    pub fn axum_paths(segments: &[Segment]) -> Vec<String> {
        let mut path = String::new();
        for segment in segments {
            match segment {
                Segment::Static(name) => {
                    path.push('/');
                    path.push_str(name);
                }
                Segment::Param(name) => path.push_str(&format!("/{{{name}}}")),
                Segment::CatchAll(name) => path.push_str(&format!("/{{*{name}}}")),
                Segment::OptionalCatchAll(name) => {
                    let without = if path.is_empty() {
                        "/".to_owned()
                    } else {
                        path.clone()
                    };
                    return vec![without, format!("{path}/{{*{name}}}")];
                }
            }
        }
        if path.is_empty() {
            path.push('/');
        }
        vec![path]
    }
}

/// HTTP methods a `route.rs` can define, as function names.
pub(crate) const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

pub(crate) fn scan(app_dir: &Path) -> Result<App, RouterError> {
    if !app_dir.is_dir() {
        return Err(RouterError::new(format!(
            "no app/ folder at {}: create app/page.rs for the home page",
            app_dir.display()
        )));
    }
    let mut scanner = Scanner {
        app: App::default(),
    };
    scanner.walk(app_dir, "app", &[], &[], &[], Above::default())?;
    check_conflicts(&scanner.app)?;
    Ok(scanner.app)
}

struct Scanner {
    app: App,
}

impl Scanner {
    fn add_module(&mut self, path: PathBuf, display: String) -> usize {
        self.app.modules.push(SourceFile { path, display });
        self.app.modules.len() - 1
    }

    /// Record the `#[action]` functions of `module`. A file that does not parse has none here:
    /// rustc reports the syntax error.
    fn add_actions(&mut self, module: usize, file: Option<&syn::File>, guard: Option<usize>) {
        let Some(file) = file else {
            return;
        };
        for item in &file.items {
            if let syn::Item::Fn(function) = item
                && has_attribute(&function.attrs, "action")
            {
                self.app.actions.push(ActionRoute {
                    module,
                    name: function.sig.ident.to_string(),
                    guard,
                });
            }
        }
    }

    fn add_metadata(&mut self, module: usize, file: Option<&syn::File>) -> Result<(), RouterError> {
        let Some(file) = file else {
            return Ok(());
        };
        for item in &file.items {
            if let syn::Item::Fn(function) = item
                && function.sig.ident == "metadata"
            {
                if matches!(function.vis, syn::Visibility::Inherited)
                    || function
                        .sig
                        .inputs
                        .iter()
                        .any(|arg| matches!(arg, syn::FnArg::Receiver(_)))
                    || !function.sig.generics.params.is_empty()
                {
                    return Err(RouterError::new(format!(
                        "{}: metadata must be `pub fn metadata() -> Metadata` or its async equivalent",
                        self.app.modules[module].display
                    )));
                }
                self.app.metadata.push((
                    module,
                    function.sig.asyncness.is_some(),
                    function.sig.inputs.len(),
                ));
            }
        }
        Ok(())
    }

    fn walk(
        &mut self,
        dir: &Path,
        display: &str,
        segments: &[Segment],
        layouts: &[usize],
        layout_fallbacks: &[Fallbacks],
        above: Above,
    ) -> Result<(), RouterError> {
        let Above {
            fallbacks: inherited,
            loading,
            mut guard,
        } = above;
        let mut layouts = layouts.to_vec();
        let mut layout_fallbacks = layout_fallbacks.to_vec();
        self.app
            .components
            .extend(crate::conventions::components(dir, display)?);
        let middleware = dir.join("middleware.rs");
        if middleware.is_file() {
            if display != "app" {
                return Err(RouterError::new(format!(
                    "{display}/middleware.rs: middleware belongs at app/middleware.rs and runs before every request"
                )));
            }
            let (methods, _, _) =
                handler_methods_named(&middleware, "app/middleware.rs", &["middleware"])?;
            if methods.is_empty() {
                return Err(RouterError::new(
                    "app/middleware.rs must define pub async fn middleware(request: Request, next: Next) -> Response",
                ));
            }
            self.app.middleware = Some(self.add_module(middleware, "app/middleware.rs".to_owned()));
        }

        let guard_file = dir.join("guard.rs");
        if guard_file.is_file() {
            let shown = format!("{display}/guard.rs");
            require_attribute(&guard_file, &shown, "guard")?;
            let module = self.add_module(guard_file, shown);
            let mut fallbacks = layout_fallbacks.clone();
            fallbacks.push(inherited);
            self.app.guards.push(Guard {
                module,
                parent: guard,
                segments: segments.to_vec(),
                layouts: layouts.clone(),
                fallbacks,
            });
            guard = Some(self.app.guards.len() - 1);
        }

        let layout = dir.join("layout.rs");
        if layout.is_file() {
            let shown = format!("{display}/layout.rs");
            let source = require_attribute(&layout, &shown, "layout")?;
            let module = self.add_module(layout, shown);
            self.add_actions(module, source.as_ref(), guard);
            self.add_metadata(module, source.as_ref())?;
            layouts.push(module);
            layout_fallbacks.push(inherited);
        }

        let mut current = inherited;
        for (file, kind) in [
            ("not_found.rs", BoundaryKind::NotFound),
            ("error.rs", BoundaryKind::Error),
        ] {
            let path = dir.join(file);
            if !path.is_file() {
                continue;
            }
            let shown = format!("{display}/{file}");
            let source = require_attribute(&path, &shown, "page")?;
            let module = self.add_module(path, shown);
            self.add_actions(module, source.as_ref(), guard);
            self.add_metadata(module, source.as_ref())?;
            let index = self.app.boundaries.len();
            self.app.boundaries.push(Boundary {
                kind,
                segments: segments.to_vec(),
                layouts: layouts.clone(),
                layout_fallbacks: layout_fallbacks.clone(),
                module,
                guard,
            });
            match kind {
                BoundaryKind::NotFound => current.not_found = Some(index),
                BoundaryKind::Error => current.error = Some(index),
            }
        }

        let mut loading = loading;
        let loading_file = dir.join("loading.rs");
        if loading_file.is_file() {
            let shown = format!("{display}/loading.rs");
            require_attribute(&loading_file, &shown, "page")?;
            let module = self.add_module(loading_file, shown);
            self.app.loadings.push((segments.to_vec(), module));
            loading = Some(Loading {
                module,
                layouts: layouts.len(),
            });
        }

        let page = dir.join("page.rs");
        let route = dir.join("route.rs");
        if page.is_file() && route.is_file() {
            return Err(RouterError::new(format!(
                "{display} has both page.rs and route.rs: a URL is either a page or a handler. \
                 Move one of them into another folder"
            )));
        }
        if page.is_file() {
            let shown = format!("{display}/page.rs");
            let source = require_attribute(&page, &shown, "page")?;
            if let Some(guard) = guard
                && source.as_ref().is_some_and(is_static_page)
            {
                return Err(RouterError::new(format!(
                    "{shown} is `#[page(static)]`, but {} guards it: a static page is rendered \
                     once, before any visitor asks, and is the same for all of them. Make it a \
                     plain `#[page]`, or move it out of the guarded folder",
                    self.app.modules[self.app.guards[guard].module].display
                )));
            }
            let param_types = infer_param_types(source.as_ref(), segments);
            let variant = variant_name(segments);
            let module = self.add_module(page, shown);
            self.add_actions(module, source.as_ref(), guard);
            self.add_metadata(module, source.as_ref())?;
            let mut fallbacks = layout_fallbacks.clone();
            fallbacks.push(current);
            self.app.pages.push(PageRoute {
                segments: segments.to_vec(),
                layouts: layouts.clone(),
                module,
                variant,
                param_types,
                fallbacks,
                loading,
                guard,
            });
        }
        if route.is_file() {
            let shown = format!("{display}/route.rs");
            let (methods, conditions, source) = handler_methods(&route, &shown)?;
            let module = self.add_module(route, shown);
            self.add_actions(module, Some(&source), guard);
            self.app.handlers.push(HandlerRoute {
                segments: segments.to_vec(),
                module,
                methods,
                conditions,
                guard,
            });
        }

        let actions = dir.join("actions.rs");
        if actions.is_file() {
            let shown = format!("{display}/actions.rs");
            let source = require_attribute(&actions, &shown, "action")?;
            let module = self.add_module(actions, shown);
            self.add_actions(module, source.as_ref(), guard);
        }

        for (name, path) in subfolders(dir, display)? {
            if name.starts_with('_') || name.starts_with('.') {
                continue;
            }
            let child_display = format!("{display}/{name}");
            if let Some(last) = segments.last().filter(|s| s.is_catch_all()) {
                return Err(RouterError::new(format!(
                    "{child_display}: nothing can be nested under the catch-all folder {}",
                    last.folder()
                )));
            }
            let mut child_segments = segments.to_vec();
            if let Some(segment) = classify(&name, &child_display)? {
                let repeated = segment
                    .param()
                    .filter(|p| segments.iter().any(|s| s.param() == Some(p)));
                if let Some(param) = repeated {
                    return Err(RouterError::new(format!(
                        "{child_display}: the parameter `{param}` is already used by a parent folder"
                    )));
                }
                child_segments.push(segment);
            }
            self.walk(
                &path,
                &child_display,
                &child_segments,
                &layouts,
                &layout_fallbacks,
                Above {
                    fallbacks: current,
                    loading,
                    guard,
                },
            )?;
        }
        Ok(())
    }
}

/// Subfolders of `dir`, sorted by name so the generated code is stable.
fn subfolders(dir: &Path, display: &str) -> Result<Vec<(String, PathBuf)>, RouterError> {
    let entries = std::fs::read_dir(dir)
        .map_err(|error| RouterError::new(format!("cannot read {display}: {error}")))?;
    let mut folders = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| RouterError::new(format!("cannot read {display}: {error}")))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|name| {
            RouterError::new(format!(
                "{display}/{}: folder names must be UTF-8",
                name.to_string_lossy()
            ))
        })?;
        folders.push((name, path));
    }
    folders.sort();
    Ok(folders)
}

/// The segment a folder name stands for, or `None` for a `(group)`.
fn classify(name: &str, display: &str) -> Result<Option<Segment>, RouterError> {
    if let Some(group) = name.strip_prefix('(').and_then(|n| n.strip_suffix(')')) {
        if group.is_empty() {
            return Err(RouterError::new(format!(
                "{display}: a group folder needs a name"
            )));
        }
        return Ok(None);
    }
    // Longest prefix first: `[[...x]]` also starts with `[...` and `[`.
    let dynamic = if let Some(inner) = name
        .strip_prefix("[[...")
        .and_then(|n| n.strip_suffix("]]"))
    {
        Some(Segment::OptionalCatchAll(inner.to_owned()))
    } else if let Some(inner) = name.strip_prefix("[...").and_then(|n| n.strip_suffix(']')) {
        Some(Segment::CatchAll(inner.to_owned()))
    } else {
        name.strip_prefix('[')
            .and_then(|n| n.strip_suffix(']'))
            .map(|inner| Segment::Param(inner.to_owned()))
    };
    if let Some(segment) = dynamic {
        let param = segment.param().unwrap_or_default();
        if !valid_param(param) {
            return Err(RouterError::new(format!(
                "{display}: `{param}` is not a valid parameter name. Use a lowercase Rust \
                 identifier like `id` or `room_id`, since it becomes a field of `Route`"
            )));
        }
        return Ok(Some(segment));
    }
    let valid = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    if !valid || name.chars().all(|c| c == '.') {
        return Err(RouterError::new(format!(
            "{display}: `{name}` is not a valid URL segment. Use letters, digits, `-`, `.`, `_` \
             or `~`, or `[name]` for a parameter"
        )));
    }
    Ok(Some(Segment::Static(name.to_owned())))
}

fn valid_param(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name != "_"
        && !name.starts_with("__cf")
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && syn::parse_str::<syn::Ident>(name).is_ok()
}

/// Read `path` and check it has a function marked `#[kind]`, so a forgotten attribute is a clear
/// error here instead of "cannot find `__cf_segment`" from rustc.
///
/// Returns the parsed file, or `None` when it does not parse: rustc will report that better.
fn require_attribute(
    path: &Path,
    display: &str,
    kind: &str,
) -> Result<Option<syn::File>, RouterError> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| RouterError::new(format!("cannot read {display}: {error}")))?;
    let Ok(file) = syn::parse_file(&source) else {
        return Ok(None);
    };
    let found = file.items.iter().any(|item| match item {
        syn::Item::Fn(function) => has_attribute(&function.attrs, kind),
        _ => false,
    });
    if !found {
        let example = match kind {
            "action" => {
                "#[action]\n    async fn save(Form(input): Form<Input>) -> Redirect { ... }"
            }
            "layout" => {
                "#[layout]\n    async fn layout(children: Children) -> View { view! { ... } }"
            }
            "guard" => "#[guard]\n    async fn guard(session: Session) -> Result<()> { ... }",
            _ => "#[page]\n    async fn page() -> View { view! { ... } }",
        };
        return Err(RouterError::new(format!(
            "{display} has no #[{kind}] function. Add one, for example:\n\n    {example}"
        )));
    }
    Ok(Some(file))
}

/// Whether the file's page is `#[page(static)]` or `#[page(static(...))]`.
fn is_static_page(file: &syn::File) -> bool {
    file.items.iter().any(|item| {
        let syn::Item::Fn(function) = item else {
            return false;
        };
        function.attrs.iter().any(|attr| {
            has_attribute(std::slice::from_ref(attr), "page")
                && attr.meta.require_list().is_ok_and(|list| {
                    let first = list.tokens.clone().into_iter().next();
                    first.is_some_and(|token| token.to_string() == "static")
                })
        })
    })
}

/// Whether `attrs` has `#[kind]` (by its last path segment, so `#[coldforge::page]` counts).
fn has_attribute(attrs: &[syn::Attribute], kind: &str) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().segments.last().is_some_and(|s| s.ident == kind))
}

/// What [`handler_methods`] finds: the methods, the `#[cfg]` condition of each conditional one,
/// and the parsed file.
type Methods = (Vec<String>, Vec<(String, String)>, syn::File);

/// The HTTP methods a `route.rs` defines, and the parsed file.
fn handler_methods(path: &Path, display: &str) -> Result<Methods, RouterError> {
    handler_methods_named(path, display, &METHODS)
}

/// The `#[cfg(...)]` conditions on an item, joined with `all(...)` when there are several.
/// `None` when it has none, so it is always compiled.
fn cfg_condition(attrs: &[syn::Attribute], display: &str) -> Result<Option<String>, RouterError> {
    let mut conditions = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("cfg")) {
        let list = attr.meta.require_list().map_err(|error| {
            RouterError::new(format!("{display}: cannot read a #[cfg]: {error}"))
        })?;
        conditions.push(list.tokens.to_string());
    }
    Ok(match conditions.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        several => Some(format!("all({})", several.join(", "))),
    })
}

fn handler_methods_named(
    path: &Path,
    display: &str,
    names: &[&str],
) -> Result<Methods, RouterError> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| RouterError::new(format!("cannot read {display}: {error}")))?;
    let file = syn::parse_file(&source)
        .map_err(|error| RouterError::new(format!("cannot parse {display}: {error}")))?;
    // Each method with its conditions; an unconditional definition makes it unconditional.
    let mut found: Vec<(String, Option<Vec<String>>)> = Vec::new();
    for item in &file.items {
        let syn::Item::Fn(function) = item else {
            continue;
        };
        let name = function.sig.ident.to_string();
        if !names.contains(&name.as_str()) || has_attribute(&function.attrs, "action") {
            continue;
        }
        if matches!(function.vis, syn::Visibility::Inherited) {
            return Err(RouterError::new(format!(
                "{display}: `fn {name}` must be `pub` so the router can mount it"
            )));
        }
        let condition = cfg_condition(&function.attrs, display)?;
        match found.iter_mut().find(|(known, _)| *known == name) {
            Some((_, conditions)) => match (conditions.as_mut(), condition) {
                (Some(list), Some(condition)) => list.push(condition),
                _ => *conditions = None,
            },
            None => found.push((name, condition.map(|condition| vec![condition]))),
        }
    }
    found.sort_by_key(|(m, _)| names.iter().position(|known| known == m));
    if found.is_empty() {
        return Err(RouterError::new(format!(
            "{display} defines no handler. Add a public function named one of: {}",
            names.join(", ")
        )));
    }
    let conditions = found
        .iter()
        .filter_map(|(name, conditions)| {
            let condition = match conditions.as_deref()? {
                [one] => one.clone(),
                several => format!("any({})", several.join(", ")),
            };
            Some((name.clone(), condition))
        })
        .collect();
    let methods = found.into_iter().map(|(name, _)| name).collect();
    Ok((methods, conditions, file))
}

/// The Rust type of each parameter, read from the page's `Path<...>` extractor.
///
/// `Path<u32>` on a one-parameter route, or `Path<(u32, String)>` on a two-parameter one, makes
/// the `Route` fields `u32` and `String`. Anything the generated module could not name (a
/// struct, a type alias) falls back to `String`, as do catch-alls, which are `Vec<String>`.
fn infer_param_types(file: Option<&syn::File>, segments: &[Segment]) -> Vec<String> {
    let params: Vec<&Segment> = segments.iter().filter(|s| s.param().is_some()).collect();
    let mut inferred: Vec<Option<String>> = vec![None; params.len()];
    if let Some(path_type) = file.and_then(page_path_type) {
        match (path_type, params.len()) {
            (syn::Type::Tuple(tuple), n) if tuple.elems.len() == n => {
                for (slot, ty) in inferred.iter_mut().zip(&tuple.elems) {
                    *slot = primitive(ty);
                }
            }
            (ty, 1) => inferred[0] = primitive(ty),
            _ => {}
        }
    }
    params
        .iter()
        .zip(inferred)
        .map(|(segment, ty)| {
            if segment.is_catch_all() {
                "Vec<String>".to_owned()
            } else {
                ty.unwrap_or_else(|| "String".to_owned())
            }
        })
        .collect()
}

/// `T` from the first `Path<T>` argument of the `#[page]` function.
fn page_path_type(file: &syn::File) -> Option<&syn::Type> {
    file.items.iter().find_map(|item| {
        let syn::Item::Fn(function) = item else {
            return None;
        };
        let is_page = function.attrs.iter().any(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|s| s.ident == "page")
        });
        if !is_page {
            return None;
        }
        function.sig.inputs.iter().find_map(|input| {
            let syn::FnArg::Typed(typed) = input else {
                return None;
            };
            let syn::Type::Path(ty) = &*typed.ty else {
                return None;
            };
            let last = ty.path.segments.last()?;
            if last.ident != "Path" {
                return None;
            }
            let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
                return None;
            };
            match args.args.first()? {
                syn::GenericArgument::Type(inner) => Some(inner),
                _ => None,
            }
        })
    })
}

fn primitive(ty: &syn::Type) -> Option<String> {
    const KNOWN: [&str; 15] = [
        "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
        "bool", "char", "String",
    ];
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let ident = path.path.get_ident()?.to_string();
    KNOWN.contains(&ident.as_str()).then_some(ident)
}

/// `RoomsId` for `/rooms/[id]`, `Home` for `/`.
fn variant_name(segments: &[Segment]) -> String {
    let mut name = String::new();
    for segment in segments {
        let text = match segment {
            Segment::Static(text) => text.as_str(),
            other => other.param().unwrap_or_default(),
        };
        for word in text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                name.push(first.to_ascii_uppercase());
                name.push_str(chars.as_str());
            }
        }
    }
    if name.is_empty() {
        return "Home".to_owned();
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert_str(0, "Page");
    }
    // `Self` is the one keyword a capitalised name can be, and it cannot be a raw identifier.
    if name == "Self" {
        name.push_str("Page");
    }
    name
}

fn check_conflicts(app: &App) -> Result<(), RouterError> {
    let routes = app
        .pages
        .iter()
        .map(|p| (&p.segments, p.module))
        .chain(app.handlers.iter().map(|h| (&h.segments, h.module)));

    let mut urls: HashMap<String, usize> = HashMap::new();
    let mut params: HashMap<String, (String, usize)> = HashMap::new();
    for (segments, module) in routes {
        for path in App::axum_paths(segments) {
            let shape = shape(&path);
            if let Some(&other) = urls.get(&shape) {
                return Err(RouterError::new(format!(
                    "two routes for {path}: {} and {}. Remove or move one of them",
                    app.modules[other].display, app.modules[module].display
                )));
            }
            urls.insert(shape, module);
        }
        for (i, segment) in segments.iter().enumerate() {
            if segment.param().is_none() {
                continue;
            }
            let prefix = shape(&App::axum_paths(&segments[..i])[0]);
            let folder = segment.folder();
            match params.get(&prefix) {
                Some((other_folder, other)) if *other_folder != folder => {
                    return Err(RouterError::new(format!(
                        "{} and {} use different parameters after {prefix}: {other_folder} and \
                         {folder}. A URL position can only have one parameter name, so rename \
                         one folder to match",
                        app.modules[*other].display, app.modules[module].display
                    )));
                }
                Some(_) => {}
                None => {
                    params.insert(prefix, (folder, module));
                }
            }
        }
    }

    let mut variants: HashMap<&str, usize> = HashMap::new();
    for page in &app.pages {
        if let Some(&other) = variants.get(page.variant.as_str()) {
            return Err(RouterError::new(format!(
                "{} and {} would both be `Route::{}`. Rename one of the folders",
                app.modules[other].display, app.modules[page.module].display, page.variant
            )));
        }
        variants.insert(&page.variant, page.module);
    }

    let mut actions: HashMap<&str, usize> = HashMap::new();
    for action in &app.actions {
        let name = action.name.trim_start_matches("r#");
        if let Some(&other) = actions.get(name) {
            return Err(RouterError::new(format!(
                "two actions named `{name}`: in {} and {}. Every action is also \
                 `crate::actions::{name}` and its URL comes from its name, so rename one of them",
                app.modules[other].display, app.modules[action.module].display
            )));
        }
        actions.insert(name, action.module);
    }
    Ok(())
}

/// A path with parameter names removed, so `/a/{id}` and `/a/{slug}` compare equal.
fn shape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_param = false;
    for c in path.chars() {
        match c {
            '{' => {
                in_param = true;
                out.push('{');
            }
            '}' => {
                in_param = false;
                out.push('}');
            }
            '*' if in_param => out.push('*'),
            _ if in_param => {}
            c => out.push(c),
        }
    }
    out
}
