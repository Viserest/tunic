//! Checkers (American / English draughts): 8x8, men move forward diagonally, captures are
//! compulsory, multi-jumps, kings. Player 1 (white) starts at the bottom and moves first.
//!
//! Moves are the path of squares: `c3-d4`, or `c3-e5-g7` for a double jump. Squares use chess names;
//! only dark squares (a1, c1, b2, ...) are playable.

use element::{Element, table};
use intelligence::game::{Game, GameAi};
use utils::{Value, json_obj};

use crate::{GameState, Status};

/// Board cell: 0 empty, 1 white man, 2 white king, -1 black man, -2 black king.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkers {
    pub board: [i8; 64],
    pub white: bool,
    /// Moves since the last capture or man move (draw at 80 plies).
    pub quiet: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub path: Vec<u8>,
    pub captured: Vec<u8>,
}

impl Move {
    pub fn text(&self) -> String {
        self.path.iter().map(|s| sq_name(*s)).collect::<Vec<_>>().join("-")
    }
}

fn sq_name(s: u8) -> String {
    format!("{}{}", (b'a' + s % 8) as char, s / 8 + 1)
}

fn parse_sq(s: &str) -> Option<u8> {
    let b = s.trim().as_bytes();
    (b.len() == 2 && (b'a'..=b'h').contains(&b[0].to_ascii_lowercase()) && (b'1'..=b'8').contains(&b[1]))
        .then(|| (b[1] - b'1') * 8 + (b[0].to_ascii_lowercase() - b'a'))
}

fn step(sq: u8, df: i8, dr: i8) -> Option<u8> {
    let (f, r) = ((sq % 8) as i8 + df, (sq / 8) as i8 + dr);
    ((0..8).contains(&f) && (0..8).contains(&r)).then(|| (r * 8 + f) as u8)
}

impl Checkers {
    pub fn new() -> Checkers {
        let mut board = [0i8; 64];
        for sq in 0..64usize {
            let (f, r) = (sq % 8, sq / 8);
            if (f + r) % 2 == 0 {
                if r < 3 {
                    board[sq] = 1;
                } else if r > 4 {
                    board[sq] = -1;
                }
            }
        }
        Checkers { board, white: true, quiet: 0 }
    }

    fn side(&self) -> i8 {
        if self.white { 1 } else { -1 }
    }

    fn dirs(piece: i8) -> Vec<(i8, i8)> {
        if piece.abs() == 2 {
            vec![(1, 1), (-1, 1), (1, -1), (-1, -1)]
        } else {
            let dr = piece.signum();
            vec![(1, dr), (-1, dr)]
        }
    }

    fn jumps(&self, board: &mut [i8; 64], from: u8, piece: i8, path: Vec<u8>, caps: Vec<u8>, out: &mut Vec<Move>) {
        let mut any = false;
        for (df, dr) in Self::dirs(piece) {
            let (Some(over), Some(land)) = (step(from, df, dr), step(from, 2 * df, 2 * dr)) else { continue };
            if board[over as usize].signum() == -piece.signum() && board[land as usize] == 0 && !caps.contains(&over) {
                any = true;
                let mut p2 = path.clone();
                p2.push(land);
                let mut c2 = caps.clone();
                c2.push(over);
                // a man reaching the far row becomes a king and stops
                let promotes = piece.abs() == 1 && (land / 8 == 7 || land / 8 == 0);
                if promotes {
                    out.push(Move { path: p2, captured: c2 });
                } else {
                    // the jumped piece stays on the board until the move ends but cannot be re-jumped
                    let saved = board[from as usize];
                    board[from as usize] = 0; // the mover has left its start square
                    self.jumps(board, land, piece, p2, c2, out);
                    board[from as usize] = saved;
                }
            }
        }
        if !any && !caps.is_empty() {
            out.push(Move { path, captured: caps });
        }
    }

    pub fn legal_moves(&self) -> Vec<Move> {
        let me = self.side();
        let mut jumps = vec![];
        let mut simple = vec![];
        for from in 0..64u8 {
            let p = self.board[from as usize];
            if p == 0 || p.signum() != me {
                continue;
            }
            let mut b = self.board;
            self.jumps(&mut b, from, p, vec![from], vec![], &mut jumps);
            for (df, dr) in Self::dirs(p) {
                if let Some(t) = step(from, df, dr) {
                    if self.board[t as usize] == 0 {
                        simple.push(Move { path: vec![from, t], captured: vec![] });
                    }
                }
            }
        }
        if jumps.is_empty() { simple } else { jumps }
    }

