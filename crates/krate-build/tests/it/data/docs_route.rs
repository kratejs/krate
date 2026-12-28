// The code of docs/features/rust-api-routes.md in one file.
use std::time::Duration;

use krate::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct User {
    id: u64,
    name: String,
}

async fn find(id: u64) -> Result<Option<User>> {
    match id {
        0 => Err(Error::new(404, "no such user")),
        1 => Err(Error::new(429u16, format!("slow down, {id}"))),
        2 => Err(Error::bad_request("bad")),
        3 => Err(Error::unauthorized("who")),
        4 => Err(Error::forbidden("no")),
        5 => Err(Error::conflict("taken")),
        6 => Err(std::io::Error::other("x").into()),
        7 => Err(Error::internal("plain text")),
        _ => Ok(Some(User { id, name: "a".into() })),
    }
}

/// A status that is only known when it runs, as code written before had it.
fn answered(status: u16, message: &'static str) -> Error {
    let e = Error::new(status, message);
    assert_eq!(e.status(), StatusCode::from_u16(status).unwrap());
    assert_eq!(e.message(), message);
    e
}

pub async fn GET(req: Request) -> Result<Json<User>> {
    let id: u64 = req.param("id")?;
    let user = find(id).await?.ok_or(Error::not_found("no such user"))?;
    Ok(Json(user))
}

pub async fn PUT(req: Request) -> Result<Response> {
    let page: u32 = req.query("page")?.unwrap_or(1);
    let user: User = req.json().await?;
    if page > 9 {
        return Err(answered(418, "tea"));
    }
    let _db = krate::state::<crate::_state::State>().db;
    let session = Cookie::new("session", "t").http_only().secure().same_site("Lax").max_age(3600);
    Ok(Response::json(&user).status(201).header("x-saved", "yes").cookie(session))
}

pub async fn DELETE() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    krate::spawn(async { Ok(()) });
    krate::revalidate_path("/blog").await?;
    Err(Error::new(410, "gone").into())
}

pub fn OPTIONS() -> Result<String> {
    Ok(std::fs::read_to_string("data/motd.txt")?)
}

pub async fn PATCH() -> Response {
    Response::events(|events| async move {
        loop {
            events.send(Event::json(&json!({ "a": 1 }))?.name("stats")).await?;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}

pub async fn POST() -> Response {
    Response::stream("text/csv", |out| async move {
        out.send("id,name\n").await?;
        out.send(format!("{},{}\n", 1, "a")).await?;
        Ok(())
    })
}
