use std::sync::Arc;
use std::time::{Duration, Instant};

use tunic_node::*;
use utils::{Shutdown, Value, json_obj};

fn node(name: &str, listen: bool, join: Vec<String>, roles: &[&str], token: Option<&str>) -> Arc<Node> {
    Node::new(NodeConfig {
        name: name.into(),
        listen: listen.then(|| "127.0.0.1:0".into()),
        join,
        roles: roles.iter().map(|r| r.to_string()).collect(),
        token: token.map(String::from),
        ping_interval: Duration::from_millis(300),
        request_timeout: Duration::from_secs(3),
        ..NodeConfig::default()
    })
    .unwrap()
}

fn wait(mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn payload_roundtrip_every_shape() {
    let id = Identity::wildcard("1.2.3.4:5");
    let samples = vec![
        Payload::Ping,
        Payload::Announce(vec!["a".into(), "route:*".into()]),
        Payload::Database(Call::new("get", json_obj! {"scope" => "s", "id" => 3})),
        Payload::call("hpc", Call::new("pull", Value::Null)),
        Payload::call("my-own", Call::new("x", Value::Bool(true))),
        Payload::Router(RouterRequest { method: "GET".into(), target: "/a?b=1".into(), host: Some("h".into()), headers: vec![("k".into(), "v".into())], body: vec![1, 2] }),
        Payload::Drive(FileTransfer::Chunk { id: "f".into(), offset: 4, total: 9, data: vec![7; 5] }),
        Payload::Hello(Hello { identity: id, capabilities: vec!["x".into()] }),
        Payload::Error("no".into()),
    ];
    for p in samples {
        let bytes = p.encode();
        assert_eq!(bytes[0], PAYLOAD_VERSION);
        assert_eq!(bytes[1], p.type_id());
        let back = Payload::decode(&bytes).unwrap();
        assert_eq!(back.encode(), bytes);
    }
    assert!(matches!(Payload::call("hpc", Call::new("x", Value::Null)), Payload::Hpc(_)));
    assert!(Payload::decode(&[9, 1]).is_err());
}

#[test]
fn passive_node_joins_calls_both_ways_and_sees_abilities() {
    let sd = Shutdown::new();
    let hub = node("hub", true, vec![], &["database"], None);
    hub.register_service("database", |m, b| Ok(json_obj! {"method" => m, "echo" => b}));
    hub.start(&sd).unwrap();
    let addr = hub.local_addr().unwrap().to_string();
    // a node with no open port
    let worker = node("worker", false, vec![addr.clone()], &["hpc-worker"], None);
    worker.register_service("hpc", |_, _| Ok(Value::Str("done".into())));
    worker.start(&sd).unwrap();
    wait(|| worker.peers().len() == 1 && hub.peers().len() == 1);
    // abilities are known on both sides
    assert!(hub.peers_with_role("hpc-worker").len() == 1);
    assert!(worker.peers_with_role("database").len() == 1);
    // worker -> hub
    let r = worker.call_role("database", "database", "get", Value::Int(7)).unwrap();
    assert_eq!(r.get("method").and_then(|v| v.as_str()), Some("get"));
    // hub -> worker over the connection the worker opened
    let w = hub.peers_with_role("hpc-worker").remove(0);
    assert!(w.addr.is_none());
    assert_eq!(hub.call(&w.target(), "hpc", "pull", Value::Null).unwrap(), Value::Str("done".into()));
    // unknown service is an error, not a hang
    assert!(worker.call_role("database", "nope", "x", Value::Null).is_err());
    // role announced later reaches peers
    hub.add_role("late");
    wait(|| !worker.peers_with_role("late").is_empty());
    sd.trigger();
    hub.join();
    worker.join();
}

#[test]
fn gossip_forwarding_token_and_peers_file() {
    let sd = Shutdown::new();
    let dir = std::env::temp_dir().join(format!("tunic-node-test-{}", NodeId::random()));
    let a = Node::new(NodeConfig {
        name: "a".into(),
        listen: Some("127.0.0.1:0".into()),
        token: Some("mesh".into()),
        peers_file: Some(dir.join("peers.json")),
        ping_interval: Duration::from_millis(300),
        request_timeout: Duration::from_secs(3),
        ..NodeConfig::default()
    })
    .unwrap();
    a.start(&sd).unwrap();
    let a_addr = a.local_addr().unwrap().to_string();
    // wrong token cannot join
    let intruder = node("intruder", false, vec![], &[], Some("wrong"));
    intruder.start(&sd).unwrap();
    assert!(intruder.hello(&a_addr).is_err());
    assert!(a.peers().is_empty());
    // b and c (both passive) join a; they learn each other through a and can call through it
    let b = node("b", false, vec![a_addr.clone()], &[], Some("mesh"));
    let c = node("c", false, vec![a_addr.clone()], &["svc"], Some("mesh"));
    c.register_service("svc", |_, b| Ok(b));
    b.start(&sd).unwrap();
    c.start(&sd).unwrap();
    wait(|| b.peers().len() == 2 && c.peers().len() == 2);
    let c_info = b.peers_with_role("svc").remove(0);
    assert!(!c_info.direct, "b only knows c through a");
    let r = b.call(&c_info.target(), "svc", "echo", Value::Int(41)).unwrap();
    assert_eq!(r, Value::Int(41));
    // the peers file is readable from outside the program
    wait(|| std::fs::read_to_string(dir.join("peers.json")).map(|t| t.contains("\"peers\"") && t.matches("\"name\"").count() >= 3).unwrap_or(false));
    sd.trigger();
    a.join();
    let _ = std::fs::remove_dir_all(dir);
}
