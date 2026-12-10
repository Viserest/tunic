//! Klondike solitaire (draw one or three). One player.
//!
//! Cards are `0..52`: suit = card / 13 (0 clubs, 1 diamonds, 2 hearts, 3 spades), rank = card % 13
//! (0 ace .. 12 king). Moves:
//!
//! * `draw`: turn cards from the stock to the waste (an empty stock is refilled from the waste)
//! * `wf`: waste to foundation; `wt N`: waste to tableau column N (1-7)
//! * `tf N`: top of column N to its foundation; `tt A B [n]`: move `n` (default 1) cards from A to B
//! * `ft S N`: top of foundation S (`c`, `d`, `h`, `s`) back to column N

use element::{Element, table};
use utils::{Value, json_obj};

use crate::{GameState, Rng, Status};

#[derive(Clone, Debug, PartialEq)]
pub struct Solitaire {
    pub stock: Vec<u8>,
    pub waste: Vec<u8>,
    /// Cards in each suit's foundation (the top card has rank `n - 1`).
    pub foundation: [u8; 4],
    pub tableau: Vec<Vec<u8>>,
    /// Face-up cards at the end of each column.
    pub up: [usize; 7],
    pub draw: usize,
    pub moves: u32,
}

pub fn suit(c: u8) -> u8 {
    c / 13
}
pub fn rank(c: u8) -> u8 {
    c % 13
}
fn red(c: u8) -> bool {
    matches!(suit(c), 1 | 2)
}

pub fn card_name(c: u8) -> String {
    let r = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"][rank(c) as usize];
    format!("{r}{}", ["♣", "♦", "♥", "♠"][suit(c) as usize])
}

impl Solitaire {
    pub fn deal(seed: u64, draw: usize) -> Solitaire {
        let mut deck: Vec<u8> = (0..52).collect();
        Rng::new(seed).shuffle(&mut deck);
        let mut tableau = vec![];
        for col in 0..7 {
            tableau.push(deck.split_off(deck.len() - (col + 1)));
        }
        Solitaire { stock: deck, waste: vec![], foundation: [0; 4], tableau, up: [1; 7], draw: if draw == 3 { 3 } else { 1 }, moves: 0 }
    }

    pub fn won(&self) -> bool {
        self.foundation.iter().all(|n| *n == 13)
    }

    fn can_found(&self, c: u8) -> bool {
        self.foundation[suit(c) as usize] == rank(c)
    }

    fn can_stack(&self, c: u8, col: usize) -> bool {
        match self.tableau[col].last() {
            None => rank(c) == 12,
            Some(&t) => red(t) != red(c) && rank(t) == rank(c) + 1,
        }
    }

    fn flip(&mut self, col: usize) {
        if !self.tableau[col].is_empty() && self.up[col] == 0 {
            self.up[col] = 1;
        }
    }

    fn column(s: &str) -> Result<usize, String> {
        match s.parse::<usize>() {
            Ok(n @ 1..=7) => Ok(n - 1),
            _ => Err("columns are 1-7".into()),
        }
    }

    fn suit_of(s: &str) -> Result<usize, String> {
        match s {
            "c" => Ok(0),
            "d" => Ok(1),
            "h" => Ok(2),
            "s" => Ok(3),
            _ => Err("suits are c, d, h, s".into()),
        }
    }

