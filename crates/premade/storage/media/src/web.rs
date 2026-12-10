use database::Uuid;
use router::{Request, Response, Router};
use user::{User, Users};
use utils::text::html_escape;
use utils::{Value, json_obj};

use crate::{Item, ItemKind, Library, LibraryKind, Media, MediaError};

/// Largest slice answered for one range request, and largest whole file sent without one.
const CHUNK: u64 = 8 * 1024 * 1024;
const WHOLE_FILE_MAX: u64 = 256 * 1024 * 1024;

/// Map a media error to an http response (shared with protocol bridges such as jellyfin).
pub fn err(e: MediaError) -> Response {
    match e {
        MediaError::NotFound => Response::not_found(),
        MediaError::Invalid(m) => Response::bad_request(m),
        MediaError::Storage(m) => Response::internal(m),
    }
}

pub(crate) fn me(users: &Users, req: &Request) -> Option<User> {
    users.from_request(req)
}

pub(crate) fn item_json(i: &Item) -> Value {
    json_obj! {"id" => i.id, "library_id" => i.library, "title" => i.title.as_str(), "kind" => i.kind.name(), "group" => i.group.as_str(), "subgroup" => i.subgroup.as_str(), "size" => i.size, "mime" => i.mime, "modified" => i.modified}
}

fn library_json(m: &Media, l: &Library) -> Value {
    let n = m.items(&l.id, false).map(|i| i.len()).unwrap_or(0);
    json_obj! {"id" => l.id, "name" => l.name.as_str(), "kind" => l.kind.name(), "items" => n}
}

/// Parse a single `bytes=` range against a file of `len` bytes. `None` means unsatisfiable.
pub(crate) fn parse_range(h: &str, len: u64) -> Option<(u64, u64)> {
    let spec = h.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || len == 0 {
        return None; // multiple ranges are not supported
    }
    let (a, b) = spec.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (len.saturating_sub(n.min(len)), len - 1)
        }
        (s, "") => (s.parse().ok()?, len - 1),
        (s, e) => (s.parse().ok()?, e.parse::<u64>().ok()?.min(len - 1)),
    };
    (start <= end && start < len).then_some((start, end.min(start + CHUNK - 1)))
}

/// Serve an item with range support (shared with protocol bridges such as jellyfin).
pub fn stream(m: &Media, id: &Uuid, req: &Request) -> Response {
    use std::io::{Read, Seek, SeekFrom};
    let (lib, item) = match m.item(id) {
        Ok(x) => x,
        Err(e) => return err(e),
    };
    let path = match m.file_path(&lib, &item) {
        Ok(p) => p,
        Err(e) => return err(e),
    };
    let Ok(mut f) = std::fs::File::open(&path) else {
        return Response::not_found();
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return Response::not_found();
    };
    let base = |r: Response| {
        r.header("Accept-Ranges", "bytes")
            .header("X-Content-Type-Options", "nosniff")
            .header("Cache-Control", "private, max-age=0")
    };
    let (start, end, partial) = match req.header("Range") {
        Some(h) => match parse_range(h, len) {
            Some((s, e)) => (s, e, true),
            None => {
                return base(Response::new(416)).header("Content-Range", format!("bytes */{len}"));
            }
        },
        None if len > WHOLE_FILE_MAX => (0, CHUNK.min(len) - 1, true),
        None => (0, len.saturating_sub(1), false),
    };
    let mut buf = vec![
        0u8;
        if len == 0 {
            0
        } else {
            (end - start + 1) as usize
        }
    ];
    if f.seek(SeekFrom::Start(start)).is_err() || f.read_exact(&mut buf).is_err() {
        return Response::internal("cannot read the file");
    }
    let r = Response::bytes(item.mime, buf);
    if partial {
        base(r.status(206)).header("Content-Range", format!("bytes {start}-{end}/{len}"))
    } else {
        base(r)
    }
}

