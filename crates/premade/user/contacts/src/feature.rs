use element::{Page, button, field, form, heading, link, table, text};
use database::{ContextDb, Uuid};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user, owned_crud};
use utils::{Context, Setting, json_obj};

use crate::{Contact, Contacts};

pub trait ContextContacts {
    fn contacts(&self, who: &str) -> Result<Contacts, String>;
}
impl ContextContacts for Context {
    fn contacts(&self, who: &str) -> Result<Contacts, String> {
        self.get::<Contacts>().ok_or_else(|| format!("`{who}` needs the `contacts` feature"))
    }
}

pub struct ContactsFeature;

impl FeatureTrait for ContactsFeature {
    fn name(&self) -> &str {
        "contacts"
    }
    fn description(&self) -> &str {
        "address book: names, companies, typed phones/emails/websites, vCard export"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("contacts.scope", Some("contacts"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("contacts")?;
        let c = Contacts::new(ctx.scope("contacts", "contacts")?).map_err(|e| e.to_string())?;
        ctx.provide(c);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Contacts>(), ctx.get::<Users>()) {
            (Some(c), Some(u)) => ui(c, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Contacts>(), ctx.get::<Users>()) {
            (Some(c), Some(u)) => api(c, u),
            _ => Router::new(),
        }
    }
}

fn me(users: &Users, req: &Request) -> Result<Uuid, Response> {
    acting_user(users, req)
}

/// Pages: the address book and one contact. Mounted at `/contacts`.
pub fn ui(cs: Contacts, users: Users) -> Router {
    let (c, u) = (cs.clone(), users.clone());
    let index = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let q = req.query_param("q").unwrap_or("").to_string();
        let rows: Vec<Vec<String>> = c
            .search(&owner, &q)
            .iter()
            .map(|x| {
                vec![
                    x.full_name(),
                    x.company_name.clone(),
                    x.phones.first().cloned().unwrap_or_default(),
                    x.emails.first().cloned().unwrap_or_default(),
                    format!("/contacts/view?id={}", x.id),
                ]
            })
            .collect();
        let mut t = table(["Name", "Company", "Phone", "Email", "Open"], rows.iter().map(|r| r[..4].to_vec()).collect::<Vec<_>>());
        let _ = &mut t;
        let mut p = Page::new("Contacts")
            .add(heading(1, "Contacts"))
            .add(form("/contacts", [field("Search", "q", q.clone()), button("Search")]))
            .add(t);
        for r in &rows {
            p = p.add(link(r[4].clone(), format!("Open {}", r[0])));
        }
        Response::page(req, &p)
    };
    let (c, u) = (cs.clone(), users.clone());
    let view = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(x) = req.query_param("id").and_then(Uuid::parse).and_then(|id| c.get(&owner, &id)) else {
            return Response::error(404, "Nothing found");
        };
        Response::page(req, &contact_page(&x))
    };
    Router::new().get("/", index).tag("contacts/authed").get("/view", view).tag("contacts/authed")
}

fn contact_page(x: &Contact) -> Page {
    let list = |v: Vec<crate::Typed>| -> Vec<Vec<String>> { v.into_iter().map(|t| vec![t.kind, t.value]).collect() };
    let mut p = Page::new(&x.full_name())
        .add(heading(1, x.full_name()))
        .add(text(format!("{} {} {}", x.company_name, x.company_role, x.company_address).trim().to_string()))
        .add(heading(2, "Phone"))
        .add(table(["Type", "Number"], list(x.phones())))
        .add(heading(2, "Email"))
        .add(table(["Type", "Address"], list(x.emails())))
        .add(heading(2, "Websites"))
        .add(table(["Type", "Website"], list(x.websites())))
        .add(text(x.address.clone()))
        .add(text(x.notes.clone()));
    // direct links into the features that build on contacts
    p = p
        .add(link(format!("/calling/start?contact={}", x.id), "Call"))
        .add(link(format!("/messaging/new?contact={}", x.id), "Message"))
        .add(link("/contacts", "All contacts"));
    p
}

/// json: crud, search and vCard export. Mounted at `/contacts`.
pub fn api(cs: Contacts, users: Users) -> Router {
    let (c, u) = (cs.clone(), users.clone());
    let search = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let list: Vec<_> = c.search(&owner, req.query_param("q").unwrap_or("")).iter().map(|x| {
            use database::Record;
            x.public_value()
        }).collect();
        Response::json(&json_obj! {"contacts" => list})
    };
    let (c, u) = (cs.clone(), users.clone());
    let vcf = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let body: String = c.search(&owner, "").iter().map(|x| x.to_vcard()).collect();
        Response::bytes("text/vcard; charset=utf-8", body.into_bytes())
            .header("Content-Disposition", "attachment; filename=\"contacts.vcf\"")
    };
    Router::new()
        .get("/search", search)
        .tag("contacts/apis")
        .get("/export.vcf", vcf)
        .tag("contacts/apis")
        .merge(owned_crud(users, cs.table).tagged("contacts/apis"))
}
