//! # Calling
//!
//! Audio and video calls, group calls and screensharing: the **signalling** half of calling.
//!
//! **There is no media transport in this crate.** It keeps the call state (who is in, who is
//! invited, who shares a screen) and delivers small signalling messages between participants through
//! a poll based queue per call. Audio/video frames are produced and consumed by clients.
//!
//! Two protocols (chosen when the call starts, see [`Protocol`]):
//!
//! * `p2p`: clients exchange `offer` / `answer` / `candidate` messages through this queue (WebRTC
//!   style) and then send media directly to each other. `relay` messages are refused.
//! * `relayed`: client-server-client. Besides the signalling kinds, clients may send opaque `relay`
//!   messages (for example base64 media chunks, up to [`MAX_SIGNAL_BYTES`]) which the server queues for
//!   the other participants. Polling is the only transport, so this is meant for low rates (and as a
//!   fallback when peers cannot reach each other), not for real time video.
//!
//! Calls start from a contact (`/calling/start?contact=ID`, linked from the contacts UI): the
//! contact's phone/email values are matched against tunic user names, so calling a contact that is a
//! user on this node rings them; otherwise the call is a dial-out record with a `target` address.
//!
//! * UI: `/calling` (your calls), `/calling/start?contact=ID`, `/calling/call?id=ID`
//! * API: `/calling/calls/{start,invite,join,leave,end,screenshare,signal,poll,config}` and
//!   `/calling/calls` (list) / `/calling/calls/get?id=`

mod feature;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use contacts::Contacts;
use database::{Database, DbError, Record, Table, Uuid};
use user::{Owned, Users};
use utils::unix_now;

pub use feature::{CallingFeature, ContextCalling, api, ui};

/// Largest accepted signalling message body.
pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;
/// Messages kept per call (oldest are dropped).
pub const QUEUE_LIMIT: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// Peers talk directly; the server only carries signalling.
    P2p,
    /// Client-server-client: the server also queues opaque `relay` payloads.
    Relayed,
}

impl Protocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Protocol::P2p => "p2p",
            Protocol::Relayed => "relayed",
        }
    }
    pub fn parse(s: &str) -> Option<Protocol> {
        match s.trim().to_ascii_lowercase().as_str() {
            "p2p" | "peer" | "direct" => Some(Protocol::P2p),
            "relayed" | "relay" | "csc" | "client-server-client" => Some(Protocol::Relayed),
            _ => None,
        }
    }
}

/// What the participants exchange.
pub const KINDS: [&str; 2] = ["audio", "video"];
/// Signal kinds a participant may send.
pub const SIGNAL_KINDS: [&str; 7] = ["offer", "answer", "candidate", "relay", "chat", "screenshare", "bye"];

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Call {
    pub id: Uuid,
    /// The user who started the call.
    pub owner: Uuid,
    #[record(default)]
    pub title: String,
    /// `audio` or `video`.
    pub kind: String,
    /// `p2p` or `relayed`.
    pub protocol: String,
    pub group: bool,
    /// `ringing` (waiting for somebody to join), `active`, `ended`.
    pub state: String,
    pub participants: Vec<Uuid>,
    pub invited: Vec<Uuid>,
    /// Participants who currently share their screen.
    pub sharing: Vec<Uuid>,
    /// Contact this call was started from (uuid string), if any.
    #[record(default)]
    pub contact: String,
    /// Dial-out address (phone/email) when the callee is not a user of this node.
    #[record(default)]
    pub target: String,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
    #[record(default)]
    pub ended_at: u64,
}