    pub fn apply_move(&mut self, mv: &str) -> Result<(), String> {
        let w: Vec<&str> = mv.split_whitespace().collect();
        match w.as_slice() {
            ["draw"] => {
                if self.stock.is_empty() {
                    if self.waste.is_empty() {
                        return Err("nothing to draw".into());
                    }
                    self.stock = std::mem::take(&mut self.waste);
                    self.stock.reverse();
                } else {
                    for _ in 0..self.draw.min(self.stock.len()) {
                        let c = self.stock.pop().unwrap();
                        self.waste.push(c);
                    }
                }
            }
            ["wf"] => {
                let c = *self.waste.last().ok_or("the waste is empty")?;
                if !self.can_found(c) {
                    return Err(format!("{} cannot go to the foundation yet", card_name(c)));
                }
                self.waste.pop();
                self.foundation[suit(c) as usize] += 1;
            }
            ["wt", n] => {
                let col = Self::column(n)?;
                let c = *self.waste.last().ok_or("the waste is empty")?;
                if !self.can_stack(c, col) {
                    return Err(format!("{} does not fit on column {n}", card_name(c)));
                }
                self.waste.pop();
                self.tableau[col].push(c);
                self.up[col] += 1;
            }
            ["tf", n] => {
                let col = Self::column(n)?;
                let c = *self.tableau[col].last().ok_or("that column is empty")?;
                if !self.can_found(c) {
                    return Err(format!("{} cannot go to the foundation yet", card_name(c)));
                }
                self.tableau[col].pop();
                self.up[col] -= 1;
                self.foundation[suit(c) as usize] += 1;
                self.flip(col);
            }
            ["tt", a, b] | ["tt", a, b, _] => {
                let (from, to) = (Self::column(a)?, Self::column(b)?);
                let n: usize = match w.get(3) {
                    Some(n) => n.parse().map_err(|_| "the count must be a number")?,
                    None => 1,
                };
                if from == to {
                    return Err("pick two different columns".into());
                }
                if n == 0 || n > self.up[from] {
                    return Err(format!("column {a} has {} face-up card(s)", self.up[from]));
                }
                let first = self.tableau[from][self.tableau[from].len() - n];
                if !self.can_stack(first, to) {
                    return Err(format!("{} does not fit on column {b}", card_name(first)));
                }
                let at = self.tableau[from].len() - n;
                let moved = self.tableau[from].split_off(at);
                self.tableau[to].extend(moved);
                self.up[from] -= n;
                self.up[to] += n;
                self.flip(from);
            }
            ["ft", s, n] => {
                let su = Self::suit_of(s)?;
                let col = Self::column(n)?;
                if self.foundation[su] == 0 {
                    return Err("that foundation is empty".into());
                }
                let c = su as u8 * 13 + self.foundation[su] - 1;
                if !self.can_stack(c, col) {
                    return Err(format!("{} does not fit on column {n}", card_name(c)));
                }
                self.foundation[su] -= 1;
                self.tableau[col].push(c);
                self.up[col] += 1;
            }
            _ => return Err("moves: draw | wf | wt N | tf N | tt A B [n] | ft S N".into()),
        }
        self.moves += 1;
        Ok(())
    }

    /// Every legal move in the text form.
    pub fn legal_moves(&self) -> Vec<String> {
        let mut out = vec![];
        let mut try_move = |m: String| {
            let mut g = self.clone();
            if g.apply_move(&m).is_ok() {
                out.push(m);
            }
        };
        for m in ["draw", "wf"] {
            try_move(m.into());
        }
        for a in 1..=7 {
            try_move(format!("wt {a}"));
            try_move(format!("tf {a}"));
            for b in 1..=7 {
                for n in 1..=self.up[a - 1].max(1) {
                    try_move(format!("tt {a} {b} {n}"));
                }
            }
            for s in ["c", "d", "h", "s"] {
                try_move(format!("ft {s} {a}"));
            }
        }
        out
    }
}

fn list(v: &[u8]) -> String {
    v.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")
}
fn unlist(s: &str) -> Result<Vec<u8>, String> {
    s.split(',').filter(|x| !x.is_empty()).map(|x| x.parse::<u8>().ok().filter(|c| *c < 52).ok_or_else(|| format!("bad card `{x}`"))).collect()
}

impl GameState for Solitaire {
    const KIND: &'static str = "solitaire";
    const NAME: &'static str = "Solitaire";
    const HELP: &'static str = "`draw`, `wf` (waste to foundation), `wt N`, `tf N`, `tt A B [n]`, `ft S N` (S is c/d/h/s). Options: `draw` (1 or 3), `seed`.";

