//! The hello example: nested layouts, typed dynamic routes, a component, an API route, and a
//! form that posts to an action.
//!
//! Run it with `cargo run -p hello` and open <http://127.0.0.1:3000>.

use std::sync::{Arc, Mutex, PoisonError};

use coldforge::Invalid;
use serde::Deserialize;

pub mod components;

/// What the booking form on a room's page sends, before it is checked.
#[derive(Debug, Clone, Deserialize)]
pub struct BookingForm {
    /// The room, from a hidden field.
    pub room: u32,
    /// Who is asking.
    pub name: String,
    /// How many nights, as typed.
    pub nights: String,
}

/// A booking request that passed the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookingRequest {
    /// The room asked for.
    pub room: u32,
    /// Who asked.
    pub name: String,
    /// From 1 to 14.
    pub nights: u8,
}

impl BookingForm {
    /// Check every field, and report every problem at once.
    ///
    /// # Errors
    ///
    /// The field errors, when any field is wrong.
    pub fn validate(&self, state: &AppState) -> Result<BookingRequest, Invalid> {
        let mut invalid = Invalid::new();
        let name = self.name.trim();
        if name.is_empty() {
            invalid.add("name", "Tell us your name");
        }
        let nights = self
            .nights
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|nights| (1..=14).contains(nights));
        if nights.is_none() {
            invalid.add("nights", "Choose from 1 to 14 nights");
        }
        if !state.rooms.iter().any(|room| room.id == self.room) {
            invalid.add_message("That room does not exist");
        }
        match nights {
            Some(nights) if invalid.is_empty() => Ok(BookingRequest {
                room: self.room,
                name: name.to_owned(),
                nights,
            }),
            _ => Err(invalid),
        }
    }
}

/// A room to show.
#[derive(Debug, Clone)]
pub struct Room {
    /// Used in the URL: `/rooms/{id}`.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// One paragraph about the room.
    pub description: String,
    /// How many people it sleeps.
    pub beds: u8,
}

/// Shared state, available to pages through `State<AppState>`.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Every room, in display order.
    pub rooms: Arc<Vec<Room>>,
    /// Booking requests, oldest first. A real app would use a database.
    pub requests: Arc<Mutex<Vec<BookingRequest>>>,
}

impl AppState {
    /// Keep a booking request.
    pub fn request_booking(&self, request: BookingRequest) {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
    }

    /// The booking requests for one room.
    #[must_use]
    pub fn requests_for(&self, room: u32) -> Vec<BookingRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|request| request.room == room)
            .cloned()
            .collect()
    }

    /// A few rooms to look at.
    #[must_use]
    pub fn demo() -> Self {
        let room = |id, name: &str, description: &str, beds| Room {
            id,
            name: name.to_owned(),
            description: description.to_owned(),
            beds,
        };
        Self {
            rooms: Arc::new(vec![
                room(1, "Garden room", "Ground floor, opens onto the garden.", 2),
                room(
                    2,
                    "Sea view & <balcony>",
                    "Top floor. The name shows escaping at work.",
                    3,
                ),
                room(3, "Loft", "Under the roof, with a skylight.", 4),
            ]),
            requests: Arc::default(),
        }
    }
}

coldforge::app!(state = crate::AppState);
