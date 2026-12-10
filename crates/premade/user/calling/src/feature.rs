use contacts::Contacts;
use database::{ContextDb, Uuid};
use element::{Page, button, field, form, heading, link, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user};
use utils::{Context, Setting, Value, json_obj};

use crate::{Call, CallError, Calling, KINDS, StartCall};

pub trait ContextCalling {
    fn calling(&self, who: &str) -> Result<Calling, String>;
}
impl ContextCalling for Context {
    fn calling(&self, who: &str) -> Result<Calling, String> {
        self.get::<Calling>().ok_or_else(|| format!("`{who}` needs the `calling` feature"))
    }
}

pub struct CallingFeature;

impl FeatureTrait for CallingFeature {
    fn name(&self) -> &str {
        "calling"
    }
    fn description(&self) -> &str {
        "audio/video call signalling: 1:1 and group calls, screensharing, p2p or relayed, started from contacts"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user", "contacts"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("calling.scope", Some("calling"), "database scope this feature stores its data in"),
            Setting::list("calling.ice-servers", "STUN/TURN urls handed to clients by /calling/calls/config"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("calling")?;
        let c = Calling::new(ctx.scope("calling", "calling")?).map_err(|e| e.to_string())?;
        ctx.provide(c);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Calling>(), ctx.get::<Users>(), ctx.get::<Contacts>()) {
            (Some(c), Some(u), Some(k)) => ui(c, u, k),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Calling>(), ctx.get::<Users>(), ctx.get::<Contacts>()) {
            (Some(c), Some(u), Some(k)) => api(c, u, k, ctx.config.list("calling.ice-servers")),
            _ => Router::new(),
        }
    }
}

// ---------------------------------------------------------------- helpers

fn fail(e: CallError) -> Response {
    match e {
        CallError::NotFound => Response::error(404, "Nothing found"),
        CallError::Forbidden => Response::forbidden(),
        CallError::Invalid(m) => Response::bad_request(m),
        CallError::Db(m) => Response::internal(m),
    }
}

/// Arguments from a json body, a form body or the query string (in that order).
struct Args {
    body: Value,
    form: Vec<(String, String)>,
}

impl Args {
    fn of(req: &Request) -> Args {
        let body = req.json().ok().filter(|v| v.as_object().is_some()).unwrap_or_else(Value::object);
        Args { body, form: if req.body.is_empty() { vec![] } else { req.form() } }
    }
    fn str(&self, req: &Request, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(|v| v.as_str().map(String::from))
            .or_else(|| self.form.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
            .or_else(|| req.query_param(name).map(String::from))
            .filter(|s| !s.is_empty())
    }
    fn bool(&self, req: &Request, name: &str) -> Option<bool> {
        self.body
            .get(name)
            .and_then(|v| v.as_bool())
            .or_else(|| self.str(req, name).map(|s| matches!(s.as_str(), "1" | "true" | "on" | "yes")))
    }
    fn list(&self, req: &Request, name: &str) -> Vec<String> {
        if let Some(a) = self.body.get(name).and_then(|v| v.as_array()) {
            return a.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        }
        self.str(req, name).map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
    }
    fn uuid(&self, req: &Request, name: &str) -> Option<Uuid> {
        self.str(req, name).and_then(|s| Uuid::parse(&s))
    }
}

fn user_ref(users: &Users, s: &str) -> Option<Uuid> {
    Uuid::parse(s).filter(|id| users.get(id).is_some()).or_else(|| users.find_by_name(s).map(|u| u.id))
}

fn name_of(users: &Users, id: &Uuid) -> String {
    users.get(id).map(|u| u.username).unwrap_or_else(|| id.to_string())
}

fn names(users: &Users, ids: &[Uuid]) -> Vec<Value> {
    ids.iter().map(|i| Value::from(name_of(users, i))).collect()
}

fn call_json(users: &Users, c: &Call) -> Value {
    json_obj! {
        "id" => c.id,
        "title" => c.title.clone(),
        "kind" => c.kind.clone(),
        "protocol" => c.protocol.clone(),
        "group" => c.group,
        "state" => c.state.clone(),
        "owner" => name_of(users, &c.owner),
        "participants" => names(users, &c.participants),
        "invited" => names(users, &c.invited),
        "sharing" => names(users, &c.sharing),
        "contact" => c.contact.clone(),
        "target" => c.target.clone(),
        "created_at" => c.created_at,
        "ended_at" => c.ended_at,
    }
}

fn me(users: &Users, req: &Request) -> Result<Uuid, Response> {
    acting_user(users, req)
}

/// Start from the request: a contact, or users / a target address.
fn start_from(calling: &Calling, contacts: &Contacts, users: &Users, owner: Uuid, req: &Request) -> Result<Call, CallError> {
    let a = Args::of(req);
    let kind = a.str(req, "kind").unwrap_or_default();
    let protocol = a.str(req, "protocol").unwrap_or_default();
    if let Some(cid) = a.str(req, "contact") {
        let cid = Uuid::parse(&cid).ok_or_else(|| CallError::Invalid("`contact` must be a uuid".into()))?;
        return calling.start_with_contact(contacts, users, owner, &cid, &kind, &protocol);
    }
    let mut invite = vec![];
    for n in a.list(req, "users") {
        invite.push(user_ref(users, &n).ok_or_else(|| CallError::Invalid(format!("no such user `{n}`")))?);
    }
    calling.start(
        owner,
        StartCall {
            title: a.str(req, "title").unwrap_or_default(),
            kind,
            protocol,
            invite,
            group: a.bool(req, "group").unwrap_or(false),
            contact: String::new(),
            target: a.str(req, "target").unwrap_or_default(),
        },
    )
}

// ---------------------------------------------------------------- ui

/// Pages. Mounted at `/calling`.
pub fn ui(calling: Calling, users: Users, contacts: Contacts) -> Router {
    let (c, u) = (calling.clone(), users.clone());
    let index = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let calls = c.calls_of(&owner, false);
        let rows: Vec<Vec<String>> = calls
            .iter()
            .map(|x| {
                vec![
                    if x.title.is_empty() { x.id.to_string() } else { x.title.clone() },
                    x.kind.clone(),
                    x.protocol.clone(),
                    x.state.clone(),
                    names(&u, &x.participants).iter().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>().join(", "),
                ]
            })
            .collect();
        let mut p = Page::new("Calls").add(heading(1, "Calls")).add(table(["Call", "Kind", "Protocol", "State", "In the call"], rows));
        for x in &calls {
            p = p.add(link(format!("/calling/call?id={}", x.id), format!("Open {}", if x.title.is_empty() { x.id.to_string() } else { x.title.clone() })));
        }
        p = p.add(link("/contacts", "Start a call from your contacts"));
        Response::page(req, &p)
    };

