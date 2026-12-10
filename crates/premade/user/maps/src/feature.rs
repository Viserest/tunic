use std::fmt::Write;

use database::{ContextDb, Record, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user};
use utils::{Context, Setting, Value, json_obj, unix_now};

use crate::osm::OsmNode;
use crate::route::{Mode, Route};
use crate::{Maps, Report};

pub trait ContextMaps {
    fn maps(&self, who: &str) -> Result<Maps, String>;
}
impl ContextMaps for Context {
    fn maps(&self, who: &str) -> Result<Maps, String> {
        self.get::<Maps>().ok_or_else(|| format!("`{who}` needs the `maps` feature"))
    }
}

pub struct MapsFeature;

impl FeatureTrait for MapsFeature {
    fn name(&self) -> &str {
        "maps"
    }
    fn description(&self) -> &str {
        "OpenStreetMap data, routing, live reports, shared markers and tracks"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("maps.scope", Some("maps"), "database scope this feature stores its data in"),
            Setting::list("maps.osm-files", "`.osm` files to import on start (skipped when a map with that file name exists)"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("maps")?;
        let m = Maps::new(ctx.scope("maps", "maps")?).map_err(|e| e.to_string())?;
        for f in ctx.config.list("maps.osm-files") {
            let name = std::path::Path::new(&f).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.clone());
            if m.sources.find(|s| s.name == name).map_err(|e| e.to_string())?.is_empty() {
                let xml = std::fs::read_to_string(&f).map_err(|e| format!("maps.osm-files {f}: {e}"))?;
                m.import(&name, &xml).map_err(|e| format!("maps.osm-files {f}: {e}"))?;
            }
        }
        ctx.provide(m);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Maps>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => ui(m, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Maps>(), ctx.get::<Users>()) {
            (Some(m), Some(u)) => api(m, u),
            _ => Router::new(),
        }
    }
}

fn params(req: &Request) -> Value {
    if let Ok(v) = req.json() {
        return v;
    }
    let mut o = Value::object();
    for (k, v) in req.form() {
        o.set(k, v);
    }
    o
}

fn num(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::Str(s) => s.trim().parse().ok(),
        x => x.as_f64(),
    }
}

fn q_num(req: &Request, k: &str) -> Option<f64> {
    req.query_param(k).and_then(|s| s.trim().parse().ok())
}

/// `"lat,lon"`.
fn q_point(req: &Request, k: &str) -> Option<(f64, f64)> {
    let (a, b) = req.query_param(k)?.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn uuids(v: &Value, k: &str) -> Vec<Uuid> {
    v.get(k).and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().and_then(Uuid::parse)).collect()).unwrap_or_default()
}

fn node_json(n: &OsmNode) -> Value {
    let mut tags = Value::object();
    let mut keys: Vec<_> = n.tags.iter().collect();
    keys.sort();
    for (k, v) in keys {
        tags.set(k.as_str(), v.as_str());
    }
    json_obj! {"id" => n.id.to_string(), "lat" => n.lat, "lon" => n.lon, "tags" => tags}
}

fn route_json(r: &Route) -> Value {
    let pts: Vec<Value> = r.points.iter().map(|p| Value::from(vec![p.0, p.1])).collect();
    let steps: Vec<Value> = r.steps.iter().map(|s| json_obj! {"road" => s.road.as_str(), "distance_m" => s.distance_m}).collect();
    json_obj! {"distance_m" => r.distance_m, "duration_s" => r.duration_s, "points" => pts, "steps" => steps}
}

fn esc(s: &str) -> String {
    element::escape(s)
}

