//! Every premade application, by group.

pub use tunic_business as business;
pub use tunic_education as education;
pub use tunic_health as health;
pub use tunic_storage as storage;
pub use tunic_user as user;

use router::Feature;

/// All premade features, groups in dependency order (user first).
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v = user::features();
    v.extend(storage::features());
    v.extend(health::features());
    v.extend(education::features());
    v.extend(business::features());
    v
}