    let (u, k) = (users.clone(), contacts.clone());
    let start_page = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let cid = req.query_param("contact").unwrap_or("").to_string();
        let who = Uuid::parse(&cid).and_then(|id| k.get(&owner, &id)).map(|c| c.full_name()).unwrap_or_default();
        let p = Page::new("Start a call")
            .add(heading(1, if who.is_empty() { "Start a call".to_string() } else { format!("Call {who}") }))
            .add(form(
                "/calling/start",
                [
                    field("Contact id", "contact", cid),
                    field("Kind (audio or video)", "kind", KINDS[0]),
                    field("Protocol (p2p or relayed)", "protocol", "p2p"),
                    button("Call"),
                ],
            ));
        Response::page(req, &p)
    };

    let (c, u, k) = (calling.clone(), users.clone(), contacts.clone());
    let start_post = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        match start_from(&c, &k, &u, owner, req) {
            Ok(call) => Response::redirect(&format!("/calling/call?id={}", call.id)),
            Err(e) => fail(e),
        }
    };

    let (c, u) = (calling.clone(), users.clone());
    let call_page = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let a = Args::of(req);
        let Some(id) = a.uuid(req, "id") else { return Response::bad_request("`id` (uuid) is required") };
        let call = match c.get_for(&owner, &id) {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let list = |ids: &[Uuid]| names(&u, ids).iter().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>().join(", ");
        let rows = vec![
            vec!["State".to_string(), call.state.clone()],
            vec!["Kind".into(), call.kind.clone()],
            vec!["Protocol".into(), call.protocol.clone()],
            vec!["Group".into(), call.group.to_string()],
            vec!["Started by".into(), name_of(&u, &call.owner)],
            vec!["In the call".into(), list(&call.participants)],
            vec!["Invited".into(), list(&call.invited)],
            vec!["Sharing a screen".into(), list(&call.sharing)],
            vec!["Dial-out target".into(), call.target.clone()],
        ];
        let act = |path: &str, label: &str| form(format!("/calling/calls/{path}"), [field("Call", "id", call.id.to_string()), button(label)]);
        let p = Page::new("Call")
            .add(heading(1, if call.title.is_empty() { "Call".to_string() } else { call.title.clone() }))
            .add(table(["", ""], rows))
            .add(text("Media is carried by the clients; this page manages the call."))
            .add(act("join", "Join"))
            .add(act("leave", "Leave"))
            .add(act("end", "End for everybody"))
            .add(link("/calling", "All calls"));
        Response::page(req, &p)
    };

    Router::new()
        .get("/", index)
        .tag("calling/authed")
        .get("/start", start_page)
        .tag("calling/authed")
        .post("/start", start_post)
        .tag("calling/authed")
        .get("/call", call_page)
        .tag("calling/authed")
}

// ---------------------------------------------------------------- api

