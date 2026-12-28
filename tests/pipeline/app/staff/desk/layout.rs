use coldforge::prelude::*;

use crate::Member;

/// Below the guard: never runs for a visitor the guard refuses.
#[layout]
fn layout(member: Member, children: Children) -> View {
    view! { <div class="desk">"Desk of " {member.0} {children}</div> }
}
