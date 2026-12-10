//! A **subset** of the Jellyfin HTTP API, so that Jellyfin clients can sign in, list libraries and
//! items, and play files directly.
//!
//! Implemented: `GET /System/Info/Public`, `GET /System/Ping`, `POST /Users/AuthenticateByName`,
//! `GET /Users/Me`, `GET /Users/:id/Views` and `GET /UserViews`, `GET /Users/:id/Items` and
//! `GET /Items` (`ParentId`, `SearchTerm`, `IncludeItemTypes`), `GET /Items/:id`, and direct streaming
//! (`/Items/:id/Download`, `/Videos/:id/stream`, `/Audio/:id/stream`).
//!
//! Not implemented: transcoding, subtitles, images/posters, playback reporting, sessions, websockets,
//! user data (watched/favourites). It has been exercised by this crate's tests, not with real
//! Jellyfin clients, so expect that some clients need more than this.
//!
//! The access token is a tunic login session; it is accepted as `X-Emby-Token`, `X-MediaBrowser-Token`,
//! `api_key=`, or `Token="..."` in the `Authorization: MediaBrowser ...` header.

use database::Uuid;
use router::{Request, Response, Router};
use user::{User, Users};
use utils::{Value, json_obj};

use std::sync::{Arc, RwLock};

use media::{Item, ItemKind, Library, LibraryKind, Media, err, stream};

const SERVER_ID: &str = "7475 6e69 6320 6d65 6469 6120 7365 7276";

fn server_id() -> String {
    SERVER_ID.replace(' ', "")
}

/// Jellyfin writes ids as 32 hex digits without dashes.
fn jf_id(u: &Uuid) -> String {
    u.to_string().replace('-', "")
}

fn parse_id(s: &str) -> Option<Uuid> {
    if s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        Uuid::parse(&format!(
            "{}-{}-{}-{}-{}",
            &s[0..8],
            &s[8..12],
            &s[12..16],
            &s[16..20],
            &s[20..32]
        ))
    } else {
        Uuid::parse(s)
    }
}

fn token(req: &Request) -> Option<String> {
    if let Some(t) = req
        .header("X-Emby-Token")
        .or_else(|| req.header("X-MediaBrowser-Token"))
        .or_else(|| req.query_param("api_key"))
        .or_else(|| req.query_param("ApiKey"))
    {
        return Some(t.to_string());
    }
    let auth = req
        .header("X-Emby-Authorization")
        .or_else(|| req.header("Authorization"))?;
    let rest = auth.split_once("Token=\"")?.1;
    Some(rest.split('"').next()?.to_string())
}

fn user_of(users: &Users, req: &Request) -> Option<User> {
    if let Some(t) = token(req) {
        return users.session_user(&parse_id(&t)?);
    }
    users.from_request(req)
}

fn user_json(u: &User) -> Value {
    json_obj! {"Name" => u.username.as_str(), "ServerId" => server_id(), "Id" => jf_id(&u.id), "HasPassword" => true, "HasConfiguredPassword" => true,
    "Policy" => json_obj! {"IsAdministrator" => u.is_admin, "IsDisabled" => false, "EnableMediaPlayback" => true}}
}

fn library_json(l: &Library) -> Value {
    let ct = match l.kind {
        LibraryKind::Movies => "movies",
        LibraryKind::Shows => "tvshows",
        LibraryKind::Music => "music",
        LibraryKind::Photos => "homevideos",
        LibraryKind::Mixed => "mixed",
    };
    json_obj! {"Name" => l.name.as_str(), "ServerId" => server_id(), "Id" => jf_id(&l.id), "Type" => "CollectionFolder", "CollectionType" => ct, "IsFolder" => true}
}

fn item_json(i: &Item, lib: Option<LibraryKind>) -> Value {
    let ty = match (i.kind, lib) {
        (ItemKind::Video, Some(LibraryKind::Shows)) => "Episode",
        (ItemKind::Video, _) => "Movie",
        (ItemKind::Audio, _) => "Audio",
        (ItemKind::Photo, _) => "Photo",
    };
    let media_type = match i.kind {
        ItemKind::Video => "Video",
        ItemKind::Audio => "Audio",
        ItemKind::Photo => "Photo",
    };
    json_obj! {"Name" => i.title.as_str(), "ServerId" => server_id(), "Id" => jf_id(&i.id), "ParentId" => jf_id(&i.library), "Type" => ty, "MediaType" => media_type,
    "IsFolder" => false, "SeriesName" => i.group.as_str(), "SeasonName" => i.subgroup.as_str(), "Container" => i.rel_path.rsplit('.').next().unwrap_or(""), "Size" => i.size}
}

