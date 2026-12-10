//! # Email
//!
//! One internal [`Email`] model for every protocol. SMTP / IMAP / POP3 and the web are all
//! translated into it.
//!
//! * Contacts: `from`, `sender` (sent as), `reply_to`, `to`, `cc`, `bcc`.
//! * Threads: `message_id`, `references`, `in_reply_to`; [`thread_of`] gives every message a thread id
//!   (first reference, else in-reply-to, else itself) so threads are real data, not a view trick.
//! * Content: `text`, `html`, `forwards` (message ids pulled in) and `attachments` (names).
//! * [`parse`] / [`render`] convert RFC 5322 text (multipart, quoted-printable, base64, encoded-word subjects,
//!   message/rfc822 forwards) to and from the model. Charsets other than UTF-8 are read lossily.
//! * Servers (std `TcpListener`, plain text, no TLS): SMTP receive with `AUTH PLAIN`, POP3, IMAP4rev1
//!   subset. See [`server`]. Mail to a local `user@domain` lands in that user's inbox; mail to other
//!   domains is handed to the smarthost in `email.relay` when set (a small SMTP client,
//!   [`smtp_send`]) and refused otherwise.
//!
//! API: `/email/{list,read,send,move,flag,delete}` and `/email/threads`; UI: `/email` (folders,
//! threads, compose form). Message bodies are never inserted into pages as html: the html part is
//! only offered as a download.

mod feature;
pub mod mime;
pub mod server;
pub use server::{MailServer, Protocol};

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContextEmail, EmailAddrs, EmailFeature, api, ui};
pub use mime::{Parsed, parse, render};

pub const FOLDERS: [&str; 4] = ["inbox", "sent", "drafts", "trash"];

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Email {
    pub id: Uuid,
    /// The mailbox owner (a tunic user).
    pub owner: Uuid,
    pub folder: String,
    /// Per owner increasing number (IMAP UID, POP3 order).
    pub uid: u64,
    pub from: String,
    #[record(default)]
    pub sender: String,
    pub reply_to: Vec<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    #[record(default)]
    pub subject: String,
    pub message_id: String,
    pub references: Vec<String>,
    #[record(default)]
    pub in_reply_to: String,
    #[record(default)]
    pub thread: String,
    #[record(default)]
    pub text: String,
    #[record(default)]
    pub html: String,
    pub forwards: Vec<String>,
    pub attachments: Vec<String>,
    #[record(default)]
    pub date: u64,
    #[record(default)]
    pub seen: bool,
}

