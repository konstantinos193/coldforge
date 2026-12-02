use coldforge::Redirect;

use crate::Route;

/// The guestbook moved: a typed, permanent redirect from a plain handler.
pub async fn get() -> Redirect {
    Redirect::permanent(Route::Guestbook)
}