fn list(items: Vec<Value>) -> Response {
    let n = items.len();
    Response::json(&json_obj! {"Items" => items, "TotalRecordCount" => n, "StartIndex" => 0})
}

/// The server name shown to clients, changeable while running.
pub type ServerName = Arc<RwLock<String>>;

pub fn routes(media: Media, users: Users) -> Router {
    routes_named(media, users, Arc::new(RwLock::new("Tunic".to_string())))
}

pub fn routes_named(media: Media, users: Users, name: ServerName) -> Router {
    macro_rules! authed {
        (|$m:ident, $me:ident, $req:ident| $body:expr) => {{
            let ($m, u) = (media.clone(), users.clone());
            move |$req: &Request| {
                let Some($me) = user_of(&u, $req) else {
                    return Response::unauthorized();
                };
                let _ = (&$m, &$me);
                $body
            }
        }};
    }

    let info = move |_: &Request| {
        let server_name = name.read().map(|n| n.clone()).unwrap_or_else(|_| "Tunic".into());
        Response::json(
            &json_obj! {"ServerName" => server_name, "Version" => "10.9.0", "ProductName" => "Tunic Media (Jellyfin API subset)", "Id" => server_id(), "StartupWizardCompleted" => true, "LocalAddress" => ""},
        )
    };
    let ping = |_: &Request| Response::text("Tunic");

    let u = users.clone();
    let auth = move |req: &Request| {
        let v = match req.json() {
            Ok(v) => v,
            Err(e) => return Response::bad_request(e),
        };
        let name = v
            .get("Username")
            .or_else(|| v.get("username"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let pw = v
            .get("Pw")
            .or_else(|| v.get("Password"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        match u.login(name, pw) {
            Ok((user, session)) => Response::json(
                &json_obj! {"User" => user_json(&user), "AccessToken" => jf_id(&session.id), "ServerId" => server_id()},
            ),
            Err(_) => Response::unauthorized(),
        }
    };

    let whoami = authed!(|m, me, req| Response::json(&user_json(&me)));

    let views = authed!(|m, me, req| match m.libraries() {
        Ok(l) => list(l.iter().map(library_json).collect()),
        Err(e) => err(e),
    });

    let items = authed!(|m, me, req| {
        let libs = match m.libraries() {
            Ok(l) => l,
            Err(e) => return err(e),
        };
        let parent = req
            .query_param("ParentId")
            .or_else(|| req.query_param("parentId"))
            .and_then(parse_id);
        let search = req.query_param("SearchTerm").map(|s| s.to_lowercase());
        let types: Vec<String> = req
            .query_param("IncludeItemTypes")
            .map(|t| t.split(',').map(|s| s.to_string()).collect())
            .unwrap_or_default();
        if parent.is_none()
            && search.is_none()
            && types.is_empty()
            && req.query_param("Recursive").is_none()
        {
            return list(libs.iter().map(library_json).collect());
        }
        let mut out = vec![];
        for l in libs.iter().filter(|l| parent.is_none_or(|p| p == l.id)) {
            for i in m.items(&l.id, false).unwrap_or_default().iter() {
                if search
                    .as_ref()
                    .is_some_and(|s| !i.title.to_lowercase().contains(s))
                {
                    continue;
                }
                let j = item_json(i, Some(l.kind));
                if !types.is_empty()
                    && !types
                        .iter()
                        .any(|t| j.get("Type").and_then(|x| x.as_str()) == Some(t.as_str()))
                {
                    continue;
                }
                out.push(j);
            }
        }
        let start = req
            .query_param("StartIndex")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0usize);
        let limit = req
            .query_param("Limit")
            .and_then(|s| s.parse().ok())
            .unwrap_or(500usize)
            .min(5000);
        list(out.into_iter().skip(start).take(limit).collect())
    });

    let one = authed!(|m, me, req| match req
        .param("id")
        .and_then(parse_id)
        .map(|id| (m.item(&id), m.library(&id)))
    {
        Some((Ok((l, i)), _)) => Response::json(&item_json(&i, Some(l.kind))),
        Some((_, Ok(l))) => Response::json(&library_json(&l)),
        _ => Response::not_found(),
    });

    let play = authed!(|m, me, req| match req.param("id").and_then(parse_id) {
        Some(id) => stream(&m, &id, req),
        None => Response::not_found(),
    });
    let play2 = play.clone();
    let play3 = play.clone();

    Router::new()
        .get("/System/Info/Public", info)
        .get("/System/Ping", ping)
        .post("/Users/AuthenticateByName", auth)
        .get("/Users/Me", whoami)
        .get("/UserViews", views.clone())
        .get("/Users/:uid/Views", views)
        .get("/Items", items.clone())
        .get("/Users/:uid/Items", items)
        .get("/Items/:id", one)
        .get("/Items/:id/Download", play)
        .get("/Videos/:id/stream", play2)
        .get("/Audio/:id/stream", play3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;
    use router::Method;
    use std::path::PathBuf;

    fn tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!("tunic-jellyfin-{}", Uuid::new_v4()));
        for f in [
            "Shows/Space Show/Season 1/e01.mkv",
            "Shows/Space Show/Season 1/e02.mkv",
            "Shows/Space Show/Season 2/e01.mkv",
            "Music/Band/Album One/01 intro.flac",
            "Music/Band/Album One/02 song.mp3",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"0123456789abcdef").unwrap();
        }
        root
    }

    #[test]
    fn jellyfin_flow() {
        let db = Database::memory();
        let users = Users::with_config(
            db.scope("user").unwrap(),
            user::UsersConfig {
                password_iterations: 50,
                ..Default::default()
            },
        )
        .unwrap();
        users.create_user("kim", "kims password", false).unwrap();
        let m = Media::new(db.scope("media").unwrap()).unwrap();
        let root = tree();
        m.add_library(
            "Shows",
            root.join("Shows").to_str().unwrap(),
            LibraryKind::Shows,
        )
        .unwrap();
        m.add_library(
            "Music",
            root.join("Music").to_str().unwrap(),
            LibraryKind::Music,
        )
        .unwrap();
        let r = routes(m, users);

        assert_eq!(
            r.handle(Request::get("/System/Info/Public"))
                .json_body()
                .unwrap()
                .get("Id")
                .unwrap()
                .as_str()
                .unwrap()
                .len(),
            32
        );
        assert_eq!(r.handle(Request::get("/UserViews")).status, 401);
        let mut bad = Request::new(Method::Post, "/Users/AuthenticateByName");
        bad.body = br#"{"Username":"kim","Pw":"wrong"}"#.to_vec();
        assert_eq!(r.handle(bad).status, 401);
        let mut login = Request::new(Method::Post, "/Users/AuthenticateByName");
        login.body = br#"{"Username":"kim","Pw":"kims password"}"#.to_vec();
        let token = r
            .handle(login)
            .json_body()
            .unwrap()
            .get("AccessToken")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(token.len(), 32);

        let get = |t: &str| {
            r.handle(Request::get(t).with_header(
                "Authorization",
                &format!("MediaBrowser Client=\"x\", Device=\"y\", Token=\"{token}\""),
            ))
        };
        let views = get("/UserViews").json_body().unwrap();
        let v = views.get("Items").unwrap().as_array().unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(
            v[0].get("CollectionType").and_then(|x| x.as_str()),
            Some("music")
        );
        let shows = v
            .iter()
            .find(|x| x.get("Name").and_then(|n| n.as_str()) == Some("Shows"))
            .unwrap();
        let pid = shows.get("Id").unwrap().as_str().unwrap();
        let items = get(&format!(
            "/Users/anything/Items?ParentId={pid}&IncludeItemTypes=Episode"
        ))
        .json_body()
        .unwrap();
        let eps = items.get("Items").unwrap().as_array().unwrap();
        assert_eq!(eps.len(), 3);
        assert_eq!(eps[0].get("Type").unwrap().as_str(), Some("Episode"));
        let id = eps[0].get("Id").unwrap().as_str().unwrap();
        assert_eq!(get(&format!("/Items/{id}")).status, 200);
        let dl = r.handle(
            Request::get(&format!("/Videos/{id}/stream?api_key={token}"))
                .with_header("Range", "bytes=0-3"),
        );
        assert_eq!((dl.status, dl.body.len()), (206, 4));
        assert_eq!(
            get("/Items?SearchTerm=intro")
                .json_body()
                .unwrap()
                .get("TotalRecordCount")
                .unwrap()
                .as_i64(),
            Some(1)
        );
        assert_eq!(
            r.handle(Request::get(&format!(
                "/Items/{id}/Download?api_key=00000000000000000000000000000000"
            )))
            .status,
            401
        );
        std::fs::remove_dir_all(root).ok();
    }
}
