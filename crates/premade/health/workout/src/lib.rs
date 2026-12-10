//! # Workout
//!
//! Log runs, rides and gym sessions. A [`Workout`] has a kind, duration, distance, calories burned
//! and free-form exercise lines (`Bench press: 3x10 @ 60kg`).
//!
//! * API: `/workout/{list,create,read,update,delete}` (per user json crud), `GET /workout/stats`
//! * UI: `/workout` (recent sessions and weekly totals)

mod feature;

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContextWorkouts, WorkoutFeature, api, ui};

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Workout {
    pub id: Uuid,
    pub owner: Uuid,
    pub name: String,
    /// `run`, `ride`, `swim`, `walk`, `lift`, ... free text.
    #[record(default)]
    pub kind: String,
    pub performed_at: u64,
    #[record(default)]
    pub duration_minutes: f64,
    #[record(default)]
    pub distance_km: f64,
    #[record(default)]
    pub kcalories_burned: f64,
    /// `Squat: 5x5 @ 100kg` lines for strength sessions.
    pub exercises: Vec<String>,
    #[record(default)]
    pub notes: String,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
}

impl Owned for Workout {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Workout {
    /// Average pace in minutes per kilometre, if both duration and distance are known.
    pub fn pace(&self) -> Option<f64> {
        (self.distance_km > 0.0 && self.duration_minutes > 0.0).then(|| self.duration_minutes / self.distance_km)
    }
}

/// Totals over a time range.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub sessions: usize,
    pub minutes: f64,
    pub distance_km: f64,
    pub kcalories: f64,
}

#[derive(Clone)]
pub struct Workouts {
    pub table: Table<Workout>,
}

impl Workouts {
    pub fn new(db: Database) -> Result<Workouts, DbError> {
        Ok(Workouts { table: Table::new(db)? })
    }

    pub fn log(&self, owner: Uuid, name: &str, kind: &str, performed_at: u64, minutes: f64) -> Result<Workout, String> {
        if name.trim().is_empty() {
            return Err("a workout needs a name".into());
        }
        if minutes < 0.0 {
            return Err("duration cannot be negative".into());
        }
        let now = unix_now();
        let w = Workout {
            id: Uuid::new_v4(),
            owner,
            name: name.trim().into(),
            kind: kind.trim().into(),
            performed_at,
            duration_minutes: minutes,
            distance_km: 0.0,
            kcalories_burned: 0.0,
            exercises: vec![],
            notes: String::new(),
            created_at: now,
            updated_at: now,
        };
        self.table.insert(&w).map_err(|e| e.to_string())?;
        Ok(w)
    }

    /// Sessions of `owner` in `[from, to)`, newest first.
    pub fn between(&self, owner: &Uuid, from: u64, to: u64) -> Vec<Workout> {
        let mut v = self
            .table
            .find(|w| w.owner == *owner && w.performed_at >= from && w.performed_at < to)
            .unwrap_or_default();
        v.sort_by(|a, b| b.performed_at.cmp(&a.performed_at).then(a.id.cmp(&b.id)));
        v
    }

    pub fn stats(&self, owner: &Uuid, from: u64, to: u64) -> Stats {
        self.between(owner, from, to).iter().fold(Stats::default(), |mut s, w| {
            s.sessions += 1;
            s.minutes += w.duration_minutes;
            s.distance_km += w.distance_km;
            s.kcalories += w.kcalories_burned;
            s
        })
    }

    /// Calories burned in `[from, to)` (the food summary uses this).
    pub fn burned(&self, owner: &Uuid, from: u64, to: u64) -> f64 {
        self.stats(owner, from, to).kcalories
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_stats_and_pace() {
        let ws = Workouts::new(Database::memory().scope("w").unwrap()).unwrap();
        let me = Uuid::new_v4();
        assert!(ws.log(me, " ", "run", 0, 1.0).is_err());
        assert!(ws.log(me, "x", "run", 0, -1.0).is_err());
        let w = ws.log(me, "Morning run", "run", 1000, 30.0).unwrap();
        ws.table.update(&w.id, |x| {
            x.distance_km = 5.0;
            x.kcalories_burned = 300.0;
        })
        .unwrap();
        ws.log(me, "Lift", "lift", 2000, 45.0).unwrap();
        ws.log(Uuid::new_v4(), "other", "run", 1000, 10.0).unwrap();
        let s = ws.stats(&me, 0, 5000);
        assert_eq!((s.sessions, s.minutes, s.distance_km), (2, 75.0, 5.0));
        assert_eq!(ws.burned(&me, 0, 1500), 300.0);
        assert_eq!(ws.between(&me, 0, 5000)[0].name, "Lift", "newest first");
        assert_eq!(ws.table.get(&w.id).unwrap().unwrap().pace(), Some(6.0));
    }
}
