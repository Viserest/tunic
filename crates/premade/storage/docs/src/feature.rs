use std::collections::BTreeMap;

use database::{ContextDb, Uuid};
use element::{Page, button, form, heading, link, section, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user};
use utils::{Context, Setting, json_obj};

use crate::{Docs, Kind, shapes::Drawing, sheet::Sheet, slides};

/// One editor (a [`Kind`]) as a feature. They share the `Docs` service.
pub struct DocsFeature(pub Kind);

pub fn features() -> Vec<Box<dyn FeatureTrait>> {
    Kind::ALL.into_iter().map(|k| Box::new(DocsFeature(k)) as Box<dyn FeatureTrait>).collect()
}

impl FeatureTrait for DocsFeature {
    fn name(&self) -> &str {
        self.0.feature()
    }
    fn description(&self) -> &str {
        match self.0 {
            Kind::Document => "markdown documents with revisions",
            Kind::Spreadsheet => "spreadsheets with formulas, csv export",
            Kind::Presentation => "markdown slide decks",
            Kind::Illustrator => "vector drawings rendered to SVG",
        }
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn mount_point(&self) -> String {
        format!("/{}", self.0.feature())
    }
    fn settings(&self) -> Vec<Setting> {
        if self.0 == Kind::Document {
            vec![Setting::str("docs.scope", Some("docs"), "database scope shared by the four editors")]
        } else {
            vec![]
        }
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users(self.0.feature())?;
        if ctx.get::<Docs>().is_none() {
            let d = Docs::new(ctx.scope("docs", "docs")?).map_err(|e| e.to_string())?;
            ctx.provide(d);
        }
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Docs>(), ctx.get::<Users>()) {
            (Some(d), Some(u)) => ui(self.0, d, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Docs>(), ctx.get::<Users>()) {
            (Some(d), Some(u)) => api(self.0, d, u, ctx.get::<drive::Drive>()),
            _ => Router::new(),
        }
    }
}

/// Request fields from a json body or a form.
fn fields(req: &Request) -> BTreeMap<String, String> {
    if let Ok(v) = req.json() {
        if let Some(o) = v.as_object() {
            return o.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_json()))).collect();
        }
    }
    req.form().into_iter().collect()
}

fn id_of(req: &Request, f: &BTreeMap<String, String>) -> Option<Uuid> {
    req.query_param("id").map(String::from).or_else(|| f.get("id").cloned()).and_then(|s| Uuid::parse(&s))
}

/// Rendered view of the content of a document of this kind.
fn render(kind: Kind, content: &str) -> Page {
    let mut p = Page::new(kind.as_str());
    match kind {
        Kind::Document => {
            for e in crate::markdown::to_elements(content) {
                p = p.add(e);
            }
        }
        Kind::Presentation => {
            for (i, s) in slides::parse(content).unwrap_or_default().iter().enumerate() {
                p = p.add(slides::to_element(i + 1, s));
            }
        }
        Kind::Spreadsheet => {
            if let Ok(sh) = Sheet::parse(content) {
                let (cols, rows) = sh.extent();
                let heads: Vec<String> = std::iter::once(String::new()).chain((1..=cols).map(crate::sheet::col_name)).collect();
                let body: Vec<Vec<String>> = (1..=rows).map(|r| std::iter::once(r.to_string()).chain((1..=cols).map(|c| if sh.raw((c, r)).is_some() { sh.eval((c, r)).show() } else { String::new() })).collect()).collect();
                p = p.add(table(heads, body));
            }
        }
        Kind::Illustrator => {
            if let Ok(d) = Drawing::parse(content) {
                // Drawing::to_svg escapes everything it prints
                p = p.raw(d.to_svg());
            }
        }
    }
    p
}

/// Pages: the list (`/`) and a document view with an edit form (`/view?id=`).
pub fn ui(kind: Kind, docs: Docs, users: Users) -> Router {
    let (d, u) = (docs.clone(), users.clone());
    let list = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let mut p = Page::new(kind.feature()).add(heading(1, kind.feature()));
        let items = d.list(&me, kind);
        p = p.add(table(["Title", "Updated"], items.iter().map(|x| vec![x.title.clone(), utils::unix_to_date(x.updated_at)]).collect::<Vec<_>>()));
        for x in &items {
            p = p.add(link(format!("/{}/view?id={}", kind.feature(), x.id), format!("Open {}", x.title)));
        }
        Response::page(req, &p)
    };
    let (d, u) = (docs, users);
    let view = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(doc) = req.query_param("id").and_then(Uuid::parse).and_then(|id| d.get(&me, kind, &id)) else { return Response::error(404, "Nothing found") };
        let mut p = render(kind, &doc.content);
        p.title = doc.title.clone();
        let edit = form(
            format!("/{}/save", kind.feature()),
            [element::field("", "id", doc.id.to_string()), element::area("Content", "content", doc.content.clone()), button("Save")],
        );
        p = p.add(section([heading(2, "Edit"), edit.into()])).add(text(format!("{} earlier revisions", doc.revisions.len())));
        Response::page(req, &p)
    };
    Router::new().get("/", list).tag(&format!("{}/authed", kind.feature())).get("/view", view).tag(&format!("{}/authed", kind.feature()))
}

