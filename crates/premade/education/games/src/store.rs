//! Saved games: per-user games and matches in the database.

use std::sync::{Arc, Mutex};

use database::{Database, DbError, Record, Table, Uuid};
use element::Element;
use utils::{Value, json_obj, unix_now};

use crate::checkers::Checkers;
use crate::chess::Chess;
use crate::hex::Hex;
use crate::solitaire::Solitaire;
use crate::sudoku::Sudoku;
use crate::wordle::Wordle;
use crate::{GameState, Status};

/// A [`GameState`] with the state kept as text, so games of different types can be handled alike.
pub trait Engine: Send + Sync {
    fn kind(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn help(&self) -> &'static str;
    fn player_range(&self) -> (usize, usize);
    /// Whether [`Engine::ai`] can play a side (two-player games), or only gives hints.
    fn has_ai_opponent(&self) -> bool;
    fn create(&self, opts: &Value, players: usize) -> Result<String, String>;
    fn play(&self, state: &str, player: usize, mv: &str) -> Result<String, String>;
    fn status(&self, state: &str) -> Result<Status, String>;
    fn json(&self, state: &str, viewer: Option<usize>) -> Result<Value, String>;
    fn render(&self, state: &str, viewer: Option<usize>) -> Result<Element, String>;
    fn ai(&self, state: &str, level: u32) -> Result<Option<String>, String>;
}

struct Adapter<G>(std::marker::PhantomData<fn() -> G>);

impl<G: GameState + 'static> Engine for Adapter<G> {
    fn kind(&self) -> &'static str {
        G::KIND
    }
    fn name(&self) -> &'static str {
        G::NAME
    }
    fn help(&self) -> &'static str {
        G::HELP
    }
    fn player_range(&self) -> (usize, usize) {
        G::player_range()
    }
    fn has_ai_opponent(&self) -> bool {
        G::player_range().1 > 1 && matches!(G::KIND, "chess" | "checkers" | "hex")
    }
    fn create(&self, opts: &Value, players: usize) -> Result<String, String> {
        let (lo, hi) = G::player_range();
        if players < lo || players > hi {
            return Err(format!("{} needs {lo}{} player(s)", G::NAME, if hi > lo { format!("-{hi}") } else { String::new() }));
        }
        Ok(G::create(opts, players)?.encode())
    }
    fn play(&self, state: &str, player: usize, mv: &str) -> Result<String, String> {
        let mut g = G::decode(state)?;
        g.play(player, mv)?;
        Ok(g.encode())
    }
    fn status(&self, state: &str) -> Result<Status, String> {
        Ok(G::decode(state)?.status())
    }
    fn json(&self, state: &str, viewer: Option<usize>) -> Result<Value, String> {
        Ok(G::decode(state)?.json(viewer))
    }
    fn render(&self, state: &str, viewer: Option<usize>) -> Result<Element, String> {
        Ok(G::decode(state)?.render(viewer))
    }
    fn ai(&self, state: &str, level: u32) -> Result<Option<String>, String> {
        Ok(G::decode(state)?.ai(level))
    }
}

/// Every game type.
pub fn engines() -> Vec<Box<dyn Engine>> {
    vec![
        Box::new(Adapter::<Chess>(Default::default())),
        Box::new(Adapter::<Checkers>(Default::default())),
        Box::new(Adapter::<Sudoku>(Default::default())),
        Box::new(Adapter::<Wordle>(Default::default())),
        Box::new(Adapter::<Solitaire>(Default::default())),
        Box::new(Adapter::<Hex>(Default::default())),
    ]
}

pub fn engine(kind: &str) -> Option<Box<dyn Engine>> {
    engines().into_iter().find(|e| e.kind() == kind)
}

/// Marks a seat taken by the computer.
pub const AI: &str = "ai";
/// Marks a seat that anyone can join.
pub const OPEN: &str = "open";

