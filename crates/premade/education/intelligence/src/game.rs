//! Game AI: generic search over any two-player, turn-based, perfect-information [`Game`].
//!
//! The games themselves live in the `games` crate (which depends on this one) and implement
//! [`Game`]; the intelligence lives here. [`GameAi`] runs iterative-deepening negamax with
//! alpha-beta pruning, a node budget and seeded tie-breaking, so an AI opponent has a strength
//! (`depth`) and a cost cap (`max_nodes`).
//!
//! ```
//! use intelligence::game::{Game, GameAi};
//!
//! /// Take 1-3 sticks; whoever takes the last stick wins.
//! #[derive(Clone)]
//! struct Nim(u32);
//! impl Game for Nim {
//!     type Move = u32;
//!     fn moves(&self) -> Vec<u32> { (1..=3.min(self.0)).collect() }
//!     fn apply(&self, m: &u32) -> Nim { Nim(self.0 - m) }
//!     fn outcome(&self) -> Option<f64> { (self.0 == 0).then_some(-1.0) } // side to move lost
//!     fn evaluate(&self) -> f64 { 0.0 }
//! }
//! let best = GameAi::new(10).best(&Nim(10)).unwrap();
//! assert_eq!(best.mv, 2); // leaves 8, a multiple of 4
//! ```

use std::fmt::Debug;

/// Score of a certain win (minus the number of plies it takes, so faster wins score higher).
pub const WIN: f64 = 1_000_000.0;

/// A two-player zero-sum game with alternating turns.
pub trait Game: Clone {
    type Move: Clone + Debug;
    /// Legal moves for the side to move (empty when the game is over).
    fn moves(&self) -> Vec<Self::Move>;
    /// The position after `m` (the other side is then to move).
    fn apply(&self, m: &Self::Move) -> Self;
    /// `None` while the game goes on. Otherwise the result from the point of view of the side to
    /// move: `1.0` win, `0.0` draw, `-1.0` loss.
    fn outcome(&self) -> Option<f64>;
    /// Heuristic value for the side to move (larger is better; keep well below [`WIN`]).
    fn evaluate(&self) -> f64;
    /// Search captures and other forcing moves first (larger = earlier). Default: no ordering.
    fn order(&self, _m: &Self::Move) -> f64 {
        0.0
    }
}

/// The move the search chose.
#[derive(Clone, Debug)]
pub struct Choice<M> {
    pub mv: M,
    /// Value for the side to move that played `mv`.
    pub score: f64,
    /// Positions visited.
    pub nodes: u64,
    /// Depth of the last completed iteration.
    pub depth: u32,
}

/// Iterative deepening negamax with alpha-beta pruning.
#[derive(Clone, Debug)]
pub struct GameAi {
    /// Deepest iteration (plies).
    pub depth: u32,
    /// Stop deepening when this many positions were visited (0 = unlimited).
    pub max_nodes: u64,
    /// Seed for choosing between equally good moves.
    pub seed: u64,
}

struct Search {
    nodes: u64,
    max_nodes: u64,
    aborted: bool,
}

fn negamax<G: Game>(g: &G, depth: u32, ply: u32, mut alpha: f64, beta: f64, s: &mut Search) -> f64 {
    s.nodes += 1;
    if s.max_nodes > 0 && s.nodes > s.max_nodes {
        s.aborted = true;
        return 0.0;
    }
    if let Some(o) = g.outcome() {
        return if o > 0.0 {
            WIN - ply as f64
        } else if o < 0.0 {
            -WIN + ply as f64
        } else {
            0.0
        };
    }
    if depth == 0 {
        return g.evaluate();
    }
    let mut moves = g.moves();
    if moves.is_empty() {
        return g.evaluate();
    }
    moves.sort_by(|a, b| g.order(b).partial_cmp(&g.order(a)).unwrap_or(std::cmp::Ordering::Equal));
    let mut best = f64::NEG_INFINITY;
    for m in &moves {
        let v = -negamax(&g.apply(m), depth - 1, ply + 1, -beta, -alpha, s);
        if s.aborted {
            return 0.0;
        }
        if v > best {
            best = v;
        }
        if best > alpha {
            alpha = best;
        }
        if alpha >= beta {
            break;
        }
    }
    best
}

