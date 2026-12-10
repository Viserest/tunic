//! Filesystem backup as json: one readable file per collection.
//!
//! The live database keeps an append-only binary-ish log (or memory); a backup writes
//! `<dir>/<scope with / as __>/<collection>.json` as `{ "<id>": <document>, ... }`, and can be
//! loaded back into any backend.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use utils::Value;

use crate::{Backend, DbError};

fn file_for(dir: &Path, ns: &str, col: &str) -> PathBuf {
    dir.join(ns.replace('/', "__")).join(format!("{col}.json"))
}

/// Write every document under `prefix` to `dir`. Returns the number of documents.
pub fn backup_json(backend: &dyn Backend, dir: &Path, prefix: &str) -> Result<usize, DbError> {
    let mut by_col: BTreeMap<(String, String), BTreeMap<String, Value>> = BTreeMap::new();
    let mut n = 0;
    for e in backend.dump(prefix)? {
        by_col.entry((e.ns, e.col)).or_default().insert(e.id, e.value);
        n += 1;
    }
    for ((ns, col), docs) in by_col {
        let path = file_for(dir, &ns, &col);
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).map_err(|e| DbError::Io(e.to_string()))?;
        }
        let mut obj = Value::object();
        for (id, v) in docs {
            obj.set(id, v);
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, obj.to_json()).map_err(|e| DbError::Io(e.to_string()))?;
        fs::rename(&tmp, &path).map_err(|e| DbError::Io(e.to_string()))?;
    }
    Ok(n)
}

/// Load a backup written by [`backup_json`] into `backend`. Returns the number of documents.
pub fn restore_json(backend: &dyn Backend, dir: &Path) -> Result<usize, DbError> {
    let mut n = 0;
    let rd = fs::read_dir(dir).map_err(|e| DbError::Io(e.to_string()))?;
    for scope_dir in rd.flatten() {
        if !scope_dir.path().is_dir() {
            continue;
        }
        let ns = scope_dir.file_name().to_string_lossy().replace("__", "/");
        for f in fs::read_dir(scope_dir.path()).map_err(|e| DbError::Io(e.to_string()))?.flatten() {
            let path = f.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let col = path.file_stem().unwrap().to_string_lossy().to_string();
            let text = fs::read_to_string(&path).map_err(|e| DbError::Io(e.to_string()))?;
            let v = utils::json::parse(&text).map_err(|e| DbError::Invalid(format!("{}: {e}", path.display())))?;
            if let Some(o) = v.as_object() {
                for (id, doc) in o {
                    backend.put(&ns, &col, id, doc)?;
                    n += 1;
                }
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalBackend;

    #[test]
    fn backup_and_restore() {
        let a = LocalBackend::memory();
        a.put("app/user", "users", "1", &utils::json_obj! {"name" => "ann"}).unwrap();
        a.put("app/user", "users", "2", &utils::json_obj! {"name" => "bob"}).unwrap();
        a.put("other", "things", "x", &Value::Int(3)).unwrap();
        let dir = std::env::temp_dir().join(format!("tunic-db-backup-{}", utils::Uuid::new_v4()));
        assert_eq!(backup_json(&a, &dir, "").unwrap(), 3);
        assert!(dir.join("app__user/users.json").exists());
        let b = LocalBackend::memory();
        assert_eq!(restore_json(&b, &dir).unwrap(), 3);
        assert_eq!(b.get("app/user", "users", "2").unwrap().unwrap().get("name").and_then(|v| v.as_str()), Some("bob"));
        let _ = fs::remove_dir_all(dir);
    }
}