impl Owned for Call {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Call {
    pub fn is_member(&self, u: &Uuid) -> bool {
        self.participants.contains(u) || self.invited.contains(u)
    }
    pub fn is_ended(&self) -> bool {
        self.state == "ended"
    }
    pub fn protocol(&self) -> Protocol {
        Protocol::parse(&self.protocol).unwrap_or(Protocol::P2p)
    }
}

/// One signalling message in a call's queue.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct Signal {
    pub id: Uuid,
    /// The sender.
    pub owner: Uuid,
    pub call: Uuid,
    /// Addressed participant; `None` = everybody else.
    pub to: Option<Uuid>,
    pub kind: String,
    pub body: String,
    /// Increasing per node; poll with `after=<last seq>`.
    pub seq: u64,
    #[record(default)]
    pub created_at: u64,
}

impl Owned for Signal {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    NotFound,
    Forbidden,
    Invalid(String),
    Db(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::NotFound => write!(f, "Nothing found"),
            CallError::Forbidden => write!(f, "Forbidden"),
            CallError::Invalid(m) => write!(f, "{m}"),
            CallError::Db(m) => write!(f, "{m}"),
        }
    }
}

impl From<DbError> for CallError {
    fn from(e: DbError) -> Self {
        CallError::Db(e.to_string())
    }
}

fn invalid<T>(m: &str) -> Result<T, CallError> {
    Err(CallError::Invalid(m.into()))
}

/// Parameters of a new call.
#[derive(Clone, Debug, Default)]
pub struct StartCall {
    pub title: String,
    /// `audio` (default) or `video`.
    pub kind: String,
    /// `p2p` (default) or `relayed`.
    pub protocol: String,
    /// Users to ring.
    pub invite: Vec<Uuid>,
    /// Make it a group call even with a single invitee.
    pub group: bool,
    pub contact: String,
    pub target: String,
}

#[derive(Clone)]
pub struct Calling {
    pub calls: Table<Call>,
    pub signals: Table<Signal>,
    lock: Arc<Mutex<()>>,
    seq: Arc<AtomicU64>,
}

impl Calling {
    pub fn new(db: Database) -> Result<Calling, DbError> {
        let signals: Table<Signal> = Table::new(db.clone())?;
        let max = signals.all()?.iter().map(|s| s.seq).max().unwrap_or(0);
        Ok(Calling {
            calls: Table::new(db)?,
            signals,
            lock: Arc::new(Mutex::new(())),
            seq: Arc::new(AtomicU64::new(max)),
        })
    }

    pub fn get(&self, id: &Uuid) -> Option<Call> {
        self.calls.get(id).ok().flatten()
    }

    /// A call the user takes part in (or is invited to).
    pub fn get_for(&self, user: &Uuid, id: &Uuid) -> Result<Call, CallError> {
        self.get(id).filter(|c| c.is_member(user)).ok_or(CallError::NotFound)
    }

    pub fn start(&self, owner: Uuid, s: StartCall) -> Result<Call, CallError> {
        let kind = if s.kind.trim().is_empty() { "audio".to_string() } else { s.kind.trim().to_lowercase() };
        if !KINDS.contains(&kind.as_str()) {
            return invalid("kind must be audio or video");
        }
        let protocol = if s.protocol.trim().is_empty() {
            Protocol::P2p
        } else {
            Protocol::parse(&s.protocol).ok_or_else(|| CallError::Invalid("protocol must be p2p or relayed".into()))?
        };
        let mut invited: Vec<Uuid> = vec![];
        for u in s.invite {
            if u != owner && !invited.contains(&u) {
                invited.push(u);
            }
        }
        if invited.is_empty() && s.target.trim().is_empty() {
            return invalid("a call needs somebody to call: invite a user or give a target address");
        }
        let now = unix_now();
        let c = Call {
            id: Uuid::new_v4(),
            owner,
            title: s.title.trim().into(),
            kind,
            protocol: protocol.as_str().into(),
            group: s.group || invited.len() >= 2,
            state: "ringing".into(),
            participants: vec![owner],
            invited,
            sharing: vec![],
            contact: s.contact,
            target: s.target.trim().into(),
            created_at: now,
            updated_at: now,
            ended_at: 0,
        };
        self.calls.insert(&c)?;
        Ok(c)
    }

