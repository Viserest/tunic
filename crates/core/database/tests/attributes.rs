//! `#[tunic_allow]`, `#[tunic_event]` and `#[tunic_version]` on a record.

use database::{Database, Record, Table, Uuid, Value};

fn now() -> u64 {
    1_700_000_000
}

#[derive(Clone, Debug, PartialEq, Record)]
struct Account {
    #[tunic_allow(r)]
    id: Uuid,
    #[tunic_allow(cru)]
    name: String,
    #[tunic_allow(none)]
    #[tunic_event(on_c(true))]
    #[tunic_version(v2:c)]
    active: bool,
    #[tunic(allow(cu), event(on_cu(|v| format!("hashed:{}", v.as_str().unwrap_or("")))))]
    password: String,
    #[tunic_allow(r)]
    #[tunic_event(on_c(now))]
    created_at: u64,
    #[tunic_allow(r)]
    #[tunic_event(on_u(now), on_c(0))]
    updated_at: u64,
    #[tunic_version(v3:u(|old: String| Ok(old.len() as u64)))]
    #[tunic_allow(list, read)]
    nick_len: u64,
}

#[test]
fn allow_and_events_shape_documents() {
    assert!(
        Account::allowed("name", 'c')
            && Account::allowed("name", 'r')
            && Account::allowed("name", 'u')
            && !Account::allowed("name", 'd')
    );
    assert!(!Account::allowed("active", 'c') && !Account::allowed("active", 'r'));
    assert!(Account::allowed("id", 'r') && !Account::allowed("id", 'c'));
    assert!(Account::allowed("unknown_but_unrestricted", 'c'));

    let mut doc = Value::object();
    doc.set("name", "ann");
    doc.set("password", "secret");
    doc.set("active", false);
    Account::filter_input('c', &mut doc);
    assert!(
        doc.get("active").is_none(),
        "active may not be set by callers"
    );
    Account::apply_event('c', &mut doc);
    assert_eq!(doc.get("active"), Some(&Value::Bool(true)));
    assert_eq!(
        doc.get("password").and_then(|v| v.as_str()),
        Some("hashed:secret")
    );
    assert_eq!(
        doc.get("created_at").and_then(|v| v.as_i64()),
        Some(now() as i64)
    );
    assert_eq!(doc.get("updated_at").and_then(|v| v.as_i64()), Some(0));
    Account::apply_event('u', &mut doc);
    assert_eq!(
        doc.get("updated_at").and_then(|v| v.as_i64()),
        Some(now() as i64)
    );
}

#[derive(Clone, Debug, PartialEq, Record)]
#[record(collection = "things")]
struct ThingV3 {
    id: Uuid,
    #[tunic_version(v1:c, v3:u(|old: String| Ok(old.len() as u64)))]
    size: u64,
}

#[test]
fn old_documents_are_migrated_on_read() {
    assert_eq!(ThingV3::VERSION, 3);
    let table = Table::<ThingV3>::new(Database::memory().scope("t").unwrap()).unwrap();
    // a document written by version 1 of the program: `size` was a string and there is no `_v`
    let id = Uuid::new_v4();
    let mut old = Value::object();
    old.set("id", id);
    old.set("size", "twelve");
    table
        .database()
        .put("things", &id.to_string(), &old)
        .unwrap();
    assert_eq!(table.get(&id).unwrap().unwrap().size, 6);
    // writing stamps the current version, so it is not converted twice
    table.insert(&ThingV3 { id, size: 6 }).unwrap();
    assert_eq!(
        table
            .database()
            .get("things", &id.to_string())
            .unwrap()
            .unwrap()
            .get("_v")
            .and_then(|v| v.as_i64()),
        Some(3)
    );
    assert_eq!(table.get(&id).unwrap().unwrap().size, 6);
}
