//! Chess: full legal move generation (castling, en passant, promotion), check / checkmate /
//! stalemate, fifty-move and insufficient-material draws. Threefold repetition is not tracked.
//!
//! Squares are `0..64` with `a1 = 0`, `h1 = 7`, `a8 = 56`. Moves are text: `e2e4`, `e7e8q`.

use element::{Element, table};
use intelligence::game::{Game, GameAi};
use utils::{Value, json_obj};

use crate::{GameState, Status};

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// Piece types.
const P: i8 = 1;
const N: i8 = 2;
const B: i8 = 3;
const R: i8 = 4;
const Q: i8 = 5;
const K: i8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: u8,
    pub to: u8,
    /// 0 or the promoted piece type (2..=5).
    pub promo: i8,
}

impl Move {
    pub fn text(&self) -> String {
        let sq = |s: u8| format!("{}{}", (b'a' + s % 8) as char, s / 8 + 1);
        let p = match self.promo {
            N => "n",
            B => "b",
            R => "r",
            Q => "q",
            _ => "",
        };
        format!("{}{}{}", sq(self.from), sq(self.to), p)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chess {
    pub board: [i8; 64],
    pub white: bool,
    /// bits: 1 white king side, 2 white queen side, 4 black king side, 8 black queen side.
    pub castling: u8,
    pub ep: Option<u8>,
    pub halfmove: u32,
    pub fullmove: u32,
}

const KNIGHT: [(i8, i8); 8] = [(1, 2), (2, 1), (2, -1), (1, -2), (-1, -2), (-2, -1), (-2, 1), (-1, 2)];
const KING: [(i8, i8); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
const DIAG: [(i8, i8); 4] = [(1, 1), (-1, 1), (-1, -1), (1, -1)];
const ORTHO: [(i8, i8); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn step(sq: u8, df: i8, dr: i8) -> Option<u8> {
    let (f, r) = ((sq % 8) as i8 + df, (sq / 8) as i8 + dr);
    ((0..8).contains(&f) && (0..8).contains(&r)).then(|| (r * 8 + f) as u8)
}

impl Chess {
    pub fn new() -> Chess {
        Chess::from_fen(START_FEN).unwrap()
    }

    pub fn from_fen(fen: &str) -> Result<Chess, String> {
        let mut parts = fen.split_whitespace();
        let placement = parts.next().ok_or("empty fen")?;
        let mut board = [0i8; 64];
        let ranks: Vec<&str> = placement.split('/').collect();
        if ranks.len() != 8 {
            return Err("fen needs 8 ranks".into());
        }
        for (i, rank) in ranks.iter().enumerate() {
            let r = 7 - i;
            let mut f = 0usize;
            for c in rank.chars() {
                if let Some(d) = c.to_digit(10) {
                    f += d as usize;
                } else {
                    let t = match c.to_ascii_lowercase() {
                        'p' => P,
                        'n' => N,
                        'b' => B,
                        'r' => R,
                        'q' => Q,
                        'k' => K,
                        _ => return Err(format!("bad piece `{c}`")),
                    };
                    if f >= 8 {
                        return Err("rank too long".into());
                    }
                    board[r * 8 + f] = if c.is_ascii_uppercase() { t } else { -t };
                    f += 1;
                }
            }
            if f != 8 {
                return Err("rank must have 8 files".into());
            }
        }
        let white = match parts.next().unwrap_or("w") {
            "w" => true,
            "b" => false,
            o => return Err(format!("bad side `{o}`")),
        };
        let mut castling = 0;
        for c in parts.next().unwrap_or("-").chars() {
            castling |= match c {
                'K' => 1,
                'Q' => 2,
                'k' => 4,
                'q' => 8,
                _ => 0,
            };
        }
        let ep = match parts.next().unwrap_or("-") {
            "-" => None,
            s => {
                let b = s.as_bytes();
                if b.len() != 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
                    return Err("bad en passant square".into());
                }
                Some((b[1] - b'1') * 8 + (b[0] - b'a'))
            }
        };
        let halfmove = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let fullmove = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        let g = Chess { board, white, castling, ep, halfmove, fullmove };
        if g.board.iter().filter(|p| **p == K).count() != 1 || g.board.iter().filter(|p| **p == -K).count() != 1 {
            return Err("each side needs exactly one king".into());
        }
        Ok(g)
    }

    pub fn fen(&self) -> String {
        let mut s = String::new();
        for r in (0..8).rev() {
            let mut empty = 0;
            for f in 0..8 {
                let p = self.board[r * 8 + f];
                if p == 0 {
                    empty += 1;
                } else {
                    if empty > 0 {
                        s += &empty.to_string();
                        empty = 0;
                    }
                    let c = ['_', 'p', 'n', 'b', 'r', 'q', 'k'][p.unsigned_abs() as usize];
                    s.push(if p > 0 { c.to_ascii_uppercase() } else { c });
                }
            }
            if empty > 0 {
                s += &empty.to_string();
            }
            if r > 0 {
                s.push('/');
            }
        }
        let mut c = String::new();
        for (bit, ch) in [(1, 'K'), (2, 'Q'), (4, 'k'), (8, 'q')] {
            if self.castling & bit != 0 {
                c.push(ch);
            }
        }
        if c.is_empty() {
            c.push('-');
        }
        let ep = self.ep.map(|e| format!("{}{}", (b'a' + e % 8) as char, e / 8 + 1)).unwrap_or_else(|| "-".into());
        format!("{s} {} {c} {ep} {} {}", if self.white { 'w' } else { 'b' }, self.halfmove, self.fullmove)
    }

    fn sign(&self) -> i8 {
        if self.white { 1 } else { -1 }
    }

    /// Is `sq` attacked by the side `by_white`?
    pub fn attacked(&self, sq: u8, by_white: bool) -> bool {
        let s = if by_white { 1 } else { -1 };
        // pawns: a white pawn attacks up, so it sits one rank below `sq`
        let pr = if by_white { -1 } else { 1 };
        for df in [-1, 1] {
            if let Some(p) = step(sq, df, pr) {
                if self.board[p as usize] == s * P {
                    return true;
                }
            }
        }
        for (df, dr) in KNIGHT {
            if let Some(p) = step(sq, df, dr) {
                if self.board[p as usize] == s * N {
                    return true;
                }
            }
        }
        for (df, dr) in KING {
            if let Some(p) = step(sq, df, dr) {
                if self.board[p as usize] == s * K {
                    return true;
                }
            }
        }
        for (dirs, a, b) in [(&DIAG, B, Q), (&ORTHO, R, Q)] {
            for (df, dr) in dirs {
                let mut cur = sq;
                while let Some(n) = step(cur, *df, *dr) {
                    let p = self.board[n as usize];
                    if p != 0 {
                        if p == s * a || p == s * b {
                            return true;
                        }
                        break;
                    }
                    cur = n;
                }
            }
        }
        false
    }

    fn king_square(&self, white: bool) -> u8 {
        let k = if white { K } else { -K };
        self.board.iter().position(|p| *p == k).unwrap() as u8
    }

    pub fn in_check(&self) -> bool {
        self.attacked(self.king_square(self.white), !self.white)
    }

    fn pseudo_moves(&self) -> Vec<Move> {
        let mut out = Vec::with_capacity(48);
        let me = self.sign();
        let push = |out: &mut Vec<Move>, from: u8, to: u8, promo_rank: bool| {
            if promo_rank {
                for pr in [Q, R, B, N] {
                    out.push(Move { from, to, promo: pr });
                }
            } else {
                out.push(Move { from, to, promo: 0 });
            }
        };
        for from in 0..64u8 {
            let p = self.board[from as usize];
            if p == 0 || p.signum() != me {
                continue;
            }
            match p.abs() {
                P => {
                    let dir = me;
                    let last = if self.white { 7 } else { 0 };
                    let start = if self.white { 1 } else { 6 };
                    if let Some(one) = step(from, 0, dir) {
                        if self.board[one as usize] == 0 {
                            push(&mut out, from, one, one / 8 == last);
                            if from / 8 == start {
                                if let Some(two) = step(one, 0, dir) {
                                    if self.board[two as usize] == 0 {
                                        out.push(Move { from, to: two, promo: 0 });
                                    }
                                }
                            }
                        }
                    }
                    for df in [-1, 1] {
                        if let Some(t) = step(from, df, dir) {
                            let tp = self.board[t as usize];
                            if (tp != 0 && tp.signum() == -me) || self.ep == Some(t) {
                                push(&mut out, from, t, t / 8 == last);
                            }
                        }
                    }
                }
                N | K => {
                    let table = if p.abs() == N { &KNIGHT } else { &KING };
                    for (df, dr) in table {
                        if let Some(t) = step(from, *df, *dr) {
                            if self.board[t as usize].signum() != me {
                                out.push(Move { from, to: t, promo: 0 });
                            }
                        }
                    }
                    if p.abs() == K {
                        self.castling_moves(from, &mut out);
                    }
                }
                B | R | Q => {
                    let dirs: Vec<(i8, i8)> = match p.abs() {
                        B => DIAG.to_vec(),
                        R => ORTHO.to_vec(),
                        _ => DIAG.iter().chain(ORTHO.iter()).copied().collect(),
                    };
                    for (df, dr) in dirs {
                        let mut cur = from;
                        while let Some(t) = step(cur, df, dr) {
                            let tp = self.board[t as usize];
                            if tp.signum() == me {
                                break;
                            }
                            out.push(Move { from, to: t, promo: 0 });
                            if tp != 0 {
                                break;
                            }
                            cur = t;
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn castling_moves(&self, from: u8, out: &mut Vec<Move>) {
        let (base, ks, qs) = if self.white { (0u8, 1, 2) } else { (56u8, 4, 8) };
        if from != base + 4 || self.attacked(from, !self.white) {
            return;
        }
        let rook = if self.white { R } else { -R };
        let e = |s: u8| self.board[s as usize] == 0;
        if self.castling & ks != 0
            && self.board[(base + 7) as usize] == rook
            && e(base + 5)
            && e(base + 6)
            && !self.attacked(base + 5, !self.white)
        {
            out.push(Move { from, to: base + 6, promo: 0 });
        }
        if self.castling & qs != 0
            && self.board[base as usize] == rook
            && e(base + 1)
            && e(base + 2)
            && e(base + 3)
            && !self.attacked(base + 3, !self.white)
        {
            out.push(Move { from, to: base + 2, promo: 0 });
        }
    }

    /// The position after `m` (no legality check).
    pub fn make(&self, m: &Move) -> Chess {
        let mut g = self.clone();
        let p = g.board[m.from as usize];
        let captured = g.board[m.to as usize];
        let (from, to) = (m.from as usize, m.to as usize);
        g.board[from] = 0;
        g.board[to] = if m.promo != 0 { p.signum() * m.promo } else { p };
        // en passant capture
        if p.abs() == P && Some(m.to) == self.ep && captured == 0 && from % 8 != to % 8 {
            g.board[(from / 8) * 8 + to % 8] = 0;
        }
        // castling: move the rook
        if p.abs() == K && (to as i8 - from as i8).abs() == 2 {
            let base = (from / 8) * 8;
            if to % 8 == 6 {
                g.board[base + 5] = g.board[base + 7];
                g.board[base + 7] = 0;
            } else {
                g.board[base + 3] = g.board[base];
                g.board[base] = 0;
            }
        }
        // rights
        for (sq, mask) in [(4usize, 3u8), (60, 12), (0, 2), (7, 1), (56, 8), (63, 4)] {
            if from == sq || to == sq {
                g.castling &= !mask;
            }
        }
        g.ep = (p.abs() == P && (to as i8 - from as i8).abs() == 16).then(|| ((from + to) / 2) as u8);
        g.halfmove = if p.abs() == P || captured != 0 { 0 } else { g.halfmove + 1 };
        if !self.white {
            g.fullmove += 1;
        }
        g.white = !self.white;
        g
    }

    pub fn legal_moves(&self) -> Vec<Move> {
        let me = self.white;
        self.pseudo_moves()
            .into_iter()
            .filter(|m| {
                let g = self.make(m);
                !g.attacked(g.king_square(me), !me)
            })
            .collect()
    }

    pub fn perft(&self, depth: u32) -> u64 {
        if depth == 0 {
            return 1;
        }
        let moves = self.legal_moves();
        if depth == 1 {
            return moves.len() as u64;
        }
        moves.iter().map(|m| self.make(m).perft(depth - 1)).sum()
    }

    pub fn parse_move(&self, text: &str) -> Result<Move, String> {
        let t = text.trim().to_lowercase();
        self.legal_moves()
            .into_iter()
            .find(|m| m.text() == t || (m.promo == Q && m.text() == format!("{t}q")))
            .ok_or_else(|| format!("`{text}` is not a legal move"))
    }

    pub fn insufficient_material(&self) -> bool {
        let pieces: Vec<i8> = self.board.iter().filter(|p| **p != 0 && p.abs() != K).map(|p| p.abs()).collect();
        match pieces.as_slice() {
            [] => true,
            [x] => *x == N || *x == B,
            _ => false,
        }
    }

    /// `Active(turn)`, a win for the side that is not to move (checkmate), or a draw.
    pub fn result(&self) -> Status {
        if self.legal_moves().is_empty() {
            return if self.in_check() { Status::Won(if self.white { 1 } else { 0 }) } else { Status::Draw };
        }
        if self.halfmove >= 100 || self.insufficient_material() {
            return Status::Draw;
        }
        Status::Active(if self.white { 0 } else { 1 })
    }
}

impl Default for Chess {
    fn default() -> Chess {
        Chess::new()
    }
}

const VALUE: [f64; 7] = [0.0, 100.0, 320.0, 330.0, 500.0, 900.0, 0.0];

impl Game for Chess {
    type Move = Move;
    fn moves(&self) -> Vec<Move> {
        self.legal_moves()
    }
    fn apply(&self, m: &Move) -> Chess {
        self.make(m)
    }
    fn outcome(&self) -> Option<f64> {
        match self.result() {
            Status::Active(_) => None,
            Status::Draw => Some(0.0),
            // the side to move is the loser of a checkmate
            _ => Some(-1.0),
        }
    }
    fn evaluate(&self) -> f64 {
        let mut score = 0.0;
        for (sq, p) in self.board.iter().enumerate() {
            if *p == 0 {
                continue;
            }
            let (f, r) = ((sq % 8) as f64, (sq / 8) as f64);
            let rel_r = if *p > 0 { r } else { 7.0 - r };
            let centre = 3.5 - ((f - 3.5).abs() + (r - 3.5).abs()) / 2.0;
            let mut v = VALUE[p.unsigned_abs() as usize];
            match p.abs() {
                P => v += rel_r * 6.0 + centre * 3.0,
                N | B => v += centre * 8.0,
                _ => {}
            }
            score += v * p.signum() as f64;
        }
        score * self.sign() as f64
    }
    fn order(&self, m: &Move) -> f64 {
        let victim = self.board[m.to as usize].unsigned_abs() as usize;
        let attacker = self.board[m.from as usize].unsigned_abs() as usize;
        let mut o = 0.0;
        if victim != 0 {
            o += 10.0 * VALUE[victim] - VALUE[attacker] / 10.0;
        }
        if m.promo != 0 {
            o += VALUE[m.promo as usize];
        }
        o
    }
}

fn glyph(p: i8) -> &'static str {
    match p {
        1 => "♙",
        2 => "♘",
        3 => "♗",
        4 => "♖",
        5 => "♕",
        6 => "♔",
        -1 => "♟",
        -2 => "♞",
        -3 => "♝",
        -4 => "♜",
        -5 => "♛",
        -6 => "♚",
        _ => "·",
    }
}

impl GameState for Chess {
    const KIND: &'static str = "chess";
    const NAME: &'static str = "Chess";
    const HELP: &'static str = "Coordinates like `e2e4`; add the piece for promotion (`e7e8q`). Castle by moving the king two squares (`e1g1`). Player 1 is white.";

    fn player_range() -> (usize, usize) {
        (2, 2)
    }
    fn create(opts: &Value, _players: usize) -> Result<Chess, String> {
        match opts.get("fen").and_then(|f| f.as_str()) {
            Some(f) => Chess::from_fen(f),
            None => Ok(Chess::new()),
        }
    }
    fn encode(&self) -> String {
        self.fen()
    }
    fn decode(s: &str) -> Result<Chess, String> {
        Chess::from_fen(s)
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
        json_obj! {"fen" => self.fen(), "check" => self.in_check(), "legal_moves" => legal}
    }
    fn render(&self, viewer: Option<usize>) -> Element {
        let flip = viewer == Some(1);
        let ranks: Vec<usize> = if flip { (0..8).collect() } else { (0..8).rev().collect() };
        let files: Vec<usize> = if flip { (0..8).rev().collect() } else { (0..8).collect() };
        let rows: Vec<Vec<String>> = ranks
            .iter()
            .map(|r| {
                let mut row = vec![(r + 1).to_string()];
                row.extend(files.iter().map(|f| glyph(self.board[r * 8 + f]).to_string()));
                row
            })
            .collect();
        let mut head = vec![" ".to_string()];
        head.extend(files.iter().map(|f| ((b'a' + *f as u8) as char).to_string()));
        table(head, rows)
    }
    fn ai(&self, level: u32) -> Option<String> {
        let depth = level.clamp(1, 5);
        GameAi::new(depth).with_max_nodes(150_000).best(self).map(|c| c.mv.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perft_start_position() {
        let g = Chess::new();
        assert_eq!(g.perft(1), 20);
        assert_eq!(g.perft(2), 400);
        assert_eq!(g.perft(3), 8902);
    }

    #[test]
    fn perft_kiwipete_covers_castling_ep_promotion() {
        let g = Chess::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1").unwrap();
        assert_eq!(g.perft(1), 48);
        assert_eq!(g.perft(2), 2039);
        assert_eq!(g.perft(3), 97862);
        // position 3 (en passant pins) and position 4 (promotions)
        let g = Chess::from_fen("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1").unwrap();
        assert_eq!(g.perft(3), 2812);
        let g = Chess::from_fen("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1").unwrap();
        assert_eq!(g.perft(2), 264);
    }

    #[test]
    fn fen_round_trip_and_moves() {
        let mut g = Chess::new();
        assert_eq!(g.fen(), START_FEN);
        g.play(0, "e2e4").unwrap();
        assert!(g.play(0, "e7e5").is_err(), "not white's turn");
        g.play(1, "c7c5").unwrap();
        assert_eq!(g.fen(), "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq c6 0 2");
        assert!(g.play(0, "e4e6").is_err());
        assert_eq!(Chess::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn checkmate_stalemate_draws() {
        let mut g = Chess::new();
        for (i, m) in ["f2f3", "e7e5", "g2g4", "d8h4"].iter().enumerate() {
            g.play(i % 2, m).unwrap();
        }
        assert_eq!(g.status(), Status::Won(1), "fool's mate: black wins");
        // stalemate
        let s = Chess::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert_eq!(s.status(), Status::Draw);
        assert!(Chess::from_fen("8/8/8/4k3/8/8/4K3/8 w - - 0 1").unwrap().insufficient_material());
        assert_eq!(Chess::from_fen("8/8/8/4k3/8/8/4K3/7R w - - 100 80").unwrap().status(), Status::Draw);
    }

    #[test]
    fn castling_ep_promotion_play() {
        let mut g = Chess::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        g.play(0, "e1g1").unwrap();
        assert_eq!(g.board[5], R);
        assert_eq!(g.board[6], K);
        g.play(1, "e8c8").unwrap();
        assert_eq!(g.board[59], -R);
        // en passant
        let mut g = Chess::from_fen("4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 1").unwrap();
        g.play(0, "e5d6").unwrap();
        assert_eq!(g.board[35], 0, "captured pawn removed");
        // promotion needs a piece unless queen is implied
        let mut g = Chess::from_fen("8/P3k3/8/8/8/8/8/4K3 w - - 0 1").unwrap();
        g.play(0, "a7a8n").unwrap();
        assert_eq!(g.board[56], N);
        // cannot castle through check
        let g = Chess::from_fen("4k3/8/8/8/8/8/5r2/R3K2R w KQ - 0 1").unwrap();
        assert!(g.parse_move("e1g1").is_err());
        assert!(g.parse_move("e1c1").is_ok());
    }

    #[test]
    fn ai_finds_mate_in_one() {
        let g = Chess::from_fen("6k1/5ppp/8/8/8/8/8/R3K3 w - - 0 1").unwrap();
        assert_eq!(g.ai(2).unwrap(), "a1a8");
    }
}
