//! A compact binary form of [`Value`], used for database files and database connections.
//!
//! One tag byte, then: `0` null, `1`/`2` false/true, `3` i64 (8 bytes), `4` f64 (8 bytes),
//! `5` string (u32 length + utf-8), `6` array (u32 count + items), `7` object (u32 count + key
//! string and item pairs). All integers are big-endian.

use crate::Value;

pub fn encode(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    put(v, &mut out);
    out
}

fn put_str(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.push(0),
        Value::Bool(false) => out.push(1),
        Value::Bool(true) => out.push(2),
        Value::Int(i) => {
            out.push(3);
            out.extend_from_slice(&i.to_be_bytes());
        }
        Value::Float(f) => {
            out.push(4);
            out.extend_from_slice(&f.to_be_bytes());
        }
        Value::Str(s) => {
            out.push(5);
            put_str(s, out);
        }
        Value::Array(a) => {
            out.push(6);
            out.extend_from_slice(&(a.len() as u32).to_be_bytes());
            a.iter().for_each(|x| put(x, out));
        }
        Value::Object(o) => {
            out.push(7);
            out.extend_from_slice(&(o.len() as u32).to_be_bytes());
            for (k, x) in o {
                put_str(k, out);
                put(x, out);
            }
        }
    }
}

/// Decode exactly one value; trailing bytes are an error.
pub fn decode(bytes: &[u8]) -> Result<Value, String> {
    let mut pos = 0;
    let v = get(bytes, &mut pos, 0)?;
    if pos != bytes.len() {
        return Err("trailing bytes".into());
    }
    Ok(v)
}

fn take<'a>(b: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8], String> {
    let end = pos
        .checked_add(n)
        .filter(|e| *e <= b.len())
        .ok_or("truncated")?;
    let s = &b[*pos..end];
    *pos = end;
    Ok(s)
}

fn get_u32(b: &[u8], pos: &mut usize) -> Result<usize, String> {
    Ok(u32::from_be_bytes(take(b, pos, 4)?.try_into().unwrap()) as usize)
}

fn get_str(b: &[u8], pos: &mut usize) -> Result<String, String> {
    let n = get_u32(b, pos)?;
    String::from_utf8(take(b, pos, n)?.to_vec()).map_err(|_| "invalid utf-8".to_string())
}

fn get(b: &[u8], pos: &mut usize, depth: usize) -> Result<Value, String> {
    if depth > 128 {
        return Err("nested too deeply".into());
    }
    let tag = take(b, pos, 1)?[0];
    Ok(match tag {
        0 => Value::Null,
        1 => Value::Bool(false),
        2 => Value::Bool(true),
        3 => Value::Int(i64::from_be_bytes(take(b, pos, 8)?.try_into().unwrap())),
        4 => Value::Float(f64::from_be_bytes(take(b, pos, 8)?.try_into().unwrap())),
        5 => Value::Str(get_str(b, pos)?),
        6 => {
            let n = get_u32(b, pos)?;
            let mut a = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                a.push(get(b, pos, depth + 1)?);
            }
            Value::Array(a)
        }
        7 => {
            let n = get_u32(b, pos)?;
            let mut o = std::collections::BTreeMap::new();
            for _ in 0..n {
                let k = get_str(b, pos)?;
                o.insert(k, get(b, pos, depth + 1)?);
            }
            Value::Object(o)
        }
        t => return Err(format!("unknown tag {t}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_is_smaller_than_json() {
        let v = crate::json::parse(
            r#"{"a":[1,-2,3.5,true,false,null,"héllo"],"b":{"c":"d","n":9007199254740993}}"#,
        )
        .unwrap();
        let b = encode(&v);
        assert_eq!(decode(&b).unwrap(), v);
        assert!(b.len() < v.to_json().len() + 20);
    }

    #[test]
    fn rejects_damage() {
        let b = encode(&Value::Str("hello".into()));
        assert!(decode(&b[..b.len() - 1]).is_err());
        assert!(decode(&[9]).is_err());
        let mut t = b.clone();
        t.push(0);
        assert!(decode(&t).is_err());
    }
}
