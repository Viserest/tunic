//! # Wallet
//!
//! Digital wallets: one [`Account`] per user holding an integer balance in minor units (cents). No
//! floating point is ever used for money.
//!
//! * Every movement is a [`WalletTx`] with two [`LedgerEntry`] rows (double entry: one debit, one
//!   credit, summing to zero). Deposits come from the system account ([`Uuid::NIL`]), which is the only
//!   account allowed below zero, so the sum of all balances is always `0`.
//! * Balances never go negative for users. Transfers are serialised by a lock and applied all or nothing
//!   (the first update is reverted if the second fails).
//! * Idempotency keys: repeating a request with the same `(account, key)` returns the first result and
//!   moves no money; the same key with other parameters is an error.
//! * Refunds: only by the receiver of the original transaction or an administrator; the sum of all
//!   refunds of a transaction cannot exceed its amount, and the receiver must hold the funds.
//! * Store integration: [`Wallets::charge`] and [`Wallets::refund`].
//!
//! API: `/wallet/{me,transfer,deposit,refund,ledger,transactions}`. UI: `/wallet`.

mod feature;

use std::sync::{Arc, Mutex};

use database::{Database, DbError, Record, Table, Uuid};
use utils::{lock, unix_now};

pub use feature::{ContextWallets, WalletFeature, api, ui};

/// The account deposits come from (it may be negative).
pub const SYSTEM: Uuid = Uuid::NIL;

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Account {
    /// Same as `owner`: one account per user.
    pub id: Uuid,
    pub owner: Uuid,
    /// Minor units (cents).
    pub balance: i64,
    #[record(default)]
    pub frozen: bool,
    #[record(default)]
    pub created_at: u64,
}

/// `transfer`, `charge`, `deposit` or `refund`.
#[derive(Clone, Debug, PartialEq, Record)]
pub struct WalletTx {
    pub id: Uuid,
    pub kind: String,
    pub from: Uuid,
    pub to: Uuid,
    pub amount: i64,
    #[record(default)]
    pub memo: String,
    /// Idempotency key chosen by the caller ("" = none), scoped to `from`.
    #[record(default)]
    pub key: String,
    /// For refunds: the refunded transaction.
    pub refund_of: Option<Uuid>,
    #[record(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct LedgerEntry {
    pub id: Uuid,
    pub tx: Uuid,
    pub account: Uuid,
    /// Negative = debit, positive = credit.
    pub delta: i64,
    pub balance_after: i64,
    #[record(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletError {
    /// Amounts are positive integers.
    InvalidAmount,
    InsufficientFunds,
    NoSuchAccount,
    NoSuchTransaction,
    Frozen,
    SameAccount,
    /// The caller may not do this.
    Forbidden,
    /// Refunds would exceed the original amount (remaining is given).
    RefundTooLarge(i64),
    NotRefundable,
    /// An idempotency key was reused with other parameters.
    KeyConflict,
    Db(String),
}

impl std::fmt::Display for WalletError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WalletError::InvalidAmount => write!(f, "amount must be a positive whole number of minor units"),
            WalletError::InsufficientFunds => write!(f, "insufficient funds"),
            WalletError::NoSuchAccount => write!(f, "no such account"),
            WalletError::NoSuchTransaction => write!(f, "no such transaction"),
            WalletError::Frozen => write!(f, "account is frozen"),
            WalletError::SameAccount => write!(f, "cannot pay yourself"),
            WalletError::Forbidden => write!(f, "forbidden"),
            WalletError::RefundTooLarge(r) => write!(f, "refund exceeds what is left to refund ({r})"),
            WalletError::NotRefundable => write!(f, "this transaction cannot be refunded"),
            WalletError::KeyConflict => write!(f, "idempotency key was used with different parameters"),
            WalletError::Db(e) => write!(f, "database: {e}"),
        }
    }
}
impl std::error::Error for WalletError {}
impl From<DbError> for WalletError {
    fn from(e: DbError) -> Self {
        WalletError::Db(e.to_string())
    }
}

#[derive(Clone)]
pub struct Wallets {
    pub accounts: Table<Account>,
    pub txs: Table<WalletTx>,
    pub ledger: Table<LedgerEntry>,
    /// Serialises every money movement.
    gate: Arc<Mutex<()>>,
}