impl Owned for Email {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

/// Thread id of a message.
pub fn thread_of(message_id: &str, references: &[String], in_reply_to: &str) -> String {
    references.first().cloned().filter(|r| !r.is_empty()).or_else(|| Some(in_reply_to.to_string()).filter(|r| !r.is_empty())).unwrap_or_else(|| message_id.to_string())
}

/// `Name <a@b.c>` or `a@b.c` -> `a@b.c` (lower case).
pub fn bare_address(s: &str) -> String {
    let s = s.trim();
    let a = match (s.rfind('<'), s.rfind('>')) {
        (Some(l), Some(r)) if l < r => &s[l + 1..r],
        _ => s,
    };
    a.trim().to_ascii_lowercase()
}

pub fn valid_address(a: &str) -> bool {
    let a = bare_address(a);
    match a.split_once('@') {
        Some((l, d)) => !l.is_empty() && !d.is_empty() && d.contains('.') | (d == "localhost") && !a.contains(char::is_whitespace) && !a.contains(['<', '>', '"', ',', ';']),
        None => false,
    }
}

/// A conversation: messages of one thread of one mailbox, oldest first.
#[derive(Clone, Debug)]
pub struct Thread {
    pub id: String,
    pub subject: String,
    pub messages: Vec<Email>,
}

#[derive(Clone)]
pub struct Mail {
    pub emails: Table<Email>,
    pub domain: String,
    pub users: user::Users,
    /// Smarthost for non-local recipients (`host:port`).
    pub relay: Option<String>,
    gate: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Mail {
    pub fn new(db: Database, users: user::Users, domain: &str, relay: Option<String>) -> Result<Mail, DbError> {
        Ok(Mail { emails: Table::new(db)?, domain: domain.to_ascii_lowercase(), users, relay, gate: Default::default() })
    }

    /// The local user an address belongs to.
    pub fn local_user(&self, addr: &str) -> Option<user::User> {
        let a = bare_address(addr);
        let (l, d) = a.split_once('@')?;
        (d == self.domain).then(|| self.users.find_by_name(l)).flatten()
    }

    pub fn address_of(&self, username: &str) -> String {
        format!("{}@{}", username.to_ascii_lowercase(), self.domain)
    }

    fn next_uid(&self, owner: &Uuid) -> u64 {
        self.emails.find(|e| e.owner == *owner).unwrap_or_default().iter().map(|e| e.uid).max().unwrap_or(0) + 1
    }

    /// Store a copy for `owner` in `folder`.
    pub fn store(&self, owner: &Uuid, folder: &str, p: &Parsed, seen: bool) -> Result<Email, String> {
        if !FOLDERS.contains(&folder) {
            return Err("unknown folder".into());
        }
        let _g = utils::lock(&self.gate);
        let message_id = if p.message_id.is_empty() { format!("<{}@{}>", Uuid::new_v4(), self.domain) } else { p.message_id.clone() };
        let e = Email {
            id: Uuid::new_v4(),
            owner: *owner,
            folder: folder.into(),
            uid: self.next_uid(owner),
            from: p.from.clone(),
            sender: p.sender.clone(),
            reply_to: p.reply_to.clone(),
            to: p.to.clone(),
            cc: p.cc.clone(),
            bcc: p.bcc.clone(),
            subject: p.subject.clone(),
            thread: thread_of(&message_id, &p.references, &p.in_reply_to),
            message_id,
            references: p.references.clone(),
            in_reply_to: p.in_reply_to.clone(),
            text: p.text.clone(),
            html: p.html.clone(),
            forwards: p.forwards.clone(),
            attachments: p.attachments.clone(),
            date: if p.date > 0 { p.date } else { unix_now() },
            seen,
        };
        self.emails.insert(&e).map_err(|e| e.to_string())?;
        Ok(e)
    }

    /// Deliver a message to the local mailboxes of `recipients` (bare addresses). Returns the
    /// recipients that are not local. Each local copy hides the `bcc` of the others.
    pub fn deliver_local(&self, recipients: &[String], p: &Parsed) -> Result<Vec<String>, String> {
        let mut remote = vec![];
        let mut seen = std::collections::HashSet::new();
        for r in recipients.iter().filter(|r| seen.insert(bare_address(r))) {
            match self.local_user(r) {
                Some(u) => {
                    let mut copy = p.clone();
                    // a recipient only sees the bcc line if it is itself the bcc recipient
                    copy.bcc.retain(|b| bare_address(b) == bare_address(r));
                    self.store(&u.id, "inbox", &copy, false)?;
                }
                None => remote.push(r.clone()),
            }
        }
        Ok(remote)
    }

    /// Send as `user`: file in Sent, deliver locally, hand the rest to the smarthost.
    pub fn send(&self, user: &user::User, mut p: Parsed) -> Result<Email, String> {
        let me = self.address_of(&user.username);
        if p.from.is_empty() {
            p.from = me.clone();
        } else if bare_address(&p.from) != me {
            return Err(format!("you can only send as {me}"));
        }
        let rcpt: Vec<String> = p.to.iter().chain(&p.cc).chain(&p.bcc).map(|a| bare_address(a)).collect();
        if rcpt.is_empty() {
            return Err("a message needs at least one recipient".into());
        }
        if let Some(bad) = rcpt.iter().find(|a| !valid_address(a)) {
            return Err(format!("`{bad}` is not an email address"));
        }
        if p.message_id.is_empty() {
            p.message_id = format!("<{}@{}>", Uuid::new_v4(), self.domain);
        }
        if p.date == 0 {
            p.date = unix_now();
        }
        let remote = self.deliver_local(&rcpt, &p)?;
        if !remote.is_empty() {
            let relay = self.relay.as_ref().ok_or_else(|| format!("no relay is configured: cannot send to {}", remote.join(", ")))?;
            mime::smtp_send(relay, &self.domain, &bare_address(&p.from), &remote, &render(&p)).map_err(|e| format!("relay: {e}"))?;
        }
        self.store(&user.id, "sent", &p, true)
    }

    pub fn folder(&self, owner: &Uuid, folder: &str) -> Vec<Email> {
        let mut v = self.emails.find(|e| e.owner == *owner && e.folder == folder).unwrap_or_default();
        v.sort_by_key(|e| e.uid);
        v
    }

    pub fn get(&self, owner: &Uuid, id: &Uuid) -> Option<Email> {
        self.emails.get(id).ok().flatten().filter(|e| e.owner == *owner)
    }

    pub fn move_to(&self, owner: &Uuid, id: &Uuid, folder: &str) -> Result<(), String> {
        if !FOLDERS.contains(&folder) {
            return Err("unknown folder".into());
        }
        self.get(owner, id).ok_or("Nothing found")?;
        self.emails.update(id, |e| e.folder = folder.into()).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_seen(&self, owner: &Uuid, id: &Uuid, seen: bool) -> Result<(), String> {
        self.get(owner, id).ok_or("Nothing found")?;
        self.emails.update(id, |e| e.seen = seen).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Delete for good (used for messages already in the trash and by POP3/IMAP expunge).
    pub fn purge(&self, owner: &Uuid, id: &Uuid) -> bool {
        self.get(owner, id).is_some() && self.emails.remove(id).unwrap_or(false)
    }

    /// Threads of a folder, newest activity first.
    pub fn threads(&self, owner: &Uuid, folder: &str) -> Vec<Thread> {
        let mut m: std::collections::BTreeMap<String, Vec<Email>> = Default::default();
        for e in self.folder(owner, folder) {
            m.entry(e.thread.clone()).or_default().push(e);
        }
        let mut v: Vec<Thread> = m
            .into_iter()
            .map(|(id, mut msgs)| {
                msgs.sort_by_key(|e| (e.date, e.uid));
                Thread { subject: msgs[0].subject.clone(), id, messages: msgs }
            })
            .collect();
        v.sort_by(|a, b| b.messages.last().map(|e| e.date).cmp(&a.messages.last().map(|e| e.date)).then(a.id.cmp(&b.id)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use user::UsersConfig;

    pub fn setup() -> Mail {
        let db = Database::memory();
        let users = user::Users::with_config(db.scope("u").unwrap(), UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        users.create_user("alice", "alice password", false).unwrap();
        users.create_user("bob", "bob password", false).unwrap();
        Mail::new(db.scope("m").unwrap(), users, "example.test", None).unwrap()
    }

    #[test]
    fn addresses() {
        assert_eq!(bare_address("Ann <ANN@Example.com>"), "ann@example.com");
        assert_eq!(bare_address(" x@y.z "), "x@y.z");
        assert!(valid_address("a@b.co") && valid_address("A <a@b.co>"));
        assert!(!valid_address("a@b") && !valid_address("nope") && !valid_address("a b@c.d"));
    }

    #[test]
    fn thread_ids() {
        assert_eq!(thread_of("<3>", &["<1>".into(), "<2>".into()], "<2>"), "<1>");
        assert_eq!(thread_of("<3>", &[], "<2>"), "<2>");
        assert_eq!(thread_of("<3>", &[], ""), "<3>");
    }

    #[test]
    fn local_delivery_threads_and_bcc() {
        let m = setup();
        let alice = m.users.find_by_name("alice").unwrap();
        let bob = m.users.find_by_name("bob").unwrap();
        let first = Parsed { to: vec!["bob@example.test".into()], bcc: vec!["alice@example.test".into(), "bob@example.test".into()], subject: "hi".into(), text: "hello".into(), ..Default::default() };
        let sent = m.send(&alice, first).unwrap();
        assert_eq!((sent.folder.as_str(), sent.from.as_str()), ("sent", "alice@example.test"));
        let inbox = m.folder(&bob.id, "inbox");
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].bcc, vec!["bob@example.test"], "others' bcc stays hidden");
        // bob replies: same thread on both sides
        let reply = Parsed { to: vec!["alice@example.test".into()], subject: "Re: hi".into(), text: "hey".into(), in_reply_to: sent.message_id.clone(), references: vec![sent.message_id.clone()], ..Default::default() };
        m.send(&bob, reply).unwrap();
        let t = m.threads(&alice.id, "inbox");
        assert_eq!((t.len(), t[0].messages.len()), (1, 2), "her own bcc copy and bob's reply share a thread");
        assert_eq!(m.threads(&bob.id, "inbox")[0].id, sent.message_id);
        assert_eq!(m.threads(&alice.id, "sent")[0].id, sent.message_id);
    }

    #[test]
    fn sending_rules() {
        let m = setup();
        let alice = m.users.find_by_name("alice").unwrap();
        assert!(m.send(&alice, Parsed::default()).is_err(), "no recipient");
        let p = Parsed { to: vec!["nobody@elsewhere.org".into()], ..Default::default() };
        assert!(m.send(&alice, p).unwrap_err().contains("no relay"));
        let spoof = Parsed { from: "bob@example.test".into(), to: vec!["alice@example.test".into()], ..Default::default() };
        assert!(m.send(&alice, spoof).is_err(), "cannot send as someone else");
        assert!(m.send(&alice, Parsed { to: vec!["not an address".into()], ..Default::default() }).is_err());
    }

    #[test]
    fn folders_flags_and_purge() {
        let m = setup();
        let alice = m.users.find_by_name("alice").unwrap();
        let bob = m.users.find_by_name("bob").unwrap();
        m.deliver_local(&["alice@example.test".into()], &Parsed { from: "x@y.zz".into(), subject: "s".into(), ..Default::default() }).unwrap();
        let e = m.folder(&alice.id, "inbox").remove(0);
        assert!(!e.seen);
        m.set_seen(&alice.id, &e.id, true).unwrap();
        assert!(m.set_seen(&bob.id, &e.id, true).is_err(), "not bob's");
        m.move_to(&alice.id, &e.id, "trash").unwrap();
        assert!(m.move_to(&alice.id, &e.id, "nowhere").is_err());
        assert_eq!(m.folder(&alice.id, "trash").len(), 1);
        assert!(!m.purge(&bob.id, &e.id));
        assert!(m.purge(&alice.id, &e.id));
    }
}
