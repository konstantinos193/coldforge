//! Turns a scanned [`App`] into the code `coldforge::app!()` includes.
//!
//! The generated code expects `__CfAppState` (the app state type) at the include site, which
//! `app!` defines.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::scan::{ActionRoute, App, PageRoute, Segment};

pub(crate) fn generate(app: &App, assets: TokenStream) -> Result<TokenStream, crate::RouterError> {
    let components = crate::conventions::component_modules(&app.components)?;
    let dispatch = match app.middleware {
        Some(index) => {
            let module = module_name(index);
            quote! {
                let routes = routes.clone().with_state(state.clone());
                let routes = ::coldforge::__private::axum::Router::new()
                    .fallback_service(routes)
                    .layer(::coldforge::__private::axum::middleware::from_fn_with_state(state, #module::middleware));
            }
        }
        None => quote! { let routes = routes.clone().with_state(state); },
    };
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
        App::axum_paths(&page.segments)
            .into_iter()
            .map(move |path| {
                quote! { .route(#path, ::coldforge::__private::axum::routing::get(#handler)) }
            })
    });
    let handler_routes = app.handlers.iter().flat_map(|handler| {
        let module = module_name(handler.module);
        let mut methods = handler.methods.iter().map(|m| format_ident!("{m}"));
        let first = methods.next().map(|m| {
            quote! { ::coldforge::__private::axum::routing::#m(#module::#m) }
        });
        let rest: Vec<_> = methods.map(|m| quote! { .#m(#module::#m) }).collect();
        App::axum_paths(&handler.segments)
            .into_iter()
            .map(move |path| {
                quote! { .route(#path, #first #(#rest)*) }
            })
    });

    // Every action runs behind the CSRF check, and renders its form's page again (through the
    // page router) when it answers `Invalid`.
    let action_handlers = app.actions.iter().enumerate().map(|(i, action)| {
        let handler = format_ident!("__cf_action{i}");
        let action = action_path(action);
        quote! {
            async fn #handler(
                ::coldforge::__private::axum::extract::State(__cf_state):
                    ::coldforge::__private::axum::extract::State<__CfAppState>,
                __cf_request: ::coldforge::__private::axum::extract::Request,
            ) -> ::coldforge::__private::axum::response::Response {
                ::coldforge::__private::run_action::<#action, _, _>(
                    __cf_request,
                    &__cf_state,
                    |__cf_request| #action::__cf_handle(__cf_request, &__cf_state),
                    __cf_page_router,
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
    let actions_module = actions_module(app);

    Ok(quote! {
        #(#modules)*

        #components

        #route_enum

        #actions_module

        #(#handlers)*

        #(#action_handlers)*

        /// Only the pages: actions render a form's page again through it.
        fn __cf_page_router() -> ::coldforge::__private::axum::Router<__CfAppState> {
            ::coldforge::__private::axum::Router::new()
                #(#page_routes)*
        }

        /// The Axum router for every page, `route.rs` handler and action in `app/`.
        pub fn router() -> ::coldforge::__private::axum::Router<__CfAppState> {
            let routes = __cf_page_router()
                #(#handler_routes)*
                #(#action_routes)*
                .fallback(|request: ::coldforge::__private::axum::extract::Request| async move {
                    ::coldforge::__private::static_response(request, #assets)
                });
            let routes = ::coldforge::__private::trace_routes(routes);
            let dispatch = ::coldforge::__private::axum::Router::new().fallback(
                move |::coldforge::__private::axum::extract::State(state):
                    ::coldforge::__private::axum::extract::State<__CfAppState>,
                    request: ::coldforge::__private::axum::extract::Request| {
                    #dispatch
                    async move {
                        match ::coldforge::__private::tower::ServiceExt::oneshot(routes, request).await {
                            Ok(response) => response,
                            Err(never) => match never {},
                        }
                    }
                }
            );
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

/// The Axum handler for one page: run every layout and the page concurrently, then compose.
fn page_handler(index: usize, page: &PageRoute, app: &App) -> TokenStream {
    let handler = format_ident!("__cf_page{index}");
    let metadata_calls: Vec<_> = page.layouts.iter().chain(std::iter::once(&page.module))
        .filter_map(|index| app.metadata.iter().find(|(module, _, _)| module == index))
        .map(|(index, is_async, count)| {
            let module = module_name(*index);
            let await_call = is_async.then(|| quote! { .await });
            let args: Vec<_> = (0..*count).map(|i| format_ident!("__cf_arg{i}")).collect();
            let parts = (*count > 0).then(|| quote! { let mut parts = __cf_metadata_parts.clone(); });
            quote! { async {
                #parts
                #(let #args = ::coldforge::__private::extract_metadata(&mut parts, &__cf_state).await?;)*
                ::coldforge::__private::IntoMetadata::into_metadata(#module::metadata(#(#args),*) #await_call)
            } }
        }).collect();
    let metadata_values: Vec<_> = (0..metadata_calls.len())
        .map(|i| format_ident!("__cf_meta{i}"))
        .collect();
    let metadata_parts = app
        .metadata
        .iter()
        .any(|(module, _, count)| {
            *count > 0 && (page.module == *module || page.layouts.contains(module))
        })
        .then(|| quote! { let __cf_metadata_parts = __cf_parts.clone(); });
    let modules: Vec<_> = page
        .layouts
        .iter()
        .chain(std::iter::once(&page.module))
        .map(|&m| module_name(m))
        .collect();
    let parts: Vec<_> = (0..modules.len())
        .map(|i| format_ident!("__cf_parts{i}"))
        .collect();
    let views: Vec<_> = (0..modules.len())
        .map(|i| format_ident!("__cf_view{i}"))
        .collect();
    let (last_parts, cloned_parts) = parts
        .split_last()
        .map_or((None, &[][..]), |(l, r)| (Some(l), r));
    let (page_view, layout_views) = views
        .split_last()
        .map_or((None, &[][..]), |(l, r)| (Some(l), r));

    quote! {
        async fn #handler(
            ::coldforge::__private::axum::extract::State(__cf_state):
                ::coldforge::__private::axum::extract::State<__CfAppState>,
            __cf_request: ::coldforge::__private::axum::extract::Request,
        ) -> ::coldforge::__private::axum::response::Response {
            let (__cf_parts, _) = __cf_request.into_parts();
            #metadata_parts
            let __cf_form = ::coldforge::__private::FormContext::from_parts(&__cf_parts);
            #(let mut #cloned_parts = __cf_parts.clone();)*
            let mut #last_parts = __cf_parts;
            match ::coldforge::__private::tokio::try_join!(
                #(#modules::__cf_segment(&mut #parts, &__cf_state),)*
                #(#metadata_calls,)*
            ) {
                ::core::result::Result::Ok((#(#views,)* #(#metadata_values,)*)) => {
                    let metadata = ::coldforge::__private::view::Metadata::new()
                        #(.merge(#metadata_values))*;
                    ::coldforge::__private::respond_with_metadata(
                        ::std::vec![#(#layout_views),*],
                        #page_view,
                        &__cf_form,
                        metadata,
                    )
                }
                ::core::result::Result::Err(response) => response,
            }
        }
    }
}