    /// Start a call to one of `owner`'s contacts. Users whose name equals one of the contact's phone
    /// numbers, emails (or the part before the `@`) are rung; the first phone (else email) is kept as the
    /// dial-out `target`.
    pub fn start_with_contact(
        &self,
        contacts: &Contacts,
        users: &Users,
        owner: Uuid,
        contact: &Uuid,
        kind: &str,
        protocol: &str,
    ) -> Result<Call, CallError> {
        let c = contacts.get(&owner, contact).ok_or(CallError::NotFound)?;
        let mut values: Vec<String> = c.phones().into_iter().chain(c.emails()).map(|t| t.value).collect();
        let locals: Vec<String> =
            values.iter().filter_map(|v| v.split_once('@').map(|(l, _)| l.to_string())).collect();
        values.extend(locals);
        let invite: Vec<Uuid> = values
            .iter()
            .filter_map(|v| users.find_by_name(v))
            .map(|u| u.id)
            .filter(|id| *id != owner)
            .take(1)
            .collect();
        let target = c.phones().first().or(c.emails().first()).map(|t| t.value.clone()).unwrap_or_default();
        if invite.is_empty() && target.is_empty() {
            return invalid("the contact has no phone, email or user to call");
        }
        self.start(
            owner,
            StartCall {
                title: c.full_name(),
                kind: kind.into(),
                protocol: protocol.into(),
                invite,
                group: false,
                contact: c.id.to_string(),
                target: if c.phones().is_empty() && c.emails().is_empty() { String::new() } else { target },
            },
        )
    }

