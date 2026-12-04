//! Ways to spread one database over several backends, plus a read cache and a generic
//! call-based transport (used for carrying database traffic over the p2p mesh).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use utils::{Value, json_obj, lock};

use crate::DbError;
use crate::backend::{Backend, Entry};

/// Every write goes to every backend; reads use the first one that answers.
/// A backend that is down on write is skipped as long as one write succeeded.
pub struct MirrorBackend {
    all: Vec<Arc<dyn Backend>>,
}

impl MirrorBackend {
    pub fn new(all: Vec<Arc<dyn Backend>>) -> Self {
        assert!(!all.is_empty(), "a mirror needs at least one backend");
        MirrorBackend { all }
    }
    fn write<T>(&self, f: impl Fn(&dyn Backend) -> Result<T, DbError>) -> Result<T, DbError> {
        let mut first = None;
        let mut err = None;
        for b in &self.all {
            match f(b.as_ref()) {
                Ok(v) => {
                    if first.is_none() {
                        first = Some(v);
                    }
                }
                Err(e) => err = Some(e),
            }
        }
        first.ok_or_else(|| err.unwrap())
    }
    fn read<T>(&self, f: impl Fn(&dyn Backend) -> Result<T, DbError>) -> Result<T, DbError> {
        let mut err = None;
        for b in &self.all {
            match f(b.as_ref()) {
                Ok(v) => return Ok(v),
                Err(e) => err = Some(e),
            }
        }
        Err(err.unwrap())
    }
}

impl Backend for MirrorBackend {
    fn get(&self, ns: &str, col: &str, id: &str) -> Result<Option<Value>, DbError> {
        self.read(|b| b.get(ns, col, id))
    }
    fn put(&self, ns: &str, col: &str, id: &str, v: &Value) -> Result<(), DbError> {
        self.write(|b| b.put(ns, col, id, v))
    }
    fn delete(&self, ns: &str, col: &str, id: &str) -> Result<bool, DbError> {
        self.write(|b| b.delete(ns, col, id))
    }
    fn list(&self, ns: &str, col: &str) -> Result<Vec<(String, Value)>, DbError> {
        self.read(|b| b.list(ns, col))
    }
    fn collections(&self, ns: &str) -> Result<Vec<String>, DbError> {
        self.read(|b| b.collections(ns))
    }
    fn dump(&self, prefix: &str) -> Result<Vec<Entry>, DbError> {
        self.read(|b| b.dump(prefix))
    }
}

