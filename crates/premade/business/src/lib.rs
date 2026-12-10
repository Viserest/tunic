//! All business crates: re-exports every crate of the group and lists their features.

pub use hiring;
pub use store;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(hiring::HiringFeature));
    v.push(Box::new(store::StoreFeature));
    v
}
