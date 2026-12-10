//! A parser for the subset of OpenStreetMap XML (`.osm`) this crate needs: `node` and `way` elements with
//! their `tag` and `nd` children. Relations, metadata attributes, comments and the XML declaration are
//! ignored. Ways keep only the nodes that are present in the file (as extracts cut at the border do).

use std::collections::HashMap;

pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

#[derive(Clone, Debug, PartialEq)]
pub struct OsmNode {
    pub id: i64,
    pub lat: f64,
    pub lon: f64,
    pub tags: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OsmWay {
    pub id: i64,
    pub nodes: Vec<i64>,
    pub tags: HashMap<String, String>,
}

impl OsmWay {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(|s| s.as_str())
    }
}

#[derive(Clone, Debug, Default)]
pub struct OsmData {
    pub nodes: HashMap<i64, OsmNode>,
    pub ways: Vec<OsmWay>,
}

/// Great-circle distance in metres.
pub fn haversine(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dlat = la2 - la1;
    let dlon = (b.1 - a.1).to_radians();
    let h = (dlat / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin()
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';') else { break };
        let ent = &rest[1..end];
        match ent {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let c = ent
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32);
                match c {
                    Some(c) => out.push(c),
                    None => out.push_str(&rest[..=end]),
                }
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `name key="value" key2='v'` -> (name, attributes).
fn parse_tag(inner: &str) -> Option<(String, Vec<(String, String)>)> {
    let inner = inner.trim();
    let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
    let name = inner[..name_end].to_string();
    if name.is_empty() {
        return None;
    }
    let mut attrs = vec![];
    let mut rest = inner[name_end..].trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next()?;
        if q != '"' && q != '\'' {
            return None;
        }
        let close = after[1..].find(q)? + 1;
        attrs.push((key, unescape(&after[1..close])));
        rest = after[close + 1..].trim_start();
    }
    Some((name, attrs))
}

enum Cur {
    Node(OsmNode),
    Way(OsmWay, Vec<i64>),
}

pub fn parse(xml: &str) -> Result<OsmData, String> {
    let mut data = OsmData::default();
    let mut cur: Option<Cur> = None;
    let mut raw_ways: Vec<(OsmWay, Vec<i64>)> = vec![];
    let b = xml.as_bytes();
    let mut i = 0;
    while let Some(off) = xml[i..].find('<') {
        i += off;
        if xml[i..].starts_with("<!--") {
            i += xml[i..].find("-->").ok_or("unterminated comment")? + 3;
            continue;
        }
        // find the closing '>' outside quotes
        let mut j = i + 1;
        let mut quote = 0u8;
        while j < b.len() {
            let c = b[j];
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                break;
            }
            j += 1;
        }
        if j >= b.len() {
            return Err("unterminated tag".into());
        }
        let mut inner = &xml[i + 1..j];
        i = j + 1;
        if inner.starts_with('?') || inner.starts_with('!') {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            match (name.trim(), cur.take()) {
                ("node", Some(Cur::Node(n))) => {
                    data.nodes.insert(n.id, n);
                }
                ("way", Some(Cur::Way(w, nds))) => raw_ways.push((w, nds)),
                (_, c) => cur = c,
            }
            continue;
        }
        let selfclose = inner.ends_with('/');
        if selfclose {
            inner = &inner[..inner.len() - 1];
        }
        let Some((name, attrs)) = parse_tag(inner) else {
            return Err(format!("bad tag `{inner}`"));
        };
        let attr = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str());
        match name.as_str() {
            "node" => {
                let id: i64 = attr("id").and_then(|v| v.parse().ok()).ok_or("node without id")?;
                let lat: f64 = attr("lat").and_then(|v| v.parse().ok()).ok_or_else(|| format!("node {id} without lat"))?;
                let lon: f64 = attr("lon").and_then(|v| v.parse().ok()).ok_or_else(|| format!("node {id} without lon"))?;
                if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                    return Err(format!("node {id} is outside the world"));
                }
                let n = OsmNode { id, lat, lon, tags: HashMap::new() };
                if selfclose {
                    data.nodes.insert(id, n);
                } else {
                    cur = Some(Cur::Node(n));
                }
            }
            "way" => {
                let id: i64 = attr("id").and_then(|v| v.parse().ok()).ok_or("way without id")?;
                let w = OsmWay { id, nodes: vec![], tags: HashMap::new() };
                if selfclose {
                    raw_ways.push((w, vec![]));
                } else {
                    cur = Some(Cur::Way(w, vec![]));
                }
            }
            "nd" => {
                if let Some(Cur::Way(_, nds)) = &mut cur {
                    nds.push(attr("ref").and_then(|v| v.parse().ok()).ok_or("nd without ref")?);
                }
            }
            "tag" => {
                if let (Some(k), Some(v)) = (attr("k"), attr("v")) {
                    match &mut cur {
                        Some(Cur::Node(n)) => {
                            n.tags.insert(k.into(), v.into());
                        }
                        Some(Cur::Way(w, _)) => {
                            w.tags.insert(k.into(), v.into());
                        }
                        None => {}
                    }
                }
            }
            "relation" if !selfclose => {
                // skip the whole relation
                let end = xml[i..].find("</relation>").ok_or("unterminated relation")?;
                i += end + "</relation>".len();
            }
            _ => {}
        }
    }
    for (mut w, nds) in raw_ways {
        w.nodes = nds.into_iter().filter(|n| data.nodes.contains_key(n)).collect();
        data.ways.push(w);
    }
    Ok(data)
}