/// json endpoints of one editor, relative to its mount point.
pub fn api(kind: Kind, docs: Docs, users: Users, drive: Option<drive::Drive>) -> Router {
    let tag = format!("{}/apis", kind.feature());
    macro_rules! authed {
        ($users:expr, $docs:expr, |$me:ident, $d:ident, $req:ident| $body:expr) => {{
            let ($d, u) = ($docs.clone(), $users.clone());
            move |$req: &Request| {
                let $me = match acting_user(&u, $req) {
                    Ok(o) => o,
                    Err(r) => return r,
                };
                $body
            }
        }};
    }
    let list = authed!(users, docs, |me, d, req| {
        let v: Vec<_> = d.list(&me, kind).iter().map(|x| json_obj! {"id" => x.id.to_string(), "title" => x.title.clone(), "updated_at" => x.updated_at, "revisions" => x.revisions.len()}).collect();
        Response::json(&json_obj! {"documents" => v})
    });
    let create = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        match d.create(me, kind, f.get("title").map(String::as_str).unwrap_or(""), f.get("content").map(String::as_str).unwrap_or("")) {
            Ok(x) => Response::json(&json_obj! {"id" => x.id.to_string()}).status(201),
            Err(e) => Response::bad_request(e),
        }
    });
    let read = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        match id_of(req, &f).and_then(|id| d.get(&me, kind, &id)) {
            Some(x) => Response::json(&json_obj! {"id" => x.id.to_string(), "title" => x.title.clone(), "content" => x.content.clone(), "revisions" => x.revisions.len(), "updated_at" => x.updated_at}),
            None => Response::not_found(),
        }
    });
    let save = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        let Some(id) = id_of(req, &f) else { return Response::bad_request("`id` is required") };
        match d.save(&me, kind, &id, f.get("content").map(String::as_str).unwrap_or("")) {
            Ok(x) => Response::json(&json_obj! {"id" => x.id.to_string(), "revisions" => x.revisions.len()}),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(e),
        }
    });
    let rename = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        let Some(id) = id_of(req, &f) else { return Response::bad_request("`id` is required") };
        match d.rename(&me, kind, &id, f.get("title").map(String::as_str).unwrap_or("")) {
            Ok(_) => Response::json(&json_obj! {"msg" => "ok"}),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(e),
        }
    });
    let delete = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        match id_of(req, &f) {
            Some(id) if d.delete(&me, kind, &id) => Response::json(&json_obj! {"msg" => "ok"}),
            _ => Response::not_found(),
        }
    });
    let revisions = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        match id_of(req, &f).and_then(|id| d.get(&me, kind, &id)) {
            Some(x) => Response::json(&json_obj! {"revisions" => x.revisions.iter().enumerate().map(|(i, r)| json_obj! {"n" => i, "bytes" => r.len(), "preview" => r.chars().take(80).collect::<String>()}).collect::<Vec<_>>()}),
            None => Response::not_found(),
        }
    });
    let restore = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        let Some(id) = id_of(req, &f) else { return Response::bad_request("`id` is required") };
        let Some(n) = f.get("n").and_then(|n| n.parse().ok()) else { return Response::bad_request("`n` is required") };
        match d.restore(&me, kind, &id, n) {
            Ok(_) => Response::json(&json_obj! {"msg" => "ok"}),
            Err(e) if e == "Nothing found" => Response::not_found(),
            Err(e) => Response::bad_request(e),
        }
    });
    let export = authed!(users, docs, |me, d, req| {
        let f = fields(req);
        match id_of(req, &f).and_then(|id| d.get(&me, kind, &id)) {
            Some(x) => match kind.export(&x.content) {
                Ok(body) => Response::bytes(kind.content_type(), body.into_bytes()),
                Err(e) => Response::bad_request(e),
            },
            None => Response::not_found(),
        }
    });
    let to_drive = {
        let (d, u) = (docs.clone(), users.clone());
        move |req: &Request| {
            let me = match acting_user(&u, req) {
                Ok(o) => o,
                Err(r) => return r,
            };
            let Some(dr) = drive.as_ref() else { return Response::error(501, "the drive feature is not enabled") };
            let f = fields(req);
            let Some(x) = id_of(req, &f).and_then(|id| d.get(&me, kind, &id)) else { return Response::not_found() };
            let body = match kind.export(&x.content) {
                Ok(b) => b,
                Err(e) => return Response::bad_request(e),
            };
            let name: String = x.title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { '_' }).collect();
            match dr.upload(&me, &format!("{name}.{}", kind.extension()), Some(kind.content_type()), body.as_bytes(), None) {
                Ok(m) => Response::json(&json_obj! {"drive_file" => m.id.to_string()}).status(201),
                Err(e) => Response::bad_request(e.to_string()),
            }
        }
    };
    let mut r = Router::new()
        .get("/list", list)
        .tag(&tag)
        .post("/create", create)
        .tag(&tag)
        .get("/read", read)
        .tag(&tag)
        .post("/save", save)
        .tag(&tag)
        .post("/rename", rename)
        .tag(&tag)
        .post("/delete", delete)
        .tag(&tag)
        .get("/revisions", revisions)
        .tag(&tag)
        .post("/restore", restore)
        .tag(&tag)
        .get("/export", export)
        .tag(&tag)
        .post("/export/drive", to_drive)
        .tag(&tag);
    if kind == Kind::Spreadsheet {
        // set one cell without sending the whole sheet
        let cell = authed!(users, docs, |me, d, req| {
            let f = fields(req);
            let Some(id) = id_of(req, &f) else { return Response::bad_request("`id` is required") };
            let Some(doc) = d.get(&me, kind, &id) else { return Response::not_found() };
            let Some(pos) = f.get("cell").and_then(|c| crate::sheet::parse_ref(c)) else { return Response::bad_request("`cell` must look like B7") };
            let mut sh = Sheet::parse(&doc.content).unwrap_or_else(|_| Sheet::new());
            sh.set(pos, f.get("value").map(String::as_str).unwrap_or(""));
            match d.save(&me, kind, &id, &sh.to_content()) {
                Ok(_) => Response::json(&json_obj! {"value" => sh.eval(pos).show()}),
                Err(e) => Response::bad_request(e),
            }
        });
        r = r.post("/cell", cell).tag(&tag);
    }
    r
}
