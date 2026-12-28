//! Scanning real folders: conventions, type inference and every error the scanner reports.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::path::Path;

use coldforge_router::{App, Segment, generate, scan};

const PAGE: &str = "#[page]\nasync fn page() -> View { view! {} }\n";
const LAYOUT: &str = "#[layout]\nasync fn layout(children: Children) -> View { view! {} }\n";

fn write(root: &Path, file: &str, contents: &str) {
    let path = root.join(file);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

fn app(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (file, contents) in files {
        write(dir.path(), file, contents);
    }
    dir
}

fn error(files: &[(&str, &str)]) -> String {
    let dir = app(files);
    scan(dir.path()).unwrap_err().to_string()
}

fn variants(app: &App) -> Vec<(&str, Vec<String>)> {
    app.pages
        .iter()
        .map(|p| (p.variant.as_str(), App::axum_paths(&p.segments)))
        .collect()
}

#[test]
fn maps_folders_to_urls() {
    let dir = app(&[
        ("page.rs", PAGE),
        ("rooms/page.rs", PAGE),
        ("rooms/[id]/page.rs", PAGE),
        ("(marketing)/about-us/page.rs", PAGE),
        ("docs/[...slug]/page.rs", PAGE),
        ("shop/[[...path]]/page.rs", PAGE),
        ("_components/card/page.rs", PAGE),
        (".hidden/page.rs", PAGE),
    ]);
    let app = scan(dir.path()).unwrap();
    let mut found = variants(&app);
    found.sort();
    assert_eq!(
        found,
        vec![
            ("AboutUs", vec!["/about-us".to_owned()]),
            ("DocsSlug", vec!["/docs/{*slug}".to_owned()]),
            ("Home", vec!["/".to_owned()]),
            ("Rooms", vec!["/rooms".to_owned()]),
            ("RoomsId", vec!["/rooms/{id}".to_owned()]),
            (
                "ShopPath",
                vec!["/shop".to_owned(), "/shop/{*path}".to_owned()]
            ),
        ]
    );
}

#[test]
fn layouts_apply_from_the_outside_in() {
    let dir = app(&[
        ("layout.rs", LAYOUT),
        ("page.rs", PAGE),
        ("(shop)/layout.rs", LAYOUT),
        ("(shop)/cart/layout.rs", LAYOUT),
        ("(shop)/cart/page.rs", PAGE),
    ]);
    let app = scan(dir.path()).unwrap();
    let layouts_of = |variant: &str| -> Vec<String> {
        let page = app.pages.iter().find(|p| p.variant == variant).unwrap();
        page.layouts
            .iter()
            .map(|&m| app.modules[m].display.clone())
            .collect()
    };
    assert_eq!(layouts_of("Home"), ["app/layout.rs"]);
    assert_eq!(
        layouts_of("Cart"),
        [
            "app/layout.rs",
            "app/(shop)/layout.rs",
            "app/(shop)/cart/layout.rs"
        ]
    );
}

#[test]
fn infers_parameter_types_from_the_path_extractor() {
    let dir = app(&[
        (
            "rooms/[id]/page.rs",
            "#[page]\nasync fn page(Path(id): Path<u32>) -> View { todo!() }",
        ),
        (
            "rooms/[id]/nights/[night]/page.rs",
            "#[page]\nasync fn page(Path((id, n)): Path<(u32, String)>) -> View { todo!() }",
        ),
        (
            "users/[name]/page.rs",
            "#[page]\nasync fn page(Path(p): Path<Params>) -> View { todo!() }",
        ),
        (
            "files/[...rest]/page.rs",
            "#[page]\nasync fn page(Path(r): Path<String>) -> View { todo!() }",
        ),
    ]);
    let app = scan(dir.path()).unwrap();
    let types = |variant: &str| {
        app.pages
            .iter()
            .find(|p| p.variant == variant)
            .unwrap()
            .param_types
            .clone()
    };
    assert_eq!(types("RoomsId"), ["u32"]);
    assert_eq!(types("RoomsIdNightsNight"), ["u32", "String"]);
    assert_eq!(types("UsersName"), ["String"]);
    assert_eq!(types("FilesRest"), ["Vec<String>"]);
}

#[test]
fn finds_route_handlers() {
    let dir = app(&[(
        "api/health/route.rs",
        "pub async fn post() {}\npub async fn get() {}\nfn helper() {}\n",
    )]);
    let app = scan(dir.path()).unwrap();
    assert_eq!(app.handlers.len(), 1);
    assert_eq!(app.handlers[0].methods, ["get", "post"]);
    assert_eq!(
        app.handlers[0].segments,
        [
            Segment::Static("api".into()),
            Segment::Static("health".into())
        ]
    );
}

#[test]
fn finds_actions_in_every_kind_of_file() {
    let dir = app(&[
        (
            "layout.rs",
            &format!("{LAYOUT}#[action]\nasync fn logout() {{}}\n"),
        ),
        (
            "rooms/page.rs",
            &format!("{PAGE}#[coldforge::action]\npub async fn book() {{}}\nfn helper() {{}}\n"),
        ),
        (
            "rooms/actions.rs",
            "#[action]\nasync fn cancel() {}\n#[action]\nasync fn r#move() {}\n",
        ),
        (
            "api/route.rs",
            "pub async fn get() {}\n#[action]\npub async fn post() {}\n",
        ),
        ("_private/actions.rs", "#[action]\nasync fn hidden() {}\n"),
    ]);
    let app = scan(dir.path()).unwrap();
    let mut found: Vec<(&str, &str)> = app
        .actions
        .iter()
        .map(|a| (a.name.as_str(), app.modules[a.module].display.as_str()))
        .collect();
    found.sort_unstable();
    assert_eq!(
        found,
        [
            ("book", "app/rooms/page.rs"),
            ("cancel", "app/rooms/actions.rs"),
            ("logout", "app/layout.rs"),
            ("post", "app/api/route.rs"),
            ("r#move", "app/rooms/actions.rs"),
        ]
    );
    // An `#[action]` named like a method is an action, not a handler.
    assert_eq!(app.handlers[0].methods, ["get"]);
    // `actions.rs` is not a route.
    assert_eq!(app.pages.len(), 1);
}

#[test]
fn generates_the_actions_module_and_routes() {
    let dir = app(&[
        ("page.rs", PAGE),
        ("actions.rs", "#[action]\nasync fn sign() {}\n"),
    ]);
    let out = dir.path().join("routes.rs");
    generate(dir.path(), &out).unwrap();
    let code = std::fs::read_to_string(&out).unwrap();
    assert!(code.contains("pub mod actions"), "{code}");
    assert!(code.contains("pub use super :: __cf_m1 :: sign"), "{code}");
    assert!(code.contains("routing :: post (__cf_action0)"), "{code}");

    let without = app(&[("page.rs", PAGE)]);
    generate(without.path(), &out).unwrap();
    let code = std::fs::read_to_string(&out).unwrap();
    assert!(!code.contains("mod actions"), "{code}");
}

#[test]
fn rejects_two_actions_with_one_name() {
    let message = error(&[
        ("a/actions.rs", "#[action]\nasync fn save() {}\n"),
        (
            "b/page.rs",
            &format!("{PAGE}#[action]\nasync fn save() {{}}\n"),
        ),
    ]);
    assert!(message.contains("two actions named `save`"), "{message}");
    assert!(
        message.contains("app/a/actions.rs") && message.contains("app/b/page.rs"),
        "{message}"
    );
}

#[test]
fn rejects_actions_file_without_actions() {
    let message = error(&[("rooms/actions.rs", "pub fn helper() {}\n")]);
    assert!(
        message.contains("app/rooms/actions.rs has no #[action] function"),
        "{message}"
    );
}

#[test]
fn rejects_two_pages_on_one_url() {
    let message = error(&[("about/page.rs", PAGE), ("(marketing)/about/page.rs", PAGE)]);
    assert!(message.contains("two routes for /about"), "{message}");
    assert!(message.contains("app/about/page.rs"), "{message}");
    assert!(
        message.contains("app/(marketing)/about/page.rs"),
        "{message}"
    );
}

#[test]
fn rejects_different_parameter_names_at_one_position() {
    let message = error(&[
        ("rooms/[id]/page.rs", PAGE),
        ("rooms/[slug]/edit/page.rs", PAGE),
    ]);
    assert!(
        message.contains("[id]") && message.contains("[slug]"),
        "{message}"
    );
}

#[test]
fn rejects_page_and_route_in_one_folder() {
    let message = error(&[("x/page.rs", PAGE), ("x/route.rs", "pub async fn get() {}")]);
    assert!(message.contains("both page.rs and route.rs"), "{message}");
}

#[test]
fn rejects_missing_attribute() {
    let message = error(&[("page.rs", "async fn page() -> View { todo!() }")]);
    assert!(
        message.contains("app/page.rs has no #[page] function"),
        "{message}"
    );
}

#[test]
fn rejects_private_handlers_and_empty_route_files() {
    let message = error(&[("api/route.rs", "async fn get() {}")]);
    assert!(message.contains("must be `pub`"), "{message}");
    let message = error(&[("api/route.rs", "pub fn helper() {}")]);
    assert!(message.contains("defines no handler"), "{message}");
}

#[test]
fn rejects_bad_folder_names() {
    assert!(error(&[("hello world/page.rs", PAGE)]).contains("not a valid URL segment"));
    assert!(error(&[("[Id]/page.rs", PAGE)]).contains("not a valid parameter name"));
    assert!(error(&[("[type]/page.rs", PAGE)]).contains("not a valid parameter name"));
    assert!(error(&[("[id]/x/[id]/page.rs", PAGE)]).contains("already used"));
    assert!(error(&[("[...a]/b/page.rs", PAGE)]).contains("nothing can be nested"));
}

#[test]
fn rejects_colliding_variant_names() {
    let message = error(&[("a-b/page.rs", PAGE), ("a_b/page.rs", PAGE)]);
    assert!(message.contains("Route::AB"), "{message}");
}

#[test]
fn missing_app_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let message = scan(&dir.path().join("app")).unwrap_err().to_string();
    assert!(message.contains("no app/ folder"), "{message}");
}

