use database::{ContextDb, Record, Uuid};
use element::{Page, button, field, form, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user};
use utils::{Context, Setting, Value, json_obj};

use crate::{WalletError, Wallets};

/// `ctx.wallets()` for features that take payments (the store).
pub trait ContextWallets {
    fn wallets(&self, who: &str) -> Result<Wallets, String>;
}
impl ContextWallets for Context {
    fn wallets(&self, who: &str) -> Result<Wallets, String> {
        self.get::<Wallets>().ok_or_else(|| format!("`{who}` needs the `wallet` feature"))
    }
}

pub struct WalletFeature;

impl FeatureTrait for WalletFeature {
    fn name(&self) -> &str {
        "wallet"
    }
    fn description(&self) -> &str {
        "digital wallets: transfers, refunds, double-entry ledger, charges for the store"
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![Setting::str("wallet.scope", Some("wallet"), "database scope this feature stores its data in")]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("wallet")?;
        let w = Wallets::new(ctx.scope("wallet", "wallet")?).map_err(|e| e.to_string())?;
        ctx.provide(w);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Wallets>(), ctx.get::<Users>()) {
            (Some(w), Some(u)) => ui(w, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Wallets>(), ctx.get::<Users>()) {
            (Some(w), Some(u)) => api(w, u),
            _ => Router::new(),
        }
    }
}

/// `12345` -> `123.45`
pub fn money(minor: i64) -> String {
    let sign = if minor < 0 { "-" } else { "" };
    let m = minor.unsigned_abs();
    format!("{sign}{}.{:02}", m / 100, m % 100)
}

fn status(e: &WalletError) -> u16 {
    match e {
        WalletError::Forbidden => 403,
        WalletError::NoSuchAccount | WalletError::NoSuchTransaction => 404,
        WalletError::Db(_) => 500,
        WalletError::InsufficientFunds | WalletError::KeyConflict | WalletError::Frozen | WalletError::RefundTooLarge(_) | WalletError::NotRefundable => 409,
        _ => 400,
    }
}

fn fail(e: WalletError) -> Response {
    Response::error(status(&e), e.to_string())
}

/// Body fields from json or a form.
fn params(req: &Request) -> Value {
    if let Ok(v) = req.json() {
        return v;
    }
    let mut o = Value::object();
    for (k, v) in req.form() {
        o.set(k, v);
    }
    o
}

fn amount_of(v: &Value, key: &str) -> Option<i64> {
    match v.get(key)? {
        Value::Str(s) => parse_money(s),
        x => x.as_i64(),
    }
}

/// `"12.34"` -> 1234, `"5"` -> 500. Whole-number JSON values are minor units.
fn parse_money(s: &str) -> Option<i64> {
    let s = s.trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.len() > 2 || whole.is_empty() && frac.is_empty() {
        return None;
    }
    let w: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let f: i64 = format!("{frac:0<2}").parse().ok()?;
    w.checked_mul(100)?.checked_add(f)
}

fn tx_value(t: &crate::WalletTx) -> Value {
    t.public_value()
}