impl Wallets {
    pub fn new(db: Database) -> Result<Wallets, DbError> {
        Ok(Wallets {
            accounts: Table::new(db.clone())?,
            txs: Table::new(db.clone())?,
            ledger: Table::new(db)?,
            gate: Arc::new(Mutex::new(())),
        })
    }

    /// The account of `user`, created empty on first use.
    pub fn account(&self, user: &Uuid) -> Result<Account, WalletError> {
        if let Some(a) = self.accounts.get(user)? {
            return Ok(a);
        }
        let a = Account { id: *user, owner: *user, balance: 0, frozen: false, created_at: unix_now() };
        self.accounts.create(&a)?;
        Ok(self.accounts.get(user)?.unwrap_or(a))
    }

    pub fn balance(&self, user: &Uuid) -> Result<i64, WalletError> {
        Ok(self.account(user)?.balance)
    }

    pub fn set_frozen(&self, user: &Uuid, frozen: bool) -> Result<(), WalletError> {
        self.account(user)?;
        self.accounts.update(user, |a| a.frozen = frozen)?;
        Ok(())
    }

    /// Create money for `to` (administrator action; the system account goes negative).
    pub fn deposit(&self, to: &Uuid, amount: i64, memo: &str, key: &str) -> Result<WalletTx, WalletError> {
        self.apply("deposit", &SYSTEM, to, amount, memo, key, None)
    }

    /// Move money from one wallet to another.
    pub fn transfer(&self, from: &Uuid, to: &Uuid, amount: i64, memo: &str, key: &str) -> Result<WalletTx, WalletError> {
        self.apply("transfer", from, to, amount, memo, key, None)
    }

    /// A payment for the store: `payer` pays `merchant`. Same rules as a transfer, recorded as `charge`
    /// so it shows up as a purchase and can be refunded by the merchant.
    pub fn charge(&self, payer: &Uuid, merchant: &Uuid, amount: i64, memo: &str, key: &str) -> Result<WalletTx, WalletError> {
        self.apply("charge", payer, merchant, amount, memo, key, None)
    }

    /// Refund (part of) `tx`: money goes back from its receiver to its sender. `by` must be the receiver
    /// or `is_admin`. `amount = None` refunds everything that is left. `key` makes the call idempotent.
    pub fn refund(&self, tx: &Uuid, amount: Option<i64>, by: &Uuid, is_admin: bool, key: &str) -> Result<WalletTx, WalletError> {
        let _g = lock(&self.gate);
        let orig = self.txs.get(tx)?.ok_or(WalletError::NoSuchTransaction)?;
        if !matches!(orig.kind.as_str(), "transfer" | "charge") {
            return Err(WalletError::NotRefundable);
        }
        if !is_admin && *by != orig.to {
            return Err(WalletError::Forbidden);
        }
        // an idempotent repeat is answered before the limit is checked
        if let Some(prev) = self.find_key(&orig.to, key)? {
            return if prev.refund_of == Some(*tx) && amount.is_none_or(|a| a == prev.amount) {
                Ok(prev)
            } else {
                Err(WalletError::KeyConflict)
            };
        }
        let refunded: i64 = self.txs.find(|t| t.refund_of == Some(*tx))?.iter().map(|t| t.amount).sum();
        let left = orig.amount - refunded;
        let amount = amount.unwrap_or(left);
        if amount > left {
            return Err(WalletError::RefundTooLarge(left.max(0)));
        }
        self.apply_locked("refund", &orig.to, &orig.from, amount, "", key, Some(*tx))
    }