#[test]
fn generate_writes_only_when_changed() {
    let dir = app(&[("page.rs", PAGE)]);
    let out = dir.path().join("routes.rs");
    generate(dir.path(), &out).unwrap();
    let code = std::fs::read_to_string(&out).unwrap();
    assert!(code.contains("pub enum Route"));
    assert!(code.contains("pub fn router"));

    let modified = std::fs::metadata(&out).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    generate(dir.path(), &out).unwrap();
    assert_eq!(
        std::fs::metadata(&out).unwrap().modified().unwrap(),
        modified
    );
}

#[test]
fn boundaries_apply_from_their_folder_down_and_layouts_fall_back_above_their_own() {
    let dir = app(&[
        ("layout.rs", LAYOUT),
        ("not_found.rs", PAGE),
        ("error.rs", PAGE),
        ("rooms/layout.rs", LAYOUT),
        ("rooms/not_found.rs", PAGE),
        ("rooms/[id]/page.rs", PAGE),
        ("about/page.rs", PAGE),
    ]);
    let app = scan(dir.path()).unwrap();
    let boundary = |display: &str| {
        app.boundaries
            .iter()
            .position(|b| app.modules[b.module].display == display)
    };
    let root_not_found = boundary("app/not_found.rs");
    let root_error = boundary("app/error.rs");
    let rooms_not_found = boundary("app/rooms/not_found.rs");
    assert!(root_not_found.is_some() && root_error.is_some() && rooms_not_found.is_some());
    let fallbacks = |not_found, error| coldforge_router::Fallbacks { not_found, error };

    let room = app.pages.iter().find(|p| p.variant == "RoomsId").unwrap();
    assert_eq!(
        room.fallbacks,
        vec![
            // The root layout: nothing above it.
            fallbacks(None, None),
            // The rooms layout: the root's, not rooms/not_found.rs, which renders inside it.
            fallbacks(root_not_found, root_error),
            // The page: the closest of each.
            fallbacks(rooms_not_found, root_error),
        ]
    );
    let about = app.pages.iter().find(|p| p.variant == "About").unwrap();
    assert_eq!(about.fallbacks[1], fallbacks(root_not_found, root_error));

    let rooms = &app.boundaries[rooms_not_found.unwrap()];
    assert_eq!(rooms.kind, coldforge_router::BoundaryKind::NotFound);
    assert_eq!(rooms.layouts.len(), 2);
    assert_eq!(rooms.segments, vec![Segment::Static("rooms".to_owned())]);
}

