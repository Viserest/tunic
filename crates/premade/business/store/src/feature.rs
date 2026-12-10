use std::sync::Arc;

use database::{ContextDb, Uuid};
use element::{Page, heading, table, text};
use router::{FeatureTrait, Request, Response, Router};
use user::{ContextUsers, Users, acting_user, owned_crud};
use utils::{Context, Setting, json_obj};

use crate::{Payments, Store};

pub trait ContextStore {
    fn store(&self) -> Option<Store>;
}
impl ContextStore for Context {
    fn store(&self) -> Option<Store> {
        self.get::<Store>()
    }
}

pub struct StoreFeature;

fn money(c: u64) -> String {
    format!("{}.{:02}", c / 100, c % 100)
}

impl FeatureTrait for StoreFeature {
    fn name(&self) -> &str {
        "store"
    }
    fn description(&self) -> &str {
        "products, inventory, storefront, cash register and sales analytics"
    }
    fn requires(&self) -> Vec<&str> {
        vec!["user"]
    }
    fn settings(&self) -> Vec<Setting> {
        vec![
            Setting::str("store.scope", Some("store"), "database scope this feature stores its data in"),
            Setting::int("store.tax-bp", Some(0), "sales tax in basis points (825 = 8.25%)"),
        ]
    }
    fn start(&self, ctx: &mut Context) -> Result<(), String> {
        ctx.users("store")?;
        // wallet payments when the wallet feature runs before us (it has a lower priority number order)
        let pay: Option<Arc<dyn Payments>> = ctx.get::<wallet::Wallets>().map(|w| Arc::new(w) as Arc<dyn Payments>);
        let tax = ctx.config.int("store.tax-bp").unwrap_or(0).clamp(0, 10_000) as u64;
        let s = Store::new(ctx.scope("store", "store")?, tax, pay).map_err(|e| e.to_string())?;
        ctx.provide(s);
        Ok(())
    }
    fn ui(&self, ctx: &Context) -> Router {
        match (ctx.get::<Store>(), ctx.get::<Users>()) {
            (Some(s), Some(u)) => ui(s, u),
            _ => Router::new(),
        }
    }
    fn api(&self, ctx: &Context) -> Router {
        match (ctx.get::<Store>(), ctx.get::<Users>()) {
            (Some(s), Some(u)) => api(s, u),
            _ => Router::new(),
        }
    }
}

/// Public storefront (`/`), owner dashboard (`/dashboard`) and register page (`/register`).
pub fn ui(st: Store, users: Users) -> Router {
    let s = st.clone();
    let front = move |req: &Request| {
        let rows: Vec<Vec<String>> = s
            .products
            .find(|p| p.active)
            .unwrap_or_default()
            .iter()
            .map(|p| (p, s.stock(&p.id)))
            .filter(|(_, n)| *n > 0)
            .map(|(p, n)| vec![p.name.clone(), p.category.clone(), money(p.price_cents), n.to_string(), p.id.to_string()])
            .collect();
        Response::page(req, &Page::new("Store").add(heading(1, "Store")).add(table(["Product", "Category", "Price", "In stock", "Id"], rows)))
    };
    let (s, u) = (st.clone(), users.clone());
    let dash = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let days: Vec<Vec<String>> = s.per_day(&me).iter().rev().take(30).map(|(d, n, r)| vec![utils::unix_to_date(d * 86_400), n.to_string(), money(*r)]).collect();
        let prods: Vec<Vec<String>> = s.per_product(&me).iter().map(|(n, q, r)| vec![n.clone(), q.to_string(), money(*r)]).collect();
        let stock: Vec<Vec<String>> = s.products.find(|p| p.owner == me).unwrap_or_default().iter().map(|p| vec![p.name.clone(), money(p.price_cents), s.stock(&p.id).to_string()]).collect();
        let p = Page::new("Store dashboard")
            .add(heading(1, "Sales"))
            .add(table(["Day", "Sales", "Revenue"], days))
            .add(heading(2, "By product"))
            .add(table(["Product", "Units", "Revenue"], prods))
            .add(heading(2, "Inventory"))
            .add(table(["Product", "Price", "Stock"], stock));
        Response::page(req, &p)
    };
    let (s, u) = (st, users);
    let register = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let n = s.products.find(|p| p.owner == me).unwrap_or_default().len();
        Response::page(req, &Page::new("Register").add(heading(1, "Cash register")).add(text(format!("{n} products. Ring up sales with POST /store/register/sale {{\"items\":[{{\"product\":\"<id>\",\"qty\":1}}],\"method\":\"cash\"}}."))))
    };
    Router::new().get("/", front).tag("store/public").get("/dashboard", dash).tag("store/authed").get("/register", register).tag("store/authed")
}

