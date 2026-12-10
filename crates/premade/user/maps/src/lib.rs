//! # Maps
//!
//! OpenStreetMap data with Waze-style live reports and ATAK-style shared markers and tracks.
//!
//! * [`osm`]: parser for the `node`/`way` subset of `.osm` XML, bounding-box and nearest queries.
//! * [`route`]: road graph (speed by `highway` / `maxspeed`, one-way streets) and A* routing, fastest or
//!   shortest, avoiding active closures and slowing down for hazards.
//! * Reports ([`Report`]): hazard, police, accident, closure. They expire; other users confirm or deny
//!   them (confirmations extend the life, enough denials remove them). Active closures and hazards
//!   are fed into routing automatically.
//! * Markers and tracks ([`Marker`], [`Track`]): points and recorded paths, private or shared with chosen
//!   users.
//!
//! Imported map files are stored in the database and the road graph is rebuilt on start.
//!
//! API: `/maps/{import,stats,bbox,nearest,route,reports,markers,tracks}`. UI: `/maps`, `/maps/route`.

pub mod osm;
pub mod route;

mod feature;

use std::sync::{Arc, RwLock};

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

use osm::{OsmData, haversine};
use route::{Avoid, Graph, Mode, Route};

pub use feature::{ContextMaps, MapsFeature, api, ui};

/// Largest accepted map file.
pub const MAX_IMPORT_BYTES: usize = 32 * 1024 * 1024;
/// Closures block routes within this distance of the report.
pub const CLOSURE_RADIUS_M: f64 = 60.0;

/// An imported `.osm` file.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct MapSource {
    pub id: Uuid,
    pub name: String,
    pub xml: String,
    #[record(default)]
    pub created_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    Hazard,
    Police,
    Accident,
    Closure,
}

impl ReportKind {
    pub fn parse(s: &str) -> Option<ReportKind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "hazard" => ReportKind::Hazard,
            "police" => ReportKind::Police,
            "accident" => ReportKind::Accident,
            "closure" => ReportKind::Closure,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            ReportKind::Hazard => "hazard",
            ReportKind::Police => "police",
            ReportKind::Accident => "accident",
            ReportKind::Closure => "closure",
        }
    }
    /// How long a fresh report is shown, in seconds.
    pub fn ttl(self) -> u64 {
        match self {
            ReportKind::Police => 3600,
            ReportKind::Hazard | ReportKind::Accident => 2 * 3600,
            ReportKind::Closure => 6 * 3600,
        }
    }
    /// Seconds added to a route passing it (closures are blocked instead).
    fn delay(self) -> f64 {
        match self {
            ReportKind::Hazard => 30.0,
            ReportKind::Accident => 300.0,
            ReportKind::Police | ReportKind::Closure => 0.0,
        }
    }
}

/// Each confirmation keeps a report alive this much longer.
pub const CONFIRM_EXTENDS_SECS: u64 = 1800;
/// A report never lives longer than this after it was made.
pub const MAX_LIFE_SECS: u64 = 24 * 3600;
/// A report is gone when denials exceed confirmations by this much.
pub const DENIAL_MARGIN: usize = 2;

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Report {
    pub id: Uuid,
    pub owner: Uuid,
    pub kind: String,
    pub lat: f64,
    pub lon: f64,
    #[record(default)]
    pub note: String,
    pub created_at: u64,
    pub expires_at: u64,
    /// Users who confirmed it (the reporter counts as the first).
    pub confirmations: Vec<Uuid>,
    pub denials: Vec<Uuid>,
}

impl Report {
    pub fn is_active(&self, now: u64) -> bool {
        self.expires_at > now && self.denials.len() < self.confirmations.len() + DENIAL_MARGIN
    }
    pub fn kind(&self) -> Option<ReportKind> {
        ReportKind::parse(&self.kind)
    }
}

