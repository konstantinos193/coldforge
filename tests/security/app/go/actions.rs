use coldforge::prelude::*;

use crate::{Repo, Route};

/// Sends the browser to a repository page, through the typed `Route`, which promises a
/// redirect that cannot leave the site.
#[action]
pub async fn go(Form(repo): Form<Repo>) -> Redirect {
    Redirect::to(Route::OwnerRepo {
        owner: repo.owner,
        repo: repo.repo,
    })
}
