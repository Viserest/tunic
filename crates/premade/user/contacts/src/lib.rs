//! # Contacts
//!
//! A user's address book. A [`Contact`] keeps a name (first, middle, last), a company (name,
//! address, role), typed phone numbers / emails / websites, an address and free notes.
//!
//! * API: `/contacts/{list,create,read,update,delete}` (per user json crud), `GET /contacts/search?q=`
//!   and `GET /contacts/export.vcf` (vCard 3.0).
//! * UI: `/contacts` (searchable table) and `/contacts/view?id=` with direct links into calling and
//!   messaging, which use this crate to start a call or a chat.

mod feature;

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContactsFeature, ContextContacts, api, ui};

/// One typed entry such as `Mobile: +1 555 0100` (phone), `Work: a@b.c` (email), `Personal: https://x`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub kind: String,
    pub value: String,
}

impl Typed {
    pub fn new(kind: &str, value: &str) -> Typed {
        Typed { kind: kind.trim().into(), value: value.trim().into() }
    }
    /// `kind: value` (the stored form).
    pub fn encode(&self) -> String {
        format!("{}: {}", self.kind, self.value)
    }
    /// Parse the stored form. Without a `kind: ` prefix the kind is empty.
    pub fn decode(s: &str) -> Typed {
        match s.split_once(": ") {
            Some((k, v)) if !k.contains(['@', '/', ':']) => Typed::new(k, v),
            _ => Typed::new("", s),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Contact {
    pub id: Uuid,
    pub owner: Uuid,
    pub first: String,
    #[record(default)]
    pub middle: String,
    #[record(default)]
    pub last: String,
    #[record(default)]
    pub company_name: String,
    #[record(default)]
    pub company_address: String,
    #[record(default)]
    pub company_role: String,
    /// `Mobile: 555 0100`, `Work: ...` (see [`Typed`]).
    pub phones: Vec<String>,
    pub emails: Vec<String>,
    #[record(default)]
    pub address: String,
    pub websites: Vec<String>,
    #[record(default)]
    pub notes: String,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
}

impl Owned for Contact {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Contact {
    /// `First Middle Last` without the empty parts.
    pub fn full_name(&self) -> String {
        [&self.first, &self.middle, &self.last]
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim())
            .collect::<Vec<_>>()
            .join(" ")
    }
    pub fn phones(&self) -> Vec<Typed> {
        self.phones.iter().map(|s| Typed::decode(s)).collect()
    }
    pub fn emails(&self) -> Vec<Typed> {
        self.emails.iter().map(|s| Typed::decode(s)).collect()
    }
    pub fn websites(&self) -> Vec<Typed> {
        self.websites.iter().map(|s| Typed::decode(s)).collect()
    }
    /// Case-insensitive match on any text field.
    pub fn matches(&self, q: &str) -> bool {
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let mut hay = vec![
            self.full_name(),
            self.company_name.clone(),
            self.company_role.clone(),
            self.address.clone(),
            self.notes.clone(),
        ];
        hay.extend(self.phones.iter().chain(&self.emails).chain(&self.websites).cloned());
        hay.iter().any(|h| h.to_lowercase().contains(&q))
    }
    /// vCard 3.0.
    pub fn to_vcard(&self) -> String {
        fn esc(s: &str) -> String {
            s.replace('\\', "\\\\").replace(',', "\\,").replace(';', "\\;").replace('\n', "\\n")
        }
        let mut o = String::from("BEGIN:VCARD\r\nVERSION:3.0\r\n");
        o += &format!("N:{};{};{};;\r\n", esc(&self.last), esc(&self.first), esc(&self.middle));
        o += &format!("FN:{}\r\n", esc(&self.full_name()));
        if !self.company_name.is_empty() {
            o += &format!("ORG:{}\r\n", esc(&self.company_name));
        }
        if !self.company_role.is_empty() {
            o += &format!("TITLE:{}\r\n", esc(&self.company_role));
        }
        for p in self.phones() {
            o += &format!("TEL;TYPE={}:{}\r\n", esc(&p.kind.to_uppercase()), esc(&p.value));
        }
        for e in self.emails() {
            o += &format!("EMAIL;TYPE={}:{}\r\n", esc(&e.kind.to_uppercase()), esc(&e.value));
        }
        for w in self.websites() {
            o += &format!("URL:{}\r\n", esc(&w.value));
        }
        if !self.address.is_empty() {
            o += &format!("ADR;TYPE=HOME:;;{};;;;\r\n", esc(&self.address));
        }
        if !self.company_address.is_empty() {
            o += &format!("ADR;TYPE=WORK:;;{};;;;\r\n", esc(&self.company_address));
        }
        if !self.notes.is_empty() {
            o += &format!("NOTE:{}\r\n", esc(&self.notes));
        }
        o += "END:VCARD\r\n";
        o
    }
}

#[derive(Clone)]
pub struct Contacts {
    pub table: Table<Contact>,
}

impl Contacts {
    pub fn new(db: Database) -> Result<Contacts, DbError> {
        Ok(Contacts { table: Table::new(db)? })
    }

    pub fn add(&self, owner: Uuid, first: &str, last: &str) -> Result<Contact, String> {
        if first.trim().is_empty() && last.trim().is_empty() {
            return Err("a contact needs a first or last name".into());
        }
        let now = unix_now();
        let c = Contact {
            id: Uuid::new_v4(),
            owner,
            first: first.trim().into(),
            middle: String::new(),
            last: last.trim().into(),
            company_name: String::new(),
            company_address: String::new(),
            company_role: String::new(),
            phones: vec![],
            emails: vec![],
            address: String::new(),
            websites: vec![],
            notes: String::new(),
            created_at: now,
            updated_at: now,
        };
        self.table.insert(&c).map_err(|e| e.to_string())?;
        Ok(c)
    }

    pub fn get(&self, owner: &Uuid, id: &Uuid) -> Option<Contact> {
        self.table.get(id).ok().flatten().filter(|c| c.owner == *owner)
    }

    /// Contacts of `owner` matching `q`, sorted by name.
    pub fn search(&self, owner: &Uuid, q: &str) -> Vec<Contact> {
        let mut v = self.table.find(|c| c.owner == *owner && c.matches(q)).unwrap_or_default();
        v.sort_by_key(|c| (c.last.to_lowercase(), c.first.to_lowercase(), c.id));
        v
    }

    /// The first contact of `owner` that has this email or phone value.
    pub fn find_by_address(&self, owner: &Uuid, value: &str) -> Option<Contact> {
        let v = value.trim().to_lowercase();
        self.table
            .find(|c| {
                c.owner == *owner
                    && c.phones().iter().chain(c.emails().iter()).any(|t| t.value.to_lowercase() == v)
            })
            .ok()?
            .into_iter()
            .next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_vcard_and_typed() {
        let db = Database::memory();
        let cs = Contacts::new(db.scope("c").unwrap()).unwrap();
        let me = Uuid::new_v4();
        assert!(cs.add(me, " ", "").is_err());
        let mut c = cs.add(me, "Ada", "Lovelace").unwrap();
        c.phones.push(Typed::new("Mobile", "555 0100").encode());
        c.emails.push(Typed::new("Work", "ada@example.com").encode());
        c.company_name = "Analytical, Inc".into();
        cs.table.update(&c.id, |x| *x = c.clone()).unwrap();
        cs.add(Uuid::new_v4(), "Ada", "Other").unwrap();
        assert_eq!(cs.search(&me, "ada").len(), 1);
        assert_eq!(cs.search(&me, "555").len(), 1);
        assert_eq!(cs.search(&me, "zzz").len(), 0);
        assert_eq!(cs.find_by_address(&me, "ADA@example.com").unwrap().id, c.id);
        let v = c.to_vcard();
        assert!(v.contains("FN:Ada Lovelace") && v.contains("TEL;TYPE=MOBILE:555 0100"), "{v}");
        assert!(v.contains("ORG:Analytical\\, Inc"));
        assert_eq!(Typed::decode("Work: a@b.c"), Typed::new("Work", "a@b.c"));
        assert_eq!(Typed::decode("https://x.y").kind, "");
    }
}