#[derive(Clone, Debug, PartialEq, Record)]
pub struct SavedGame {
    pub id: Uuid,
    /// Creator.
    pub owner: Uuid,
    pub kind: String,
    /// One entry per seat: a user id, `ai` or `open`.
    pub players: Vec<String>,
    pub state: String,
    /// `active`, `won`, `draw` or `failed`.
    pub status: String,
    /// Seat to move (while active).
    #[record(default)]
    pub turn: u64,
    /// Seat that won (when won).
    #[record(default)]
    pub winner: u64,
    #[record(default)]
    pub level: u64,
    #[record(default)]
    pub moves: u64,
    #[record(default)]
    pub created_at: u64,
    #[record(default)]
    pub updated_at: u64,
}

impl SavedGame {
    /// The seat of `user`.
    pub fn seat(&self, user: &Uuid) -> Option<usize> {
        let u = user.to_string();
        self.players.iter().position(|p| *p == u)
    }
    pub fn is_open(&self) -> bool {
        self.status == "active" && self.players.iter().any(|p| p == OPEN)
    }
}

#[derive(Clone)]
pub struct Games {
    pub table: Table<SavedGame>,
    lock: Arc<Mutex<()>>,
}

fn db_err(e: DbError) -> String {
    e.to_string()
}

impl Games {
    pub fn new(db: Database) -> Result<Games, DbError> {
        Ok(Games { table: Table::new(db)?, lock: Arc::new(Mutex::new(())) })
    }

    /// Start a game. `opponents` fills the other seats: `ai`, `open` or a user id.
    /// `play_as_second` puts the creator in the last seat (black in chess).
    pub fn create(&self, owner: Uuid, kind: &str, opts: &Value, opponents: &[String], play_as_second: bool, level: u32) -> Result<SavedGame, String> {
        let e = engine(kind).ok_or_else(|| format!("unknown game `{kind}`"))?;
        let (lo, _) = e.player_range();
        // two-player games without an opponent given wait for one
        let mut opp: Vec<String> = opponents.to_vec();
        if opp.is_empty() && lo > 1 {
            opp = vec![OPEN.into(); lo - 1];
        }
        for o in &opp {
            if o != AI && o != OPEN && Uuid::parse(o).is_none() {
                return Err(format!("opponent `{o}` must be `ai`, `open` or a user id"));
            }
            if o == AI && !e.has_ai_opponent() {
                return Err(format!("{} has no computer opponent", e.name()));
            }
        }
        let n = 1 + opp.len();
        let state = e.create(opts, n)?;
        let me = owner.to_string();
        let mut players = vec![];
        if play_as_second && n > 1 {
            players.extend(opp);
            players.push(me);
        } else {
            players.push(me);
            players.extend(opp);
        }
        let now = unix_now();
        let mut g = SavedGame {
            id: Uuid::new_v4(),
            owner,
            kind: kind.into(),
            players,
            state,
            status: "active".into(),
            turn: 0,
            winner: 0,
            level: level.clamp(1, 5) as u64,
            moves: 0,
            created_at: now,
            updated_at: now,
        };
        self.sync_status(&*e, &mut g)?;
        self.run_ai(&*e, &mut g)?;
        self.table.insert(&g).map_err(db_err)?;
        Ok(g)
    }

    fn sync_status(&self, e: &dyn Engine, g: &mut SavedGame) -> Result<(), String> {
        match e.status(&g.state)? {
            Status::Active(t) => {
                g.status = "active".into();
                g.turn = t as u64;
            }
            Status::Won(w) => {
                g.status = "won".into();
                g.winner = w as u64;
            }
            Status::Draw => g.status = "draw".into(),
            Status::Failed => g.status = "failed".into(),
        }
        Ok(())
    }

    /// Let the computer play while it is its turn.
    fn run_ai(&self, e: &dyn Engine, g: &mut SavedGame) -> Result<(), String> {
        for _ in 0..2000 {
            if g.status != "active" || g.players.iter().any(|p| p == OPEN) || g.players.get(g.turn as usize).map(|p| p.as_str()) != Some(AI) {
                break;
            }
            let Some(mv) = e.ai(&g.state, g.level as u32)? else { break };
            g.state = e.play(&g.state, g.turn as usize, &mv)?;
            g.moves += 1;
            self.sync_status(e, g)?;
        }
        g.updated_at = unix_now();
        Ok(())
    }

    pub fn get(&self, id: &Uuid) -> Option<SavedGame> {
        self.table.get(id).ok().flatten()
    }

