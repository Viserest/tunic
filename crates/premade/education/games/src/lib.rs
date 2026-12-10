//! # Games
//!
//! Chess, checkers, sudoku, wordle, solitaire and a hexagon territory game, each a [`GameState`]:
//! a value that serialises to text, accepts moves as text and renders itself with `element`.
//! [`Games`] stores them per user in the database, runs matches between two users (or against the
//! AI of the `intelligence` crate) and the feature publishes:
//!
//! * API `/games/{kinds,list,open,create,state,move,hint,join,resign}` (json) and
//!   `/games/sudoku/solve`
//! * UI `/games` (your games, start a new one) and `/games/play?id=`

pub mod checkers;
pub mod chess;
mod feature;
pub mod hex;
mod rng;
pub mod solitaire;
mod store;
pub mod sudoku;
pub mod wordle;

use element::Element;
use utils::Value;

pub use feature::{ContextGames, GamesFeature, api, ui};
pub use rng::Rng;
pub use store::{Engine, Games, SavedGame, engine, engines};

/// Where a game stands. Player numbers are 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waiting for this player to move.
    Active(usize),
    Won(usize),
    Draw,
    /// A single-player game that was lost (out of guesses).
    Failed,
}

/// One game type.
pub trait GameState: Sized {
    const KIND: &'static str;
    const NAME: &'static str;
    /// How moves are written.
    const HELP: &'static str;

    /// Fewest and most players (equal for fixed games).
    fn player_range() -> (usize, usize);
    /// A new game; `opts` are the game's options (`seed`, `fen`, `clues`, ...).
    fn create(opts: &Value, players: usize) -> Result<Self, String>;
    fn encode(&self) -> String;
    fn decode(s: &str) -> Result<Self, String>;
    /// `player` (0-based) plays `mv`. Must refuse a move out of turn.
    fn play(&mut self, player: usize, mv: &str) -> Result<(), String>;
    fn status(&self) -> Status;
    /// State for clients; `viewer` is the viewing player (hide secrets from others).
    fn json(&self, viewer: Option<usize>) -> Value;
    fn render(&self, viewer: Option<usize>) -> Element;
    /// The AI's (or a hint) move for whoever is to play, at strength `level` (1-5).
    fn ai(&self, _level: u32) -> Option<String> {
        None
    }
}
