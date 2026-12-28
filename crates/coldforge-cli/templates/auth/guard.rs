//! Everything in this folder is for people who are signed in: pages, handlers and actions.

use coldforge::prelude::*;

use crate::accounts::User;

/// `User` sends everyone else to the sign-in page.
#[guard]
fn guard(_user: User) {}
