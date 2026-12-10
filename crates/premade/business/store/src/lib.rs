//! # Store
//!
//! Products, inventory, a storefront, a cash register and sales analytics.
//!
//! * [`Product`] prices are integer minor units (cents). Stock is never stored as a number that can
//!   drift: it is the sum of [`StockMove`]s, and a sale or adjustment that would make it negative is
//!   refused. A [`Sale`] is created atomically: all lines are checked first, then stock moves and
//!   the sale are written (and undone if a later write fails).
//! * Payment: `cash` (the register just records it) or `wallet` through the [`Payments`] trait,
//!   implemented for `wallet::Wallets`. A wallet payment that fails leaves stock untouched.
//! * Tax is a rate in basis points on the subtotal, rounded half up.
//! * Public storefront `/store` lists active products in stock. Signed-in customers order with
//!   `POST /store/order` (pays from their wallet); the owner rings up sales with
//!   `POST /store/register/sale`.
//! * Analytics: sales per day and per product.
//!
//! A cart can only hold products of one store owner.

mod feature;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContextStore, StoreFeature, api, ui};

/// How a wallet payment is taken. `key` makes retries safe.
pub trait Payments: Send + Sync {
    fn charge(&self, payer: &Uuid, merchant: &Uuid, cents: i64, memo: &str, key: &str) -> Result<(), String>;
}