    fn find_key(&self, from: &Uuid, key: &str) -> Result<Option<WalletTx>, WalletError> {
        if key.is_empty() {
            return Ok(None);
        }
        Ok(self.txs.first(|t| t.from == *from && t.key == key)?)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(&self, kind: &str, from: &Uuid, to: &Uuid, amount: i64, memo: &str, key: &str, refund_of: Option<Uuid>) -> Result<WalletTx, WalletError> {
        let _g = lock(&self.gate);
        self.apply_locked(kind, from, to, amount, memo, key, refund_of)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_locked(&self, kind: &str, from: &Uuid, to: &Uuid, amount: i64, memo: &str, key: &str, refund_of: Option<Uuid>) -> Result<WalletTx, WalletError> {
        if let Some(prev) = self.find_key(from, key)? {
            return if prev.kind == kind && prev.to == *to && prev.amount == amount && prev.refund_of == refund_of {
                Ok(prev)
            } else {
                Err(WalletError::KeyConflict)
            };
        }
        if amount <= 0 {
            return Err(WalletError::InvalidAmount);
        }
        if from == to {
            return Err(WalletError::SameAccount);
        }
        let a_from = if *from == SYSTEM { self.system_account()? } else { self.account(from)? };
        let a_to = if *to == SYSTEM { self.system_account()? } else { self.account(to)? };
        if kind != "refund" && (a_from.frozen || a_to.frozen) {
            return Err(WalletError::Frozen);
        }
        if *from != SYSTEM && a_from.balance < amount {
            return Err(WalletError::InsufficientFunds);
        }
        let new_to = a_to.balance.checked_add(amount).ok_or(WalletError::InvalidAmount)?;
        let new_from = a_from.balance - amount;

        self.accounts.update(from, |a| a.balance = new_from)?;
        if let Err(e) = self.accounts.update(to, |a| a.balance = new_to) {
            let _ = self.accounts.update(from, |a| a.balance = a_from.balance); // all or nothing
            return Err(e.into());
        }
        let now = unix_now();
        let tx = WalletTx {
            id: Uuid::new_v4(),
            kind: kind.into(),
            from: *from,
            to: *to,
            amount,
            memo: memo.into(),
            key: key.into(),
            refund_of,
            created_at: now,
        };
        let e1 = LedgerEntry { id: Uuid::new_v4(), tx: tx.id, account: *from, delta: -amount, balance_after: new_from, created_at: now };
        let e2 = LedgerEntry { id: Uuid::new_v4(), tx: tx.id, account: *to, delta: amount, balance_after: new_to, created_at: now };
        let written = self.txs.insert(&tx).and_then(|_| self.ledger.insert(&e1)).and_then(|_| self.ledger.insert(&e2));
        if let Err(e) = written {
            let _ = self.accounts.update(from, |a| a.balance = a_from.balance);
            let _ = self.accounts.update(to, |a| a.balance = a_to.balance);
            let _ = self.txs.remove(&tx.id);
            let _ = self.ledger.remove(&e1.id);
            let _ = self.ledger.remove(&e2.id);
            return Err(e.into());
        }
        Ok(tx)
    }

    fn system_account(&self) -> Result<Account, WalletError> {
        if let Some(a) = self.accounts.get(&SYSTEM)? {
            return Ok(a);
        }
        let a = Account { id: SYSTEM, owner: SYSTEM, balance: 0, frozen: false, created_at: unix_now() };
        self.accounts.create(&a)?;
        Ok(self.accounts.get(&SYSTEM)?.unwrap_or(a))
    }

    /// Ledger rows of one account, newest first.
    pub fn entries(&self, account: &Uuid) -> Vec<LedgerEntry> {
        let mut v = self.ledger.find(|e| e.account == *account).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        v
    }

    /// Transactions the user sent or received, newest first.
    pub fn transactions(&self, user: &Uuid) -> Vec<WalletTx> {
        let mut v = self.txs.find(|t| t.from == *user || t.to == *user).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        v
    }

    /// Checks the invariants: balances equal the sum of their ledger rows, and the sum of all balances
    /// is zero. Returns a description of the first violation.
    pub fn audit(&self) -> Result<(), String> {
        let accounts = self.accounts.all().map_err(|e| e.to_string())?;
        let entries = self.ledger.all().map_err(|e| e.to_string())?;
        let mut total = 0i64;
        for a in &accounts {
            let sum: i64 = entries.iter().filter(|e| e.account == a.id).map(|e| e.delta).sum();
            if sum != a.balance {
                return Err(format!("account {} balance {} != ledger {}", a.id, a.balance, sum));
            }
            if a.id != SYSTEM && a.balance < 0 {
                return Err(format!("account {} is negative", a.id));
            }
            total += a.balance;
        }
        if total != 0 {
            return Err(format!("balances sum to {total}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> Wallets {
        Wallets::new(Database::memory().scope("w").unwrap()).unwrap()
    }

    #[test]
    fn transfers_balances_and_ledger() {
        let w = w();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(w.deposit(&a, 0, "", "").unwrap_err(), WalletError::InvalidAmount);
        w.deposit(&a, 1000, "gift", "").unwrap();
        assert_eq!(w.transfer(&a, &b, 1001, "", "").unwrap_err(), WalletError::InsufficientFunds);
        assert_eq!(w.transfer(&a, &a, 1, "", "").unwrap_err(), WalletError::SameAccount);
        assert_eq!(w.transfer(&a, &b, -5, "", "").unwrap_err(), WalletError::InvalidAmount);
        w.transfer(&a, &b, 400, "lunch", "").unwrap();
        assert_eq!((w.balance(&a).unwrap(), w.balance(&b).unwrap()), (600, 400));
        assert_eq!(w.entries(&b).len(), 1);
        assert_eq!(w.entries(&a).len(), 2);
        assert_eq!(w.balance(&SYSTEM).unwrap(), -1000);
        w.audit().unwrap();
        w.set_frozen(&b, true).unwrap();
        assert_eq!(w.transfer(&a, &b, 1, "", "").unwrap_err(), WalletError::Frozen);
    }

    #[test]
    fn idempotency_keys() {
        let w = w();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        w.deposit(&a, 1000, "", "d1").unwrap();
        let t1 = w.transfer(&a, &b, 100, "", "k1").unwrap();
        let t2 = w.transfer(&a, &b, 100, "", "k1").unwrap();
        assert_eq!(t1.id, t2.id);
        assert_eq!(w.balance(&b).unwrap(), 100, "moved once");
        assert_eq!(w.transfer(&a, &b, 200, "", "k1").unwrap_err(), WalletError::KeyConflict);
        // same deposit key again does not mint twice
        w.deposit(&a, 1000, "", "d1").unwrap();
        assert_eq!(w.balance(&a).unwrap(), 900);
    }

    #[test]
    fn refunds_are_limited_and_authorised() {
        let w = w();
        let (buyer, shop, other) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        w.deposit(&buyer, 1000, "", "").unwrap();
        let c = w.charge(&buyer, &shop, 500, "order 1", "").unwrap();
        assert_eq!(c.kind, "charge");
        assert_eq!(w.refund(&c.id, Some(100), &other, false, "").unwrap_err(), WalletError::Forbidden);
        assert_eq!(w.refund(&c.id, Some(100), &buyer, false, "").unwrap_err(), WalletError::Forbidden, "the payer cannot refund itself");
        w.refund(&c.id, Some(200), &shop, false, "r1").unwrap();
        w.refund(&c.id, Some(200), &shop, false, "r1").unwrap(); // idempotent repeat
        assert_eq!(w.balance(&buyer).unwrap(), 700);
        assert_eq!(w.refund(&c.id, Some(400), &shop, false, "r2").unwrap_err(), WalletError::RefundTooLarge(300));
        w.refund(&c.id, None, &other, true, "r3").unwrap(); // admin refunds the rest
        assert_eq!(w.balance(&buyer).unwrap(), 1000);
        assert_eq!(w.balance(&shop).unwrap(), 0);
        assert_eq!(w.refund(&c.id, Some(1), &shop, false, "").unwrap_err(), WalletError::RefundTooLarge(0));
        let dep = w.txs.first(|t| t.kind == "deposit").unwrap().unwrap();
        assert_eq!(w.refund(&dep.id, None, &buyer, true, "").unwrap_err(), WalletError::NotRefundable);
        w.audit().unwrap();
    }

    #[test]
    fn refund_needs_the_money_to_be_there() {
        let w = w();
        let (buyer, shop, friend) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        w.deposit(&buyer, 100, "", "").unwrap();
        let c = w.charge(&buyer, &shop, 100, "", "").unwrap();
        w.transfer(&shop, &friend, 100, "", "").unwrap();
        assert_eq!(w.refund(&c.id, None, &shop, false, "").unwrap_err(), WalletError::InsufficientFunds);
        w.audit().unwrap();
    }

    #[test]
    fn concurrent_transfers_never_overdraw() {
        let w = w();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        w.deposit(&a, 1000, "", "").unwrap();
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let w = w.clone();
                std::thread::spawn(move || {
                    let mut ok = 0;
                    for j in 0..20 {
                        let r = if i % 2 == 0 { w.transfer(&a, &b, 7, "", "") } else { w.transfer(&b, &a, 3, "", &format!("k{i}-{j}")) };
                        if r.is_ok() {
                            ok += 1;
                        }
                    }
                    ok
                })
            })
            .collect();
        let _: i32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
        let (ba, bb) = (w.balance(&a).unwrap(), w.balance(&b).unwrap());
        assert!(ba >= 0 && bb >= 0);
        assert_eq!(ba + bb, 1000, "money is conserved");
        w.audit().unwrap();
    }
}