/// Balance, history and a send form. Mounted at `/wallet`.
pub fn ui(ws: Wallets, users: Users) -> Router {
    let page = move |req: &Request| {
        let me = match acting_user(&users, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let bal = match ws.balance(&me) {
            Ok(b) => b,
            Err(e) => return fail(e),
        };
        let rows: Vec<Vec<String>> = ws
            .transactions(&me)
            .iter()
            .map(|t| {
                let sign = if t.from == me { "-" } else { "+" };
                vec![utils::unix_to_ical(t.created_at), t.kind.clone(), format!("{sign}{}", money(t.amount)), t.memo.clone(), t.id.to_string()]
            })
            .collect();
        let p = Page::new("Wallet")
            .add(heading(1, "Wallet"))
            .add(text(format!("Balance: {}", money(bal))))
            .add(heading(2, "Send money"))
            .add(form("/wallet/transfer", [field("To (user id)", "to", ""), field("Amount (e.g. 12.50)", "amount", ""), field("Memo", "memo", ""), button("Send")]))
            .add(heading(2, "History"))
            .add(table(["When (UTC)", "Kind", "Amount", "Memo", "Id"], rows));
        Response::page(req, &p)
    };
    Router::new().get("/", page).tag("wallet/authed")
}

/// json endpoints. Mounted at `/wallet`.
pub fn api(ws: Wallets, users: Users) -> Router {
    let (w, u) = (ws.clone(), users.clone());
    let me = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        match w.account(&me) {
            Ok(a) => Response::json(&json_obj! {"id" => a.id, "balance" => a.balance, "balance_display" => money(a.balance), "frozen" => a.frozen}),
            Err(e) => fail(e),
        }
    };

    let (w, u) = (ws.clone(), users.clone());
    let transfer = move |req: &Request| {
        let me = match u.from_request(req) {
            Some(m) => m.id,
            None => return Response::unauthorized(),
        };
        let b = params(req);
        let Some(to) = b.get("to").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`to` (user uuid) is required");
        };
        if u.get(&to).is_none() {
            return fail(WalletError::NoSuchAccount);
        }
        let Some(amount) = amount_of(&b, "amount") else {
            return Response::bad_request("`amount` is required");
        };
        let memo = b.get("memo").and_then(|v| v.as_str()).unwrap_or("");
        let key = b.get("key").and_then(|v| v.as_str()).unwrap_or("");
        match w.transfer(&me, &to, amount, memo, key) {
            Ok(t) => Response::json(&tx_value(&t)).status(201),
            Err(e) => fail(e),
        }
    };

    let (w, u) = (ws.clone(), users.clone());
    let deposit = move |req: &Request| {
        match u.from_request(req) {
            None => return Response::unauthorized(),
            Some(m) if !m.is_admin => return Response::forbidden(),
            Some(_) => {}
        }
        let b = params(req);
        let Some(to) = b.get("user").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`user` (uuid) is required");
        };
        if u.get(&to).is_none() {
            return fail(WalletError::NoSuchAccount);
        }
        let Some(amount) = amount_of(&b, "amount") else {
            return Response::bad_request("`amount` is required");
        };
        let memo = b.get("memo").and_then(|v| v.as_str()).unwrap_or("");
        let key = b.get("key").and_then(|v| v.as_str()).unwrap_or("");
        match w.deposit(&to, amount, memo, key) {
            Ok(t) => Response::json(&tx_value(&t)).status(201),
            Err(e) => fail(e),
        }
    };

    let (w, u) = (ws.clone(), users.clone());
    let refund = move |req: &Request| {
        let Some(me) = u.from_request(req) else {
            return Response::unauthorized();
        };
        let b = params(req);
        let Some(tx) = b.get("tx").and_then(|v| v.as_str()).and_then(Uuid::parse) else {
            return Response::bad_request("`tx` (uuid) is required");
        };
        let amount = amount_of(&b, "amount");
        let key = b.get("key").and_then(|v| v.as_str()).unwrap_or("");
        match w.refund(&tx, amount, &me.id, me.is_admin, key) {
            Ok(t) => Response::json(&tx_value(&t)).status(201),
            Err(e) => fail(e),
        }
    };

    let (w, u) = (ws.clone(), users.clone());
    let ledger = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let list: Vec<Value> = w.entries(&me).iter().map(|e| e.public_value()).collect();
        Response::json(&json_obj! {"entries" => list})
    };

    let (w, u) = (ws.clone(), users.clone());
    let txs = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let list: Vec<Value> = w.transactions(&me).iter().map(tx_value).collect();
        Response::json(&json_obj! {"transactions" => list})
    };

    let (w, u) = (ws, users);
    let read = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let Some(t) = req.query_param("id").and_then(Uuid::parse).and_then(|id| w.txs.get(&id).ok().flatten()) else {
            return fail(WalletError::NoSuchTransaction);
        };
        if t.from != me && t.to != me {
            return fail(WalletError::NoSuchTransaction); // other people's payments do not exist
        }
        Response::json(&tx_value(&t))
    };

    Router::new()
        .get("/me", me)
        .post("/transfer", transfer)
        .post("/deposit", deposit)
        .post("/refund", refund)
        .get("/ledger", ledger)
        .get("/transactions", txs)
        .get("/transactions/read", read)
        .tagged("wallet/apis")
}