impl Payments for wallet::Wallets {
    fn charge(&self, payer: &Uuid, merchant: &Uuid, cents: i64, memo: &str, key: &str) -> Result<(), String> {
        wallet::Wallets::charge(self, payer, merchant, cents, memo, key).map(|_| ()).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Product {
    pub id: Uuid,
    /// The store owner.
    pub owner: Uuid,
    pub name: String,
    #[record(default)]
    pub sku: String,
    #[record(default)]
    pub category: String,
    pub price_cents: u64,
    #[record(default)]
    pub description: String,
    pub active: bool,
}

impl Owned for Product {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct StockMove {
    pub id: Uuid,
    pub product: Uuid,
    pub delta: i64,
    /// `restock`, `sale`, `adjustment`, ...
    pub reason: String,
    pub at: u64,
}

/// One sold line, stored as `product|qty|unit_price_cents|name`.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub product: Uuid,
    pub qty: u64,
    pub unit_cents: u64,
    pub name: String,
}

impl Line {
    pub fn encode(&self) -> String {
        format!("{}|{}|{}|{}", self.product, self.qty, self.unit_cents, self.name.replace('|', "/"))
    }
    pub fn decode(s: &str) -> Option<Line> {
        let mut p = s.splitn(4, '|');
        Some(Line { product: Uuid::parse(p.next()?)?, qty: p.next()?.parse().ok()?, unit_cents: p.next()?.parse().ok()?, name: p.next()?.to_string() })
    }
    pub fn total(&self) -> u64 {
        self.qty * self.unit_cents
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Sale {
    pub id: Uuid,
    pub owner: Uuid,
    /// Who rang it up (the owner or a customer for online orders).
    pub buyer: Option<Uuid>,
    pub lines: Vec<String>,
    pub subtotal_cents: u64,
    pub tax_cents: u64,
    pub total_cents: u64,
    /// `cash` or `wallet`.
    pub method: String,
    pub at: u64,
}

impl Sale {
    pub fn lines(&self) -> Vec<Line> {
        self.lines.iter().filter_map(|l| Line::decode(l)).collect()
    }
}

/// `subtotal * bp / 10000`, rounded half up.
pub fn tax_for(subtotal: u64, basis_points: u64) -> u64 {
    (subtotal * basis_points + 5_000) / 10_000
}

#[derive(Clone)]
pub struct Store {
    pub products: Table<Product>,
    pub moves: Table<StockMove>,
    pub sales: Table<Sale>,
    pub tax_bp: u64,
    payments: Option<Arc<dyn Payments>>,
    gate: Arc<Mutex<()>>,
}

impl Store {
    pub fn new(db: Database, tax_bp: u64, payments: Option<Arc<dyn Payments>>) -> Result<Store, DbError> {
        Ok(Store { products: Table::new(db.clone())?, moves: Table::new(db.clone())?, sales: Table::new(db)?, tax_bp, payments, gate: Default::default() })
    }

    pub fn add_product(&self, owner: Uuid, name: &str, category: &str, price_cents: u64) -> Result<Product, String> {
        if name.trim().is_empty() {
            return Err("a product needs a name".into());
        }
        let p = Product { id: Uuid::new_v4(), owner, name: name.trim().into(), sku: String::new(), category: category.trim().into(), price_cents, description: String::new(), active: true };
        self.products.insert(&p).map_err(|e| e.to_string())?;
        Ok(p)
    }

    pub fn stock(&self, product: &Uuid) -> i64 {
        self.moves.find(|m| m.product == *product).unwrap_or_default().iter().map(|m| m.delta).sum()
    }

    /// Change stock by `delta`; never below zero.
    pub fn adjust(&self, product: &Uuid, delta: i64, reason: &str) -> Result<i64, String> {
        let _g = utils::lock(&self.gate);
        self.products.get(product).map_err(|e| e.to_string())?.ok_or("Nothing found")?;
        let now = self.stock(product);
        if now + delta < 0 {
            return Err(format!("only {now} in stock"));
        }
        self.moves.insert(&StockMove { id: Uuid::new_v4(), product: *product, delta, reason: reason.into(), at: unix_now() }).map_err(|e| e.to_string())?;
        Ok(now + delta)
    }

    /// Sell `cart` (`product, qty`). `buyer` is needed (and charged) for `wallet`.
    pub fn checkout(&self, owner: &Uuid, buyer: Option<Uuid>, cart: &[(Uuid, u64)], method: &str) -> Result<Sale, String> {
        if cart.is_empty() {
            return Err("the cart is empty".into());
        }
        if !matches!(method, "cash" | "wallet") {
            return Err("payment method is cash or wallet".into());
        }
        let _g = utils::lock(&self.gate);
        // merge duplicate lines and validate everything before touching anything
        let mut want: BTreeMap<Uuid, u64> = BTreeMap::new();
        for (p, q) in cart {
            if *q == 0 {
                return Err("quantities must be at least 1".into());
            }
            *want.entry(*p).or_default() += q;
        }
        let mut lines = vec![];
        for (pid, qty) in &want {
            let p = self.products.get(pid).map_err(|e| e.to_string())?.ok_or("unknown product")?;
            if p.owner != *owner {
                return Err("a cart can only hold products of one store".into());
            }
            if !p.active {
                return Err(format!("`{}` is not for sale", p.name));
            }
            let have = self.stock(pid);
            if (*qty as i64) > have {
                return Err(format!("only {have} of `{}` in stock", p.name));
            }
            lines.push(Line { product: *pid, qty: *qty, unit_cents: p.price_cents, name: p.name });
        }
        let subtotal: u64 = lines.iter().map(Line::total).sum();
        let tax = tax_for(subtotal, self.tax_bp);
        let total = subtotal + tax;
        let sale = Sale { id: Uuid::new_v4(), owner: *owner, buyer, lines: lines.iter().map(Line::encode).collect(), subtotal_cents: subtotal, tax_cents: tax, total_cents: total, method: method.into(), at: unix_now() };
        if method == "wallet" {
            let payer = buyer.ok_or("a wallet payment needs a signed-in buyer")?;
            let pay = self.payments.as_ref().ok_or("wallet payments are not available (enable the wallet feature)")?;
            // the sale id is the idempotency key: a retry cannot charge twice
            pay.charge(&payer, owner, total as i64, &format!("store sale {}", sale.id), &sale.id.to_string())?;
        }
        // write the moves; undo them if something fails
        let mut done: Vec<Uuid> = vec![];
        for l in &lines {
            let m = StockMove { id: Uuid::new_v4(), product: l.product, delta: -(l.qty as i64), reason: "sale".into(), at: sale.at };
            if let Err(e) = self.moves.insert(&m) {
                for id in done {
                    let _ = self.moves.remove(&id);
                }
                return Err(e.to_string());
            }
            done.push(m.id);
        }
        if let Err(e) = self.sales.insert(&sale) {
            for id in done {
                let _ = self.moves.remove(&id);
            }
            return Err(e.to_string());
        }
        Ok(sale)
    }

    /// `(day number, sales, revenue cents)` of the owner, oldest first.
    pub fn per_day(&self, owner: &Uuid) -> Vec<(u64, usize, u64)> {
        let mut m: BTreeMap<u64, (usize, u64)> = BTreeMap::new();
        for s in self.sales.find(|s| s.owner == *owner).unwrap_or_default() {
            let e = m.entry(s.at / 86_400).or_default();
            e.0 += 1;
            e.1 += s.total_cents;
        }
        m.into_iter().map(|(d, (n, r))| (d, n, r)).collect()
    }

    /// `(product name, units, revenue before tax)`, best sellers first.
    pub fn per_product(&self, owner: &Uuid) -> Vec<(String, u64, u64)> {
        let mut m: BTreeMap<Uuid, (String, u64, u64)> = BTreeMap::new();
        for s in self.sales.find(|s| s.owner == *owner).unwrap_or_default() {
            for l in s.lines() {
                let e = m.entry(l.product).or_insert((l.name.clone(), 0, 0));
                e.1 += l.qty;
                e.2 += l.total();
            }
        }
        let mut v: Vec<_> = m.into_values().collect();
        v.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as M;

    struct Fake {
        balance: M<i64>,
    }
    impl Payments for Fake {
        fn charge(&self, _: &Uuid, _: &Uuid, cents: i64, _: &str, _: &str) -> Result<(), String> {
            let mut b = self.balance.lock().unwrap();
            if *b < cents {
                return Err("insufficient funds".into());
            }
            *b -= cents;
            Ok(())
        }
    }

    fn store(pay: Option<Arc<dyn Payments>>, tax: u64) -> (Store, Uuid) {
        (Store::new(Database::memory().scope("s").unwrap(), tax, pay).unwrap(), Uuid::new_v4())
    }

    #[test]
    fn tax_rounding() {
        assert_eq!(tax_for(1000, 825), 83); // 82.5 rounds up
        assert_eq!(tax_for(999, 0), 0);
        assert_eq!(tax_for(1, 1000), 0);
    }

    #[test]
    fn stock_never_negative_and_sales_move_it() {
        let (s, owner) = store(None, 1000);
        let p = s.add_product(owner, "Bread", "food", 350).unwrap();
        assert!(s.adjust(&p.id, -1, "x").is_err());
        assert_eq!(s.adjust(&p.id, 10, "restock").unwrap(), 10);
        assert!(s.checkout(&owner, None, &[(p.id, 11)], "cash").is_err(), "not enough");
        assert_eq!(s.stock(&p.id), 10, "a refused sale changes nothing");
        let sale = s.checkout(&owner, None, &[(p.id, 2), (p.id, 1)], "cash").unwrap();
        assert_eq!((sale.subtotal_cents, sale.tax_cents, sale.total_cents), (1050, 105, 1155));
        assert_eq!(sale.lines().len(), 1, "duplicate lines merge");
        assert_eq!(s.stock(&p.id), 7);
        assert!(s.checkout(&owner, None, &[], "cash").is_err());
        assert!(s.checkout(&owner, None, &[(p.id, 0)], "cash").is_err());
        assert!(s.checkout(&owner, None, &[(p.id, 1)], "bitcoin").is_err());
    }

    #[test]
    fn carts_are_single_store_and_active_only() {
        let (s, owner) = store(None, 0);
        let other = s.add_product(Uuid::new_v4(), "Other", "", 100).unwrap();
        s.adjust(&other.id, 5, "r").unwrap();
        assert!(s.checkout(&owner, None, &[(other.id, 1)], "cash").is_err());
        let p = s.add_product(owner, "Hidden", "", 100).unwrap();
        s.adjust(&p.id, 5, "r").unwrap();
        s.products.update(&p.id, |p| p.active = false).unwrap();
        assert!(s.checkout(&owner, None, &[(p.id, 1)], "cash").is_err());
    }

    #[test]
    fn wallet_payments() {
        let fake = Arc::new(Fake { balance: M::new(1000) });
        let (s, owner) = store(Some(fake.clone()), 0);
        let p = s.add_product(owner, "Cake", "", 400).unwrap();
        s.adjust(&p.id, 5, "r").unwrap();
        let buyer = Uuid::new_v4();
        assert!(s.checkout(&owner, None, &[(p.id, 1)], "wallet").is_err(), "needs a buyer");
        s.checkout(&owner, Some(buyer), &[(p.id, 2)], "wallet").unwrap();
        assert_eq!(*fake.balance.lock().unwrap(), 200);
        assert!(s.checkout(&owner, Some(buyer), &[(p.id, 1)], "wallet").is_err(), "insufficient funds");
        assert_eq!(s.stock(&p.id), 3, "a failed payment leaves stock alone");
        let (no_pay, o2) = store(None, 0);
        let q = no_pay.add_product(o2, "x", "", 1).unwrap();
        no_pay.adjust(&q.id, 1, "r").unwrap();
        assert!(no_pay.checkout(&o2, Some(buyer), &[(q.id, 1)], "wallet").is_err());
    }

    #[test]
    fn analytics() {
        let (s, owner) = store(None, 0);
        let a = s.add_product(owner, "A", "", 100).unwrap();
        let b = s.add_product(owner, "B", "", 500).unwrap();
        s.adjust(&a.id, 10, "r").unwrap();
        s.adjust(&b.id, 10, "r").unwrap();
        s.checkout(&owner, None, &[(a.id, 3), (b.id, 1)], "cash").unwrap();
        s.checkout(&owner, None, &[(a.id, 2)], "cash").unwrap();
        let pp = s.per_product(&owner);
        assert_eq!(pp, vec![("B".into(), 1, 500), ("A".into(), 5, 500)].into_iter().collect::<Vec<_>>().tap_sorted());
        let days = s.per_day(&owner);
        assert_eq!((days.len(), days[0].1, days[0].2), (1, 2, 1000));
    }

    trait Tap {
        fn tap_sorted(self) -> Self;
    }
    impl Tap for Vec<(String, u64, u64)> {
        // equal revenue sorts by name: A before B
        fn tap_sorted(mut self) -> Self {
            self.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
            self
        }
    }

    #[test]
    fn concurrent_sales_never_oversell() {
        let (s, owner) = store(None, 0);
        let p = s.add_product(owner, "Last one", "", 100).unwrap();
        s.adjust(&p.id, 5, "r").unwrap();
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let (s, pid) = (s.clone(), p.id);
                std::thread::spawn(move || s.checkout(&owner, None, &[(pid, 1)], "cash").is_ok())
            })
            .collect();
        let ok = handles.into_iter().map(|h| h.join().unwrap()).filter(|x| *x).count();
        assert_eq!(ok, 5);
        assert_eq!(s.stock(&p.id), 0);
    }
}
