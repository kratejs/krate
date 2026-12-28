//! `/api/quotes/<id>`: an API route in Rust. `krate dev` and `krate build`
//! compile it with your cargo.

use krate::prelude::*;

#[derive(Serialize)]
pub struct Quote {
    id: usize,
    text: &'static str,
}

const QUOTES: [&str; 3] = [
    "Make it work, make it right, make it fast.",
    "Simplicity is prerequisite for reliability.",
    "Programs must be written for people to read.",
];

// GET /api/quotes/1. An id that is not a number is a 400.
pub async fn GET(req: Request) -> Result<Json<Quote>> {
    let id: usize = req.param("id")?;
    let text = QUOTES
        .get(id.wrapping_sub(1))
        .ok_or(Error::not_found("no such quote"))?;
    Ok(Json(Quote { id, text }))
}

#[derive(Deserialize)]
struct Vote {
    stars: u8,
}

// POST /api/quotes/1 with {"stars":5}.
pub async fn POST(req: Request) -> Result<Response> {
    let id: usize = req.param("id")?;
    let vote: Vote = req.json().await?;
    if vote.stars > 5 {
        return Err(Error::bad_request("at most 5 stars"));
    }
    Ok(Response::json(&json!({ "id": id, "stars": vote.stars })).status(201))
}