impl Owned for Report {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

/// A named point. Visible to its owner and to the users in `shared_with`.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct Marker {
    pub id: Uuid,
    pub owner: Uuid,
    pub name: String,
    /// `waypoint`, `rally`, `friendly`, `hostile`, `neutral`, `poi`, ... free text.
    #[record(default)]
    pub kind: String,
    pub lat: f64,
    pub lon: f64,
    #[record(default)]
    pub note: String,
    pub shared_with: Vec<Uuid>,
    #[record(default)]
    pub created_at: u64,
}

impl Owned for Marker {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

/// A recorded path: `points` is `[lat0, lon0, lat1, lon1, ...]`.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct Track {
    pub id: Uuid,
    pub owner: Uuid,
    pub name: String,
    pub points: Vec<f64>,
    pub shared_with: Vec<Uuid>,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
}

impl Owned for Track {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Track {
    pub fn coords(&self) -> Vec<(f64, f64)> {
        self.points.chunks_exact(2).map(|c| (c[0], c[1])).collect()
    }
    pub fn length_m(&self) -> f64 {
        self.coords().windows(2).map(|w| haversine(w[0], w[1])).sum()
    }
}

/// Longest track (points).
pub const MAX_TRACK_POINTS: usize = 100_000;

pub struct MapState {
    pub data: OsmData,
    pub graph: Graph,
}

#[derive(Clone)]
pub struct Maps {
    pub sources: Table<MapSource>,
    pub reports: Table<Report>,
    pub markers: Table<Marker>,
    pub tracks: Table<Track>,
    state: Arc<RwLock<MapState>>,
}

fn check_point(lat: f64, lon: f64) -> Result<(), String> {
    if lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Ok(())
    } else {
        Err("lat must be within ±90 and lon within ±180".into())
    }
}

impl Maps {
    /// Opens the tables and rebuilds the map from the stored sources.
    pub fn new(db: Database) -> Result<Maps, DbError> {
        let m = Maps {
            sources: Table::new(db.clone())?,
            reports: Table::new(db.clone())?,
            markers: Table::new(db.clone())?,
            tracks: Table::new(db)?,
            state: Arc::new(RwLock::new(MapState { data: OsmData::default(), graph: Graph::default() })),
        };
        m.rebuild();
        Ok(m)
    }

    fn rebuild(&self) {
        let mut data = OsmData::default();
        let mut srcs = self.sources.all().unwrap_or_default();
        srcs.sort_by_key(|s| (s.created_at, s.id));
        for s in srcs {
            if let Ok(d) = osm::parse(&s.xml) {
                data.nodes.extend(d.nodes);
                data.ways.extend(d.ways);
            }
        }
        let graph = Graph::build(&data);
        *self.state.write().unwrap_or_else(|e| e.into_inner()) = MapState { data, graph };
    }

    /// Parse and store a `.osm` file and add it to the map. Returns (nodes, ways) of the file.
    pub fn import(&self, name: &str, xml: &str) -> Result<(usize, usize), String> {
        if xml.len() > MAX_IMPORT_BYTES {
            return Err(format!("map file is larger than {MAX_IMPORT_BYTES} bytes"));
        }
        let d = osm::parse(xml)?;
        if d.nodes.is_empty() {
            return Err("the file has no nodes".into());
        }
        let counts = (d.nodes.len(), d.ways.len());
        self.sources
            .insert(&MapSource { id: Uuid::new_v4(), name: name.trim().into(), xml: xml.into(), created_at: unix_now() })
            .map_err(|e| e.to_string())?;
        self.rebuild();
        Ok(counts)
    }