#[test]
fn boundaries_need_a_page_function() {
    let message = error(&[("page.rs", PAGE), ("error.rs", "fn nothing() {}\n")]);
    assert!(
        message.contains("app/error.rs has no #[page] function"),
        "{message}"
    );
}

const GUARD: &str = "#[guard]\nfn guard() {}\n";

#[test]
fn a_guard_covers_its_folder_and_below() {
    let action = "#[action]\npub async fn go() {}\n";
    let dir = app(&[
        ("layout.rs", LAYOUT),
        ("page.rs", PAGE),
        ("admin/guard.rs", GUARD),
        ("admin/layout.rs", LAYOUT),
        ("admin/page.rs", PAGE),
        ("admin/not_found.rs", PAGE),
        ("admin/actions.rs", action),
        ("admin/deep/guard.rs", GUARD),
        ("admin/deep/page.rs", PAGE),
        ("admin/export/route.rs", "pub async fn get() {}\n"),
        ("open/page.rs", PAGE),
    ]);
    let app = scan(dir.path()).unwrap();
    let shown = |guard: Option<usize>| {
        guard.map(|guard| app.modules[app.guards[guard].module].display.as_str())
    };
    let pages: Vec<_> = app
        .pages
        .iter()
        .map(|page| (page.variant.as_str(), shown(page.guard)))
        .collect();
    let outer = Some("app/admin/guard.rs");
    let deep = Some("app/admin/deep/guard.rs");
    assert!(pages.contains(&("Home", None)), "{pages:?}");
    assert!(pages.contains(&("Open", None)), "{pages:?}");
    assert!(pages.contains(&("Admin", outer)), "{pages:?}");
    assert!(pages.contains(&("AdminDeep", deep)), "{pages:?}");
    assert_eq!(shown(app.handlers[0].guard), outer);
    assert_eq!(shown(app.actions[0].guard), outer);
    assert_eq!(shown(app.boundaries[0].guard), outer);
    let inner = app
        .guards
        .iter()
        .find(|guard| guard.parent.is_some())
        .unwrap();
    assert_eq!(shown(inner.parent), outer);
    // Refusals render inside the root layout, never inside the guarded folder's own.
    let guard = app
        .guards
        .iter()
        .find(|guard| guard.parent.is_none())
        .unwrap();
    assert_eq!(guard.layouts.len(), 1);
    assert!(
        app.route_table().contains("app/admin/guard.rs"),
        "{}",
        app.route_table()
    );
}

#[test]
fn a_static_page_cannot_be_guarded() {
    for page in [
        "#[page(static)]",
        "#[page(static(params = all))]",
        "#[coldforge::page(static)]",
    ] {
        let page = format!("{page}\nfn page() -> View {{ view! {{}} }}\n");
        let message = error(&[("admin/guard.rs", GUARD), ("admin/x/page.rs", &page)]);
        assert!(message.contains("app/admin/x/page.rs"), "{message}");
        assert!(
            message.contains("app/admin/guard.rs guards it"),
            "{message}"
        );
    }
    let dir = app(&[
        ("admin/guard.rs", GUARD),
        ("page.rs", "#[page(static)]\nfn page() {}\n"),
    ]);
    assert!(scan(dir.path()).is_ok());
}

#[test]
fn a_guard_file_needs_a_guard_function() {
    let message = error(&[("guard.rs", "fn guard() {}\n"), ("page.rs", PAGE)]);
    assert!(message.contains("#[guard]"), "{message}");
}