    pub fn make(&self, m: &Move) -> Checkers {
        let mut g = self.clone();
        let from = m.path[0] as usize;
        let to = *m.path.last().unwrap() as usize;
        let mut piece = g.board[from];
        g.board[from] = 0;
        for c in &m.captured {
            g.board[*c as usize] = 0;
        }
        if piece.abs() == 1 && (to / 8 == 7 || to / 8 == 0) {
            piece *= 2;
        }
        g.board[to] = piece;
        g.quiet = if !m.captured.is_empty() || self.board[from].abs() == 1 { 0 } else { self.quiet + 1 };
        g.white = !self.white;
        g
    }

    pub fn parse_move(&self, text: &str) -> Result<Move, String> {
        let path: Option<Vec<u8>> = text.split(['-', 'x', ' ']).filter(|s| !s.is_empty()).map(parse_sq).collect();
        let path = path.ok_or("moves look like `c3-d4` or `c3-e5-g7`")?;
        self.legal_moves()
            .into_iter()
            .find(|m| m.path == path)
            .ok_or_else(|| {
                if self.legal_moves().iter().any(|m| !m.captured.is_empty()) {
                    format!("`{text}` is not legal: a capture is compulsory")
                } else {
                    format!("`{text}` is not a legal move")
                }
            })
    }

    pub fn result(&self) -> Status {
        if self.legal_moves().is_empty() {
            return Status::Won(if self.white { 1 } else { 0 });
        }
        if self.quiet >= 80 {
            return Status::Draw;
        }
        Status::Active(if self.white { 0 } else { 1 })
    }
}

impl Default for Checkers {
    fn default() -> Checkers {
        Checkers::new()
    }
}

impl Game for Checkers {
    type Move = Move;
    fn moves(&self) -> Vec<Move> {
        self.legal_moves()
    }
    fn apply(&self, m: &Move) -> Checkers {
        self.make(m)
    }
    fn outcome(&self) -> Option<f64> {
        match self.result() {
            Status::Active(_) => None,
            Status::Draw => Some(0.0),
            _ => Some(-1.0),
        }
    }
    fn evaluate(&self) -> f64 {
        let mut s = 0.0;
        for (sq, p) in self.board.iter().enumerate() {
            if *p == 0 {
                continue;
            }
            let r = (sq / 8) as f64;
            let adv = if *p > 0 { r } else { 7.0 - r };
            let v = if p.abs() == 2 { 160.0 } else { 100.0 + adv * 4.0 };
            s += v * p.signum() as f64;
        }
        s * self.side() as f64
    }
    fn order(&self, m: &Move) -> f64 {
        m.captured.len() as f64
    }
}

impl GameState for Checkers {
    const KIND: &'static str = "checkers";
    const NAME: &'static str = "Checkers";
    const HELP: &'static str = "Squares like `c3-d4`; a multi-jump lists every landing square (`c3-e5-g7`). Captures are compulsory. Player 1 (white) moves first.";