    fn player_range() -> (usize, usize) {
        (1, 1)
    }
    fn create(opts: &Value, _players: usize) -> Result<Solitaire, String> {
        let draw = opts.get("draw").and_then(|d| d.as_u64()).unwrap_or(1);
        if draw != 1 && draw != 3 {
            return Err("`draw` is 1 or 3".into());
        }
        let seed = opts.get("seed").and_then(|s| s.as_u64()).unwrap_or_else(utils::random_u64);
        Ok(Solitaire::deal(seed, draw as usize))
    }
    fn encode(&self) -> String {
        let cols: Vec<String> = self.tableau.iter().zip(self.up).map(|(c, u)| format!("{u}:{}", list(c))).collect();
        format!(
            "{};{};{};{};{};{}",
            self.draw,
            self.moves,
            list(&self.stock),
            list(&self.waste),
            self.foundation.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(","),
            cols.join("|")
        )
    }
    fn decode(s: &str) -> Result<Solitaire, String> {
        let p: Vec<&str> = s.split(';').collect();
        if p.len() != 6 {
            return Err("bad solitaire state".into());
        }
        let f: Vec<u8> = p[4].split(',').map(|x| x.parse().map_err(|_| "bad foundation")).collect::<Result<_, _>>()?;
        let mut tableau = vec![];
        let mut up = [0usize; 7];
        for (i, col) in p[5].split('|').enumerate() {
            if i >= 7 {
                return Err("too many columns".into());
            }
            let (u, cards) = col.split_once(':').ok_or("bad column")?;
            up[i] = u.parse().map_err(|_| "bad face-up count")?;
            tableau.push(unlist(cards)?);
        }
        if tableau.len() != 7 || f.len() != 4 {
            return Err("bad solitaire state".into());
        }
        Ok(Solitaire {
            draw: p[0].parse().map_err(|_| "bad draw")?,
            moves: p[1].parse().map_err(|_| "bad moves")?,
            stock: unlist(p[2])?,
            waste: unlist(p[3])?,
            foundation: [f[0], f[1], f[2], f[3]],
            tableau,
            up,
        })
    }
    fn play(&mut self, _player: usize, mv: &str) -> Result<(), String> {
        if self.won() {
            return Err("the game is won".into());
        }
        self.apply_move(mv.trim())
    }
    fn status(&self) -> Status {
        if self.won() { Status::Won(0) } else { Status::Active(0) }
    }
    fn json(&self, _viewer: Option<usize>) -> Value {
        let cols: Vec<Value> = self
            .tableau
            .iter()
            .zip(self.up)
            .map(|(c, u)| {
                let hidden = c.len() - u.min(c.len());
                json_obj! {"hidden" => hidden, "up" => c[hidden..].iter().map(|x| card_name(*x)).collect::<Vec<_>>()}
            })
            .collect();
        json_obj! {
            "stock" => self.stock.len(),
            "waste" => self.waste.iter().rev().take(3).map(|c| card_name(*c)).collect::<Vec<_>>(),
            "foundation" => self.foundation.iter().map(|n| *n as usize).collect::<Vec<_>>(),
            "tableau" => cols,
            "moves" => self.moves,
        }
    }
    fn render(&self, _viewer: Option<usize>) -> Element {
        let tall = self.tableau.iter().map(|c| c.len()).max().unwrap_or(0);
        let mut rows: Vec<Vec<String>> = (0..tall)
            .map(|i| {
                (0..7)
                    .map(|col| {
                        let c = &self.tableau[col];
                        let hidden = c.len() - self.up[col].min(c.len());
                        match c.get(i) {
                            None => String::new(),
                            Some(_) if i < hidden => "▒▒".into(),
                            Some(x) => card_name(*x),
                        }
                    })
                    .collect()
            })
            .collect();
        let found: Vec<String> = (0..4).map(|s| if self.foundation[s] == 0 { "–".into() } else { card_name(s as u8 * 13 + self.foundation[s] - 1) }).collect();
        rows.insert(0, vec![format!("Stock {}", self.stock.len()), self.waste.last().map(|c| card_name(*c)).unwrap_or_default(), String::new(), found[0].clone(), found[1].clone(), found[2].clone(), found[3].clone()]);
        table(["1", "2", "3", "4", "5", "6", "7"], rows)
    }
    fn ai(&self, _level: u32) -> Option<String> {
        // hint: foundation moves first, then moves that flip a card, then drawing
        let moves = self.legal_moves();
        let pick = |pre: &str| moves.iter().find(|m| m.starts_with(pre)).cloned();
        pick("wf").or_else(|| pick("tf")).or_else(|| moves.iter().find(|m| m.starts_with("tt") && {
            let w: Vec<&str> = m.split(' ').collect();
            let from = w[1].parse::<usize>().unwrap() - 1;
            let n: usize = w[3].parse().unwrap();
            n == self.up[from] && self.tableau[from].len() > n
        }).cloned()).or_else(|| pick("wt")).or_else(|| pick("draw"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_cards(g: &Solitaire) -> Vec<u8> {
        let mut v: Vec<u8> = g.stock.iter().chain(&g.waste).copied().chain(g.tableau.iter().flatten().copied()).collect();
        for s in 0..4u8 {
            v.extend((0..g.foundation[s as usize]).map(|r| s * 13 + r));
        }
        v.sort();
        v
    }

    #[test]
    fn deal_is_a_full_deck() {
        let g = Solitaire::deal(5, 1);
        assert_eq!(all_cards(&g), (0..52).collect::<Vec<u8>>());
        assert_eq!(g.stock.len(), 24);
        assert_eq!(g.tableau.iter().map(|c| c.len()).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(Solitaire::deal(5, 1), g);
        assert_ne!(Solitaire::deal(6, 1), g);
        assert_eq!(Solitaire::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn rules() {
        let mut g = Solitaire::deal(1, 3);
        g.tableau = vec![vec![]; 7];
        g.up = [0; 7];
        g.stock = vec![];
        g.waste = vec![];
        g.tableau[0] = vec![13 + 9, 12 + 0 * 13 + 0]; // 10♦ under ... 
        g.up[0] = 2;
        g.tableau[0] = vec![13 + 9, 0 * 13 + 8]; // 10♦, 9♣
        g.tableau[1] = vec![3 * 13 + 10]; // J♠
        g.up[1] = 1;
        // 10♦ + 9♣ (2 cards) onto J♠: needs alternate colours and rank one lower
        assert!(g.clone().apply_move("tt 1 2 1").is_err(), "9♣ on J♠ is wrong rank");
        g.apply_move("tt 1 2 2").unwrap();
        assert_eq!(g.tableau[1].len(), 3);
        assert_eq!(g.up[1], 3);
        assert!(g.tableau[0].is_empty());
        // empty columns take only kings
        g.tableau[2] = vec![];
        g.tableau[3] = vec![2 * 13 + 12];
        g.up[3] = 1;
        g.apply_move("tt 4 3").unwrap();
        assert!(g.apply_move("tt 2 3 1").is_err());
        // aces to the foundation, flipping the card below
        g.tableau[4] = vec![30, 13];
        g.up[4] = 1;
        g.apply_move("tf 5").unwrap();
        assert_eq!(g.foundation[1], 1);
        assert_eq!(g.up[4], 1, "the card below was turned face up");
        assert!(g.apply_move("tf 5").is_err());
        assert!(g.apply_move("nonsense").is_err());
        assert!(g.apply_move("tt 1 9").is_err());
    }

    #[test]
    fn draw_and_recycle() {
        let mut g = Solitaire::deal(3, 3);
        let before = g.stock.len();
        g.apply_move("draw").unwrap();
        assert_eq!((g.stock.len(), g.waste.len()), (before - 3, 3));
        while !g.stock.is_empty() {
            g.apply_move("draw").unwrap();
        }
        let top_first = g.waste[0];
        g.apply_move("draw").unwrap(); // recycles
        assert!(g.waste.is_empty());
        assert_eq!(*g.stock.last().unwrap(), top_first);
        assert_eq!(all_cards(&g), (0..52).collect::<Vec<u8>>());
    }

    #[test]
    fn hint_plays_legal_moves_and_game_reports_status() {
        let mut g = Solitaire::deal(11, 1);
        for _ in 0..40 {
            if let Some(h) = g.ai(1) {
                g.play(0, &h).unwrap();
            }
        }
        assert_eq!(all_cards(&g), (0..52).collect::<Vec<u8>>());
        assert_eq!(g.status(), Status::Active(0));
        g.foundation = [13; 4];
        assert_eq!(g.status(), Status::Won(0));
    }
}