impl GameAi {
    pub fn new(depth: u32) -> GameAi {
        GameAi { depth: depth.max(1), max_nodes: 0, seed: 0x9e37_79b9_7f4a_7c15 }
    }
    pub fn with_max_nodes(mut self, n: u64) -> GameAi {
        self.max_nodes = n;
        self
    }
    pub fn with_seed(mut self, seed: u64) -> GameAi {
        self.seed = seed;
        self
    }

    /// Best move for the side to move, `None` when there is no legal move.
    pub fn best<G: Game>(&self, g: &G) -> Option<Choice<G::Move>> {
        let mut moves = g.moves();
        if moves.is_empty() || g.outcome().is_some() {
            return None;
        }
        moves.sort_by(|a, b| g.order(b).partial_cmp(&g.order(a)).unwrap_or(std::cmp::Ordering::Equal));
        let mut rng = self.seed | 1;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut total = 0u64;
        let mut chosen: Option<Choice<G::Move>> = None;
        for depth in 1..=self.depth {
            let mut s = Search {
                nodes: 0,
                max_nodes: if self.max_nodes == 0 { 0 } else { self.max_nodes.saturating_sub(total).max(1) },
                aborted: false,
            };
            let mut scored: Vec<(f64, usize)> = vec![];
            let mut alpha = f64::NEG_INFINITY;
            for (i, m) in moves.iter().enumerate() {
                // a full window below the best so far finds *ties* too (alpha - epsilon)
                let v = -negamax(&g.apply(m), depth - 1, 1, f64::NEG_INFINITY, -(alpha - 1e-9), &mut s);
                if s.aborted {
                    break;
                }
                if v > alpha {
                    alpha = v;
                }
                scored.push((v, i));
            }
            total += s.nodes;
            if s.aborted {
                break;
            }
            let top = scored.iter().map(|(v, _)| *v).fold(f64::NEG_INFINITY, f64::max);
            let ties: Vec<usize> = scored.iter().filter(|(v, _)| (*v - top).abs() < 1e-9).map(|(_, i)| *i).collect();
            let pick = ties[(next() % ties.len() as u64) as usize];
            chosen = Some(Choice { mv: moves[pick].clone(), score: top, nodes: total, depth });
            // order the next iteration by this one's values
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            moves = scored.iter().map(|(_, i)| moves[*i].clone()).collect();
            if top.abs() > WIN / 2.0 {
                break; // a forced result was found
            }
        }
        chosen.or_else(|| {
            let m = moves[(next() % moves.len() as u64) as usize].clone();
            Some(Choice { mv: m, score: 0.0, nodes: total, depth: 0 })
        })
    }

    /// A uniformly random legal move (the weakest opponent).
    pub fn random<G: Game>(&self, g: &G) -> Option<G::Move> {
        let moves = g.moves();
        if moves.is_empty() {
            return None;
        }
        let mut x = self.seed | 1;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        Some(moves[(x % moves.len() as u64) as usize].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Nim(u32);
    impl Game for Nim {
        type Move = u32;
        fn moves(&self) -> Vec<u32> {
            (1..=3.min(self.0)).collect()
        }
        fn apply(&self, m: &u32) -> Nim {
            Nim(self.0 - m)
        }
        fn outcome(&self) -> Option<f64> {
            (self.0 == 0).then_some(-1.0)
        }
        fn evaluate(&self) -> f64 {
            0.0
        }
    }

    #[test]
    fn nim_is_solved() {
        for n in 1..=21u32 {
            let c = GameAi::new(24).best(&Nim(n));
            let c = c.unwrap();
            if n % 4 == 0 {
                assert!(c.score < 0.0, "{n} is lost");
            } else {
                assert_eq!(c.mv, n % 4, "n={n}");
                assert!(c.score > 0.0);
            }
        }
    }

    #[test]
    fn node_budget_and_no_moves() {
        let c = GameAi::new(30).with_max_nodes(50).best(&Nim(20)).unwrap();
        assert!(c.nodes <= 60 && (1..=3).contains(&c.mv));
        assert!(GameAi::new(3).best(&Nim(0)).is_none());
        assert!(GameAi::new(3).random(&Nim(0)).is_none());
        assert!(GameAi::new(3).random(&Nim(5)).is_some());
    }
}
