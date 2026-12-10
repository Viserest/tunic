//! # Habits
//!
//! Daily habits with a weekly schedule, check-ins and streaks.
//!
//! * A [`Habit`] is due on the weekdays in its schedule (empty = every day).
//! * Checking in marks a day done ([`Habits::check_in`]); a day can be checked once.
//! * [`streaks`] counts the current and longest run of *due* days that were done. Days on which the
//!   habit is not due neither extend nor break a streak; today does not break a streak while it is
//!   still open.
//!
//! API: `/habits/{list,create,read,update,delete}` (json crud), `POST /habits/checkin`,
//! `GET /habits/stats`. UI: `/habits`. Days are UTC days since the epoch.

mod feature;

use database::{Database, DbError, Record, Table, Uuid};
use user::Owned;
use utils::unix_now;

pub use feature::{ContextHabits, HabitsFeature, api, ui};

pub const DAY: u64 = 86_400;

/// `0` = Monday .. `6` = Sunday, for a day number (days since 1970-01-01, a Thursday).
pub fn weekday(day: u64) -> u8 {
    ((day + 3) % 7) as u8
}

pub fn today() -> u64 {
    unix_now() / DAY
}

pub const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Habit {
    pub id: Uuid,
    pub owner: Uuid,
    pub name: String,
    /// `mon`..`sun`; empty means every day.
    pub schedule: Vec<String>,
    #[record(default)]
    pub notes: String,
    #[record(default)]
    pub archived: bool,
    #[record(default)]
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct CheckIn {
    pub id: Uuid,
    pub owner: Uuid,
    pub habit: Uuid,
    /// Day number.
    pub day: u64,
}

impl Owned for Habit {
    fn owner(&self) -> Uuid {
        self.owner
    }
}
impl Owned for CheckIn {
    fn owner(&self) -> Uuid {
        self.owner
    }
}

impl Habit {
    pub fn due_on(&self, day: u64) -> bool {
        self.schedule.is_empty() || self.schedule.iter().any(|s| s == WEEKDAYS[weekday(day) as usize])
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("a habit needs a name".into());
        }
        if let Some(bad) = self.schedule.iter().find(|s| !WEEKDAYS.contains(&s.as_str())) {
            return Err(format!("`{bad}` is not a weekday (mon..sun)"));
        }
        Ok(())
    }
}

/// `(current, longest)` streak of due days that were checked, as of `today`.
pub fn streaks(habit: &Habit, done: &[u64], today: u64) -> (u32, u32) {
    let mut days: Vec<u64> = done.to_vec();
    days.sort_unstable();
    days.dedup();
    let Some(&first) = days.first() else { return (0, 0) };
    let set: std::collections::HashSet<u64> = days.iter().copied().collect();
    let (mut run, mut longest) = (0u32, 0u32);
    for d in first..=today {
        if !habit.due_on(d) {
            continue;
        }
        if set.contains(&d) {
            run += 1;
            longest = longest.max(run);
        } else if d == today {
            // today is still open: keep the run alive but do not count it
        } else {
            run = 0;
        }
    }
    (run, longest)
}

#[derive(Clone)]
pub struct Habits {
    pub habits: Table<Habit>,
    pub checkins: Table<CheckIn>,
}

impl Habits {
    pub fn new(db: Database) -> Result<Habits, DbError> {
        Ok(Habits { habits: Table::new(db.clone())?, checkins: Table::new(db)? })
    }

    pub fn add(&self, owner: Uuid, name: &str, schedule: &[&str]) -> Result<Habit, String> {
        let h = Habit {
            id: Uuid::new_v4(),
            owner,
            name: name.trim().into(),
            schedule: schedule.iter().map(|s| s.to_string()).collect(),
            notes: String::new(),
            archived: false,
            created_at: unix_now(),
        };
        h.validate()?;
        self.habits.insert(&h).map_err(|e| e.to_string())?;
        Ok(h)
    }

