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
