use coldforge::live::Events;
use coldforge::prelude::*;

use crate::{Booked, BOOKED};

/// Bookings for rooms below 100, as they are made.
pub async fn get(client: ClientIp) -> Events<Booked> {
    BOOKED.events(client).only(|booked| booked.room < 100)
}