    /// The game, if `user` has a seat in it.
    pub fn get_for(&self, id: &Uuid, user: &Uuid) -> Option<SavedGame> {
        self.get(id).filter(|g| g.seat(user).is_some())
    }

    /// Games `user` plays in, most recently changed first.
    pub fn list(&self, user: &Uuid) -> Vec<SavedGame> {
        let mut v = self.table.find(|g| g.seat(user).is_some()).unwrap_or_default();
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        v
    }

    /// Games waiting for an opponent (not created by `user`).
    pub fn open(&self, user: &Uuid) -> Vec<SavedGame> {
        let mut v = self.table.find(|g| g.is_open() && g.seat(user).is_none()).unwrap_or_default();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        v
    }

    pub fn join(&self, id: &Uuid, user: &Uuid) -> Result<SavedGame, String> {
        let _l = self.lock.lock().unwrap();
        let mut g = self.get(id).ok_or("no such game")?;
        if g.seat(user).is_some() {
            return Err("you already play in this game".into());
        }
        let seat = g.players.iter().position(|p| p == OPEN).ok_or("this game has no open seat")?;
        g.players[seat] = user.to_string();
        let e = engine(&g.kind).ok_or("unknown game")?;
        self.run_ai(&*e, &mut g)?;
        self.table.update(&g.id, |x| *x = g.clone()).map_err(db_err)?;
        Ok(g)
    }

    /// `user` plays `mv`; the computer answers if it is its turn.
    pub fn play(&self, id: &Uuid, user: &Uuid, mv: &str) -> Result<SavedGame, String> {
        let _l = self.lock.lock().unwrap();
        let mut g = self.get_for(id, user).ok_or("no such game")?;
        if g.status != "active" {
            return Err("the game is over".into());
        }
        if g.players.iter().any(|p| p == OPEN) {
            return Err("waiting for an opponent to join".into());
        }
        let e = engine(&g.kind).ok_or("unknown game")?;
        let seat = g.seat(user).unwrap();
        if g.players.len() > 1 && seat as u64 != g.turn {
            return Err("it is not your turn".into());
        }
        g.state = e.play(&g.state, seat, mv)?;
        g.moves += 1;
        self.sync_status(&*e, &mut g)?;
        self.run_ai(&*e, &mut g)?;
        self.table.update(&g.id, |x| *x = g.clone()).map_err(db_err)?;
        Ok(g)
    }

    /// A suggested move for the player to move (the AI's choice, or the sudoku/solitaire hint).
    pub fn hint(&self, id: &Uuid, user: &Uuid) -> Result<String, String> {
        let g = self.get_for(id, user).ok_or("no such game")?;
        if g.status != "active" {
            return Err("the game is over".into());
        }
        let e = engine(&g.kind).ok_or("unknown game")?;
        if g.players.len() > 1 && g.seat(user).map(|s| s as u64) != Some(g.turn) {
            return Err("it is not your turn".into());
        }
        e.ai(&g.state, g.level as u32)?.ok_or_else(|| "no hint available for this game".into())
    }

    /// Give up: in a match the other side wins, otherwise the game is failed.
    pub fn resign(&self, id: &Uuid, user: &Uuid) -> Result<SavedGame, String> {
        let _l = self.lock.lock().unwrap();
        let mut g = self.get_for(id, user).ok_or("no such game")?;
        if g.status != "active" {
            return Err("the game is over".into());
        }
        let seat = g.seat(user).unwrap();
        if g.players.len() == 2 {
            g.status = "won".into();
            g.winner = 1 - seat as u64;
        } else {
            g.status = "failed".into();
        }
        g.updated_at = unix_now();
        self.table.update(&g.id, |x| *x = g.clone()).map_err(db_err)?;
        Ok(g)
    }

