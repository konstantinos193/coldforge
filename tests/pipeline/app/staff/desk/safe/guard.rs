use coldforge::prelude::*;

use crate::Member;

/// Inside another guard: it only sees who the one above let in.
#[guard]
fn guard(member: Member) -> Result<()> {
    if member.0 == "Ada" {
        Ok(())
    } else {
        Err(Error::not_found())
    }
}
