//! All health crates: re-exports every crate of the group and lists their features.

pub use habits;
pub use food;
pub use workout;

use router::Feature;

/// Every feature of the group, in start-friendly order.
pub fn features() -> Vec<Box<dyn Feature>> {
    let mut v: Vec<Box<dyn Feature>> = vec![];
    v.push(Box::new(habits::HabitsFeature));
    v.push(Box::new(food::FoodFeature));
    v.push(Box::new(workout::WorkoutFeature));
    v
}