    /// Json view of a game for the seat of `user`.
    pub fn view(&self, g: &SavedGame, user: &Uuid) -> Result<Value, String> {
        let e = engine(&g.kind).ok_or("unknown game")?;
        let seat = g.seat(user);
        let mut o = json_obj! {
            "id" => g.id,
            "kind" => g.kind.as_str(),
            "players" => g.players.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
            "you" => seat.map(|s| s as f64),
            "status" => g.status.as_str(),
            "moves" => g.moves as usize,
            "game" => e.json(&g.state, seat)?,
            "help" => e.help(),
        };
        if g.status == "active" {
            o.set("turn", g.turn as usize);
            o.set("your_turn", g.players.len() == 1 || seat.map(|s| s as u64) == Some(g.turn));
        }
        if g.status == "won" {
            o.set("winner", g.winner as usize);
        }
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn games() -> Games {
        Games::new(Database::memory().scope("g").unwrap()).unwrap()
    }
    fn none() -> Value {
        Value::object()
    }

    #[test]
    fn match_between_two_users() {
        let gs = games();
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let g = gs.create(a, "chess", &none(), &[], false, 1).unwrap();
        assert!(g.is_open());
        assert!(gs.play(&g.id, &a, "e2e4").unwrap_err().contains("waiting"));
        assert_eq!(gs.open(&b).len(), 1);
        assert!(gs.open(&a).is_empty(), "own games are not offered");
        gs.join(&g.id, &b).unwrap();
        assert!(gs.join(&g.id, &c).is_err(), "no seat left");
        assert!(gs.play(&g.id, &c, "e2e4").is_err(), "outsiders cannot play");
        assert!(gs.play(&g.id, &b, "e7e5").unwrap_err().contains("turn"));
        gs.play(&g.id, &a, "e2e4").unwrap();
        let g2 = gs.play(&g.id, &b, "e7e5").unwrap();
        assert_eq!((g2.moves, g2.turn), (2, 0));
        assert!(gs.get_for(&g.id, &c).is_none());
        assert_eq!(gs.list(&a).len(), 1);
        let after = gs.resign(&g.id, &a).unwrap();
        assert_eq!((after.status.as_str(), after.winner), ("won", 1));
        assert!(gs.play(&g.id, &b, "g1f3").is_err());
        let v = gs.view(&after, &b).unwrap();
        assert_eq!(v.get("you").unwrap().as_i64(), Some(1));
    }

    #[test]
    fn computer_opponent_answers() {
        let gs = games();
        let a = Uuid::new_v4();
        let g = gs.create(a, "chess", &none(), &["ai".into()], false, 1).unwrap();
        let g = gs.play(&g.id, &a, "e2e4").unwrap();
        assert_eq!(g.moves, 2, "the AI replied");
        assert_eq!(g.turn, 0);
        // playing black: the AI opens
        let g = gs.create(a, "checkers", &none(), &["ai".into()], true, 1).unwrap();
        assert_eq!(g.players[1], a.to_string());
        assert_eq!((g.moves, g.turn), (1, 1));
        assert!(gs.hint(&g.id, &a).is_ok());
        assert!(gs.create(a, "sudoku", &none(), &["ai".into()], false, 1).is_err());
    }

    #[test]
    fn single_player_games() {
        let gs = games();
        let a = Uuid::new_v4();
        let g = gs.create(a, "wordle", &json_obj! {"answer" => "crane"}, &[], false, 1).unwrap();
        let g = gs.play(&g.id, &a, "crane").unwrap();
        assert_eq!(g.status, "won");
        let s = gs.create(a, "sudoku", &json_obj! {"seed" => 3.0}, &[], false, 1).unwrap();
        let hint = gs.hint(&s.id, &a).unwrap();
        gs.play(&s.id, &a, &hint).unwrap();
        assert!(gs.create(a, "nope", &none(), &[], false, 1).is_err());
        assert!(gs.create(a, "wordle", &none(), &["open".into()], false, 1).is_err(), "one player only");
        let h = gs.create(a, "hex", &none(), &["ai".into(), "ai".into()], false, 1).unwrap();
        assert_eq!(h.players.len(), 3);
        assert!(gs.view(&h, &a).unwrap().get("game").is_some());
    }

    #[test]
    fn every_engine_round_trips() {
        for e in engines() {
            let (lo, _) = e.player_range();
            let st = e.create(&none(), lo).unwrap();
            assert!(matches!(e.status(&st).unwrap(), Status::Active(_)), "{}", e.kind());
            e.json(&st, Some(0)).unwrap();
            e.render(&st, Some(0)).unwrap();
            assert!(!e.help().is_empty());
        }
    }
}