#[cfg(test)]
mod tests {
    use super::*;
    use database::Database;

    fn setup() -> (Router, Wallets, Users, String, String, Uuid, Uuid) {
        let db = Database::memory();
        let users = Users::with_config(db.scope("u").unwrap(), user::UsersConfig { password_iterations: 20, ..Default::default() }).unwrap();
        let admin = users.create_user("root", "root password", true).unwrap().id;
        let bob = users.create_user("bob", "bob password", false).unwrap().id;
        let ck = |n: &str, p: &str| format!("session_id={}", users.login(n, p).unwrap().1.id);
        let (ca, cb) = (ck("root", "root password"), ck("bob", "bob password"));
        let w = Wallets::new(db.scope("w").unwrap()).unwrap();
        (api(w.clone(), users.clone()), w, users, ca, cb, admin, bob)
    }

    #[test]
    fn money_helpers() {
        assert_eq!(money(12345), "123.45");
        assert_eq!(money(-5), "-0.05");
        assert_eq!(parse_money("12.5"), Some(1250));
        assert_eq!(parse_money("5"), Some(500));
        assert_eq!(parse_money("1.234"), None);
        assert_eq!(parse_money("abc"), None);
    }

    #[test]
    fn http_flow() {
        let (r, w, _, ca, cb, admin, bob) = setup();
        let post = |p: &str, b: String, c: &str| r.handle(Request::post(p, b).with_header("cookie", c));
        // only admins deposit
        assert_eq!(post("/deposit", format!(r#"{{"user":"{bob}","amount":5000}}"#), &cb).status, 403);
        assert_eq!(post("/deposit", format!(r#"{{"user":"{bob}","amount":5000}}"#), &ca).status, 201);
        assert_eq!(r.handle(Request::get("/me")).status, 401);
        let me = r.handle(Request::get("/me").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(me.get("balance").unwrap().as_i64(), Some(5000));
        // pay the admin, with a decimal string, then too much
        assert_eq!(post("/transfer", format!(r#"{{"to":"{admin}","amount":"12.50","key":"a"}}"#), &cb).status, 201);
        assert_eq!(post("/transfer", format!(r#"{{"to":"{admin}","amount":"12.50","key":"a"}}"#), &cb).status, 201);
        assert_eq!(w.balance(&admin).unwrap(), 1250, "idempotent");
        assert_eq!(post("/transfer", format!(r#"{{"to":"{admin}","amount":999999}}"#), &cb).status, 409);
        assert_eq!(post("/transfer", format!(r#"{{"to":"{admin}","amount":0}}"#), &cb).status, 400);
        // refund by the receiver
        let t = w.transactions(&bob).into_iter().find(|t| t.kind == "transfer").unwrap();
        assert_eq!(post("/refund", format!(r#"{{"tx":"{}"}}"#, t.id), &cb).status, 403);
        assert_eq!(post("/refund", format!(r#"{{"tx":"{}","amount":250}}"#, t.id), &ca).status, 201);
        let list = r.handle(Request::get("/transactions").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(list.get("transactions").unwrap().as_array().unwrap().len(), 3);
        let ledger = r.handle(Request::get("/ledger").with_header("cookie", &cb)).json_body().unwrap();
        assert_eq!(ledger.get("entries").unwrap().as_array().unwrap().len(), 3);
        w.audit().unwrap();
    }

    #[test]
    fn page_renders() {
        let (_, w, users, _, cb, _, _) = setup();
        let r = ui(w, users);
        let p = r.handle(Request::get("/").with_header("cookie", &cb));
        assert!(p.body_str().contains("Balance: 0.00"), "{}", p.body_str());
        assert_eq!(r.handle(Request::get("/")).status, 401);
    }
}