/// Spreads documents over backends by a hash of `scope/collection/id`.
/// Listing merges every shard, so a shard that is down fails the listing.
pub struct ShardedBackend {
    shards: Vec<Arc<dyn Backend>>,
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl ShardedBackend {
    pub fn new(shards: Vec<Arc<dyn Backend>>) -> Self {
        assert!(!shards.is_empty(), "sharding needs at least one backend");
        ShardedBackend { shards }
    }
    fn of(&self, ns: &str, col: &str, id: &str) -> &dyn Backend {
        self.shards[(fnv(&format!("{ns}/{col}/{id}")) % self.shards.len() as u64) as usize].as_ref()
    }
}

impl Backend for ShardedBackend {
    fn get(&self, ns: &str, col: &str, id: &str) -> Result<Option<Value>, DbError> {
        self.of(ns, col, id).get(ns, col, id)
    }
    fn put(&self, ns: &str, col: &str, id: &str, v: &Value) -> Result<(), DbError> {
        self.of(ns, col, id).put(ns, col, id, v)
    }
    fn delete(&self, ns: &str, col: &str, id: &str) -> Result<bool, DbError> {
        self.of(ns, col, id).delete(ns, col, id)
    }
    fn list(&self, ns: &str, col: &str) -> Result<Vec<(String, Value)>, DbError> {
        let mut out = Vec::new();
        for s in &self.shards {
            out.extend(s.list(ns, col)?);
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
    fn collections(&self, ns: &str) -> Result<Vec<String>, DbError> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.shards {
            for c in s.collections(ns)? {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
        out.sort();
        Ok(out)
    }
    fn dump(&self, prefix: &str) -> Result<Vec<Entry>, DbError> {
        let mut out = Vec::new();
        for s in &self.shards {
            out.extend(s.dump(prefix)?);
        }
        Ok(out)
    }
}

/// Caches `get` and `list` results for a short time. Every write through this backend drops the
/// cached entries of that collection, so one process sees its own writes at once; a change made
/// by another node shows up after `ttl`.
pub struct CachedBackend {
    inner: Arc<dyn Backend>,
    ttl: Duration,
    max_entries: usize,
    gets: Mutex<HashMap<(String, String, String), (Instant, Option<Value>)>>,
    lists: Mutex<HashMap<(String, String), (Instant, Vec<(String, Value)>)>>,
}

impl CachedBackend {
    pub fn new(inner: Arc<dyn Backend>, ttl: Duration, max_entries: usize) -> Self {
        CachedBackend {
            inner,
            ttl,
            max_entries: max_entries.max(1),
            gets: Default::default(),
            lists: Default::default(),
        }
    }
    fn forget(&self, ns: &str, col: &str) {
        lock(&self.gets).retain(|(n, c, _), _| !(n == ns && c == col));
        lock(&self.lists).remove(&(ns.to_string(), col.to_string()));
    }
}

impl Backend for CachedBackend {
    fn get(&self, ns: &str, col: &str, id: &str) -> Result<Option<Value>, DbError> {
        let key = (ns.to_string(), col.to_string(), id.to_string());
        if let Some((at, v)) = lock(&self.gets).get(&key) {
            if at.elapsed() < self.ttl {
                return Ok(v.clone());
            }
        }
        let v = self.inner.get(ns, col, id)?;
        let mut g = lock(&self.gets);
        if g.len() >= self.max_entries {
            g.clear();
        }
        g.insert(key, (Instant::now(), v.clone()));
        Ok(v)
    }
    fn put(&self, ns: &str, col: &str, id: &str, v: &Value) -> Result<(), DbError> {
        let r = self.inner.put(ns, col, id, v);
        self.forget(ns, col);
        r
    }
    fn delete(&self, ns: &str, col: &str, id: &str) -> Result<bool, DbError> {
        let r = self.inner.delete(ns, col, id);
        self.forget(ns, col);
        r
    }
    fn list(&self, ns: &str, col: &str) -> Result<Vec<(String, Value)>, DbError> {
        let key = (ns.to_string(), col.to_string());
        if let Some((at, v)) = lock(&self.lists).get(&key) {
            if at.elapsed() < self.ttl {
                return Ok(v.clone());
            }
        }
        let v = self.inner.list(ns, col)?;
        let mut l = lock(&self.lists);
        if l.len() >= self.max_entries {
            l.clear();
        }
        l.insert(key, (Instant::now(), v.clone()));
        Ok(v)
    }
    fn collections(&self, ns: &str) -> Result<Vec<String>, DbError> {
        self.inner.collections(ns)
    }
    fn dump(&self, prefix: &str) -> Result<Vec<Entry>, DbError> {
        self.inner.dump(prefix)
    }
}

// ---- generic call transport -------------------------------------------------------------

fn entry_json(e: &Entry) -> Value {
    json_obj! {"ns" => e.ns.clone(), "col" => e.col.clone(), "id" => e.id.clone(), "value" => e.value.clone()}
}

/// Answer one database call (`get`, `put`, `delete`, `list`, `collections`, `dump`) against
/// `backend`. This is the server half of [`CallBackend`].
pub fn serve_call(backend: &dyn Backend, method: &str, p: &Value) -> Result<Value, String> {
    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let e = |e: DbError| e.to_string();
    match method {
        "get" => Ok(backend
            .get(&s("ns"), &s("col"), &s("id"))
            .map_err(e)?
            .unwrap_or(Value::Null))
        .map(|v| json_obj! {"value" => v}),
        "put" => {
            backend
                .put(
                    &s("ns"),
                    &s("col"),
                    &s("id"),
                    p.get("value").unwrap_or(&Value::Null),
                )
                .map_err(e)?;
            Ok(Value::Null)
        }
        "delete" => {
            Ok(json_obj! {"deleted" => backend.delete(&s("ns"), &s("col"), &s("id")).map_err(e)?})
        }
        "list" => Ok(Value::Array(
            backend
                .list(&s("ns"), &s("col"))
                .map_err(e)?
                .into_iter()
                .map(|(id, v)| json_obj! {"id" => id, "value" => v})
                .collect(),
        )),
        "collections" => Ok(Value::Array(
            backend
                .collections(&s("ns"))
                .map_err(e)?
                .into_iter()
                .map(Value::Str)
                .collect(),
        )),
        "dump" => Ok(Value::Array(
            backend
                .dump(&s("prefix"))
                .map_err(e)?
                .iter()
                .map(entry_json)
                .collect(),
        )),
        other => Err(format!("unknown database call `{other}`")),
    }
}

/// A backend that forwards every operation to a function. The p2p mesh plugs in here, so
/// database traffic can travel over mesh connections instead of a dedicated database port.
pub struct CallBackend {
    call: Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>,
}

impl CallBackend {
    pub fn new(
        call: impl Fn(&str, Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        CallBackend {
            call: Arc::new(call),
        }
    }
    fn go(&self, method: &str, payload: Value) -> Result<Value, DbError> {
        (self.call)(method, payload).map_err(DbError::Remote)
    }
}

impl Backend for CallBackend {
    fn get(&self, ns: &str, col: &str, id: &str) -> Result<Option<Value>, DbError> {
        let r = self.go("get", json_obj! {"ns" => ns, "col" => col, "id" => id})?;
        Ok(match r.get("value") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.clone()),
        })
    }
    fn put(&self, ns: &str, col: &str, id: &str, v: &Value) -> Result<(), DbError> {
        self.go(
            "put",
            json_obj! {"ns" => ns, "col" => col, "id" => id, "value" => v.clone()},
        )
        .map(|_| ())
    }
    fn delete(&self, ns: &str, col: &str, id: &str) -> Result<bool, DbError> {
        Ok(self
            .go("delete", json_obj! {"ns" => ns, "col" => col, "id" => id})?
            .get("deleted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false))
    }
    fn list(&self, ns: &str, col: &str) -> Result<Vec<(String, Value)>, DbError> {
        let r = self.go("list", json_obj! {"ns" => ns, "col" => col})?;
        Ok(r.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| {
                        (
                            e.get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            e.get("value").cloned().unwrap_or(Value::Null),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
    fn collections(&self, ns: &str) -> Result<Vec<String>, DbError> {
        let r = self.go("collections", json_obj! {"ns" => ns})?;
        Ok(r.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }
    fn dump(&self, prefix: &str) -> Result<Vec<Entry>, DbError> {
        let r = self.go("dump", json_obj! {"prefix" => prefix})?;
        let s = |e: &Value, k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        Ok(r.as_array()
            .map(|a| {
                a.iter()
                    .map(|e| Entry {
                        ns: s(e, "ns"),
                        col: s(e, "col"),
                        id: s(e, "id"),
                        value: e.get("value").cloned().unwrap_or(Value::Null),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[allow(dead_code)]
fn _unused(_: BTreeMap<String, Value>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalBackend;

    fn mem() -> Arc<dyn Backend> {
        Arc::new(LocalBackend::memory())
    }

    #[test]
    fn mirror_writes_everywhere_and_reads_from_survivor() {
        let (a, b) = (mem(), mem());
        let m = MirrorBackend::new(vec![a.clone(), b.clone()]);
        m.put("x", "c", "1", &Value::Int(1)).unwrap();
        assert_eq!(a.get("x", "c", "1").unwrap(), Some(Value::Int(1)));
        assert_eq!(b.get("x", "c", "1").unwrap(), Some(Value::Int(1)));
        assert!(m.delete("x", "c", "1").unwrap());
        assert_eq!(b.get("x", "c", "1").unwrap(), None);
    }

    #[test]
    fn shards_split_and_merge() {
        let (a, b) = (mem(), mem());
        let s = ShardedBackend::new(vec![a.clone(), b.clone()]);
        for i in 0..40 {
            s.put("x", "c", &format!("{i:02}"), &Value::Int(i)).unwrap();
        }
        let (na, nb) = (
            a.list("x", "c").unwrap().len(),
            b.list("x", "c").unwrap().len(),
        );
        assert!(na > 0 && nb > 0 && na + nb == 40);
        let all = s.list("x", "c").unwrap();
        assert_eq!(all.len(), 40);
        assert_eq!(all[0].0, "00");
        assert_eq!(s.get("x", "c", "07").unwrap(), Some(Value::Int(7)));
    }

    #[test]
    fn cache_serves_reads_and_sees_own_writes() {
        let inner = mem();
        let c = CachedBackend::new(inner.clone(), Duration::from_secs(60), 100);
        c.put("x", "c", "1", &Value::Int(1)).unwrap();
        assert_eq!(c.get("x", "c", "1").unwrap(), Some(Value::Int(1)));
        inner.put("x", "c", "1", &Value::Int(2)).unwrap(); // behind the cache's back
        assert_eq!(c.get("x", "c", "1").unwrap(), Some(Value::Int(1)), "cached");
        c.put("x", "c", "1", &Value::Int(3)).unwrap();
        assert_eq!(c.get("x", "c", "1").unwrap(), Some(Value::Int(3)));
        assert_eq!(c.list("x", "c").unwrap().len(), 1);
    }

    #[test]
    fn call_transport_round_trips() {
        let store = mem();
        let st = store.clone();
        let cb = CallBackend::new(move |m, p| serve_call(st.as_ref(), m, &p));
        cb.put("x/y", "c", "1", &Value::Str("hi".into())).unwrap();
        assert_eq!(
            store.get("x/y", "c", "1").unwrap(),
            Some(Value::Str("hi".into()))
        );
        assert_eq!(
            cb.get("x/y", "c", "1").unwrap(),
            Some(Value::Str("hi".into()))
        );
        assert_eq!(cb.get("x/y", "c", "nope").unwrap(), None);
        assert_eq!(cb.list("x/y", "c").unwrap().len(), 1);
        assert_eq!(cb.collections("x/y").unwrap(), vec!["c".to_string()]);
        assert_eq!(cb.dump("x").unwrap().len(), 1);
        assert!(cb.delete("x/y", "c", "1").unwrap());
    }
}
