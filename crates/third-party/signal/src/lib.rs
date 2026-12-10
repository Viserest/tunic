//! # Signal
//!
//! A bridge between `messaging` groups and Signal groups through a running
//! [`signal-cli`](https://github.com/AsamK/signal-cli) daemon (`signal-cli -a <number> daemon --tcp
//! 127.0.0.1:7583`), spoken to with its JSON-RPC interface (newline-delimited).
//!
//! **Tunic does not implement the Signal protocol.** End-to-end encryption happens inside
//! signal-cli; messages are plain text on the local socket and in tunic's database. Bridged groups
//! are therefore *not* end-to-end encrypted on the tunic side.
//!
//! * Incoming: `receive` notifications with a `dataMessage` in a mapped group become messages
//!   in the mapped tunic group (author `signal:<name or number>`).
//! * Outgoing: messages posted in a mapped tunic group are sent with the `send` method (not the
//!   ones that came in from Signal, so nothing echoes back).
//! * Mapping: `signal.groups.<signal group id> = "<tunic group name>"`.
//!
//! The JSON shapes follow signal-cli's documentation; they are covered by tests with sample
//! messages but have **not** been run against a real daemon.
//!
//! UI `/signal`, API `/signal/...` (administrators only).

mod feature;

pub use feature::{SignalFeature, SignalState};

use utils::Value;

/// A message received from Signal.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub group_id: String,
    pub author: String,
    pub body: String,
}

/// Convert one JSON-RPC line from the daemon. `None` for anything that is not a group text
/// message (receipts, typing indicators, direct messages, responses to our own calls).
pub fn convert_incoming(line: &str) -> Option<Incoming> {
    let v = utils::json::parse(line).ok()?;
    if v.get("method")?.as_str()? != "receive" {
        return None;
    }
    let env = v.get("params")?.get("envelope")?;
    let dm = env.get("dataMessage")?;
    let body = dm.get("message")?.as_str()?.to_string();
    let group_id = dm.get("groupInfo")?.get("groupId")?.as_str()?.to_string();
    let author = env
        .get("sourceName")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| env.get("sourceNumber").and_then(|s| s.as_str()))
        .or_else(|| env.get("source").and_then(|s| s.as_str()))
        .unwrap_or("unknown")
        .to_string();
    if body.trim().is_empty() {
        return None;
    }
    Some(Incoming { group_id, author, body })
}

/// JSON-RPC `send` request line (without the trailing newline).
pub fn send_request(id: u64, account: &str, group_id: &str, text: &str) -> String {
    let mut params = Value::object();
    params.set("groupId", group_id);
    params.set("message", text);
    if !account.is_empty() {
        params.set("account", account);
    }
    let mut r = Value::object();
    r.set("jsonrpc", "2.0");
    r.set("method", "send");
    r.set("id", id);
    r.set("params", params);
    r.to_json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_group_messages() {
        let line = r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+15550100","sourceNumber":"+15550100","sourceName":"Dana","timestamp":1,"dataMessage":{"timestamp":1,"message":"hello \"team\"","groupInfo":{"groupId":"abc=","type":"DELIVER"}}}}}"#;
        let m = convert_incoming(line).unwrap();
        assert_eq!(m, Incoming { group_id: "abc=".into(), author: "Dana".into(), body: "hello \"team\"".into() });
        // without a name the number is used
        let no_name = line.replace(r#""sourceName":"Dana","#, "");
        assert_eq!(convert_incoming(&no_name).unwrap().author, "+15550100");
    }

    #[test]
    fn everything_else_is_ignored() {
        assert!(convert_incoming(r#"{"jsonrpc":"2.0","id":1,"result":{"timestamp":5}}"#).is_none());
        assert!(convert_incoming(r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+1","receiptMessage":{}}}}"#).is_none());
        assert!(convert_incoming(r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"source":"+1","dataMessage":{"message":"direct"}}}}"#).is_none());
        assert!(convert_incoming(r#"{"jsonrpc":"2.0","method":"receive","params":{"envelope":{"dataMessage":{"message":"  ","groupInfo":{"groupId":"g"}}}}}"#).is_none());
        assert!(convert_incoming("not json").is_none());
    }

    #[test]
    fn send_request_is_valid_json() {
        let r = send_request(7, "+15550100", "abc=", "line1\nline \"2\"");
        let v = utils::json::parse(&r).unwrap();
        assert_eq!(v.get("method").and_then(|m| m.as_str()), Some("send"));
        let p = v.get("params").unwrap();
        assert_eq!(p.get("message").and_then(|m| m.as_str()), Some("line1\nline \"2\""));
        assert_eq!(p.get("groupId").and_then(|m| m.as_str()), Some("abc="));
        assert!(!r.contains('\n'), "one line per request");
    }
}
