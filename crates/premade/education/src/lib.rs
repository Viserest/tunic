//! All education crates: re-exports every crate of the group and lists their features.

pub use hpc;
pub use games;
pub use intelligence;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(hpc::SchedulerFeature));
    v.push(Box::new(hpc::WorkerFeature));
    v.push(Box::new(games::GamesFeature));
    v.push(Box::new(intelligence::IntelligenceFeature));
    v
}