impl OsmData {
    /// Nodes inside the box.
    pub fn bbox(&self, min_lat: f64, min_lon: f64, max_lat: f64, max_lon: f64) -> Vec<&OsmNode> {
        let mut v: Vec<&OsmNode> = self.nodes.values().filter(|n| n.lat >= min_lat && n.lat <= max_lat && n.lon >= min_lon && n.lon <= max_lon).collect();
        v.sort_by_key(|n| n.id);
        v
    }

    /// The node closest to the point and its distance in metres. (Linear scan: fine for city extracts.)
    pub fn nearest(&self, lat: f64, lon: f64) -> Option<(&OsmNode, f64)> {
        self.nodes
            .values()
            .map(|n| (n, haversine((lat, lon), (n.lat, n.lon))))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.id.cmp(&b.0.id)))
    }

    /// `(min_lat, min_lon, max_lat, max_lon)` of all nodes.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut it = self.nodes.values();
        let f = it.next()?;
        Some(it.fold((f.lat, f.lon, f.lat, f.lon), |b, n| (b.0.min(n.lat), b.1.min(n.lon), b.2.max(n.lat), b.3.max(n.lon))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version='1.0' encoding='UTF-8'?>
<!-- a comment with <tags> inside -->
<osm version="0.6" generator="test">
  <bounds minlat="0" minlon="0" maxlat="1" maxlon="1"/>
  <node id="1" lat="10.0" lon="20.0" version="3"/>
  <node id="2" lat="10.5" lon="20.5"><tag k="name" v="Caf&#233; &amp; Bar"/><tag k="amenity" v='cafe'/></node>
  <way id="9"><nd ref="1"/><nd ref="2"/><nd ref="404"/><tag k="highway" v="residential"/><tag k="name" v="A &gt; B"/></way>
  <relation id="5"><member type="way" ref="9" role=""/><tag k="type" v="route"/></relation>
</osm>"#;

    #[test]
    fn parses_nodes_ways_tags_and_entities() {
        let d = parse(XML).unwrap();
        assert_eq!(d.nodes.len(), 2);
        assert_eq!(d.nodes[&2].tags["name"], "Café & Bar");
        assert_eq!(d.nodes[&2].tags["amenity"], "cafe");
        assert_eq!(d.ways.len(), 1);
        assert_eq!(d.ways[0].nodes, vec![1, 2], "missing node 404 dropped");
        assert_eq!(d.ways[0].tag("name"), Some("A > B"));
        assert_eq!(d.bounds(), Some((10.0, 20.0, 10.5, 20.5)));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("<node id=\"1\" lat=\"x\" lon=\"2\"/>").is_err());
        assert!(parse("<node id=\"1\" lat=\"95\" lon=\"2\"/>").is_err());
        assert!(parse("<node id=\"1\" lat=\"1\"").is_err());
        assert!(parse("<!-- open").is_err());
        assert!(parse("").unwrap().nodes.is_empty());
    }

    #[test]
    fn spatial_queries() {
        let d = parse(XML).unwrap();
        assert_eq!(d.bbox(10.4, 20.4, 11.0, 21.0).len(), 1);
        let (n, dist) = d.nearest(10.01, 20.0).unwrap();
        assert_eq!(n.id, 1);
        assert!((dist - 1112.0).abs() < 5.0, "{dist}");
        assert!((haversine((0.0, 0.0), (0.0, 1.0)) - 111_195.0).abs() < 50.0);
        assert_eq!(haversine((1.0, 2.0), (1.0, 2.0)), 0.0);
    }
}