fn hue(s: &str) -> u32 {
    s.bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32))
        % 360
}

const STYLE: &str = r#"
:root{color-scheme:dark}*{box-sizing:border-box}
body{margin:0;background:#141414;color:#e5e5e5;font-family:system-ui,sans-serif}
header{position:sticky;top:0;z-index:5;display:flex;gap:1.5rem;align-items:center;padding:.8rem 4%;background:linear-gradient(#000c,#0000)}
header a{color:#e5e5e5;text-decoration:none;font-size:.9rem}header .brand{color:#e50914;font-weight:800;font-size:1.4rem;letter-spacing:.05em}
.hero{padding:6rem 4% 4rem;margin-top:-3.2rem;min-height:55vh;display:flex;flex-direction:column;justify-content:flex-end;gap:.8rem}
.hero h1{font-size:clamp(2rem,6vw,4rem);margin:0;max-width:20ch}.hero p{margin:0;color:#b3b3b3}
.btn{display:inline-block;background:#fff;color:#000;padding:.6rem 1.6rem;border-radius:4px;font-weight:700;text-decoration:none;width:max-content}
h2{margin:1.6rem 4% .5rem;font-size:1.15rem}
.row{display:flex;gap:.5rem;overflow-x:auto;padding:.4rem 4% 1rem;scroll-snap-type:x proximity}
.card{flex:0 0 auto;width:10.5rem;aspect-ratio:2/3;border-radius:6px;padding:.7rem;display:flex;flex-direction:column;justify-content:flex-end;color:#fff;text-decoration:none;scroll-snap-align:start;transition:transform .15s}
.card:hover{transform:scale(1.07);z-index:2}.card span{font-weight:700;text-shadow:0 1px 3px #000;overflow-wrap:anywhere}.card small{color:#ddd}
.watch{padding:1rem 4%}video,audio{width:100%;max-height:78vh;background:#000}img.photo{max-width:100%;max-height:80vh}
.muted{color:#999}
"#;

fn page(title: &str, body: &str) -> Response {
    Response::html(format!("<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><header><a class=\"brand\" href=\"/media\">TUNIC</a><a href=\"/media\">Home</a></header>{body}</body></html>", html_escape(title)))
        .header("Content-Security-Policy", "default-src 'self'; style-src 'unsafe-inline'; media-src 'self'; img-src 'self' data:")
        .header("X-Content-Type-Options", "nosniff")
}

fn card(i: &Item, label: &str) -> String {
    let h = hue(&i.group);
    format!(
        "<a class=\"card\" href=\"/media/watch/{}\" style=\"background:linear-gradient(160deg,hsl({h} 55% 32%),hsl({} 60% 12%))\"><span>{}</span><small>{}</small></a>",
        i.id,
        (h + 40) % 360,
        html_escape(&i.title),
        html_escape(label)
    )
}

pub(crate) fn group_rows(items: &[Item]) -> String {
    let mut out = String::new();
    let mut groups: Vec<(&str, Vec<&Item>)> = vec![];
    for i in items {
        match groups.iter_mut().find(|(g, _)| *g == i.group) {
            Some((_, v)) => v.push(i),
            None => groups.push((&i.group, vec![i])),
        }
    }
    for (g, v) in groups {
        out.push_str(&format!("<h2>{}</h2><div class=\"row\">", html_escape(g)));
        for i in v {
            out.push_str(&card(i, &i.subgroup));
        }
        out.push_str("</div>");
    }
    out
}

/// `login`: where signed-out visitors are sent (the `user` feature's login page).
pub fn router(media: Media, users: Users, login: &str) -> Router {
    let login = login.to_string();
    macro_rules! authed {
        (|$m:ident, $me:ident, $req:ident| $body:expr) => {{
            let ($m, u) = (media.clone(), users.clone());
            let login = login.clone();
            move |$req: &Request| {
                let Some($me) = me(&u, $req) else {
                    return if $req.is_http()
                        && $req
                            .header("accept")
                            .is_some_and(|a| a.contains("text/html"))
                    {
                        Response::redirect(&login)
                    } else {
                        Response::unauthorized()
                    };
                };
                let _ = (&$m, &$me);
                $body
            }
        }};
    }

    let home = authed!(|m, me, req| {
        let libs = match m.libraries() {
            Ok(l) => l,
            Err(e) => return err(e),
        };
        if !req.is_http() {
            let p = element::Page::new("Media")
                .add(element::heading(1, "Media"))
                .add(element::list(libs.iter().map(|l| {
                    element::link(format!("/media/library/{}", l.id), l.name.clone())
                })));
            return Response::page(req, &p);
        }
        let mut body = String::new();
        let first = libs
            .iter()
            .find_map(|l| m.items(&l.id, false).ok().and_then(|i| i.first().cloned()));
        match &first {
            Some(i) => body.push_str(&format!("<div class=\"hero\" style=\"background:linear-gradient(90deg,#141414 10%,hsl({} 50% 22%))\"><h1>{}</h1><p>{}</p><a class=\"btn\" href=\"/media/watch/{}\">&#9654; Play</a></div>", hue(&i.group), html_escape(&i.title), html_escape(&i.group), i.id)),
            None => body.push_str("<div class=\"hero\"><h1>Nothing here yet</h1><p>An administrator adds a library: a directory of movies, shows or music.</p></div>"),
        }
        for l in &libs {
            if let Ok(items) = m.items(&l.id, false) {
                body.push_str(&format!(
                    "<h2 class=\"muted\">{} &middot; {}</h2>",
                    html_escape(&l.name),
                    l.kind.name()
                ));
                body.push_str(&group_rows(&items));
            }
        }
        page("Media", &body)
    });

    let library_page = authed!(|m, me, req| {
        let Some(id) = req.param("id").and_then(Uuid::parse) else {
            return Response::not_found();
        };
        match (m.library(&id), m.items(&id, false)) {
            (Ok(l), Ok(items)) => page(
                &l.name,
                &format!(
                    "<h2 style=\"margin-top:5rem\">{}</h2>{}",
                    html_escape(&l.name),
                    group_rows(&items)
                ),
            ),
            (Err(e), _) | (_, Err(e)) => err(e),
        }
    });

    let watch = authed!(|m, me, req| {
        let Some(id) = req.param("id").and_then(Uuid::parse) else {
            return Response::not_found();
        };
        let (_, i) = match m.item(&id) {
            Ok(x) => x,
            Err(e) => return err(e),
        };
        let src = format!("/media/stream/{}", i.id);
        let player = match i.kind {
            ItemKind::Video => {
                format!("<video controls autoplay preload=\"metadata\" src=\"{src}\"></video>")
            }
            ItemKind::Audio => format!("<audio controls autoplay src=\"{src}\"></audio>"),
            ItemKind::Photo => format!(
                "<img class=\"photo\" src=\"{src}\" alt=\"{}\">",
                html_escape(&i.title)
            ),
        };
        page(
            &i.title,
            &format!(
                "<div class=\"watch\" style=\"margin-top:3.5rem\">{player}<h1>{}</h1><p class=\"muted\">{} {}</p></div>",
                html_escape(&i.title),
                html_escape(&i.group),
                html_escape(&i.subgroup)
            ),
        )
    });

    let stream_route = authed!(|m, me, req| match req.param("id").and_then(Uuid::parse) {
        Some(id) => stream(&m, &id, req),
        None => Response::not_found(),
    });

    let libs = authed!(|m, me, req| match m.libraries() {
        Ok(l) => Response::json(
            &json_obj! {"libraries" => l.iter().map(|x| library_json(&m, x)).collect::<Vec<_>>()}
        ),
        Err(e) => err(e),
    });

    let items = authed!(|m, me, req| {
        let Some(id) = req.param("id").and_then(Uuid::parse) else {
            return Response::not_found();
        };
        let all = match m.items(&id, req.query_param("rescan").is_some() && me.is_admin) {
            Ok(i) => i,
            Err(e) => return err(e),
        };
        let q = req.query_param("q").map(|s| s.to_lowercase());
        let group = req.query_param("group");
        let list: Vec<Value> = all
            .iter()
            .filter(|i| group.is_none_or(|g| i.group == g))
            .filter(|i| {
                q.as_ref()
                    .is_none_or(|q| i.title.to_lowercase().contains(q))
            })
            .map(item_json)
            .collect();
        Response::json(&json_obj! {"items" => list})
    });

    let add = authed!(|m, me, req| {
        if !me.is_admin {
            return Response::forbidden();
        }
        let v = match req.json() {
            Ok(v) => v,
            Err(e) => return Response::bad_request(e),
        };
        let kind = v
            .get("kind")
            .and_then(|k| k.as_str())
            .and_then(LibraryKind::parse)
            .unwrap_or(LibraryKind::Mixed);
        match m.add_library(
            v.get("name").and_then(|n| n.as_str()).unwrap_or(""),
            v.get("path").and_then(|n| n.as_str()).unwrap_or(""),
            kind,
        ) {
            Ok(l) => Response::json(&library_json(&m, &l)).status(201),
            Err(e) => err(e),
        }
    });

    let del = authed!(|m, me, req| {
        if !me.is_admin {
            return Response::forbidden();
        }
        match req
            .param("id")
            .and_then(Uuid::parse)
            .map(|id| m.remove_library(&id))
        {
            Some(Ok(true)) => Response::ok_msg("removed"),
            Some(Ok(false)) | None => Response::not_found(),
            Some(Err(e)) => err(e),
        }
    });

    Router::new()
        .get("/media", home)
        .tag("media/authed")
        .get("/media/library/:id", library_page)
        .tag("media/authed")
        .get("/media/watch/:id", watch)
        .tag("media/authed")
        .get("/media/stream/:id", stream_route)
        .tag("media/stream")
        .get("/media/api/libraries", libs)
        .post("/media/api/libraries", add)
        .get("/media/api/libraries/:id/items", items)
        .delete("/media/api/libraries/:id", del)
        .tagged("media/apis")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::tree;
    use database::Database;
    use router::Method;

    fn setup() -> (Router, Media, Users, std::path::PathBuf) {
        let db = Database::memory();
        let users = Users::with_config(
            db.scope("user").unwrap(),
            user::UsersConfig {
                password_iterations: 50,
                ..Default::default()
            },
        )
        .unwrap();
        users.create_user("root", "root password", true).unwrap();
        users
            .create_user("viewer", "viewer password", false)
            .unwrap();
        let m = Media::new(db.scope("media").unwrap()).unwrap();
        let root = tree();
        (
            router(m.clone(), users.clone(), "/user/login"),
            m,
            users,
            root,
        )
    }
    fn cookie(u: &Users, n: &str, p: &str) -> String {
        format!("session_id={}", u.login(n, p).unwrap().1.id)
    }
    fn call(r: &Router, c: &str, m: Method, t: &str, body: &str, h: &[(&str, &str)]) -> Response {
        let mut req = Request::new(m, t).with_header("Cookie", c);
        req.body = body.as_bytes().to_vec();
        for (k, v) in h {
            req = req.with_header(k, v);
        }
        r.handle(req)
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-3", 16), Some((0, 3)));
        assert_eq!(parse_range("bytes=4-", 16), Some((4, 15)));
        assert_eq!(parse_range("bytes=-4", 16), Some((12, 15)));
        assert_eq!(parse_range("bytes=10-999", 16), Some((10, 15)));
        assert_eq!(parse_range("bytes=20-30", 16), None);
        assert_eq!(parse_range("bytes=5-2", 16), None);
        assert_eq!(parse_range("bytes=0-1,4-5", 16), None);
        assert_eq!(parse_range("items=0-1", 16), None);
        assert_eq!(parse_range("bytes=0-1", 0), None);
    }

    #[test]
    fn libraries_pages_and_streaming() {
        let (r, m, u, root) = setup();
        let (admin, viewer) = (
            cookie(&u, "root", "root password"),
            cookie(&u, "viewer", "viewer password"),
        );
        assert_eq!(r.handle(Request::get("/media/api/libraries")).status, 401);
        assert_eq!(
            r.handle(Request::get("/media").with_header("accept", "text/html"))
                .status,
            302,
            "signed-out visitors are sent to log in"
        );

        let body = format!(
            r#"{{"name":"Shows","path":"{}","kind":"shows"}}"#,
            root.join("Shows").display()
        );
        assert_eq!(
            call(
                &r,
                &viewer,
                Method::Post,
                "/media/api/libraries",
                &body,
                &[]
            )
            .status,
            403,
            "only admins add libraries"
        );
        let made = call(&r, &admin, Method::Post, "/media/api/libraries", &body, &[]);
        assert_eq!(made.status, 201, "{}", made.body_str());
        let lib = made
            .json_body()
            .unwrap()
            .get("id")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();

        let items = call(
            &r,
            &viewer,
            Method::Get,
            &format!("/media/api/libraries/{lib}/items?q=e01"),
            "",
            &[],
        )
        .json_body()
        .unwrap();
        assert_eq!(items.get("items").unwrap().as_array().unwrap().len(), 2);

        let home = call(
            &r,
            &viewer,
            Method::Get,
            "/media",
            "",
            &[("accept", "text/html")],
        );
        let html = home.body_str();
        assert!(
            home.status == 200
                && html.contains("Space Show")
                && html.contains("class=\"card\"")
                && html.contains("Play"),
            "{html}"
        );
        assert!(home.headers.get("Content-Security-Policy").is_some());

        let id = items.get("items").unwrap().as_array().unwrap()[0]
            .get("id")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            call(
                &r,
                &viewer,
                Method::Get,
                &format!("/media/watch/{id}"),
                "",
                &[]
            )
            .body_str()
            .contains("<video")
        );
        let full = call(
            &r,
            &viewer,
            Method::Get,
            &format!("/media/stream/{id}"),
            "",
            &[],
        );
        assert_eq!((full.status, full.body.len()), (200, 16));
        let part = call(
            &r,
            &viewer,
            Method::Get,
            &format!("/media/stream/{id}"),
            "",
            &[("Range", "bytes=2-5")],
        );
        assert_eq!(part.status, 206);
        assert_eq!(part.body, b"2345");
        assert_eq!(part.headers.get("Content-Range"), Some("bytes 2-5/16"));
        assert_eq!(
            call(
                &r,
                &viewer,
                Method::Get,
                &format!("/media/stream/{id}"),
                "",
                &[("Range", "bytes=99-")]
            )
            .status,
            416
        );
        // clients can only name ids, never paths
        assert_eq!(
            call(
                &r,
                &viewer,
                Method::Get,
                "/media/stream/..%2F..%2Fetc%2Fpasswd",
                "",
                &[]
            )
            .status,
            404
        );
        assert_eq!(
            call(
                &r,
                &viewer,
                Method::Delete,
                &format!("/media/api/libraries/{lib}"),
                "",
                &[]
            )
            .status,
            403
        );
        assert_eq!(
            call(
                &r,
                &admin,
                Method::Delete,
                &format!("/media/api/libraries/{lib}"),
                "",
                &[]
            )
            .status,
            200
        );
        assert_eq!(m.libraries().unwrap().len(), 0);
        std::fs::remove_dir_all(root).ok();
    }
}
