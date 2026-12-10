//! # Hiring
//!
//! Job postings, applications and the applicant pipeline.
//!
//! * A [`Posting`] belongs to the user who created it (the employer side).
//! * Anyone may apply to an *open* posting on the public page `/hiring/apply?posting=ID` (online),
//!   and the employer can type in paper applications (`source = "paper"`).
//! * Applicants move through [`Stage`]s: applied -> screening -> interview -> offer -> hired; any open
//!   stage can go to rejected. Hired and rejected are final. Every move and note is kept in the
//!   application's history.
//! * `GET /hiring/hired.csv?posting=ID` exports the hired applicants.
//!
//! Only the posting's owner (or an administrator) sees its applications.

mod feature;

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContextHiring, HiringFeature, api, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Applied,
    Screening,
    Interview,
    Offer,
    Hired,
    Rejected,
}

impl Stage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Stage::Applied => "applied",
            Stage::Screening => "screening",
            Stage::Interview => "interview",
            Stage::Offer => "offer",
            Stage::Hired => "hired",
            Stage::Rejected => "rejected",
        }
    }
    pub fn parse(s: &str) -> Option<Stage> {
        Some(match s {
            "applied" => Stage::Applied,
            "screening" => Stage::Screening,
            "interview" => Stage::Interview,
            "offer" => Stage::Offer,
            "hired" => Stage::Hired,
            "rejected" => Stage::Rejected,
            _ => return None,
        })
    }
    pub fn is_final(&self) -> bool {
        matches!(self, Stage::Hired | Stage::Rejected)
    }
    /// Allowed moves: one step forward (skipping ahead is not allowed) or rejection from any open stage.
    pub fn can_move_to(&self, to: Stage) -> bool {
        use Stage::*;
        matches!((self, to), (Applied, Screening) | (Screening, Interview) | (Interview, Offer) | (Offer, Hired)) || (!self.is_final() && to == Rejected)
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Posting {
    pub id: Uuid,
    pub owner: Uuid,
    pub title: String,
    #[record(default)]
    pub description: String,
    #[record(default)]
    pub location: String,
    pub open: bool,
    #[record(default)]
    pub created_at: u64,
}

impl Owned for Posting {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Application {
    pub id: Uuid,
    pub posting: Uuid,
    pub name: String,
    pub email: String,
    #[record(default)]
    pub phone: String,
    /// Cover letter / resume text.
    #[record(default)]
    pub resume: String,
    /// `online` or `paper`.
    pub source: String,
    pub stage: String,
    /// `<unix time> <text>` lines: notes and stage changes.
    pub history: Vec<String>,
    #[record(default)]
    pub created_at: u64,
}

impl Application {
    pub fn stage(&self) -> Stage {
        Stage::parse(&self.stage).unwrap_or(Stage::Applied)
    }
}

fn email_ok(e: &str) -> bool {
    let e = e.trim();
    match e.split_once('@') {
        Some((l, d)) => !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !e.contains(char::is_whitespace),
        None => false,
    }
}

fn csv_cell(s: &str) -> String {
    // quoting plus protection against spreadsheet formula injection
    let s = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
    format!("\"{}\"", s.replace('"', "\"\""))
}

#[derive(Clone)]
pub struct Hiring {
    pub postings: Table<Posting>,
    pub applications: Table<Application>,
}

impl Hiring {
    pub fn new(db: Database) -> Result<Hiring, DbError> {
        Ok(Hiring { postings: Table::new(db.clone())?, applications: Table::new(db)? })
    }

    pub fn post(&self, owner: Uuid, title: &str, description: &str, location: &str) -> Result<Posting, String> {
        if title.trim().is_empty() {
            return Err("a posting needs a title".into());
        }
        let p = Posting { id: Uuid::new_v4(), owner, title: title.trim().into(), description: description.into(), location: location.into(), open: true, created_at: unix_now() };
        self.postings.insert(&p).map_err(|e| e.to_string())?;
        Ok(p)
    }

    /// Apply to an open posting. `source` is `online` (public form) or `paper` (entered by staff).
    pub fn apply(&self, posting: &Uuid, source: &str, name: &str, email: &str, phone: &str, resume: &str) -> Result<Application, String> {
        let p = self.postings.get(posting).map_err(|e| e.to_string())?.ok_or("Nothing found")?;
        if !p.open {
            return Err("this posting is closed".into());
        }
        if name.trim().is_empty() {
            return Err("name is required".into());
        }
        if !email_ok(email) {
            return Err("a valid email address is required".into());
        }
        if resume.len() > 20_000 {
            return Err("resume text is too long".into());
        }
        if self.applications.first(|a| a.posting == p.id && a.email.eq_ignore_ascii_case(email.trim())).map_err(|e| e.to_string())?.is_some() {
            return Err("an application with this email already exists for this posting".into());
        }
        let now = unix_now();
        let a = Application {
            id: Uuid::new_v4(),
            posting: p.id,
            name: name.trim().into(),
            email: email.trim().into(),
            phone: phone.trim().into(),
            resume: resume.into(),
            source: if source == "paper" { "paper" } else { "online" }.into(),
            stage: Stage::Applied.as_str().into(),
            history: vec![format!("{now} applied ({source})")],
            created_at: now,
        };
        self.applications.insert(&a).map_err(|e| e.to_string())?;
        Ok(a)
    }

    pub fn move_to(&self, id: &Uuid, to: Stage, note: &str) -> Result<Application, String> {
        let a = self.applications.get(id).map_err(|e| e.to_string())?.ok_or("Nothing found")?;
        if !a.stage().can_move_to(to) {
            return Err(format!("cannot move from {} to {}", a.stage, to.as_str()));
        }
        let line = format!("{} {} -> {}{}", unix_now(), a.stage, to.as_str(), if note.is_empty() { String::new() } else { format!(": {note}") });
        self.applications
            .update(id, |a| {
                a.stage = to.as_str().into();
                a.history.push(line);
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Nothing found".into())
    }

    pub fn note(&self, id: &Uuid, text: &str) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err("note is empty".into());
        }
        let line = format!("{} note: {}", unix_now(), text.trim());
        self.applications.update(id, |a| a.history.push(line)).map_err(|e| e.to_string())?.map(|_| ()).ok_or_else(|| "Nothing found".into())
    }

    pub fn for_posting(&self, posting: &Uuid) -> Vec<Application> {
        let mut v = self.applications.find(|a| a.posting == *posting).unwrap_or_default();
        v.sort_by_key(|a| (a.created_at, a.id));
        v
    }

    /// Whether `who` (not an admin) may see the applications of `posting`.
    pub fn owns(&self, who: &Uuid, posting: &Uuid) -> bool {
        self.postings.get(posting).ok().flatten().is_some_and(|p| p.owner == *who)
    }

    pub fn hired_csv(&self, posting: &Uuid) -> String {
        let mut o = String::from("name,email,phone,source\n");
        for a in self.for_posting(posting).iter().filter(|a| a.stage() == Stage::Hired) {
            o += &format!("{},{},{},{}\n", csv_cell(&a.name), csv_cell(&a.email), csv_cell(&a.phone), csv_cell(&a.source));
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Hiring, Uuid, Posting) {
        let h = Hiring::new(Database::memory().scope("h").unwrap()).unwrap();
        let boss = Uuid::new_v4();
        let p = h.post(boss, "Baker", "bread", "Oslo").unwrap();
        (h, boss, p)
    }

    #[test]
    fn stage_graph() {
        use Stage::*;
        assert!(Applied.can_move_to(Screening) && Applied.can_move_to(Rejected));
        assert!(!Applied.can_move_to(Interview), "no skipping");
        assert!(!Screening.can_move_to(Applied), "no going back");
        assert!(!Hired.can_move_to(Rejected) && !Rejected.can_move_to(Screening), "final");
        assert!(Offer.can_move_to(Hired));
    }

    #[test]
    fn apply_validation() {
        let (h, _, p) = setup();
        assert!(h.apply(&p.id, "online", "", "a@b.co", "", "").is_err());
        assert!(h.apply(&p.id, "online", "Ann", "not-an-email", "", "").is_err());
        let a = h.apply(&p.id, "online", "Ann", "ann@example.com", "", "cv").unwrap();
        assert_eq!(a.stage(), Stage::Applied);
        assert!(h.apply(&p.id, "paper", "Ann again", "ANN@example.com", "", "").is_err(), "one application per email");
        assert!(h.apply(&Uuid::new_v4(), "online", "Bob", "bob@example.com", "", "").is_err(), "unknown posting");
        h.postings.update(&p.id, |p| p.open = false).unwrap();
        assert!(h.apply(&p.id, "online", "Bob", "bob@example.com", "", "").is_err(), "closed");
    }

    #[test]
    fn pipeline_history_and_export() {
        let (h, boss, p) = setup();
        let a = h.apply(&p.id, "paper", "Ann \"A\" =cmd", "ann@example.com", "555", "").unwrap();
        assert_eq!(a.source, "paper");
        assert!(h.move_to(&a.id, Stage::Offer, "").is_err());
        for s in [Stage::Screening, Stage::Interview, Stage::Offer, Stage::Hired] {
            h.move_to(&a.id, s, "ok").unwrap();
        }
        h.note(&a.id, "start monday").unwrap();
        assert!(h.move_to(&a.id, Stage::Rejected, "").is_err());
        let a = h.applications.get(&a.id).unwrap().unwrap();
        assert_eq!(a.history.len(), 6);
        assert!(h.owns(&boss, &p.id) && !h.owns(&Uuid::new_v4(), &p.id));
        let csv = h.hired_csv(&p.id);
        assert!(csv.contains("\"Ann \"\"A\"\" =cmd\"") && csv.contains("\"ann@example.com\""), "{csv}");
        let b = h.apply(&p.id, "online", "=HYPERLINK(1)", "x@example.com", "", "").unwrap();
        for s in [Stage::Screening, Stage::Interview, Stage::Offer, Stage::Hired] {
            h.move_to(&b.id, s, "").unwrap();
        }
        assert!(h.hired_csv(&p.id).contains("\"'=HYPERLINK(1)\""), "formula injection is defused");
    }
}