/// json endpoints. Mounted at `/calling`; all of them live below `/calls`.
pub fn api(calling: Calling, users: Users, contacts: Contacts, ice_servers: Vec<String>) -> Router {
    // a call action: authenticate, read `id`, run, answer with the call
    macro_rules! action {
        ($calling:expr, $users:expr, |$c:ident, $me:ident, $id:ident, $a:ident, $req:ident| $body:expr) => {{
            let ($c, u) = ($calling.clone(), $users.clone());
            move |$req: &Request| {
                let $me = match me(&u, $req) {
                    Ok(o) => o,
                    Err(r) => return r,
                };
                let $a = Args::of($req);
                let Some($id) = $a.uuid($req, "id") else { return Response::bad_request("`id` (uuid) is required") };
                let _ = &$a;
                match (|| -> Result<_, CallError> { $body })() {
                    Ok(call) => Response::json(&json_obj! {"msg" => "ok", "content" => call_json(&u, &call)}),
                    Err(e) => fail(e),
                }
            }
        }};
    }

    let (c, u, k) = (calling.clone(), users.clone(), contacts.clone());
    let start = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        match start_from(&c, &k, &u, owner, req) {
            Ok(call) => Response::json(&json_obj! {"msg" => "Successfully created", "content" => call_json(&u, &call)}).status(201),
            Err(e) => fail(e),
        }
    };

    let (c, u) = (calling.clone(), users.clone());
    let list = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let active = Args::of(req).bool(req, "active").unwrap_or(false);
        let v: Vec<Value> = c.calls_of(&owner, active).iter().map(|x| call_json(&u, x)).collect();
        Response::json(&json_obj! {"calls" => v})
    };

    let (c, u) = (calling.clone(), users.clone());
    let get = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(id) = Args::of(req).uuid(req, "id") else { return Response::bad_request("`id` (uuid) is required") };
        match c.get_for(&owner, &id) {
            Ok(call) => Response::json(&call_json(&u, &call)),
            Err(e) => fail(e),
        }
    };

    let uu = users.clone();
    let invite = action!(calling, users, |c, me, id, a, req| {
        let who = a.str(req, "user").ok_or_else(|| CallError::Invalid("`user` is required".into()))?;
        let target = user_ref(&uu, &who).ok_or_else(|| CallError::Invalid(format!("no such user `{who}`")))?;
        c.invite(&id, &me, target)
    });
    let join = action!(calling, users, |c, me, id, a, req| c.join(&id, &me));
    let leave = action!(calling, users, |c, me, id, a, req| c.leave(&id, &me));
    let end = action!(calling, users, |c, me, id, a, req| c.end(&id, &me));
    let share = action!(calling, users, |c, me, id, a, req| c.screenshare(&id, &me, a.bool(req, "on").unwrap_or(true)));

    let (c, u) = (calling.clone(), users.clone());
    let signal = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let a = Args::of(req);
        let Some(id) = a.uuid(req, "id") else { return Response::bad_request("`id` (uuid) is required") };
        let to = match a.str(req, "to") {
            Some(t) => match user_ref(&u, &t) {
                Some(x) => Some(x),
                None => return Response::bad_request("no such user in `to`"),
            },
            None => None,
        };
        let kind = a.str(req, "kind").unwrap_or_default();
        let body = a.str(req, "body").unwrap_or_default();
        match c.signal(&id, &owner, to, &kind, &body) {
            Ok(seq) => Response::json(&json_obj! {"msg" => "queued", "seq" => seq}).status(201),
            Err(e) => fail(e),
        }
    };

    let (c, u) = (calling.clone(), users.clone());
    let poll = move |req: &Request| {
        let owner = match me(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let a = Args::of(req);
        let Some(id) = a.uuid(req, "id") else { return Response::bad_request("`id` (uuid) is required") };
        let after = a.str(req, "after").and_then(|s| s.parse().ok()).unwrap_or(0u64);
        match c.poll(&id, &owner, after) {
            Ok(v) => {
                let last = v.last().map(|s| s.seq).unwrap_or(after);
                let items: Vec<Value> = v
                    .iter()
                    .map(|s| json_obj! {"seq" => s.seq, "from" => name_of(&u, &s.owner), "to" => s.to.map(|t| name_of(&u, &t)).unwrap_or_default(), "kind" => s.kind.clone(), "body" => s.body.clone()})
                    .collect();
                Response::json(&json_obj! {"signals" => items, "last" => last})
            }
            Err(e) => fail(e),
        }
    };

    let ice = ice_servers;
    let u = users.clone();
    let config = move |req: &Request| {
        if let Err(r) = me(&u, req) {
            return r;
        }
        let servers: Vec<Value> = ice.iter().map(|s| Value::from(s.clone())).collect();
        let protocols: Vec<Value> = vec!["p2p".into(), "relayed".into()];
        Response::json(&json_obj! {"ice_servers" => servers, "protocols" => protocols, "max_signal_bytes" => crate::MAX_SIGNAL_BYTES})
    };

    Router::new()
        .get("/calls", list)
        .tag("calling/apis")
        .get("/calls/get", get)
        .tag("calling/apis")
        .get("/calls/config", config)
        .tag("calling/apis")
        .post("/calls/start", start)
        .tag("calling/apis")
        .post("/calls/invite", invite)
        .tag("calling/apis")
        .post("/calls/join", join)
        .tag("calling/apis")
        .post("/calls/leave", leave)
        .tag("calling/apis")
        .post("/calls/end", end)
        .tag("calling/apis")
        .post("/calls/screenshare", share)
        .tag("calling/apis")
        .post("/calls/signal", signal)
        .tag("calling/apis")
        .get("/calls/poll", poll)
        .tag("calling/apis")
}