/// An inline SVG of the map data with reports, markers and (optionally) a route.
pub fn svg(maps: &Maps, reports: &[Report], markers: &[(f64, f64, String)], route: Option<&Route>) -> String {
    const W: f64 = 800.0;
    const H: f64 = 500.0;
    maps.with_state(|s| {
        let Some((min_lat, min_lon, max_lat, max_lon)) = s.data.bounds() else {
            return "<svg viewBox=\"0 0 800 500\" width=\"100%\"><text x=\"20\" y=\"40\">No map data imported yet.</text></svg>".to_string();
        };
        let kx = ((min_lat + max_lat) / 2.0).to_radians().cos().max(0.01);
        let (dx, dy) = (((max_lon - min_lon) * kx).max(1e-9), (max_lat - min_lat).max(1e-9));
        let scale = ((W - 20.0) / dx).min((H - 20.0) / dy);
        let pt = |lat: f64, lon: f64| (10.0 + (lon - min_lon) * kx * scale, H - 10.0 - (lat - min_lat) * scale);
        let mut o = format!("<svg viewBox=\"0 0 {W} {H}\" width=\"100%\" role=\"img\" aria-label=\"map\" style=\"background:#f6f4ee\">");
        for w in s.data.ways.iter().filter(|w| w.tag("highway").is_some()).take(5000) {
            let pts: Vec<String> = w.nodes.iter().filter_map(|id| s.data.nodes.get(id)).map(|n| {
                let (x, y) = pt(n.lat, n.lon);
                format!("{x:.1},{y:.1}")
            }).collect();
            if pts.len() > 1 {
                let wd = if matches!(w.tag("highway"), Some("motorway" | "trunk" | "primary")) { 3 } else { 1.5 as i32 };
                let _ = write!(o, "<polyline points=\"{}\" fill=\"none\" stroke=\"#888\" stroke-width=\"{wd}\"/>", pts.join(" "));
            }
        }
        if let Some(r) = route {
            let pts: Vec<String> = r.points.iter().map(|p| {
                let (x, y) = pt(p.0, p.1);
                format!("{x:.1},{y:.1}")
            }).collect();
            let _ = write!(o, "<polyline points=\"{}\" fill=\"none\" stroke=\"#1769e0\" stroke-width=\"4\"/>", pts.join(" "));
        }
        for r in reports {
            let (x, y) = pt(r.lat, r.lon);
            let colour = match r.kind.as_str() {
                "closure" => "#c0392b",
                "police" => "#2c3e9c",
                "accident" => "#e67e22",
                _ => "#d4a017",
            };
            let _ = write!(o, "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"6\" fill=\"{colour}\"><title>{}: {}</title></circle>", esc(&r.kind), esc(&r.note));
        }
        for (lat, lon, name) in markers {
            let (x, y) = pt(*lat, *lon);
            let _ = write!(o, "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"10\" height=\"10\" fill=\"#2e8b57\"><title>{}</title></rect>", x - 5.0, y - 5.0, esc(name));
        }
        o.push_str("</svg>");
        o
    })
}

fn dist(m: f64) -> String {
    if m >= 1000.0 { format!("{:.1} km", m / 1000.0) } else { format!("{m:.0} m") }
}

/// Map page and route page. Mounted at `/maps`.
pub fn ui(maps: Maps, users: Users) -> Router {
    let (m, u) = (maps.clone(), users.clone());
    let index = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let now = unix_now();
        let reports = m.active_reports(now);
        let markers = m.markers_for(&me);
        let (nodes, ways, graph_nodes) = m.with_state(|s| (s.data.nodes.len(), s.data.ways.len(), s.graph.nodes()));
        let rep_rows: Vec<Vec<String>> = reports.iter().map(|r| vec![r.kind.clone(), format!("{:.5}, {:.5}", r.lat, r.lon), r.note.clone(), format!("{} / {}", r.confirmations.len(), r.denials.len()), format!("{} min", r.expires_at.saturating_sub(now) / 60)]).collect();
        let mk_rows: Vec<Vec<String>> = markers.iter().map(|k| vec![k.name.clone(), k.kind.clone(), format!("{:.5}, {:.5}", k.lat, k.lon), k.note.clone()]).collect();
        let pts: Vec<(f64, f64, String)> = markers.iter().map(|k| (k.lat, k.lon, k.name.clone())).collect();
        let p = Page::new("Maps")
            .add(heading(1, "Maps"))
            .add(text(format!("{nodes} nodes, {ways} ways, {graph_nodes} road junctions. Route: /maps/route?from=LAT,LON&to=LAT,LON")))
            .raw(svg(&m, &reports, &pts, None))
            .add(heading(2, "Live reports"))
            .add(table(["Kind", "Where", "Note", "Confirm / deny", "Expires in"], rep_rows))
            .add(heading(2, "Markers"))
            .add(table(["Name", "Kind", "Where", "Note"], mk_rows));
        Response::page(req, &p)
    };
    let (m, u) = (maps, users);
    let route = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let (Some(from), Some(to)) = (q_point(req, "from"), q_point(req, "to")) else {
            return Response::bad_request("`from` and `to` are required as lat,lon");
        };
        let Some(mode) = Mode::parse(req.query_param("mode").unwrap_or("")) else {
            return Response::bad_request("`mode` is time or distance");
        };
        let r = match m.route(from, to, mode) {
            Ok(r) => r,
            Err(e) => return Response::error(404, e),
        };
        let rows: Vec<Vec<String>> = r.steps.iter().map(|s| vec![s.road.clone(), dist(s.distance_m)]).collect();
        let pts: Vec<(f64, f64, String)> = m.markers_for(&me).iter().map(|k| (k.lat, k.lon, k.name.clone())).collect();
        let p = Page::new("Route")
            .add(heading(1, "Route"))
            .add(text(format!("{} in {:.0} min", dist(r.distance_m), (r.duration_s / 60.0).ceil())))
            .raw(svg(&m, &m.active_reports(unix_now()), &pts, Some(&r)))
            .add(table(["Road", "Distance"], rows));
        Response::page(req, &p)
    };
    Router::new().get("/", index).tag("maps/authed").get("/route", route).tag("maps/authed")
}