    pub fn check_in(&self, owner: &Uuid, habit: &Uuid, day: u64) -> Result<(), String> {
        let h = self.habits.get(habit).ok().flatten().filter(|h| h.owner == *owner).ok_or("Nothing found")?;
        if day > today() {
            return Err("cannot check in for a future day".into());
        }
        if !h.due_on(day) {
            return Err("this habit is not due on that day".into());
        }
        let c = CheckIn { id: Uuid::new_v4(), owner: *owner, habit: h.id, day };
        // `create` is false when the id exists; the day check keeps one entry per day
        if self.checkins.first(|c| c.habit == h.id && c.day == day).map_err(|e| e.to_string())?.is_some() {
            return Err("already checked in for that day".into());
        }
        self.checkins.insert(&c).map_err(|e| e.to_string())
    }

    pub fn done_days(&self, habit: &Uuid) -> Vec<u64> {
        self.checkins.find(|c| c.habit == *habit).unwrap_or_default().iter().map(|c| c.day).collect()
    }

    /// Habits of `owner` with `(current, longest, done today)`.
    pub fn overview(&self, owner: &Uuid, today: u64) -> Vec<(Habit, u32, u32, bool)> {
        let mut v: Vec<_> = self
            .habits
            .find(|h| h.owner == *owner && !h.archived)
            .unwrap_or_default()
            .into_iter()
            .map(|h| {
                let days = self.done_days(&h.id);
                let (cur, best) = streaks(&h, &days, today);
                let done = days.contains(&today);
                (h, cur, best, done)
            })
            .collect();
        v.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daily() -> Habit {
        Habit { id: Uuid::new_v4(), owner: Uuid::new_v4(), name: "run".into(), schedule: vec![], notes: String::new(), archived: false, created_at: 0 }
    }

    #[test]
    fn weekday_of_the_epoch_is_thursday() {
        assert_eq!(weekday(0), 3);
        assert_eq!(WEEKDAYS[weekday(4) as usize], "mon"); // 1970-01-05
    }

    #[test]
    fn streak_rules() {
        let h = daily();
        assert_eq!(streaks(&h, &[], 10), (0, 0));
        assert_eq!(streaks(&h, &[7, 8, 9, 10], 10), (4, 4));
        assert_eq!(streaks(&h, &[7, 8, 9], 10), (3, 3), "today is still open");
        assert_eq!(streaks(&h, &[1, 2, 3, 6, 7], 8), (2, 3), "a missed day resets, longest is kept");
        assert_eq!(streaks(&h, &[7, 7, 7], 7), (1, 1), "duplicates count once");
    }

    #[test]
    fn days_not_due_do_not_break_streaks() {
        // mon/wed/fri only: day 4 = Monday, 6 = Wednesday, 8 = Friday
        let h = Habit { schedule: vec!["mon".into(), "wed".into(), "fri".into()], ..daily() };
        assert!(h.due_on(4) && !h.due_on(5) && h.due_on(6) && h.due_on(8));
        assert_eq!(streaks(&h, &[4, 6, 8], 8), (3, 3));
    }

    #[test]
    fn check_in_rules() {
        let hb = Habits::new(Database::memory().scope("h").unwrap()).unwrap();
        let me = Uuid::new_v4();
        assert!(hb.add(me, "", &[]).is_err());
        assert!(hb.add(me, "x", &["funday"]).is_err());
        let h = hb.add(me, "read", &[]).unwrap();
        let t = today();
        hb.check_in(&me, &h.id, t).unwrap();
        assert!(hb.check_in(&me, &h.id, t).is_err(), "once per day");
        assert!(hb.check_in(&me, &h.id, t + 1).is_err(), "no future");
        assert!(hb.check_in(&Uuid::new_v4(), &h.id, t - 1).is_err(), "not yours");
        hb.check_in(&me, &h.id, t - 1).unwrap();
        let o = hb.overview(&me, t);
        assert_eq!((o[0].1, o[0].2, o[0].3), (2, 2, true));
    }
}
