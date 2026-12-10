//! # Docs
//!
//! Four small built-in editors on one store: **documents** (markdown), **spreadsheet** (grid with
//! formulas), **presentation** (markdown slides separated by `---`) and **illustrator** (a list of
//! shapes rendered to SVG).
//!
//! Honest scope: the TODO prefers integrating existing programs. Tunic cannot embed those, so these
//! are minimal implementations: markdown subset, formulas `+ - * /`, `SUM AVG MIN MAX COUNT ABS ROUND`,
//! rectangles/circles/lines/text. Editing is done by saving the whole content text (a textarea or an
//! api call); there is no live collaborative editing and no import of Office formats.
//!
//! * Every save keeps the previous content as a revision (the last [`MAX_REVISIONS`]), restorable.
//! * A document can be exported to the user's Drive (when the `drive` feature runs) as `md`, `csv`,
//!   `md` (slides) or `svg`.
//! * Each editor is a feature of its own ([`features`]) with its own mount point:
//!   `/documents`, `/spreadsheet`, `/presentation`, `/illustrator`.

mod feature;
pub mod markdown;
pub mod shapes;
pub mod sheet;
pub mod slides;

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{DocsFeature, api, features, ui};

pub const MAX_REVISIONS: usize = 20;
pub const MAX_CONTENT: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Document,
    Spreadsheet,
    Presentation,
    Illustrator,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Document, Kind::Spreadsheet, Kind::Presentation, Kind::Illustrator];
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Document => "document",
            Kind::Spreadsheet => "spreadsheet",
            Kind::Presentation => "presentation",
            Kind::Illustrator => "illustrator",
        }
    }
    /// The feature name (and tag prefix).
    pub fn feature(&self) -> &'static str {
        match self {
            Kind::Document => "documents",
            k => k.as_str(),
        }
    }
    pub fn extension(&self) -> &'static str {
        match self {
            Kind::Document | Kind::Presentation => "md",
            Kind::Spreadsheet => "csv",
            Kind::Illustrator => "svg",
        }
    }
    pub fn content_type(&self) -> &'static str {
        match self {
            Kind::Document | Kind::Presentation => "text/markdown; charset=utf-8",
            Kind::Spreadsheet => "text/csv; charset=utf-8",
            Kind::Illustrator => "image/svg+xml",
        }
    }
    /// Check content for this kind (a sheet and a drawing must parse).
    pub fn validate(&self, content: &str) -> Result<(), String> {
        if content.len() > MAX_CONTENT {
            return Err("content is too large".into());
        }
        match self {
            Kind::Document => Ok(()),
            Kind::Spreadsheet => sheet::Sheet::parse(content).map(|_| ()),
            Kind::Presentation => slides::parse(content).map(|_| ()),
            Kind::Illustrator => shapes::Drawing::parse(content).map(|_| ()),
        }
    }
    /// What gets exported: the evaluated csv for a sheet, the svg for a drawing, the text otherwise.
    pub fn export(&self, content: &str) -> Result<String, String> {
        match self {
            Kind::Spreadsheet => Ok(sheet::Sheet::parse(content)?.to_csv()),
            Kind::Illustrator => Ok(shapes::Drawing::parse(content)?.to_svg()),
            _ => Ok(content.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Doc {
    pub id: Uuid,
    pub owner: Uuid,
    /// `document`, `spreadsheet`, `presentation` or `illustrator`.
    pub kind: String,
    pub title: String,
    #[record(default)]
    pub content: String,
    /// Older contents, oldest first.
    pub revisions: Vec<String>,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
}

impl Owned for Doc {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Doc {
    pub fn kind(&self) -> Kind {
        Kind::ALL.into_iter().find(|k| k.as_str() == self.kind).unwrap_or(Kind::Document)
    }
}

#[derive(Clone)]
pub struct Docs {
    pub table: Table<Doc>,
}

impl Docs {
    pub fn new(db: Database) -> Result<Docs, DbError> {
        Ok(Docs { table: Table::new(db)? })
    }

    pub fn create(&self, owner: Uuid, kind: Kind, title: &str, content: &str) -> Result<Doc, String> {
        if title.trim().is_empty() {
            return Err("a title is required".into());
        }
        kind.validate(content)?;
        let now = unix_now();
        let d = Doc { id: Uuid::new_v4(), owner, kind: kind.as_str().into(), title: title.trim().into(), content: content.into(), revisions: vec![], created_at: now, updated_at: now };
        self.table.insert(&d).map_err(|e| e.to_string())?;
        Ok(d)
    }

    pub fn get(&self, owner: &Uuid, kind: Kind, id: &Uuid) -> Option<Doc> {
        self.table.get(id).ok().flatten().filter(|d| d.owner == *owner && d.kind == kind.as_str())
    }

    pub fn list(&self, owner: &Uuid, kind: Kind) -> Vec<Doc> {
        let mut v = self.table.find(|d| d.owner == *owner && d.kind == kind.as_str()).unwrap_or_default();
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        v
    }

    /// Replace the content; the old content becomes a revision (unless unchanged).
    pub fn save(&self, owner: &Uuid, kind: Kind, id: &Uuid, content: &str) -> Result<Doc, String> {
        kind.validate(content)?;
        let cur = self.get(owner, kind, id).ok_or("Nothing found")?;
        if cur.content == content {
            return Ok(cur);
        }
        let now = unix_now();
        self.table
            .update(id, |d| {
                d.revisions.push(std::mem::take(&mut d.content));
                if d.revisions.len() > MAX_REVISIONS {
                    d.revisions.remove(0);
                }
                d.content = content.to_string();
                d.updated_at = now;
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Nothing found".into())
    }

    /// Bring back revision `n` (0 = oldest kept). The current content becomes a new revision.
    pub fn restore(&self, owner: &Uuid, kind: Kind, id: &Uuid, n: usize) -> Result<Doc, String> {
        let cur = self.get(owner, kind, id).ok_or("Nothing found")?;
        let old = cur.revisions.get(n).ok_or("no such revision")?.clone();
        self.save(owner, kind, id, &old)
    }

    pub fn rename(&self, owner: &Uuid, kind: Kind, id: &Uuid, title: &str) -> Result<Doc, String> {
        if title.trim().is_empty() {
            return Err("a title is required".into());
        }
        self.get(owner, kind, id).ok_or("Nothing found")?;
        self.table.update(id, |d| d.title = title.trim().into()).map_err(|e| e.to_string())?.ok_or_else(|| "Nothing found".into())
    }

    pub fn delete(&self, owner: &Uuid, kind: Kind, id: &Uuid) -> bool {
        self.get(owner, kind, id).is_some() && self.table.remove(id).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Docs {
        Docs::new(Database::memory().scope("d").unwrap()).unwrap()
    }

    #[test]
    fn validation_per_kind() {
        let (d, me) = (docs(), Uuid::new_v4());
        assert!(d.create(me, Kind::Document, " ", "x").is_err());
        assert!(d.create(me, Kind::Illustrator, "bad", "blob 1 2 3").is_err());
        assert!(d.create(me, Kind::Illustrator, "ok", "canvas 100 100\nrect 1 1 5 5 red none").is_ok());
        assert!(d.create(me, Kind::Spreadsheet, "ok", "A1\t=1+2\n").is_ok());
        assert!(d.create(me, Kind::Document, "big", &"x".repeat(MAX_CONTENT + 1)).is_err());
    }

    #[test]
    fn revisions_and_restore() {
        let (d, me) = (docs(), Uuid::new_v4());
        let doc = d.create(me, Kind::Document, "notes", "v1").unwrap();
        d.save(&me, Kind::Document, &doc.id, "v2").unwrap();
        d.save(&me, Kind::Document, &doc.id, "v2").unwrap(); // unchanged: no new revision
        let v3 = d.save(&me, Kind::Document, &doc.id, "v3").unwrap();
        assert_eq!(v3.revisions, vec!["v1", "v2"]);
        let back = d.restore(&me, Kind::Document, &doc.id, 0).unwrap();
        assert_eq!((back.content.as_str(), back.revisions.len()), ("v1", 3));
        assert!(d.restore(&me, Kind::Document, &doc.id, 9).is_err());
        for i in 0..30 {
            d.save(&me, Kind::Document, &doc.id, &format!("n{i}")).unwrap();
        }
        assert_eq!(d.get(&me, Kind::Document, &doc.id).unwrap().revisions.len(), MAX_REVISIONS);
    }

    #[test]
    fn ownership_and_kind_are_enforced() {
        let (d, me, other) = (docs(), Uuid::new_v4(), Uuid::new_v4());
        let doc = d.create(me, Kind::Document, "mine", "x").unwrap();
        assert!(d.get(&other, Kind::Document, &doc.id).is_none());
        assert!(d.get(&me, Kind::Spreadsheet, &doc.id).is_none(), "a document is not a spreadsheet");
        assert!(d.save(&other, Kind::Document, &doc.id, "hacked").is_err());
        assert!(!d.delete(&other, Kind::Document, &doc.id));
        assert!(d.delete(&me, Kind::Document, &doc.id));
        assert!(d.list(&me, Kind::Document).is_empty());
    }

    #[test]
    fn exports() {
        assert_eq!(Kind::Spreadsheet.export("A1\t=1+2\nB1\thi\n").unwrap(), "3,hi\r\n");
        assert!(Kind::Illustrator.export("canvas 10 10\n").unwrap().contains("<svg"));
        assert_eq!(Kind::Document.export("# t").unwrap(), "# t");
    }
}