/// json endpoints. Mounted at `/maps`.
pub fn api(maps: Maps, users: Users) -> Router {
    let (m, u) = (maps.clone(), users.clone());
    let import = move |req: &Request| {
        match u.from_request(req) {
            None => return Response::unauthorized(),
            Some(me) if !me.is_admin => return Response::forbidden(),
            Some(_) => {}
        }
        // raw xml or {"name": .., "xml": ..}
        let (name, xml) = match req.json() {
            Ok(b) => (b.get("name").and_then(|v| v.as_str()).unwrap_or("import").to_string(), b.get("xml").and_then(|v| v.as_str()).unwrap_or("").to_string()),
            Err(_) => (req.query_param("name").unwrap_or("import").to_string(), req.body_str().unwrap_or("").to_string()),
        };
        match m.import(&name, &xml) {
            Ok((n, w)) => Response::json(&json_obj! {"nodes" => n, "ways" => w}).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let stats = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let (n, w, g, e) = m.with_state(|s| (s.data.nodes.len(), s.data.ways.len(), s.graph.nodes(), s.graph.edges()));
        Response::json(&json_obj! {"nodes" => n, "ways" => w, "road_nodes" => g, "road_edges" => e, "active_reports" => m.active_reports(unix_now()).len()})
    };
    let (m, u) = (maps.clone(), users.clone());
    let bbox = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let (Some(a), Some(b), Some(c), Some(d)) = (q_num(req, "min_lat"), q_num(req, "min_lon"), q_num(req, "max_lat"), q_num(req, "max_lon")) else {
            return Response::bad_request("min_lat, min_lon, max_lat and max_lon are required");
        };
        let nodes: Vec<Value> = m.bbox(a, b, c, d).iter().take(5000).map(node_json).collect();
        Response::json(&json_obj! {"nodes" => nodes})
    };
    let (m, u) = (maps.clone(), users.clone());
    let nearest = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let (Some(lat), Some(lon)) = (q_num(req, "lat"), q_num(req, "lon")) else {
            return Response::bad_request("lat and lon are required");
        };
        match m.nearest(lat, lon) {
            Some((n, d)) => Response::json(&json_obj! {"node" => node_json(&n), "distance_m" => d}),
            None => Response::error(404, "no map data"),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let route = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let (Some(from), Some(to)) = (q_point(req, "from"), q_point(req, "to")) else {
            return Response::bad_request("`from` and `to` are required as lat,lon");
        };
        let Some(mode) = Mode::parse(req.query_param("mode").unwrap_or("")) else {
            return Response::bad_request("`mode` is time or distance");
        };
        match m.route(from, to, mode) {
            Ok(r) => Response::json(&route_json(&r)),
            Err(e) => Response::error(404, e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let report = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let (Some(lat), Some(lon)) = (num(&b, "lat"), num(&b, "lon")) else {
            return Response::bad_request("lat and lon are required");
        };
        match m.report(me, b.get("kind").and_then(|v| v.as_str()).unwrap_or(""), lat, lon, b.get("note").and_then(|v| v.as_str()).unwrap_or("")) {
            Ok(r) => Response::json(&r.public_value()).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let reports = move |req: &Request| {
        if let Err(r) = acting_user(&u, req) {
            return r;
        }
        let now = unix_now();
        let list = match (q_num(req, "lat"), q_num(req, "lon")) {
            (Some(lat), Some(lon)) => m.reports_near(lat, lon, q_num(req, "radius_km").unwrap_or(10.0) * 1000.0, now),
            _ => m.active_reports(now),
        };
        Response::json(&json_obj! {"reports" => list.iter().map(|r| r.public_value()).collect::<Vec<Value>>()})
    };
    let vote = |yes: bool, m: Maps, u: Users| {
        move |req: &Request| {
            let me = match acting_user(&u, req) {
                Ok(o) => o,
                Err(r) => return r,
            };
            let Some(id) = params(req).get("id").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
                return Response::bad_request("`id` (uuid) is required");
            };
            let r = if yes { m.confirm(&me, &id, unix_now()) } else { m.deny(&me, &id, unix_now()) };
            match r {
                Ok(r) => Response::json(&r.public_value()),
                Err(e) => Response::error(409, e),
            }
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let marker = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let (Some(lat), Some(lon)) = (num(&b, "lat"), num(&b, "lon")) else {
            return Response::bad_request("lat and lon are required");
        };
        let s = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        match m.add_marker(me, &s("name"), &s("kind"), lat, lon, &s("note"), uuids(&b, "share")) {
            Ok(k) => Response::json(&k.public_value()).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let markers = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        Response::json(&json_obj! {"markers" => m.markers_for(&me).iter().map(|k| k.public_value()).collect::<Vec<Value>>()})
    };
    let (m, u) = (maps.clone(), users.clone());
    let marker_delete = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(id) = params(req).get("id").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`id` (uuid) is required");
        };
        match m.markers.get(&id) {
            Ok(Some(k)) if k.owner == me => {
                let _ = m.markers.remove(&id);
                Response::ok_msg("deleted")
            }
            _ => Response::error(404, "Nothing found"),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let track = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        match m.start_track(me, b.get("name").and_then(|v| v.as_str()).unwrap_or(""), uuids(&b, "share")) {
            Ok(t) => Response::json(&t.public_value()).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let track_point = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = params(req);
        let (Some(id), Some(lat), Some(lon)) = (b.get("id").and_then(|v| v.as_str()).and_then(Uuid::parse), num(&b, "lat"), num(&b, "lon")) else {
            return Response::bad_request("id, lat and lon are required");
        };
        match m.add_track_point(&me, &id, lat, lon) {
            Ok(t) => Response::json(&json_obj! {"id" => t.id, "points" => t.points.len() / 2, "length_m" => t.length_m()}),
            Err(e) => Response::bad_request(e),
        }
    };
    let (m, u) = (maps.clone(), users.clone());
    let tracks = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        Response::json(&json_obj! {"tracks" => m.tracks_for(&me).iter().map(|t| t.public_value()).collect::<Vec<Value>>()})
    };
    Router::new()
        .post("/import", import)
        .get("/stats", stats)
        .get("/bbox", bbox)
        .get("/nearest", nearest)
        .get("/route", route)
        .post("/reports", report)
        .get("/reports", reports)
        .post("/reports/confirm", vote(true, maps.clone(), users.clone()))
        .post("/reports/deny", vote(false, maps, users))
        .post("/markers", marker)
        .get("/markers", markers)
        .post("/markers/delete", marker_delete)
        .post("/tracks", track)
        .post("/tracks/point", track_point)
        .get("/tracks", tracks)
        .tagged("maps/apis")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::tests::GRID;
    use database::Database;

    struct Env {
        api: Router,
        ui: Router,
        admin: String,
        bob: String,
        bob_id: Uuid,
    }

    fn env() -> Env {
        let db = Database::memory();
        let users = Users::with_config(db.scope("u").unwrap(), user::UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        users.create_user("root", "root password", true).unwrap();
        let bob_id = users.create_user("bob", "bob password", false).unwrap().id;
        let ck = |n: &str, p: &str| format!("session_id={}", users.login(n, p).unwrap().1.id);
        let (admin, bob) = (ck("root", "root password"), ck("bob", "bob password"));
        let maps = Maps::new(db.scope("m").unwrap()).unwrap();
        Env { api: api(maps.clone(), users.clone()), ui: ui(maps, users), admin, bob, bob_id }
    }

    #[test]
    fn api_import_route_reports_and_sharing() {
        let e = env();
        let post = |p: &str, b: String, c: &str| e.api.handle(Request::post(p, b).with_header("cookie", c));
        let get = |p: &str, c: &str| e.api.handle(Request::get(p).with_header("cookie", c));
        assert_eq!(e.api.handle(Request::get("/stats")).status, 401);
        assert_eq!(post("/import", GRID.to_string(), &e.bob).status, 403);
        assert_eq!(post("/import", "<osm>".to_string(), &e.admin).status, 400);
        let imp = post("/import?name=grid", GRID.to_string(), &e.admin);
        assert_eq!(imp.status, 201, "{}", imp.body_str());
        let st = get("/stats", &e.bob).json_body().unwrap();
        assert_eq!(st.get("nodes").unwrap().as_i64(), Some(6));

        let near = get("/nearest?lat=0.0099&lon=0.0001", &e.bob).json_body().unwrap();
        assert_eq!(near.get("node").unwrap().get("id").unwrap().as_str(), Some("4"));
        let bb = get("/bbox?min_lat=-1&min_lon=-1&max_lat=1&max_lon=1", &e.bob).json_body().unwrap();
        assert_eq!(bb.get("nodes").unwrap().as_array().unwrap().len(), 6);
        assert_eq!(get("/bbox?min_lat=1", &e.bob).status, 400);

        let r = get("/route?from=0,0&to=0.01,0.02", &e.bob).json_body().unwrap();
        assert_eq!(r.get("steps").unwrap().as_array().unwrap()[0].get("road").unwrap().as_str(), Some("Fast Rd"));
        assert_eq!(get("/route?from=0,0&to=0.01,0.02&mode=teleport", &e.bob).status, 400);
        assert_eq!(get("/route?from=50,50&to=0,0", &e.bob).status, 404);

        // a closure report re-routes everybody
        let rep = post("/reports", r#"{"kind":"closure","lat":0.01,"lon":0.0,"note":"works"}"#.into(), &e.bob);
        assert_eq!(rep.status, 201);
        let id = rep.json_body().unwrap().get("id").unwrap().as_str().unwrap().to_string();
        let r2 = get("/route?from=0,0&to=0.01,0.02", &e.admin).json_body().unwrap();
        assert_ne!(r2.get("steps").unwrap().as_array().unwrap()[0].get("road").unwrap().as_str(), Some("Fast Rd"));
        assert_eq!(post("/reports", r#"{"kind":"closure"}"#.into(), &e.bob).status, 400);
        assert_eq!(post("/reports/confirm", format!(r#"{{"id":"{id}"}}"#), &e.bob).status, 409, "reporter already confirmed");
        assert_eq!(post("/reports/confirm", format!(r#"{{"id":"{id}"}}"#), &e.admin).status, 200);
        assert_eq!(get("/reports?lat=0&lon=0&radius_km=5", &e.bob).json_body().unwrap().get("reports").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(get("/reports?lat=40&lon=40", &e.bob).json_body().unwrap().get("reports").unwrap().as_array().unwrap().len(), 0);

        // sharing: admin shares a marker with bob only
        assert_eq!(post("/markers", format!(r#"{{"name":"Base","kind":"rally","lat":0,"lon":0,"share":["{}"]}}"#, e.bob_id), &e.admin).status, 201);
        assert_eq!(post("/markers", r#"{"name":"Mine","lat":0,"lon":0}"#.into(), &e.admin).status, 201);
        assert_eq!(get("/markers", &e.bob).json_body().unwrap().get("markers").unwrap().as_array().unwrap().len(), 1);
        assert_eq!(get("/markers", &e.admin).json_body().unwrap().get("markers").unwrap().as_array().unwrap().len(), 2);
        // tracks
        let t = post("/tracks", format!(r#"{{"name":"Run","share":["{}"]}}"#, e.bob_id), &e.admin).json_body().unwrap();
        let tid = t.get("id").unwrap().as_str().unwrap().to_string();
        assert_eq!(post("/tracks/point", format!(r#"{{"id":"{tid}","lat":0,"lon":0}}"#), &e.bob).status, 400, "not the owner");
        assert_eq!(post("/tracks/point", format!(r#"{{"id":"{tid}","lat":0,"lon":0}}"#), &e.admin).status, 200);
        let p = post("/tracks/point", format!(r#"{{"id":"{tid}","lat":0,"lon":0.01}}"#), &e.admin).json_body().unwrap();
        assert!((p.get("length_m").unwrap().as_f64().unwrap() - 1112.0).abs() < 5.0);
        assert_eq!(get("/tracks", &e.bob).json_body().unwrap().get("tracks").unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn pages_contain_an_svg_map_and_the_route() {
        let e = env();
        let empty = e.ui.handle(Request::get("/").with_header("cookie", &e.bob));
        assert!(empty.body_str().contains("No map data"), "{}", empty.body_str());
        e.api.handle(Request::post("/import?name=g", GRID).with_header("cookie", &e.admin));
        let page = e.ui.handle(Request::get("/").with_header("cookie", &e.bob));
        let body = page.body_str();
        assert!(body.contains("<svg") && body.contains("<polyline"), "{body}");
        let r = e.ui.handle(Request::get("/route?from=0,0&to=0.01,0.02").with_header("cookie", &e.bob));
        let body = r.body_str();
        assert!(body.contains("#1769e0") && body.contains("Fast Rd") && body.contains("North Rd"), "{body}");
        assert_eq!(e.ui.handle(Request::get("/route?from=0,0").with_header("cookie", &e.bob)).status, 400);
        assert_eq!(e.ui.handle(Request::get("/")).status, 401);
    }
}
