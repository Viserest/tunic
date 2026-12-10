//! All storage crates: re-exports every crate of the group and lists their features.

pub use drive;
pub use docs;
pub use media;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(drive::DriveFeature));
    v.extend(docs::features());
    v.push(Box::new(media::MediaFeature));
    v
}