    fn modify(&self, id: &Uuid, f: impl FnOnce(&mut Call) -> Result<(), CallError>) -> Result<Call, CallError> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.get(id).ok_or(CallError::NotFound)?;
        f(&mut c)?;
        c.updated_at = unix_now();
        let new = c.clone();
        self.calls.update(id, |x| *x = new)?;
        Ok(c)
    }

    /// Ask another user to join. The call becomes a group call once more than two people are in it.
    pub fn invite(&self, id: &Uuid, by: &Uuid, user: Uuid) -> Result<Call, CallError> {
        self.modify(id, |c| {
            if !c.participants.contains(by) {
                return Err(CallError::NotFound);
            }
            if c.is_ended() {
                return invalid("the call has ended");
            }
            if !c.is_member(&user) {
                c.invited.push(user);
            }
            if c.participants.len() + c.invited.iter().filter(|i| !c.participants.contains(i)).count() > 2 {
                c.group = true;
            }
            Ok(())
        })
    }

    pub fn join(&self, id: &Uuid, user: &Uuid) -> Result<Call, CallError> {
        self.modify(id, |c| {
            if c.is_ended() {
                return invalid("the call has ended");
            }
            if !c.is_member(user) {
                return Err(CallError::NotFound);
            }
            if !c.participants.contains(user) {
                if !c.group && c.participants.len() >= 2 {
                    return invalid("the call is full");
                }
                c.participants.push(*user);
            }
            if c.participants.len() >= 2 {
                c.state = "active".into();
            }
            Ok(())
        })
    }

    /// Leave a call. A one-to-one call ends when somebody leaves; a group call when the last one leaves.
    pub fn leave(&self, id: &Uuid, user: &Uuid) -> Result<Call, CallError> {
        self.modify(id, |c| {
            if !c.participants.contains(user) {
                return Err(CallError::NotFound);
            }
            c.participants.retain(|p| p != user);
            c.sharing.retain(|p| p != user);
            if c.participants.is_empty() || !c.group {
                c.state = "ended".into();
                c.ended_at = unix_now();
                c.sharing.clear();
            }
            Ok(())
        })
    }

    /// End the call for everybody. Only the user who started it may.
    pub fn end(&self, id: &Uuid, by: &Uuid) -> Result<Call, CallError> {
        self.modify(id, |c| {
            if !c.is_member(by) {
                return Err(CallError::NotFound);
            }
            if c.owner != *by {
                return Err(CallError::Forbidden);
            }
            c.state = "ended".into();
            c.ended_at = unix_now();
            c.sharing.clear();
            Ok(())
        })
    }

    /// Start or stop sharing a screen; other participants get a `screenshare` signal.
    pub fn screenshare(&self, id: &Uuid, user: &Uuid, on: bool) -> Result<Call, CallError> {
        let c = self.modify(id, |c| {
            if c.is_ended() {
                return invalid("the call has ended");
            }
            if !c.participants.contains(user) {
                return Err(CallError::Forbidden);
            }
            c.sharing.retain(|p| p != user);
            if on {
                c.sharing.push(*user);
            }
            Ok(())
        })?;
        self.signal(id, user, None, "screenshare", if on { "on" } else { "off" })?;
        Ok(c)
    }

    /// Queue a signalling message from a participant (to one member, or to everybody else).
    pub fn signal(&self, id: &Uuid, from: &Uuid, to: Option<Uuid>, kind: &str, body: &str) -> Result<u64, CallError> {
        let c = self.get(id).ok_or(CallError::NotFound)?;
        if !c.participants.contains(from) {
            return Err(CallError::NotFound);
        }
        if c.is_ended() && kind != "bye" {
            return invalid("the call has ended");
        }
        if !SIGNAL_KINDS.contains(&kind) {
            return invalid("unknown signal kind");
        }
        if kind == "relay" && c.protocol() != Protocol::Relayed {
            return invalid("this call is peer-to-peer: send media directly, not through the server");
        }
        if body.len() > MAX_SIGNAL_BYTES {
            return invalid("signal too large");
        }
        if let Some(t) = &to {
            if !c.is_member(t) {
                return invalid("`to` is not part of this call");
            }
        }
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.signals.insert(&Signal {
            id: Uuid::new_v4(),
            owner: *from,
            call: *id,
            to,
            kind: kind.into(),
            body: body.into(),
            seq,
            created_at: unix_now(),
        })?;
        // keep the queue bounded
        let mut mine = self.signals.find(|s| s.call == *id)?;
        if mine.len() > QUEUE_LIMIT {
            mine.sort_by_key(|s| s.seq);
            for s in &mine[..mine.len() - QUEUE_LIMIT] {
                let _ = self.signals.remove(&s.id);
            }
        }
        Ok(seq)
    }

    /// Messages for `me` with `seq > after`, oldest first (at most 200).
    pub fn poll(&self, id: &Uuid, me: &Uuid, after: u64) -> Result<Vec<Signal>, CallError> {
        self.get_for(me, id)?;
        let mut v = self.signals.find(|s| s.call == *id && s.seq > after && s.owner != *me && s.to.is_none_or(|t| t == *me))?;
        v.sort_by_key(|s| s.seq);
        v.truncate(200);
        Ok(v)
    }

    /// Calls `user` is in or invited to, newest first. `active_only` hides ended calls.
    pub fn calls_of(&self, user: &Uuid, active_only: bool) -> Vec<Call> {
        let mut v = self.calls.find(|c| c.is_member(user) && (!active_only || !c.is_ended())).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Calling, Uuid, Uuid, Uuid) {
        let c = Calling::new(Database::memory().scope("calls").unwrap()).unwrap();
        (c, Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4())
    }

    fn start(c: &Calling, owner: Uuid, invite: Vec<Uuid>, protocol: &str) -> Call {
        c.start(owner, StartCall { invite, protocol: protocol.into(), ..Default::default() }).unwrap()
    }

    #[test]
    fn one_to_one_lifecycle() {
        let (c, a, b, x) = setup();
        assert!(c.start(a, StartCall::default()).is_err(), "nobody to call");
        assert!(c.start(a, StartCall { invite: vec![b], kind: "fax".into(), ..Default::default() }).is_err());
        let call = start(&c, a, vec![b], "");
        assert_eq!((call.state.as_str(), call.group, call.protocol.as_str()), ("ringing", false, "p2p"));
        assert_eq!(c.join(&call.id, &x), Err(CallError::NotFound), "strangers cannot join");
        assert_eq!(c.join(&call.id, &b).unwrap().state, "active");
        assert_eq!(c.leave(&call.id, &b).unwrap().state, "ended", "1:1 ends when someone leaves");
        assert!(c.join(&call.id, &a).is_err());
        assert_eq!(c.calls_of(&a, true).len(), 0);
        assert_eq!(c.calls_of(&a, false).len(), 1);
    }

    #[test]
    fn group_calls_and_screenshare() {
        let (c, a, b, x) = setup();
        let call = start(&c, a, vec![b], "");
        let call = c.invite(&call.id, &a, x).unwrap();
        assert!(call.group);
        assert_eq!(c.invite(&call.id, &x, a), Err(CallError::NotFound), "only participants invite");
        c.join(&call.id, &b).unwrap();
        c.join(&call.id, &x).unwrap();
        assert_eq!(c.screenshare(&call.id, &b, true).unwrap().sharing, vec![b]);
        // the others are told
        let got = c.poll(&call.id, &x, 0).unwrap();
        assert_eq!((got[0].kind.as_str(), got[0].body.as_str()), ("screenshare", "on"));
        assert_eq!(c.leave(&call.id, &b).unwrap().sharing, Vec::<Uuid>::new());
        assert_eq!(c.get(&call.id).unwrap().state, "active", "group call goes on");
        assert_eq!(c.end(&call.id, &x), Err(CallError::Forbidden));
        assert_eq!(c.end(&call.id, &a).unwrap().state, "ended");
    }

    #[test]
    fn signalling_queue_and_protocols() {
        let (c, a, b, x) = setup();
        let p2p = start(&c, a, vec![b], "p2p");
        c.join(&p2p.id, &b).unwrap();
        assert!(c.signal(&p2p.id, &a, None, "relay", "x").is_err(), "no relay on p2p");
        assert!(c.signal(&p2p.id, &a, None, "bogus", "x").is_err());
        assert!(c.signal(&p2p.id, &x, None, "offer", "x").is_err(), "not in the call");
        let s1 = c.signal(&p2p.id, &a, None, "offer", "sdp").unwrap();
        let s2 = c.signal(&p2p.id, &b, Some(a), "answer", "sdp2").unwrap();
        assert!(s2 > s1);
        assert_eq!(c.poll(&p2p.id, &b, 0).unwrap().len(), 1, "own messages are not returned");
        assert_eq!(c.poll(&p2p.id, &a, 0).unwrap()[0].kind, "answer");
        assert!(c.poll(&p2p.id, &a, s2).unwrap().is_empty(), "after= skips what was seen");
        assert!(c.poll(&p2p.id, &x, 0).is_err());

        let rel = start(&c, a, vec![b], "relayed");
        c.join(&rel.id, &b).unwrap();
        c.signal(&rel.id, &a, Some(b), "relay", "AAEC").unwrap();
        assert_eq!(c.poll(&rel.id, &b, 0).unwrap()[0].body, "AAEC");
        let big = "x".repeat(MAX_SIGNAL_BYTES + 1);
        assert!(c.signal(&rel.id, &a, None, "relay", &big).is_err());
    }

    #[test]
    fn queue_is_bounded_and_seq_survives_reopen() {
        let db = Database::memory().scope("q").unwrap();
        let c = Calling::new(db.clone()).unwrap();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let call = start(&c, a, vec![b], "");
        for i in 0..(QUEUE_LIMIT + 5) {
            c.signal(&call.id, &a, None, "chat", &i.to_string()).unwrap();
        }
        assert_eq!(c.signals.find(|s| s.call == call.id).unwrap().len(), QUEUE_LIMIT);
        let again = Calling::new(db).unwrap();
        let s = again.signal(&call.id, &a, None, "chat", "next").unwrap();
        assert_eq!(s as usize, QUEUE_LIMIT + 6);
    }
}