    fn player_range() -> (usize, usize) {
        (2, 2)
    }
    fn create(_opts: &Value, _players: usize) -> Result<Checkers, String> {
        Ok(Checkers::new())
    }
    fn encode(&self) -> String {
        let cells: String = self
            .board
            .iter()
            .map(|p| match p {
                1 => 'w',
                2 => 'W',
                -1 => 'b',
                -2 => 'B',
                _ => '.',
            })
            .collect();
        format!("{cells} {} {}", if self.white { 'w' } else { 'b' }, self.quiet)
    }
    fn decode(s: &str) -> Result<Checkers, String> {
        let mut it = s.split_whitespace();
        let cells = it.next().ok_or("empty state")?;
        if cells.chars().count() != 64 {
            return Err("a board has 64 cells".into());
        }
        let mut board = [0i8; 64];
        for (i, c) in cells.chars().enumerate() {
            board[i] = match c {
                'w' => 1,
                'W' => 2,
                'b' => -1,
                'B' => -2,
                '.' => 0,
                _ => return Err(format!("bad cell `{c}`")),
            };
        }
        let white = it.next() != Some("b");
        let quiet = it.next().and_then(|q| q.parse().ok()).unwrap_or(0);
        Ok(Checkers { board, white, quiet })
    }
    fn play(&mut self, player: usize, mv: &str) -> Result<(), String> {
        if (player == 0) != self.white {
            return Err("it is not your turn".into());
        }
        let m = self.parse_move(mv)?;
        *self = self.make(&m);
        Ok(())
    }
    fn status(&self) -> Status {
        self.result()
    }
    fn json(&self, _viewer: Option<usize>) -> Value {
        let legal: Vec<Value> = self.legal_moves().iter().map(|m| Value::from(m.text())).collect();
        json_obj! {"board" => self.encode(), "legal_moves" => legal}
    }
    fn render(&self, viewer: Option<usize>) -> Element {
        let flip = viewer == Some(1);
        let ranks: Vec<usize> = if flip { (0..8).collect() } else { (0..8).rev().collect() };
        let files: Vec<usize> = if flip { (0..8).rev().collect() } else { (0..8).collect() };
        let rows: Vec<Vec<String>> = ranks
            .iter()
            .map(|r| {
                let mut row = vec![(r + 1).to_string()];
                row.extend(files.iter().map(|f| {
                    match self.board[r * 8 + f] {
                        1 => "○",
                        2 => "◎",
                        -1 => "●",
                        -2 => "◉",
                        _ if (r + f) % 2 == 0 => "·",
                        _ => " ",
                    }
                    .to_string()
                }));
                row
            })
            .collect();
        let mut head = vec![" ".to_string()];
        head.extend(files.iter().map(|f| ((b'a' + *f as u8) as char).to_string()));
        table(head, rows)
    }
    fn ai(&self, level: u32) -> Option<String> {
        GameAi::new(level.clamp(1, 8) + 2).with_max_nodes(200_000).best(self).map(|c| c.mv.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty(white: bool) -> Checkers {
        Checkers { board: [0; 64], white, quiet: 0 }
    }
    fn sq(s: &str) -> usize {
        parse_sq(s).unwrap() as usize
    }

    #[test]
    fn opening_has_seven_moves() {
        let g = Checkers::new();
        assert_eq!(g.legal_moves().len(), 7);
        assert_eq!(Checkers::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn capture_is_compulsory_and_multi_jump() {
        let mut g = empty(true);
        g.board[sq("c3")] = 1;
        g.board[sq("d4")] = -1;
        g.board[sq("f6")] = -1;
        g.board[sq("a1")] = 1;
        let moves: Vec<String> = g.legal_moves().iter().map(|m| m.text()).collect();
        assert_eq!(moves, vec!["c3-e5-g7"]);
        assert!(g.clone().play(0, "a1-b2").unwrap_err().contains("compulsory"));
        g.play(0, "c3-e5-g7").unwrap();
        assert_eq!(g.board[sq("d4")], 0);
        assert_eq!(g.board[sq("f6")], 0);
        assert_eq!(g.board[sq("g7")], 1);
    }

    #[test]
    fn promotion_ends_the_jump_and_kings_move_backwards() {
        let mut g = empty(true);
        g.board[sq("e5")] = 1;
        g.board[sq("f6")] = -1;
        g.board[sq("f8")] = 0;
        g.board[sq("d8")] = -1; // would be jumpable only by a king
        g.play(0, "e5-g7").unwrap();
        assert_eq!(g.board[sq("g7")], 1, "g7 is not the king row");
        // a man landing on row 8 becomes a king
        let mut h = empty(true);
        h.board[sq("g7")] = 1;
        h.board[sq("a1")] = -1;
        h.play(0, "g7-h8").unwrap();
        assert_eq!(h.board[sq("h8")], 2);
        // kings go both ways
        let mut k = empty(false);
        k.board[sq("d4")] = -2;
        k.board[sq("h2")] = 1;
        let ms: Vec<String> = k.legal_moves().iter().map(|m| m.text()).collect();
        assert!(ms.contains(&"d4-c3".to_string()) && ms.contains(&"d4-e5".to_string()));
    }

    #[test]
    fn no_moves_loses() {
        let mut g = empty(false);
        g.board[sq("a1")] = -1; // black man on its own back-rank side cannot move down
        g.board[sq("h8")] = 1;
        assert_eq!(g.status(), Status::Won(0));
    }

    #[test]
    fn ai_takes_a_free_piece() {
        let mut g = empty(true);
        g.board[sq("c3")] = 1;
        g.board[sq("d4")] = -1;
        g.board[sq("h2")] = 1;
        assert_eq!(g.ai(2).unwrap(), "c3-e5");
    }
}
