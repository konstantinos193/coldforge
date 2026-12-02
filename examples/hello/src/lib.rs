//! The hello example: nested layouts, typed dynamic routes, a component and an API route.
//!
//! Run it with `cargo run -p hello` and open <http://127.0.0.1:3000>.

use std::sync::Arc;

pub mod components;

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
}

impl AppState {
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
        }
    }
}

coldforge::app!(state = crate::AppState);
