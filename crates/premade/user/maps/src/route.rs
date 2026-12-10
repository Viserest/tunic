//! Road graph and A* routing over [`OsmData`].

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::osm::{OsmData, haversine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Fastest: minimise travel time (speed by `highway` / `maxspeed`).
    Time,
    /// Shortest: minimise distance.
    Distance,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "" | "time" | "fastest" => Some(Mode::Time),
            "distance" | "shortest" => Some(Mode::Distance),
            _ => None,
        }
    }
}

/// Default speed in km/h of a `highway=*` value; `None` = not drivable.
pub fn default_speed(highway: &str) -> Option<f64> {
    Some(match highway {
        "motorway" => 110.0,
        "motorway_link" => 60.0,
        "trunk" => 90.0,
        "trunk_link" => 50.0,
        "primary" => 70.0,
        "primary_link" => 40.0,
        "secondary" => 60.0,
        "secondary_link" => 40.0,
        "tertiary" => 50.0,
        "tertiary_link" => 35.0,
        "unclassified" => 40.0,
        "residential" => 30.0,
        "service" => 20.0,
        "living_street" => 10.0,
        _ => return None,
    })
}

/// `maxspeed` tag: `50`, `50 km/h`, `30 mph` -> km/h.
pub fn parse_maxspeed(s: &str) -> Option<f64> {
    let s = s.trim();
    let (num, unit) = s.split_at(s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len()));
    let v: f64 = num.parse().ok()?;
    if v <= 0.0 {
        return None;
    }
    match unit.trim() {
        "" | "km/h" | "kmh" => Some(v),
        "mph" => Some(v * 1.609_344),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub to: usize,
    pub dist: f64,
    pub secs: f64,
    /// Index into [`Graph::roads`].
    pub road: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub ids: Vec<i64>,
    pub index: HashMap<i64, usize>,
    pub pos: Vec<(f64, f64)>,
    pub adj: Vec<Vec<Edge>>,
    /// Display name of each road (way).
    pub roads: Vec<String>,
    pub max_speed_ms: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Avoid {
    /// Positions routes may not pass: `(lat, lon, radius_m)`.
    pub closed: Vec<(f64, f64, f64)>,
    /// Positions that cost extra seconds when passed: `(lat, lon, radius_m, seconds)`.
    pub slow: Vec<(f64, f64, f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub road: String,
    pub distance_m: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub distance_m: f64,
    pub duration_s: f64,
    pub points: Vec<(f64, f64)>,
    pub node_ids: Vec<i64>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteError {
    NoRoadNearby,
    NoRoute,
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::NoRoadNearby => write!(f, "no road within 2 km of that point"),
            RouteError::NoRoute => write!(f, "no route between the points"),
        }
    }
}

/// How far a point may be from the road network and still be snapped to it.
pub const MAX_SNAP_M: f64 = 2000.0;

impl Graph {
    pub fn build(d: &OsmData) -> Graph {
        let mut g = Graph { max_speed_ms: 30.0 / 3.6, ..Default::default() };
        for w in &d.ways {
            let Some(hw) = w.tag("highway") else { continue };
            let Some(mut kmh) = default_speed(hw) else { continue };
            if w.tag("access") == Some("no") || w.tag("motor_vehicle") == Some("no") {
                continue;
            }
            if let Some(ms) = w.tag("maxspeed").and_then(parse_maxspeed) {
                kmh = ms;
            }
            let ms = kmh / 3.6;
            g.max_speed_ms = g.max_speed_ms.max(ms);
            let (fwd, back) = match w.tag("oneway") {
                Some("yes" | "true" | "1") => (true, false),
                Some("-1" | "reverse") => (false, true),
                _ if hw == "motorway" || w.tag("junction") == Some("roundabout") => (true, false),
                _ => (true, true),
            };
            let name = w.tag("name").or_else(|| w.tag("ref")).map(String::from).unwrap_or_else(|| format!("unnamed {hw}"));
            let road = g.roads.len();
            g.roads.push(name);
            for pair in w.nodes.windows(2) {
                let (Some(a), Some(b)) = (d.nodes.get(&pair[0]), d.nodes.get(&pair[1])) else { continue };
                let dist = haversine((a.lat, a.lon), (b.lat, b.lon));
                let (ia, ib) = (g.node(a.id, (a.lat, a.lon)), g.node(b.id, (b.lat, b.lon)));
                if fwd {
                    g.adj[ia].push(Edge { to: ib, dist, secs: dist / ms, road });
                }
                if back {
                    g.adj[ib].push(Edge { to: ia, dist, secs: dist / ms, road });
                }
            }
        }
        g
    }

    fn node(&mut self, id: i64, pos: (f64, f64)) -> usize {
        if let Some(i) = self.index.get(&id) {
            return *i;
        }
        let i = self.ids.len();
        self.ids.push(id);
        self.index.insert(id, i);
        self.pos.push(pos);
        self.adj.push(vec![]);
        i
    }

    pub fn nodes(&self) -> usize {
        self.ids.len()
    }

    pub fn edges(&self) -> usize {
        self.adj.iter().map(|a| a.len()).sum()
    }

    /// Closest road node to the point.
    pub fn snap(&self, lat: f64, lon: f64) -> Result<usize, RouteError> {
        self.pos
            .iter()
            .enumerate()
            .map(|(i, p)| (i, haversine((lat, lon), *p)))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(self.ids[a.0].cmp(&self.ids[b.0])))
            .filter(|(_, d)| *d <= MAX_SNAP_M)
            .map(|(i, _)| i)
            .ok_or(RouteError::NoRoadNearby)
    }

    /// A* from the road node nearest `from` to the one nearest `to`.
    pub fn route(&self, from: (f64, f64), to: (f64, f64), mode: Mode, avoid: &Avoid) -> Result<Route, RouteError> {
        let (s, t) = (self.snap(from.0, from.1)?, self.snap(to.0, to.1)?);
        let blocked: HashSet<usize> = (0..self.nodes())
            .filter(|i| *i != s && *i != t && avoid.closed.iter().any(|c| haversine((c.0, c.1), self.pos[*i]) <= c.2))
            .collect();
        let mut penalty: HashMap<usize, f64> = HashMap::new();
        for (i, p) in self.pos.iter().enumerate() {
            let extra: f64 = avoid.slow.iter().filter(|c| haversine((c.0, c.1), *p) <= c.2).map(|c| c.3).fold(0.0, f64::max);
            if extra > 0.0 {
                penalty.insert(i, extra);
            }
        }
        let h = |i: usize| -> f64 {
            let d = haversine(self.pos[i], self.pos[t]);
            match mode {
                Mode::Distance => d,
                Mode::Time => d / self.max_speed_ms,
            }
        };
        let mut best = vec![f64::INFINITY; self.nodes()];
        let mut prev: Vec<Option<(usize, usize)>> = vec![None; self.nodes()]; // (node, edge index)
        let mut heap = BinaryHeap::new();
        best[s] = 0.0;
        // costs are never negative, so the bit pattern of an f64 orders like the number
        heap.push(Reverse(((h(s)).to_bits(), s)));
        while let Some(Reverse((_, u))) = heap.pop() {
            if u == t {
                break;
            }
            let gu = best[u];
            for (ei, e) in self.adj[u].iter().enumerate() {
                if blocked.contains(&e.to) {
                    continue;
                }
                let step = match mode {
                    Mode::Distance => e.dist,
                    Mode::Time => e.secs + penalty.get(&e.to).copied().unwrap_or(0.0),
                };
                let ng = gu + step;
                if ng < best[e.to] {
                    best[e.to] = ng;
                    prev[e.to] = Some((u, ei));
                    heap.push(Reverse(((ng + h(e.to)).to_bits(), e.to)));
                }
            }
        }
        if !best[t].is_finite() {
            return Err(RouteError::NoRoute);
        }
        let mut chain = vec![];
        let mut cur = t;
        while let Some((p, ei)) = prev[cur] {
            chain.push((p, ei));
            cur = p;
        }
        chain.reverse();
        let mut r = Route { distance_m: 0.0, duration_s: 0.0, points: vec![self.pos[s]], node_ids: vec![self.ids[s]], steps: vec![] };
        for (p, ei) in chain {
            let e = &self.adj[p][ei];
            r.distance_m += e.dist;
            r.duration_s += e.secs + penalty.get(&e.to).copied().unwrap_or(0.0);
            r.points.push(self.pos[e.to]);
            r.node_ids.push(self.ids[e.to]);
            let name = &self.roads[e.road];
            match r.steps.last_mut() {
                Some(st) if st.road == *name => st.distance_m += e.dist,
                _ => r.steps.push(Step { road: name.clone(), distance_m: e.dist }),
            }
        }
        Ok(r)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::osm::parse;

    /// A 2x3 grid, 0.01 degrees (~1.1 km) apart:
    /// ```text
    /// 4 --- 5 --- 6      lat 0.01   (4-5-6 primary "North Rd")
    /// |     |     |
    /// 1 --- 2 --- 3      lat 0      (1-2-3 residential "South St")
    /// ```
    /// 1->4 is a one-way motorway ("Fast Rd"); 2-5 and 3-6 are residential links.
    pub const GRID: &str = r#"<osm>
<node id="1" lat="0.0" lon="0.0"/><node id="2" lat="0.0" lon="0.01"/><node id="3" lat="0.0" lon="0.02"/>
<node id="4" lat="0.01" lon="0.0"/><node id="5" lat="0.01" lon="0.01"/><node id="6" lat="0.01" lon="0.02"/>
<way id="100"><nd ref="1"/><nd ref="2"/><nd ref="3"/><tag k="highway" v="residential"/><tag k="name" v="South St"/></way>
<way id="101"><nd ref="4"/><nd ref="5"/><nd ref="6"/><tag k="highway" v="primary"/><tag k="name" v="North Rd"/></way>
<way id="102"><nd ref="1"/><nd ref="4"/><tag k="highway" v="motorway"/><tag k="name" v="Fast Rd"/></way>
<way id="103"><nd ref="2"/><nd ref="5"/><tag k="highway" v="residential"/><tag k="name" v="Mid Ln"/></way>
<way id="104"><nd ref="3"/><nd ref="6"/><tag k="highway" v="residential"/><tag k="name" v="East Ln"/></way>
<way id="105"><nd ref="1"/><nd ref="6"/><tag k="highway" v="footway"/></way>
</osm>"#;

    pub fn grid() -> Graph {
        Graph::build(&parse(GRID).unwrap())
    }

    #[test]
    fn graph_skips_footways_and_honours_oneway() {
        let g = grid();
        assert_eq!(g.nodes(), 6);
        // 1-2,2-3 (x2) + 4-5,5-6 (x2) + 1->4 (x1) + 2-5,3-6 (x2)
        assert_eq!(g.edges(), 4 + 4 + 1 + 4);
        assert_eq!(g.roads.len(), 5, "footway is not a road");
    }

    #[test]
    fn fastest_takes_the_motorway_shortest_may_not() {
        let g = grid();
        let none = Avoid::default();
        let fast = g.route((0.0, 0.0), (0.01, 0.02), Mode::Time, &none).unwrap();
        assert_eq!(fast.node_ids, vec![1, 4, 5, 6]);
        assert_eq!(fast.steps.iter().map(|s| s.road.as_str()).collect::<Vec<_>>(), vec!["Fast Rd", "North Rd"]);
        assert!((fast.distance_m - 3336.0).abs() < 30.0, "{}", fast.distance_m);
        let slow = g.route((0.0, 0.0), (0.01, 0.02), Mode::Distance, &none).unwrap();
        assert!(slow.distance_m <= fast.distance_m + 1.0);
        assert!(slow.duration_s >= fast.duration_s);
    }

    #[test]
    fn oneway_is_respected() {
        let g = grid();
        let r = g.route((0.01, 0.0), (0.0, 0.0), Mode::Distance, &Avoid::default()).unwrap();
        assert!(r.distance_m > 2500.0, "cannot drive 4->1 directly: {}", r.distance_m);
        assert_eq!(r.node_ids, vec![4, 5, 2, 1]);
    }

    #[test]
    fn closures_and_slowdowns_change_the_route() {
        let g = grid();
        let closed = Avoid { closed: vec![(0.01, 0.0, 50.0)], slow: vec![] };
        let r = g.route((0.0, 0.0), (0.01, 0.02), Mode::Time, &closed).unwrap();
        assert!(!r.node_ids.contains(&4));
        // closing both ways out of node 1's neighbours isolates the target
        let all = Avoid { closed: vec![(0.01, 0.01, 50.0), (0.0, 0.02, 50.0), (0.01, 0.0, 50.0)], slow: vec![] };
        assert_eq!(g.route((0.0, 0.0), (0.01, 0.02), Mode::Time, &all), Err(RouteError::NoRoute));
        // a hazard on the motorway end costs 10 minutes: avoid it
        let slow = Avoid { closed: vec![], slow: vec![(0.01, 0.0, 50.0, 600.0)] };
        let r = g.route((0.0, 0.0), (0.01, 0.02), Mode::Time, &slow).unwrap();
        assert!(!r.node_ids.contains(&4));
    }

    #[test]
    fn snapping_and_trivial_routes() {
        let g = grid();
        assert_eq!(g.route((50.0, 50.0), (0.0, 0.0), Mode::Time, &Avoid::default()), Err(RouteError::NoRoadNearby));
        let r = g.route((0.0, 0.0), (0.0001, 0.0), Mode::Time, &Avoid::default()).unwrap();
        assert_eq!((r.distance_m, r.node_ids.len()), (0.0, 1));
    }

    #[test]
    fn maxspeed_parsing() {
        assert_eq!(parse_maxspeed("50"), Some(50.0));
        assert_eq!(parse_maxspeed("50 km/h"), Some(50.0));
        assert!((parse_maxspeed("30 mph").unwrap() - 48.28).abs() < 0.01);
        assert_eq!(parse_maxspeed("walk"), None);
        assert_eq!(parse_maxspeed("0"), None);
    }
}
