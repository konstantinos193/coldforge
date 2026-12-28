//! Turns a scanned [`App`] into the code `coldforge::app!()` includes.
//!
//! The generated code expects `__CfAppState` (the app state type) at the include site, which
//! `app!` defines.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::RouterError;
use crate::scan::{ActionRoute, App, BoundaryKind, Fallbacks, Guard, PageRoute, Segment};

pub(crate) fn generate(
    app: &App,
    assets: TokenStream,
    stylesheet: Option<&str>,
    islands_script: Option<&str>,
    js_islands_script: Option<&str>,
) -> Result<TokenStream, crate::RouterError> {
    let stylesheets = stylesheet.into_iter();
    // Pages that render an island load the islands script.
    let islands = islands_script.map(|script| {
        quote! {
            let dispatch = dispatch.layer(::coldforge::__private::axum::Extension(
                ::coldforge::__private::IslandsScript(#script),
            ));
        }
    });
    // Pages that render a `<JsIsland>` load the npm components' loader.
    let js_islands = js_islands_script.map(|script| {
        quote! {
            let dispatch = dispatch.layer(::coldforge::__private::axum::Extension(
                ::coldforge::__private::JsIslandsScript(#script),
            ));
        }
    });
    let components = crate::conventions::component_modules(&app.components)?;
    // The middleware (if any) around a router that already has its state.
    let guard = |routes: TokenStream| match app.middleware {
        Some(index) => {
            let module = module_name(index);
            quote! {
                ::coldforge::__private::axum::Router::new()
                    .fallback_service(#routes)
                    .layer(::coldforge::__private::axum::middleware::from_fn_with_state(::core::clone::Clone::clone(&state), #module::middleware))
            }
        }
        None => routes,
    };
    let guarded = guard(quote! { routes.clone().with_state(::core::clone::Clone::clone(&state)) });
    let dispatch = quote! { let routes = #guarded; };
    let guarded_pages =
        guard(quote! { __cf_page_router().with_state(::core::clone::Clone::clone(&state)) });
    let modules = app.modules.iter().enumerate().map(|(i, file)| {
        let name = module_name(i);
        let path = file.path.to_string_lossy();
        let doc = format!("`{}`", file.display);
        quote! {
            #[doc = #doc]
            #[path = #path]
            mod #name;
        }
    });

    let route_enum = route_enum(app);
    let handlers = app
        .pages
        .iter()
        .enumerate()
        .map(|(i, page)| page_handler(i, page, app));

    let page_routes = app.pages.iter().enumerate().flat_map(|(i, page)| {
        let handler = format_ident!("__cf_page{i}");
        let module = module_name(page.module);
        App::axum_paths(&page.segments)
            .into_iter()
            .map(move |path| {
                // `#[page(cache(...))]` settings; without them the layer passes requests on.
                let methods = guarded_route(
                    page.guard,
                    true,
                    quote! {
                        ::coldforge::__private::axum::routing::get(#handler)
                            .layer(::coldforge::__private::PageCacheLayer(#module::__CF_CACHE))
                    },
                );
                quote! { .route(#path, #methods) }
            })
    });
    // Every page's route and settings: `serve` renders the static ones at start, those with
    // parameters at the URLs their `params` lists.
    let fixed_pages = app.pages.iter().flat_map(|page| {
        let module = module_name(page.module);
        App::axum_paths(&page.segments)
            .into_iter()
            .map(move |path| quote! { (#path, #module::__CF_CACHE, #module::__CF_PARAMS) })
    });
    let handler_routes = app
        .handlers
        .iter()
        .map(|handler| {
            let module = module_name(handler.module);
            // A method under `#[cfg]` is added under the same condition, so a handler that is
            // compiled out is not mounted either.
            let mut conditional = false;
            let methods = handler
                .methods
                .iter()
                .map(|method| {
                    let ident = format_ident!("{method}");
                    let add = quote! { __cf_methods = __cf_methods.#ident(#module::#ident); };
                    match handler.condition(method) {
                        None => Ok(add),
                        Some(condition) => {
                            conditional = true;
                            let condition: TokenStream = condition.parse().map_err(|_| {
                                RouterError::new(format!(
                                    "{}: cannot read #[cfg({condition})] on `fn {method}`",
                                    app.modules[handler.module].display
                                ))
                            })?;
                            Ok(quote! { #[cfg(#condition)] { #add } })
                        }
                    }
                })
                .collect::<Result<Vec<_>, RouterError>>()?;
            let router = if conditional {
                quote! {{
                    #[allow(unused_mut)]
                    let mut __cf_methods = ::coldforge::__private::axum::routing::MethodRouter::new();
                    #(#methods)*
                    __cf_methods
                }}
            } else {
                let mut methods = handler.methods.iter().map(|m| format_ident!("{m}"));
                let first = methods.next().map(|m| {
                    quote! { ::coldforge::__private::axum::routing::#m(#module::#m) }
                });
                let rest = methods.map(|m| quote! { .#m(#module::#m) });
                quote! { #first #(#rest)* }
            };
            let routes: Vec<TokenStream> = App::axum_paths(&handler.segments)
                .into_iter()
                .map(|path| {
                    let methods = guarded_route(handler.guard, false, quote! {
                        (#router).route_layer(
                            ::coldforge::__private::axum::middleware::from_fn(
                                ::coldforge::__private::limit_handler,
                            ),
                        )
                    });
                    quote! { .route(#path, #methods) }
                })
                .collect();
            Ok(routes)
        })
        .collect::<Result<Vec<_>, RouterError>>()?
        .into_iter()
        .flatten();

    // Every action runs behind the CSRF check, and renders its form's page again (through the
    // page router) when it answers `Invalid`.
    let action_handlers = app.actions.iter().enumerate().map(|(i, action)| {
        let handler = format_ident!("__cf_action{i}");
        // An action has a URL of its own, so nothing about the page's route protects it: the
        // guard of its folder runs here.
        let guard = match action.guard {
            Some(guard) => {
                let guard = guard_name(guard);
                quote! {
                    |mut __cf_parts: ::coldforge::__private::axum::http::request::Parts| async {
                        let __cf_allowed = #guard(&mut __cf_parts, &__cf_state).await;
                        (__cf_parts, __cf_allowed.map_err(|(_, response)| response))
                    }
                }
            }
            None => quote! { ::coldforge::__private::no_guard },
        };
        let action = action_path(action);
        quote! {
            async fn #handler(
                ::coldforge::__private::axum::extract::State(__cf_state):
                    ::coldforge::__private::axum::extract::State<__CfAppState>,
                __cf_request: ::coldforge::__private::axum::extract::Request,
            ) -> ::coldforge::__private::axum::response::Response {
                ::coldforge::__private::run_action::<#action, _, _, _>(
                    __cf_request,
                    &__cf_state,
                    #guard,
                    |__cf_request| #action::__cf_handle(__cf_request, &__cf_state),
                    __cf_guarded_pages,
                )
                .await
            }
        }
    });
    let action_routes = app.actions.iter().enumerate().map(|(i, action)| {
        let handler = format_ident!("__cf_action{i}");
        let action = action_path(action);
        quote! {
            .route(
                <#action as ::coldforge::__private::Action>::PATH,
                ::coldforge::__private::axum::routing::post(#handler),
            )
        }
    });
    // What `#[action]` asserts: this action is one the router mounts.
    let mounted = app.actions.iter().map(|action| {
        let action = action_path(action);
        quote! { impl ::coldforge::__private::Mounted for #action {} }
    });
    let actions_module = actions_module(app);
    let boundary_renderer = boundary_renderer(app);
    let not_found_routes = not_found_routes(app);
    let guards = guards(app);
    let fallback = if not_found_routes.is_some() {
        quote! {
            .fallback(|
                ::coldforge::__private::axum::extract::State(__cf_state):
                    ::coldforge::__private::axum::extract::State<__CfAppState>,
                request: ::coldforge::__private::axum::extract::Request,
            | async move {
                ::coldforge::__private::fallback_response(
                    request,
                    #assets,
                    __CF_NOT_FOUND,
                    move |__cf_b| __cf_not_found_router(__cf_b).with_state(__cf_state),
                )
                .await
            })
        }
    } else {
        quote! {
            .fallback(|request: ::coldforge::__private::axum::extract::Request| async move {
                ::coldforge::__private::static_response(request, #assets)
            })
        }
    };

    Ok(quote! {
        #(#modules)*

        #components

        #route_enum

        #(#mounted)*

        #actions_module

        #(#handlers)*

        #boundary_renderer

        #guards

        #not_found_routes

        #(#action_handlers)*

        /// Only the pages: actions render a form's page again through it.
        fn __cf_page_router() -> ::coldforge::__private::axum::Router<__CfAppState> {
            ::coldforge::__private::axum::Router::new()
                #(#page_routes)*
        }

        /// The pages behind the app's middleware: actions render a form's page again through it,
        /// so a page the middleware protects or rewrites is not rendered around it.
        #[allow(clippy::clone_on_copy, clippy::let_unit_value, clippy::unit_arg)]
        fn __cf_guarded_pages(state: &__CfAppState) -> ::coldforge::__private::axum::Router {
            let state = ::core::clone::Clone::clone(state);
            #guarded_pages
        }

        /// The Axum router for every page, `route.rs` handler and action in `app/`.
        #[allow(clippy::clone_on_copy, clippy::let_unit_value, clippy::unit_arg)]
        pub fn router() -> ::coldforge::__private::axum::Router<__CfAppState> {
            let routes = __cf_page_router()
                #(#handler_routes)*
                #(#action_routes)*
                #fallback;
            let routes = ::coldforge::__private::trace_routes(routes);
            let dispatch = ::coldforge::__private::axum::Router::new().fallback(
                move |::coldforge::__private::axum::extract::State(state):
                    ::coldforge::__private::axum::extract::State<__CfAppState>,
                    request: ::coldforge::__private::axum::extract::Request| {
                    // `serve` or an export asks which pages to render, or a static page's
                    // `params` function for its URLs, with the state.
                    let __cf_answer = ::coldforge::__private::answer_prerender(
                        &request,
                        &state,
                        &[#(#fixed_pages),*],
                        #assets,
                    );
                    #dispatch
                    async move {
                        if let ::core::option::Option::Some(response) = __cf_answer {
                            return response;
                        }
                        match ::coldforge::__private::tower::ServiceExt::oneshot(routes, request).await {
                            Ok(response) => response,
                            Err(never) => match never {},
                        }
                    }
                }
            );
            // Every page links the app's stylesheet from `styles/` through `<Head />`.
            let dispatch = dispatch.layer(::coldforge::__private::axum::Extension(
                ::coldforge::__private::Stylesheets(&[#(#stylesheets),*]),
            ));
            #islands
            #js_islands
            ::coldforge::__private::http_layers(dispatch)
        }
    })
}

/// `__cf_m3::sign`: the action's struct, from the include site.
fn action_path(action: &ActionRoute) -> TokenStream {
    let module = module_name(action.module);
    let name = format_ident!("{}", action.name);
    quote! { #module::#name }
}

/// `pub mod actions`, re-exporting every action by name, or nothing when there are none.
fn actions_module(app: &App) -> TokenStream {
    if app.actions.is_empty() {
        return TokenStream::new();
    }
    let exports = app.actions.iter().map(|action| {
        let path = action_path(action);
        let doc = format!("From `{}`.", app.modules[action.module].display);
        quote! {
            #[doc = #doc]
            pub use super::#path;
        }
    });
    quote! {
        /// Every `#[action]` in `app/`, by name. Use one as a form's `action` attribute.
        pub mod actions {
            #(#exports)*
        }
    }
}

fn module_name(index: usize) -> proc_macro2::Ident {
    format_ident!("__cf_m{index}")
}

fn route_enum(app: &App) -> TokenStream {
    let variants = app.pages.iter().map(|page| {
        let name = format_ident!("{}", page.variant);
        let doc = format!("`{}`", App::axum_paths(&page.segments).join("` and `"));
        let fields = param_fields(page).map(|(field, ty, folder)| {
            let doc = if folder.starts_with("[...") {
                format!("The `{folder}` segment. Supply at least one non-empty segment. An empty Vec builds the base URL, which does not match this required catch-all; use [[...name]] to allow an empty path.")
            } else {
                format!("The `{folder}` segment.")
            };
            quote! { #[doc = #doc] #field: #ty }
        });
        if page.param_types.is_empty() {
            quote! { #[doc = #doc] #name }
        } else {
            quote! { #[doc = #doc] #name { #(#fields,)* } }
        }
    });

    let display_arms = app.pages.iter().map(display_arm);
    let display_body = if app.pages.is_empty() {
        quote! { match *self {} }
    } else {
        quote! { match self { #(#display_arms)* } }
    };

    quote! {
        /// Every page in `app/`. Its `Display` (and [`Route::href`]) is the URL, with parameters
        /// percent-encoded. Use it in markup as `<a href={Route::Home}>`.
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum Route {
            #(#variants,)*
        }

        impl Route {
            /// The URL of this page.
            #[must_use]
            pub fn href(&self) -> ::std::string::String {
                ::std::string::ToString::to_string(self)
            }
        }

        impl ::core::fmt::Display for Route {
            fn fmt(&self, __cf_f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                #display_body
            }
        }

        impl ::coldforge::__private::AppRoute for Route {}

        impl ::coldforge::__private::view::Render for Route {
            fn render(&self, out: &mut ::coldforge::__private::view::HtmlWriter) {
                out.display(self);
            }
        }

        impl ::coldforge::__private::view::AttributeValue for Route {
            fn render_attribute(
                &self,
                name: &str,
                out: &mut ::coldforge::__private::view::HtmlWriter,
            ) {
                ::coldforge::__private::view::AttributeValue::render_attribute(
                    &self.href(), name, out,
                );
            }
        }
    }
}

/// `(field ident, field type, folder name)` for each parameter of `page`.
fn param_fields(
    page: &PageRoute,
) -> impl Iterator<Item = (proc_macro2::Ident, TokenStream, String)> + '_ {
    page.segments
        .iter()
        .filter(|s| s.param().is_some())
        .zip(&page.param_types)
        .map(|(segment, ty)| {
            let field = format_ident!("{}", segment.param().unwrap_or_default());
            // The scanner only produces well-formed type names, so this never falls back.
            let ty: TokenStream = ty
                .parse()
                .unwrap_or_else(|_| quote! { ::std::string::String });
            (field, ty, segment.folder())
        })
}

fn display_arm(page: &PageRoute) -> TokenStream {
    let name = format_ident!("{}", page.variant);
    let fields: Vec<_> = param_fields(page).map(|(field, _, _)| field).collect();
    let pattern = if fields.is_empty() {
        quote! { Self::#name }
    } else {
        quote! { Self::#name { #(#fields),* } }
    };

    let mut writes = Vec::new();
    let mut literal = String::new();
    for segment in &page.segments {
        match segment {
            Segment::Static(text) => {
                literal.push('/');
                literal.push_str(text);
            }
            Segment::Param(param) => {
                literal.push('/');
                writes.push(quote! { __cf_f.write_str(#literal)?; });
                literal.clear();
                let field = format_ident!("{param}");
                writes
                    .push(quote! { ::coldforge::__private::path::write_segment(__cf_f, #field)?; });
            }
            Segment::CatchAll(param) | Segment::OptionalCatchAll(param) => {
                let field = format_ident!("{param}");
                if literal.is_empty() && writes.is_empty() {
                    writes.push(quote! {
                        if #field.is_empty() {
                            return __cf_f.write_str("/");
                        }
                    });
                } else if !literal.is_empty() {
                    writes.push(quote! { __cf_f.write_str(#literal)?; });
                    literal.clear();
                }
                writes.push(quote! { ::coldforge::__private::path::write_segments(__cf_f, #field.as_slice())?; });
            }
        }
    }
    if page.segments.is_empty() {
        literal.push('/');
    }
    if !literal.is_empty() {
        writes.push(quote! { __cf_f.write_str(#literal)?; });
    }
    quote! {
        #pattern => {
            #(#writes)*
            ::core::result::Result::Ok(())
        }
    }
}

/// The Axum handler for one page.
fn page_handler(index: usize, page: &PageRoute, app: &App) -> TokenStream {
    let handler = format_ident!("__cf_page{index}");
    let chain: Vec<usize> = page
        .layouts
        .iter()
        .copied()
        .chain(std::iter::once(page.module))
        .collect();
    match page.loading {
        Some(loading) => loading_handler(&handler, &chain, &page.fallbacks, loading, app),
        None => segment_handler(&handler, &chain, &page.fallbacks, false, app),
    }
}

/// A page under a `loading.rs`: the layouts down to its folder, every `metadata()` and the
/// loading view run here, while the rest of the page renders on its own task; then
/// [`finish_loading_page`](coldforge_server::finish_loading_page) sends the page, or the loading
/// view first and the page after.
fn loading_handler(
    handler: &proc_macro2::Ident,
    chain: &[usize],
    fallbacks: &[Fallbacks],
    loading: crate::scan::Loading,
    app: &App,
) -> TokenStream {
    let state = quote! { &__cf_state };
    let mut metadata_calls = Vec::new();
    let mut metadata_positions = Vec::new();
    for (position, &module) in chain.iter().enumerate() {
        if let Some(call) = metadata_call(module, app, &state) {
            metadata_calls.push(call);
            metadata_positions.push(position);
        }
    }
    let metadata_values: Vec<_> = (0..metadata_calls.len())
        .map(|i| format_ident!("__cf_meta{i}"))
        .collect();
    let metadata_parts = chain
        .iter()
        .any(|&module| metadata_needs_parts(module, app))
        .then(|| quote! { let __cf_metadata_parts = __cf_parts.clone(); });
    let has_boundary = fallbacks
        .iter()
        .any(|f| f.not_found.is_some() || f.error.is_some());
    let boundary_parts =
        has_boundary.then(|| quote! { let __cf_boundary_parts = __cf_parts.clone(); });
    // The page may be finished on its own task, after this handler has returned: the boundary
    // renderer owns what it needs.
    let render = if has_boundary {
        quote! {{
            let __cf_state = ::core::clone::Clone::clone(&__cf_state);
            move |__cf_b, __cf_error| async move {
                __cf_boundary(__cf_b, __cf_boundary_parts, &__cf_state, __cf_error).await
            }
        }}
    } else {
        quote! {
            |_, _| ::core::future::ready(::core::result::Result::Err(
                ::coldforge::__private::axum::response::IntoResponse::into_response(
                    ::coldforge::__private::axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                ),
            ))
        }
    };
    let fallbacks = fallbacks.iter().map(fallbacks_tokens);
    let split = loading.layouts.min(chain.len().saturating_sub(1));
    let (outer, inner) = chain.split_at(split);
    let outer_modules: Vec<_> = outer.iter().map(|&m| module_name(m)).collect();
    let inner_modules: Vec<_> = inner.iter().map(|&m| module_name(m)).collect();
    let outer_parts: Vec<_> = (0..outer.len())
        .map(|i| format_ident!("__cf_outer_parts{i}"))
        .collect();
    let inner_parts: Vec<_> = (0..inner.len())
        .map(|i| format_ident!("__cf_inner_parts{i}"))
        .collect();
    let outer_views: Vec<_> = (0..outer.len())
        .map(|i| format_ident!("__cf_outer{i}"))
        .collect();
    let inner_views: Vec<_> = (0..inner.len())
        .map(|i| format_ident!("__cf_inner{i}"))
        .collect();
    let loading_module = module_name(loading.module);

    quote! {
        async fn #handler(
            ::coldforge::__private::axum::extract::State(__cf_state):
                ::coldforge::__private::axum::extract::State<__CfAppState>,
            __cf_request: ::coldforge::__private::axum::extract::Request,
        ) -> ::coldforge::__private::axum::response::Response {
            const __CF_FALLBACKS: &[::coldforge::__private::Fallbacks] = &[#(#fallbacks),*];
            let (__cf_parts, _) = __cf_request.into_parts();
            #metadata_parts
            #boundary_parts
            let __cf_form = ::coldforge::__private::FormContext::from_parts(&__cf_parts);
            let __cf_rest = ::coldforge::__private::Rendering::new({
                let __cf_state = ::core::clone::Clone::clone(&__cf_state);
                #(let mut #inner_parts = __cf_parts.clone();)*
                async move {
                    let (#(#inner_views,)*) = ::coldforge::__private::tokio::join!(
                        #(#inner_modules::__cf_segment(&mut #inner_parts, &__cf_state),)*
                    );
                    ::std::vec![#(#inner_views),*]
                }
            });
            let mut __cf_loading_parts = __cf_parts.clone();
            #(let mut #outer_parts = __cf_parts.clone();)*
            let __cf_shell = async {
                let (#(#outer_views,)* (), #(#metadata_values,)*) =
                    ::coldforge::__private::tokio::join!(
                        #(#outer_modules::__cf_segment(&mut #outer_parts, &__cf_state),)*
                        async {},
                        #(#metadata_calls,)*
                    );
                (
                    ::std::vec![#(#outer_views),*],
                    ::std::vec![#((#metadata_positions, #metadata_values)),*],
                )
            };
            // Separate from the shell, so a page that is ready never waits for it.
            let __cf_loading =
                #loading_module::__cf_segment(&mut __cf_loading_parts, &__cf_state);
            ::coldforge::__private::finish_loading_page(
                __cf_shell,
                __cf_loading,
                __cf_rest,
                __CF_FALLBACKS,
                __CF_BOUNDARY_LAYOUTS,
                &__cf_form,
                #render,
            )
            .await
        }
    }
}

fn guard_name(index: usize) -> proc_macro2::Ident {
    format_ident!("__cf_guard{index}")
}

/// `methods`, a `MethodRouter`, behind `guard`: outside the page cache, the handlers and the
/// first byte of a page. What the guard refuses is shown on the app's own error page when
/// `page`, and sent as it is otherwise.
fn guarded_route(guard: Option<usize>, page: bool, methods: TokenStream) -> TokenStream {
    let Some(guard) = guard else {
        return methods;
    };
    let guard = guard_name(guard);
    let refused = if page {
        quote! { __cf_refused(__cf_guard, __cf_parts, __cf_state, __cf_response).await }
    } else {
        quote! {{
            let _ = __cf_guard;
            __cf_response
        }}
    };
    quote! {
        ::coldforge::__private::axum::routing::any(|
            ::coldforge::__private::axum::extract::State(__cf_state):
                ::coldforge::__private::axum::extract::State<__CfAppState>,
            __cf_request: ::coldforge::__private::axum::extract::Request,
        | async move {
            let (mut __cf_parts, __cf_body) = __cf_request.into_parts();
            match #guard(&mut __cf_parts, &__cf_state).await {
                ::core::result::Result::Ok(()) => {
                    let __cf_request = ::coldforge::__private::axum::http::Request::from_parts(
                        __cf_parts,
                        __cf_body,
                    );
                    ::coldforge::__private::run_guarded(#methods, __cf_state, __cf_request).await
                }
                ::core::result::Result::Err((__cf_guard, __cf_response)) => #refused,
            }
        })
    }
}

/// A function per `guard.rs`, which runs the guards above it first and names the one that
/// refused, and `__cf_refused`, which shows a refusal inside the layouts above that guard.
fn guards(app: &App) -> TokenStream {
    if app.guards.is_empty() {
        return TokenStream::new();
    }
    let functions = app.guards.iter().enumerate().map(|(i, guard)| {
        let Guard { module, parent, .. } = guard;
        let name = guard_name(i);
        let module = module_name(*module);
        let above = parent.map(|parent| {
            let parent = guard_name(parent);
            quote! { #parent(__cf_parts, __cf_state).await?; }
        });
        quote! {
            async fn #name(
                __cf_parts: &mut ::coldforge::__private::axum::http::request::Parts,
                __cf_state: &__CfAppState,
            ) -> ::core::result::Result<
                (),
                (usize, ::coldforge::__private::axum::response::Response),
            > {
                #above
                #module::__cf_guard(__cf_parts, __cf_state)
                    .await
                    .map_err(|response| (#i, response))
            }
        }
    });
    let shown: Vec<_> = app
        .guards
        .iter()
        .enumerate()
        .filter(|(_, guard)| has_boundary(&guard.fallbacks))
        .collect();
    let handlers = shown.iter().map(|(i, guard)| {
        let handler = format_ident!("__cf_refused{i}");
        segment_handler(&handler, &guard.layouts, &guard.fallbacks, true, app)
    });
    let arms = shown.iter().map(|(i, _)| {
        let handler = format_ident!("__cf_refused{i}");
        quote! { #i => #handler(__cf_state, __cf_parts, __cf_response).await, }
    });
    quote! {
        #(#functions)*

        #(#handlers)*

        #[allow(dead_code, unused_variables)]
        async fn __cf_refused(
            __cf_guard: usize,
            __cf_parts: ::coldforge::__private::axum::http::request::Parts,
            __cf_state: __CfAppState,
            __cf_response: ::coldforge::__private::axum::response::Response,
        ) -> ::coldforge::__private::axum::response::Response {
            // A redirect to the sign-in page is an answer: no layout runs for it.
            let status = __cf_response.status();
            if !status.is_client_error() && !status.is_server_error() {
                return __cf_response;
            }
            match __cf_guard {
                #(#arms)*
                _ => __cf_response,
            }
        }
    }
}

fn has_boundary(fallbacks: &[Fallbacks]) -> bool {
    fallbacks
        .iter()
        .any(|f| f.not_found.is_some() || f.error.is_some())
}

/// `Option<usize>` as tokens.
fn option_tokens(value: Option<usize>) -> TokenStream {
    match value {
        Some(index) => quote! { ::core::option::Option::Some(#index) },
        None => quote! { ::core::option::Option::None },
    }
}

fn fallbacks_tokens(fallbacks: &Fallbacks) -> TokenStream {
    let not_found = option_tokens(fallbacks.not_found);
    let error = option_tokens(fallbacks.error);
    quote! { ::coldforge::__private::Fallbacks { not_found: #not_found, error: #error } }
}

/// A future calling `module`'s `metadata()`, if it has one, with its extractors run on a copy
/// of `__cf_metadata_parts`. `state` is an expression for `&__CfAppState`.
fn metadata_call(module: usize, app: &App, state: &TokenStream) -> Option<TokenStream> {
    let (index, is_async, count) = app.metadata.iter().find(|(m, _, _)| *m == module)?;
    let module = module_name(*index);
    let await_call = is_async.then(|| quote! { .await });
    let args: Vec<_> = (0..*count).map(|i| format_ident!("__cf_arg{i}")).collect();
    let parts = (*count > 0).then(|| quote! { let mut parts = __cf_metadata_parts.clone(); });
    Some(quote! { async {
        #parts
        #(let #args = ::coldforge::__private::extract_metadata(&mut parts, #state).await?;)*
        ::coldforge::__private::IntoMetadata::into_metadata(#module::metadata(#(#args),*) #await_call)
    } })
}

/// Whether `module` has a `metadata()` that takes extractors.
fn metadata_needs_parts(module: usize, app: &App) -> bool {
    app.metadata
        .iter()
        .any(|(m, _, count)| *m == module && *count > 0)
}

/// `__cf_boundary`: render one `not_found.rs` or `error.rs` with the error in its request, for
/// [`finish_page`](coldforge_server::finish_page), and the table of how many layouts each one
/// renders inside.
fn boundary_renderer(app: &App) -> TokenStream {
    let counts = app.boundaries.iter().map(|boundary| boundary.layouts.len());
    let table = quote! {
        #[allow(dead_code)]
        const __CF_BOUNDARY_LAYOUTS: &[usize] = &[#(#counts),*];
    };
    let signature = |parts: TokenStream| {
        quote! {
            #[allow(dead_code)]
            async fn __cf_boundary(
                __cf_b: usize,
                #parts: ::coldforge::__private::axum::http::request::Parts,
                __cf_state: &__CfAppState,
                __cf_error: ::coldforge::__private::PageError,
            ) -> ::core::result::Result<
                (::coldforge::__private::view::View, ::coldforge::__private::view::Metadata),
                ::coldforge::__private::axum::response::Response,
            >
        }
    };
    let failure = quote! {
        ::core::result::Result::Err(::coldforge::__private::axum::response::IntoResponse::into_response(
            ::coldforge::__private::axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        ))
    };
    if app.boundaries.is_empty() {
        let signature = signature(quote! { __cf_parts });
        return quote! {
            #table
            #signature {
                let _ = (__cf_b, __cf_parts, __cf_state, __cf_error);
                #failure
            }
        };
    }
    let state = quote! { __cf_state };
    let arms = app.boundaries.iter().enumerate().map(|(i, boundary)| {
        let module = module_name(boundary.module);
        let metadata_parts = metadata_needs_parts(boundary.module, app)
            .then(|| quote! { let __cf_metadata_parts = __cf_parts.clone(); });
        let metadata = match metadata_call(boundary.module, app, &state) {
            Some(call) => quote! { #call.await? },
            None => quote! { ::coldforge::__private::view::Metadata::new() },
        };
        quote! {
            #i => {
                #metadata_parts
                let __cf_view = #module::__cf_segment(&mut __cf_parts, __cf_state).await?;
                let __cf_metadata = #metadata;
                ::core::result::Result::Ok((__cf_view, __cf_metadata))
            }
        }
    });
    let signature = signature(quote! { mut __cf_parts });
    quote! {
        #table
        #signature {
            __cf_parts.extensions.insert(__cf_error);
            match __cf_b {
                #(#arms)*
                _ => #failure,
            }
        }
    }
}

/// For URLs that match no route: a handler per `not_found.rs` (its layouts and itself), the
/// router mounting one of them on its folder's URL, and the table of their folders. `None` when
/// there is no `not_found.rs`.
fn not_found_routes(app: &App) -> Option<TokenStream> {
    let found: Vec<_> = app
        .boundaries
        .iter()
        .enumerate()
        .filter(|(_, boundary)| boundary.kind == BoundaryKind::NotFound)
        .collect();
    if found.is_empty() {
        return None;
    }
    let handlers = found.iter().map(|(i, boundary)| {
        let handler = format_ident!("__cf_not_found{i}");
        let chain: Vec<usize> = boundary
            .layouts
            .iter()
            .copied()
            .chain(std::iter::once(boundary.module))
            .collect();
        let mut fallbacks = boundary.layout_fallbacks.clone();
        fallbacks.push(Fallbacks::default());
        segment_handler(&handler, &chain, &fallbacks, false, app)
    });
    let arms = found.iter().map(|(i, boundary)| {
        let handler = format_ident!("__cf_not_found{i}");
        let routes = App::axum_paths(&boundary.segments).into_iter().map(|path| {
            let methods = guarded_route(
                boundary.guard,
                true,
                quote! { ::coldforge::__private::axum::routing::get(#handler) },
            );
            quote! { .route(#path, #methods) }
        });
        quote! { #i => ::coldforge::__private::axum::Router::new() #(#routes)*, }
    });
    let table = found.iter().map(|(i, boundary)| {
        let patterns = boundary.segments.iter().map(|segment| match segment {
            Segment::Static(name) => quote! { ::coldforge::__private::UrlPattern::Static(#name) },
            Segment::Param(_) => quote! { ::coldforge::__private::UrlPattern::Param },
            Segment::CatchAll(_) => quote! { ::coldforge::__private::UrlPattern::CatchAll },
            Segment::OptionalCatchAll(_) => {
                quote! { ::coldforge::__private::UrlPattern::OptionalCatchAll }
            }
        });
        quote! { (#i, &[#(#patterns),*]) }
    });
    Some(quote! {
        #(#handlers)*

        /// The `not_found.rs` folders a URL that matches no route can fall back to.
        const __CF_NOT_FOUND: &[(usize, &[::coldforge::__private::UrlPattern])] = &[#(#table),*];

        /// One `not_found.rs`, mounted on its folder's URL.
        fn __cf_not_found_router(__cf_b: usize) -> ::coldforge::__private::axum::Router<__CfAppState> {
            match __cf_b {
                #(#arms)*
                _ => ::coldforge::__private::axum::Router::new(),
            }
        }
    })
}

/// An Axum handler that runs the segments in `chain` (layouts, then the page) concurrently,
/// waits for all of them, then composes them or shows the boundary for the outermost failure.
///
/// With `refused`, `chain` is only the layouts above a guard, and the function also takes the
/// guard's answer, which stands where the rest of the page would be.
fn segment_handler(
    handler: &proc_macro2::Ident,
    chain: &[usize],
    fallbacks: &[Fallbacks],
    refused: bool,
    app: &App,
) -> TokenStream {
    let state = quote! { &__cf_state };
    let mut metadata_calls = Vec::new();
    let mut metadata_positions = Vec::new();
    for (position, &module) in chain.iter().enumerate() {
        if let Some(call) = metadata_call(module, app, &state) {
            metadata_calls.push(call);
            metadata_positions.push(position);
        }
    }
    let metadata_values: Vec<_> = (0..metadata_calls.len())
        .map(|i| format_ident!("__cf_meta{i}"))
        .collect();
    let metadata_parts = chain
        .iter()
        .any(|&module| metadata_needs_parts(module, app))
        .then(|| quote! { let __cf_metadata_parts = __cf_parts.clone(); });
    let has_boundary = fallbacks
        .iter()
        .any(|f| f.not_found.is_some() || f.error.is_some());
    let boundary_parts =
        has_boundary.then(|| quote! { let __cf_boundary_parts = __cf_parts.clone(); });
    let render = if has_boundary {
        quote! {{
            let __cf_state_ref = &__cf_state;
            move |__cf_b, __cf_error| __cf_boundary(__cf_b, __cf_boundary_parts, __cf_state_ref, __cf_error)
        }}
    } else {
        quote! {
            |_, _| ::core::future::ready(::core::result::Result::Err(
                ::coldforge::__private::axum::response::IntoResponse::into_response(
                    ::coldforge::__private::axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                ),
            ))
        }
    };
    let fallbacks = fallbacks.iter().map(fallbacks_tokens);
    let modules: Vec<_> = chain.iter().map(|&m| module_name(m)).collect();
    let parts: Vec<_> = (0..modules.len())
        .map(|i| format_ident!("__cf_parts{i}"))
        .collect();
    let views: Vec<_> = (0..modules.len())
        .map(|i| format_ident!("__cf_view{i}"))
        .collect();
    let (last_parts, cloned_parts) = parts
        .split_last()
        .map_or((None, &[][..]), |(l, r)| (Some(l), r));

    let arguments = if refused {
        quote! {
            __cf_state: __CfAppState,
            __cf_parts: ::coldforge::__private::axum::http::request::Parts,
            __cf_refusal: ::coldforge::__private::axum::response::Response,
        }
    } else {
        quote! {
            ::coldforge::__private::axum::extract::State(__cf_state):
                ::coldforge::__private::axum::extract::State<__CfAppState>,
            __cf_request: ::coldforge::__private::axum::extract::Request,
        }
    };
    let into_parts =
        (!refused).then(|| quote! { let (__cf_parts, _) = __cf_request.into_parts(); });
    let refusal = refused.then(|| quote! { ::core::result::Result::Err(__cf_refusal), });
    let last_parts = last_parts.map(|parts| quote! { let mut #parts = __cf_parts; });

    // `join!`, not `try_join!`: a failure shows the boundary inside the layouts above it, so
    // those layouts' views are needed even when the page fails.
    quote! {
        async fn #handler(#arguments) -> ::coldforge::__private::axum::response::Response {
            #into_parts
            #metadata_parts
            #boundary_parts
            let __cf_form = ::coldforge::__private::FormContext::from_parts(&__cf_parts);
            #(let mut #cloned_parts = __cf_parts.clone();)*
            #last_parts
            let (#(#views,)* (), #(#metadata_values,)*) = ::coldforge::__private::tokio::join!(
                #(#modules::__cf_segment(&mut #parts, &__cf_state),)*
                async {},
                #(#metadata_calls,)*
            );
            ::coldforge::__private::finish_page(
                ::std::vec![#(#views,)* #refusal],
                ::std::vec![#((#metadata_positions, #metadata_values)),*],
                &[#(#fallbacks),*],
                __CF_BOUNDARY_LAYOUTS,
                &__cf_form,
                #render,
            )
            .await
        }
    }
}