fn cart_of(b: &utils::Value) -> Result<Vec<(Uuid, u64)>, String> {
    b.get("items")
        .and_then(|v| v.as_array())
        .ok_or("`items` is required")?
        .iter()
        .map(|i| {
            let p = i.get("product").and_then(|v| v.as_str()).and_then(Uuid::parse).ok_or("each item needs a `product` uuid")?;
            let q = i.get("qty").and_then(|v| v.as_u64()).ok_or("each item needs a `qty`")?;
            Ok((p, q))
        })
        .collect()
}

/// json: product crud (own products), stock, register sales, customer orders, analytics.
pub fn api(st: Store, users: Users) -> Router {
    let s = st.clone();
    let catalog = move |_: &Request| {
        let v: Vec<_> = s
            .products
            .find(|p| p.active)
            .unwrap_or_default()
            .iter()
            .map(|p| json_obj! {"id" => p.id.to_string(), "owner" => p.owner.to_string(), "name" => p.name.clone(), "category" => p.category.clone(), "price_cents" => p.price_cents, "stock" => s.stock(&p.id)})
            .collect();
        Response::json(&json_obj! {"products" => v})
    };
    let (s, u) = (st.clone(), users.clone());
    let stock = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let Some(pid) = b.get("product").and_then(|v| v.as_str()).and_then(Uuid::parse) else { return Response::bad_request("`product` is required") };
        if s.products.get(&pid).ok().flatten().is_none_or(|p| p.owner != me) {
            return Response::not_found();
        }
        let delta = b.get("delta").and_then(|v| v.as_i64()).unwrap_or(0);
        match s.adjust(&pid, delta, b.get("reason").and_then(|v| v.as_str()).unwrap_or("adjustment")) {
            Ok(n) => Response::json(&json_obj! {"stock" => n}),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (st.clone(), users.clone());
    let register = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let cart = match cart_of(&b) {
            Ok(c) => c,
            Err(e) => return Response::bad_request(e),
        };
        let buyer = b.get("buyer").and_then(|v| v.as_str()).and_then(Uuid::parse);
        match s.checkout(&me, buyer, &cart, b.get("method").and_then(|v| v.as_str()).unwrap_or("cash")) {
            Ok(sale) => Response::json(&json_obj! {"id" => sale.id.to_string(), "subtotal_cents" => sale.subtotal_cents, "tax_cents" => sale.tax_cents, "total_cents" => sale.total_cents}).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (st.clone(), users.clone());
    let order = move |req: &Request| {
        let Some(me) = u.from_request(req) else { return Response::unauthorized() };
        let b = match req.json() {
            Ok(b) => b,
            Err(e) => return Response::bad_request(e),
        };
        let cart = match cart_of(&b) {
            Ok(c) => c,
            Err(e) => return Response::bad_request(e),
        };
        let Some(first) = cart.first().and_then(|(p, _)| s.products.get(p).ok().flatten()) else { return Response::bad_request("unknown product") };
        // customers always pay from their own wallet
        match s.checkout(&first.owner, Some(me.id), &cart, "wallet") {
            Ok(sale) => Response::json(&json_obj! {"id" => sale.id.to_string(), "total_cents" => sale.total_cents}).status(201),
            Err(e) => Response::bad_request(e),
        }
    };
    let (s, u) = (st.clone(), users.clone());
    let analytics = move |req: &Request| {
        let me = match acting_user(&u, req) {
            Ok(o) => o,
            Err(r) => return r,
        };
        let days: Vec<_> = s.per_day(&me).iter().map(|(d, n, r)| json_obj! {"day" => *d, "sales" => *n, "revenue_cents" => *r}).collect();
        let prods: Vec<_> = s.per_product(&me).iter().map(|(n, q, r)| json_obj! {"product" => n.clone(), "units" => *q, "revenue_cents" => *r}).collect();
        Response::json(&json_obj! {"per_day" => days, "per_product" => prods})
    };
    Router::new()
        .get("/catalog", catalog)
        .tag("store/public")
        .post("/stock", stock)
        .tag("store/apis")
        .post("/register/sale", register)
        .tag("store/apis")
        .post("/order", order)
        .tag("store/apis")
        .get("/analytics", analytics)
        .tag("store/apis")
        .nest("/products", owned_crud(users, st.products).tagged("store/apis"))
}
