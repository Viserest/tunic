//! The core of tunic: [`utils`], [`element`], [`router`], [`database`] and [`node`], plus the
//! features they run as (`utils`, `element`, `database`, `node`, `router`).

pub use database;
pub use element;
pub use node;
pub use router;
pub use utils;

mod features;
pub use features::{ElementFeature, UtilsFeature, gallery, view_json, widget_json};

use router::Feature;

/// The core features: database, node, router. The database and node start before every other
/// feature, the router serves after all of them.
pub fn features() -> Vec<Box<dyn Feature>> {
    vec![
        Box::new(UtilsFeature),
        Box::new(ElementFeature),
        Box::new(database::DatabaseFeature),
        Box::new(node::NodeFeature),
        Box::new(router::RouterFeature),
    ]
}
