//! # SimpleX
//!
//! A bridge between `messaging` groups and SimpleX Chat groups through a running `simplex-chat`
//! CLI (`simplex-chat -p 5225`), whose WebSocket API takes JSON commands such as `#group text`.
//!
//! **Tunic does not implement the SimpleX protocols.** Encryption and the SMP/XFTP relays are the
//! CLI's job; bridged messages are plain text in tunic's database.
//!
//! * Incoming: `newChatItems` events for group messages received from members, for groups in the
//!   mapping, become messages in the mapped tunic group (author `simplex:<member>`).
//! * Outgoing: messages posted in a mapped tunic group are sent as `#<simplex group> <text>`
//!   (not the ones that came from SimpleX).
//! * Mapping: `simplex.groups.<simplex group name> = "<tunic group name>"`.
//!
//! The event shapes follow simplex-chat's published JSON API as remembered; they are covered by
//! tests with sample events but have **not** been run against a real `simplex-chat`.
//!
//! UI `/simplex`, API `/simplex/...` (administrators only).

mod feature;
pub mod ws;

pub use feature::{SimplexFeature, SimplexState};

use utils::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub group: String,
    pub author: String,
    pub body: String,
}

fn item_to_incoming(item: &Value) -> Option<Incoming> {
    let info = item.get("chatInfo")?;
    if info.get("type")?.as_str()? != "group" {
        return None;
    }
    let group = info.get("groupInfo")?.get("localDisplayName")?.as_str()?.to_string();
    let ci = item.get("chatItem")?;
    let dir = ci.get("chatDir")?;
    if dir.get("type")?.as_str()? != "groupRcv" {
        return None; // our own messages
    }
    let author = dir.get("groupMember")?.get("localDisplayName")?.as_str()?.to_string();
    let content = ci.get("content")?.get("msgContent")?;
    if content.get("type")?.as_str()? != "text" {
        return None;
    }
    let body = content.get("text")?.as_str()?.to_string();
    (!body.trim().is_empty()).then_some(Incoming { group, author, body })
}

/// Convert one WebSocket text message from the CLI into group messages.
pub fn convert_events(text: &str) -> Vec<Incoming> {
    let Ok(v) = utils::json::parse(text) else { return vec![] };
    let Some(resp) = v.get("resp") else { return vec![] };
    let kind = resp.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match kind {
        "newChatItems" => resp.get("chatItems").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(item_to_incoming).collect()).unwrap_or_default(),
        "newChatItem" => item_to_incoming(resp.get("chatItem").unwrap_or(resp)).into_iter().collect(),
        _ => vec![],
    }
}

/// Command line for the CLI: `#group text`. Line breaks would end the command, so they become spaces.
pub fn send_command(corr: u64, group: &str, text: &str) -> String {
    let flat: String = text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
    let mut o = Value::object();
    o.set("corrId", corr.to_string());
    o.set("cmd", format!("#{group} {flat}"));
    o.to_json()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: &str = r#"{"corrId":null,"resp":{"type":"newChatItems","user":{},"chatItems":[
      {"chatInfo":{"type":"group","groupInfo":{"localDisplayName":"team"}},"chatItem":{"chatDir":{"type":"groupRcv","groupMember":{"localDisplayName":"bob"}},"content":{"type":"rcvMsgContent","msgContent":{"type":"text","text":"hi all"}}}},
      {"chatInfo":{"type":"group","groupInfo":{"localDisplayName":"team"}},"chatItem":{"chatDir":{"type":"groupSnd"},"content":{"type":"sndMsgContent","msgContent":{"type":"text","text":"mine"}}}},
      {"chatInfo":{"type":"direct","contact":{}},"chatItem":{"chatDir":{"type":"directRcv"},"content":{"msgContent":{"type":"text","text":"dm"}}}},
      {"chatInfo":{"type":"group","groupInfo":{"localDisplayName":"team"}},"chatItem":{"chatDir":{"type":"groupRcv","groupMember":{"localDisplayName":"eve"}},"content":{"msgContent":{"type":"image","text":""}}}}
    ]}}"#;

    #[test]
    fn only_received_group_text_is_bridged() {
        let v = convert_events(EVENT);
        assert_eq!(v, vec![Incoming { group: "team".into(), author: "bob".into(), body: "hi all".into() }]);
        assert!(convert_events("garbage").is_empty());
        assert!(convert_events(r#"{"resp":{"type":"contactSubscribed"}}"#).is_empty());
    }

    #[test]
    fn commands_stay_on_one_line() {
        let c = send_command(3, "team", "a\nb \"q\"");
        let v = utils::json::parse(&c).unwrap();
        assert_eq!(v.get("cmd").and_then(|x| x.as_str()), Some("#team a b \"q\""));
        assert_eq!(v.get("corrId").and_then(|x| x.as_str()), Some("3"));
    }
}