    /// Read access to the map (nodes, ways, road graph).
    pub fn with_state<T>(&self, f: impl FnOnce(&MapState) -> T) -> T {
        f(&self.state.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn bbox(&self, min_lat: f64, min_lon: f64, max_lat: f64, max_lon: f64) -> Vec<osm::OsmNode> {
        self.with_state(|s| s.data.bbox(min_lat, min_lon, max_lat, max_lon).into_iter().cloned().collect())
    }

    pub fn nearest(&self, lat: f64, lon: f64) -> Option<(osm::OsmNode, f64)> {
        self.with_state(|s| s.data.nearest(lat, lon).map(|(n, d)| (n.clone(), d)))
    }

    /// Route between two points, avoiding active closures and slowing for hazards.
    pub fn route(&self, from: (f64, f64), to: (f64, f64), mode: Mode) -> Result<Route, String> {
        check_point(from.0, from.1)?;
        check_point(to.0, to.1)?;
        let avoid = self.avoid(unix_now());
        self.with_state(|s| s.graph.route(from, to, mode, &avoid)).map_err(|e| e.to_string())
    }

    fn avoid(&self, now: u64) -> Avoid {
        let mut a = Avoid::default();
        for r in self.active_reports(now) {
            match r.kind() {
                Some(ReportKind::Closure) => a.closed.push((r.lat, r.lon, CLOSURE_RADIUS_M)),
                Some(k) if k.delay() > 0.0 => a.slow.push((r.lat, r.lon, CLOSURE_RADIUS_M, k.delay())),
                _ => {}
            }
        }
        a
    }

    // ------------------------------------------------------------ reports

    pub fn report(&self, owner: Uuid, kind: &str, lat: f64, lon: f64, note: &str) -> Result<Report, String> {
        let kind = ReportKind::parse(kind).ok_or("kind must be hazard, police, accident or closure")?;
        check_point(lat, lon)?;
        if note.len() > 500 {
            return Err("note is longer than 500 bytes".into());
        }
        let now = unix_now();
        let r = Report {
            id: Uuid::new_v4(),
            owner,
            kind: kind.name().into(),
            lat,
            lon,
            note: note.into(),
            created_at: now,
            expires_at: now + kind.ttl(),
            confirmations: vec![owner],
            denials: vec![],
        };
        self.reports.insert(&r).map_err(|e| e.to_string())?;
        Ok(r)
    }

    /// `user` says the report is still there. Once per user; extends its life (up to [`MAX_LIFE_SECS`]).
    pub fn confirm(&self, user: &Uuid, id: &Uuid, now: u64) -> Result<Report, String> {
        self.vote(user, id, now, true)
    }

    /// `user` says it is gone. Once per user; a user's confirmation is replaced by their denial.
    pub fn deny(&self, user: &Uuid, id: &Uuid, now: u64) -> Result<Report, String> {
        self.vote(user, id, now, false)
    }

    fn vote(&self, user: &Uuid, id: &Uuid, now: u64, yes: bool) -> Result<Report, String> {
        let cur = self.reports.get(id).map_err(|e| e.to_string())?.ok_or("no such report")?;
        if !cur.is_active(now) {
            return Err("that report has already expired".into());
        }
        if (yes && cur.confirmations.contains(user)) || (!yes && cur.denials.contains(user)) {
            return Err("you already voted".into());
        }
        self.reports
            .update(id, |r| {
                r.confirmations.retain(|u| u != user);
                r.denials.retain(|u| u != user);
                if yes {
                    r.confirmations.push(*user);
                    r.expires_at = (r.expires_at + CONFIRM_EXTENDS_SECS).min(r.created_at + MAX_LIFE_SECS);
                } else {
                    r.denials.push(*user);
                }
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no such report".into())
    }

    pub fn active_reports(&self, now: u64) -> Vec<Report> {
        let mut v = self.reports.find(|r| r.is_active(now)).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        v
    }

    pub fn reports_near(&self, lat: f64, lon: f64, radius_m: f64, now: u64) -> Vec<Report> {
        self.active_reports(now).into_iter().filter(|r| haversine((lat, lon), (r.lat, r.lon)) <= radius_m).collect()
    }

    /// Remove expired reports. Returns how many.
    pub fn purge_reports(&self, now: u64) -> usize {
        let dead: Vec<Uuid> = self.reports.find(|r| !r.is_active(now)).unwrap_or_default().iter().map(|r| r.id).collect();
        dead.iter().filter(|id| self.reports.remove(id).unwrap_or(false)).count()
    }

    // ------------------------------------------------------------ markers and tracks

    pub fn add_marker(&self, owner: Uuid, name: &str, kind: &str, lat: f64, lon: f64, note: &str, shared_with: Vec<Uuid>) -> Result<Marker, String> {
        check_point(lat, lon)?;
        if name.trim().is_empty() {
            return Err("a marker needs a name".into());
        }
        let m = Marker { id: Uuid::new_v4(), owner, name: name.trim().into(), kind: kind.trim().into(), lat, lon, note: note.into(), shared_with, created_at: unix_now() };
        self.markers.insert(&m).map_err(|e| e.to_string())?;
        Ok(m)
    }

    /// Markers `user` owns or that were shared with them.
    pub fn markers_for(&self, user: &Uuid) -> Vec<Marker> {
        let mut v = self.markers.find(|m| m.owner == *user || m.shared_with.contains(user)).unwrap_or_default();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn start_track(&self, owner: Uuid, name: &str, shared_with: Vec<Uuid>) -> Result<Track, String> {
        if name.trim().is_empty() {
            return Err("a track needs a name".into());
        }
        let now = unix_now();
        let t = Track { id: Uuid::new_v4(), owner, name: name.trim().into(), points: vec![], shared_with, created_at: now, updated_at: now };
        self.tracks.insert(&t).map_err(|e| e.to_string())?;
        Ok(t)
    }

    /// Append a position to the owner's track.
    pub fn add_track_point(&self, owner: &Uuid, id: &Uuid, lat: f64, lon: f64) -> Result<Track, String> {
        check_point(lat, lon)?;
        let t = self.tracks.get(id).map_err(|e| e.to_string())?.filter(|t| t.owner == *owner).ok_or("no such track")?;
        if t.points.len() / 2 >= MAX_TRACK_POINTS {
            return Err("track is full".into());
        }
        self.tracks
            .update(id, |t| {
                t.points.push(lat);
                t.points.push(lon);
                t.updated_at = unix_now();
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no such track".into())
    }

    pub fn tracks_for(&self, user: &Uuid) -> Vec<Track> {
        let mut v = self.tracks.find(|t| t.owner == *user || t.shared_with.contains(user)).unwrap_or_default();
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use route::tests::GRID;

    fn maps() -> Maps {
        let m = Maps::new(Database::memory().scope("m").unwrap()).unwrap();
        m.import("grid", GRID).unwrap();
        m
    }

    #[test]
    fn import_persists_and_rebuilds() {
        let db = Database::memory();
        let m = Maps::new(db.scope("m").unwrap()).unwrap();
        assert!(m.import("empty", "<osm/>").is_err());
        assert!(m.import("bad", "<node id=\"1\"").is_err());
        assert_eq!(m.import("grid", GRID).unwrap(), (6, 6));
        assert_eq!(m.with_state(|s| s.graph.nodes()), 6);
        // a second Maps over the same database sees the same map
        let m2 = Maps::new(db.scope("m").unwrap()).unwrap();
        assert_eq!(m2.with_state(|s| s.graph.nodes()), 6);
        assert_eq!(m2.nearest(0.0099, 0.0).unwrap().0.id, 4);
        assert_eq!(m2.bbox(-0.001, -0.001, 0.001, 0.011).len(), 2);
    }

    #[test]
    fn routing_uses_closure_reports() {
        let m = maps();
        let (a, b) = ((0.0, 0.0), (0.01, 0.02));
        assert_eq!(m.route(a, b, Mode::Time).unwrap().node_ids, vec![1, 4, 5, 6]);
        let me = Uuid::new_v4();
        let rep = m.report(me, "closure", 0.01, 0.0, "roadworks").unwrap();
        assert!(!m.route(a, b, Mode::Time).unwrap().node_ids.contains(&4));
        // denied by two others -> gone, the motorway is open again
        m.deny(&Uuid::new_v4(), &rep.id, unix_now()).unwrap();
        m.deny(&Uuid::new_v4(), &rep.id, unix_now()).unwrap();
        // margin: 2 denials vs 1 confirmation (the reporter) -> 2 < 1 + 2, still active
        assert!(!m.route(a, b, Mode::Time).unwrap().node_ids.contains(&4));
        m.deny(&Uuid::new_v4(), &rep.id, unix_now()).unwrap();
        assert_eq!(m.route(a, b, Mode::Time).unwrap().node_ids, vec![1, 4, 5, 6]);
        assert!(m.route((100.0, 0.0), b, Mode::Time).is_err());
        assert!(m.route((f64::NAN, 0.0), b, Mode::Time).is_err());
    }

    #[test]
    fn report_lifecycle() {
        let m = maps();
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        assert!(m.report(me, "alien", 0.0, 0.0, "").is_err());
        assert!(m.report(me, "hazard", 91.0, 0.0, "").is_err());
        assert!(m.report(me, "hazard", 0.0, 0.0, &"x".repeat(501)).is_err());
        let r = m.report(me, "police", 0.001, 0.001, "radar").unwrap();
        let now = r.created_at;
        assert_eq!(r.expires_at, now + 3600);
        assert_eq!(m.active_reports(now).len(), 1);
        assert_eq!(m.reports_near(0.0, 0.0, 1000.0, now).len(), 1);
        assert_eq!(m.reports_near(1.0, 1.0, 1000.0, now).len(), 0);
        // expiry
        assert!(m.active_reports(now + 3601).is_empty());
        // confirming extends, once per user
        let r2 = m.confirm(&other, &r.id, now + 10).unwrap();
        assert_eq!(r2.expires_at, now + 3600 + CONFIRM_EXTENDS_SECS);
        assert!(m.confirm(&other, &r.id, now + 11).is_err(), "only once");
        // changing your mind replaces the confirmation
        let r3 = m.deny(&other, &r.id, now + 12).unwrap();
        assert_eq!((r3.confirmations.len(), r3.denials.len()), (1, 1));
        // never beyond the maximum life
        let mut r4 = r3;
        for _ in 0..200 {
            let u = Uuid::new_v4();
            r4 = m.confirm(&u, &r.id, now + 20).unwrap();
        }
        assert_eq!(r4.expires_at, now + MAX_LIFE_SECS);
        // expired reports cannot be voted on and get purged
        assert!(m.confirm(&other, &r.id, now + MAX_LIFE_SECS + 1).is_err());
        assert_eq!(m.purge_reports(now + MAX_LIFE_SECS + 1), 1);
        assert_eq!(m.reports.count().unwrap(), 0);
    }

    #[test]
    fn markers_and_tracks_are_shared_only_with_chosen_users() {
        let m = maps();
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        assert!(m.add_marker(a, " ", "poi", 0.0, 0.0, "", vec![]).is_err());
        assert!(m.add_marker(a, "x", "poi", 0.0, 181.0, "", vec![]).is_err());
        m.add_marker(a, "Rally", "rally", 0.005, 0.005, "", vec![b]).unwrap();
        m.add_marker(a, "Secret", "poi", 0.0, 0.0, "", vec![]).unwrap();
        assert_eq!(m.markers_for(&a).len(), 2);
        assert_eq!(m.markers_for(&b).iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Rally"]);
        assert!(m.markers_for(&c).is_empty());

        let t = m.start_track(a, "Patrol", vec![b]).unwrap();
        assert!(m.add_track_point(&b, &t.id, 0.0, 0.0).is_err(), "only the owner records");
        m.add_track_point(&a, &t.id, 0.0, 0.0).unwrap();
        let t = m.add_track_point(&a, &t.id, 0.0, 0.01).unwrap();
        assert_eq!(t.coords().len(), 2);
        assert!((t.length_m() - 1112.0).abs() < 5.0);
        assert_eq!(m.tracks_for(&b).len(), 1);
        assert!(m.tracks_for(&c).is_empty());
        assert!(m.add_track_point(&a, &t.id, 91.0, 0.0).is_err());
    }
}
