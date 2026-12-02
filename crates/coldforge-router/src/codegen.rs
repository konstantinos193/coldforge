//! Turns a scanned [`App`] into the code `coldforge::app!()` includes.
//!
//! The generated code expects `__CfAppState` (the app state type) at the include site, which
//! `app!` defines.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::scan::{ActionRoute, App, PageRoute, Segment};

pub(crate) fn generate(app: &App) -> TokenStream {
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
        .map(|(i, page)| page_handler(i, page));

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

    quote! {
        #(#modules)*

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
            __cf_page_router()
                #(#handler_routes)*
                #(#action_routes)*
        }
    }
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
            let doc = format!("The `{folder}` segment.");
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
fn page_handler(index: usize, page: &PageRoute) -> TokenStream {
    let handler = format_ident!("__cf_page{index}");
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
            let __cf_form = ::coldforge::__private::FormContext::from_parts(&__cf_parts);
            #(let mut #cloned_parts = __cf_parts.clone();)*
            let mut #last_parts = __cf_parts;
            match ::coldforge::__private::tokio::try_join!(
                #(#modules::__cf_segment(&mut #parts, &__cf_state),)*
            ) {
                ::core::result::Result::Ok((#(#views,)*)) => {
                    ::coldforge::__private::respond(
                        ::std::vec![#(#layout_views),*],
                        #page_view,
                        &__cf_form,
                    )
                }
                ::core::result::Result::Err(response) => response,
            }
        }
    }
}
