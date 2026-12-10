//! Hex conquest: a hexagonal board of tiles, 2-4 players, played like Risk. Whoever holds the most
//! tiles at the end wins.
//!
//! Each turn: **reinforce** (place the armies you receive: `max(3, tiles / 3)`), then **attack**
//! as often as you like, then `end`. An attack rolls Risk dice (attacker up to 3, defender up to 2,
//! highest against highest, ties go to the defender). A conquered tile is taken with all but one
//! army of the attacker. The game ends when one player holds every tile, or after `rounds` rounds
//! (default 20) when the most tiles win (a tie is a draw).
//!
//! Moves: `place q,r [n]`, `attack q,r q,r` (one dice round), `blitz q,r q,r` (until conquered or
//! the attacker is down to one army), `end`. Tiles are axial coordinates `q,r`.

use element::{Element, table};
use utils::{Value, json_obj};

use crate::{GameState, Rng, Status};

#[derive(Clone, Debug, PartialEq)]
pub struct Hex {
    pub radius: i32,
    /// Owner (player index) and armies of every tile, in [`Hex::tiles`] order.
    pub owner: Vec<u8>,
    pub armies: Vec<u32>,
    pub players: usize,
    pub turn: usize,
    /// 0 = reinforce, 1 = attack.
    pub phase: u8,
    pub pool: u32,
    pub round: u32,
    pub rounds: u32,
    pub rng: u64,
}

/// All tiles of a board with this radius as `(q, r)`.
pub fn tiles(radius: i32) -> Vec<(i32, i32)> {
    let mut v = vec![];
    for r in -radius..=radius {
        for q in -radius..=radius {
            if (q + r).abs() <= radius {
                v.push((q, r));
            }
        }
    }
    v
}

const NEIGHBOURS: [(i32, i32); 6] = [(1, 0), (1, -1), (0, -1), (-1, 0), (-1, 1), (0, 1)];

impl Hex {
    pub fn new(players: usize, radius: i32, rounds: u32, seed: u64) -> Hex {
        let mut rng = Rng::new(seed);
        let ts = tiles(radius);
        let n = ts.len();
        let mut order: Vec<usize> = (0..n).collect();
        rng.shuffle(&mut order);
        let mut owner = vec![0u8; n];
        for (k, i) in order.iter().enumerate() {
            owner[*i] = (k % players) as u8;
        }
        let mut armies = vec![1u32; n];
        // every player spreads one extra army per tile they own
        for p in 0..players {
            let mine: Vec<usize> = (0..n).filter(|i| owner[*i] as usize == p).collect();
            for _ in 0..mine.len() {
                armies[mine[rng.below(mine.len())]] += 1;
            }
        }
        let mut g = Hex { radius, owner, armies, players, turn: 0, phase: 0, pool: 0, round: 1, rounds, rng: rng.0 };
        g.pool = g.income(0);
        g
    }

    pub fn tiles(&self) -> Vec<(i32, i32)> {
        tiles(self.radius)
    }

    pub fn index(&self, q: i32, r: i32) -> Option<usize> {
        if (q + r).abs() > self.radius || q.abs() > self.radius || r.abs() > self.radius {
            return None;
        }
        self.tiles().iter().position(|t| *t == (q, r))
    }

    pub fn neighbours(&self, i: usize) -> Vec<usize> {
        let (q, r) = self.tiles()[i];
        NEIGHBOURS.iter().filter_map(|(dq, dr)| self.index(q + dq, r + dr)).collect()
    }

    pub fn owned(&self, p: usize) -> usize {
        self.owner.iter().filter(|o| **o as usize == p).count()
    }

    pub fn income(&self, p: usize) -> u32 {
        ((self.owned(p) / 3) as u32).max(3)
    }

    fn alive(&self, p: usize) -> bool {
        self.owned(p) > 0
    }

    fn roll(&mut self) -> u32 {
        let mut r = Rng(self.rng);
        let v = r.below(6) as u32 + 1;
        self.rng = r.0;
        v
    }

    fn parse_tile(&self, s: &str) -> Result<usize, String> {
        let (q, r) = s.split_once(',').ok_or("tiles are written `q,r`")?;
        let (q, r): (i32, i32) = (q.trim().parse().map_err(|_| "bad tile")?, r.trim().parse().map_err(|_| "bad tile")?);
        self.index(q, r).ok_or_else(|| format!("there is no tile {q},{r}"))
    }

    /// One dice round: returns whether the defender lost its last army.
    fn dice_round(&mut self, a: usize, d: usize) -> bool {
        let na = (self.armies[a] - 1).min(3);
        let nd = self.armies[d].min(2);
        let mut ra: Vec<u32> = (0..na).map(|_| self.roll()).collect();
        let mut rd: Vec<u32> = (0..nd).map(|_| self.roll()).collect();
        ra.sort_by(|x, y| y.cmp(x));
        rd.sort_by(|x, y| y.cmp(x));
        for (x, y) in ra.iter().zip(&rd) {
            if x > y {
                self.armies[d] -= 1;
            } else {
                self.armies[a] -= 1;
            }
        }
        self.armies[d] == 0
    }

    fn conquer(&mut self, a: usize, d: usize) {
        let moved = self.armies[a] - 1;
        self.owner[d] = self.owner[a];
        self.armies[d] = moved.max(1);
        self.armies[a] -= self.armies[d];
    }

    fn next_turn(&mut self) {
        let mut next = self.turn;
        let mut wrapped = false;
        loop {
            next = (next + 1) % self.players;
            if next <= self.turn {
                wrapped = true;
            }
            if self.alive(next) {
                break;
            }
        }
        if wrapped {
            self.round += 1;
        }
        self.turn = next;
        self.phase = 0;
        self.pool = self.income(next);
    }

    pub fn result(&self) -> Status {
        let alive: Vec<usize> = (0..self.players).filter(|p| self.alive(*p)).collect();
        if let [only] = alive.as_slice() {
            return Status::Won(*only);
        }
        if self.round > self.rounds {
            let best = (0..self.players).map(|p| self.owned(p)).max().unwrap_or(0);
            let leaders: Vec<usize> = (0..self.players).filter(|p| self.owned(*p) == best).collect();
            return if leaders.len() == 1 { Status::Won(leaders[0]) } else { Status::Draw };
        }
        Status::Active(self.turn)
    }

    fn tile_name(&self, i: usize) -> String {
        let (q, r) = self.tiles()[i];
        format!("{q},{r}")
    }
}

impl GameState for Hex {
    const KIND: &'static str = "hex";
    const NAME: &'static str = "Hex conquest";
    const HELP: &'static str = "`place q,r [n]` while reinforcing, `attack q,r q,r` (one dice round) or `blitz q,r q,r`, then `end`. Options: `radius` (1-6, default 3), `rounds` (default 20), `seed`.";

    fn player_range() -> (usize, usize) {
        (2, 4)
    }
    fn create(opts: &Value, players: usize) -> Result<Hex, String> {
        let radius = opts.get("radius").and_then(|r| r.as_i64()).unwrap_or(3);
        if !(1..=6).contains(&radius) {
            return Err("`radius` is 1-6".into());
        }
        let rounds = opts.get("rounds").and_then(|r| r.as_u64()).unwrap_or(20).clamp(1, 1000) as u32;
        let seed = opts.get("seed").and_then(|s| s.as_u64()).unwrap_or_else(utils::random_u64);
        if (tiles(radius as i32).len()) < players * 2 {
            return Err("the board is too small for that many players".into());
        }
        Ok(Hex::new(players, radius as i32, rounds, seed))
    }
    fn encode(&self) -> String {
        let owners: String = self.owner.iter().map(|o| char::from(b'0' + o)).collect();
        let armies: Vec<String> = self.armies.iter().map(|a| a.to_string()).collect();
        format!("{} {} {} {} {} {} {} {} {} {}", self.radius, self.players, self.turn, self.phase, self.pool, self.round, self.rounds, self.rng, owners, armies.join(","))
    }
    fn decode(s: &str) -> Result<Hex, String> {
        let p: Vec<&str> = s.split(' ').collect();
        if p.len() != 10 {
            return Err("bad hex state".into());
        }
        let n = |i: usize| p[i].parse::<u64>().map_err(|_| "bad hex state".to_string());
        let radius = p[0].parse::<i32>().map_err(|_| "bad hex state")?;
        let owner: Vec<u8> = p[8].bytes().map(|b| b - b'0').collect();
        let armies: Vec<u32> = p[9].split(',').map(|a| a.parse().map_err(|_| "bad armies")).collect::<Result<_, _>>()?;
        if owner.len() != tiles(radius).len() || armies.len() != owner.len() {
            return Err("bad hex state".into());
        }
        Ok(Hex { radius, players: n(1)? as usize, turn: n(2)? as usize, phase: n(3)? as u8, pool: n(4)? as u32, round: n(5)? as u32, rounds: n(6)? as u32, rng: n(7)?, owner, armies })
    }
    fn play(&mut self, player: usize, mv: &str) -> Result<(), String> {
        if !matches!(self.result(), Status::Active(_)) {
            return Err("the game is over".into());
        }
        if player != self.turn {
            return Err("it is not your turn".into());
        }
        let w: Vec<&str> = mv.split_whitespace().collect();
        match w.as_slice() {
            ["place", t, rest @ ..] => {
                if self.phase != 0 {
                    return Err("you can only place armies while reinforcing".into());
                }
                let i = self.parse_tile(t)?;
                let n: u32 = match rest {
                    [] => 1,
                    [n] => n.parse().map_err(|_| "the count must be a number")?,
                    _ => return Err("place q,r [n]".into()),
                };
                if self.owner[i] as usize != player {
                    return Err("that tile is not yours".into());
                }
                if n == 0 || n > self.pool {
                    return Err(format!("you have {} army(ies) to place", self.pool));
                }
                self.armies[i] += n;
                self.pool -= n;
            }
            [cmd @ ("attack" | "blitz"), a, d] => {
                if self.pool > 0 {
                    return Err(format!("place your {} remaining army(ies) first", self.pool));
                }
                self.phase = 1;
                let (a, d) = (self.parse_tile(a)?, self.parse_tile(d)?);
                if self.owner[a] as usize != player || self.owner[d] as usize == player {
                    return Err("attack from your tile to an enemy tile".into());
                }
                if !self.neighbours(a).contains(&d) {
                    return Err("the tiles are not adjacent".into());
                }
                if self.armies[a] < 2 {
                    return Err("an attacking tile needs at least 2 armies".into());
                }
                loop {
                    let won = self.dice_round(a, d);
                    if won {
                        self.conquer(a, d);
                        break;
                    }
                    if *cmd == "attack" || self.armies[a] < 2 {
                        break;
                    }
                }
            }
            ["end"] => {
                if self.pool > 0 {
                    return Err(format!("place your {} remaining army(ies) first", self.pool));
                }
                self.next_turn();
            }
            _ => return Err("moves: place q,r [n] | attack q,r q,r | blitz q,r q,r | end".into()),
        }
        Ok(())
    }
    fn status(&self) -> Status {
        self.result()
    }
    fn json(&self, _viewer: Option<usize>) -> Value {
        let tiles: Vec<Value> = self
            .tiles()
            .iter()
            .enumerate()
            .map(|(i, (q, r))| json_obj! {"q" => *q as f64, "r" => *r as f64, "owner" => self.owner[i] as usize, "armies" => self.armies[i] as usize})
            .collect();
        json_obj! {"tiles" => tiles, "turn" => self.turn, "phase" => if self.phase == 0 { "reinforce" } else { "attack" }, "to_place" => self.pool as usize, "round" => self.round as usize, "rounds" => self.rounds as usize,
            "owned" => (0..self.players).map(|p| self.owned(p)).collect::<Vec<_>>()}
    }
    fn render(&self, _viewer: Option<usize>) -> Element {
        let letters = ['A', 'B', 'C', 'D'];
        let rows: Vec<Vec<String>> = (-self.radius..=self.radius)
            .map(|r| {
                let mut row = vec![format!("r={r}")];
                for q in -self.radius..=self.radius {
                    row.push(match self.index(q, r) {
                        Some(i) => format!("{}{}", letters[self.owner[i] as usize], self.armies[i]),
                        None => String::new(),
                    });
                }
                row
            })
            .collect();
        let mut head = vec![String::new()];
        head.extend((-self.radius..=self.radius).map(|q| format!("q={q}")));
        table(head, rows)
    }
    /// One greedy step of the turn of whoever is to play (call again until the turn passes).
    fn ai(&self, _level: u32) -> Option<String> {
        if !matches!(self.result(), Status::Active(_)) {
            return None;
        }
        let me = self.turn;
        let n = self.owner.len();
        let border = |i: usize| self.neighbours(i).into_iter().filter(|j| self.owner[*j] as usize != me).count();
        if self.pool > 0 {
            let i = (0..n).filter(|i| self.owner[*i] as usize == me).max_by_key(|i| (border(*i), self.armies[*i]))?;
            return Some(format!("place {} {}", self.tile_name(i), self.pool));
        }
        let mut best: Option<(i64, usize, usize)> = None;
        for a in (0..n).filter(|i| self.owner[*i] as usize == me && self.armies[*i] >= 2) {
            for d in self.neighbours(a).into_iter().filter(|j| self.owner[*j] as usize != me) {
                let edge = self.armies[a] as i64 - self.armies[d] as i64;
                if edge >= 1 && best.is_none_or(|(b, _, _)| edge > b) {
                    best = Some((edge, a, d));
                }
            }
        }
        Some(match best {
            Some((_, a, d)) => format!("blitz {} {}", self.tile_name(a), self.tile_name(d)),
            None => "end".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_geometry() {
        assert_eq!(tiles(1).len(), 7);
        assert_eq!(tiles(3).len(), 37);
        let g = Hex::new(2, 2, 10, 1);
        let centre = g.index(0, 0).unwrap();
        assert_eq!(g.neighbours(centre).len(), 6);
        let corner = g.index(2, 0).unwrap();
        assert_eq!(g.neighbours(corner).len(), 3);
        assert!(g.index(2, 2).is_none());
    }

    #[test]
    fn setup_is_fair_and_deterministic() {
        let g = Hex::new(3, 3, 20, 9);
        assert_eq!(g, Hex::new(3, 3, 20, 9));
        let counts: Vec<usize> = (0..3).map(|p| g.owned(p)).collect();
        assert!(counts.iter().max().unwrap() - counts.iter().min().unwrap() <= 1, "{counts:?}");
        assert_eq!(g.pool, g.income(0));
        assert_eq!(Hex::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn turn_rules() {
        let mut g = Hex::new(2, 2, 10, 4);
        let mine = (0..g.owner.len()).find(|i| g.owner[*i] == 0).unwrap();
        let theirs = (0..g.owner.len()).find(|i| g.owner[*i] == 1).unwrap();
        let name = g.tile_name(mine);
        assert!(g.play(1, "end").is_err(), "not player 2's turn");
        assert!(g.play(0, "end").is_err(), "armies must be placed first");
        assert!(g.play(0, &format!("place {} 99", name)).is_err());
        let their = g.tile_name(theirs);
        assert!(g.play(0, &format!("place {their}")).is_err(), "not your tile");
        let pool = g.pool;
        g.play(0, &format!("place {name} {pool}")).unwrap();
        assert!(g.play(0, &format!("place {name}")).is_err(), "pool is empty");
        g.play(0, "end").unwrap();
        assert_eq!(g.turn, 1);
        assert_eq!(g.pool, g.income(1));
    }

    #[test]
    fn attacks_conserve_armies_and_conquer() {
        let mut g = Hex::new(2, 1, 10, 3);
        // hand-made position: player 0 owns the centre with a big army
        g.owner = vec![1, 1, 1, 0, 1, 1, 1];
        g.armies = vec![1; 7];
        let centre = g.index(0, 0).unwrap();
        assert_eq!(centre, 3);
        g.armies[centre] = 40;
        g.pool = 0;
        let target = g.neighbours(centre)[0];
        let total_before: u32 = g.armies.iter().sum();
        let name = (g.tile_name(centre), g.tile_name(target));
        g.play(0, &format!("blitz {} {}", name.0, name.1)).unwrap();
        assert_eq!(g.owner[target], 0, "40 armies against 1 conquer");
        assert!(g.armies[centre] >= 1 && g.armies[target] >= 1);
        let total_after: u32 = g.armies.iter().sum();
        assert!(total_after <= total_before, "armies are only lost in battle");
        assert!(g.play(0, &format!("attack {} {}", name.0, g.tile_name(centre))).is_err(), "own tile");
    }

    #[test]
    fn game_ends_by_elimination_or_rounds() {
        let mut g = Hex::new(2, 1, 10, 3);
        g.owner = vec![0; 7];
        assert_eq!(g.status(), Status::Won(0));
        let mut g = Hex::new(2, 1, 1, 3);
        g.owner = vec![0, 0, 0, 0, 1, 1, 1];
        g.round = 2;
        assert_eq!(g.status(), Status::Won(0), "most tiles win after the last round");
        g.owner = vec![0, 0, 0, 1, 1, 1, 1];
        assert_eq!(g.status(), Status::Won(1));
    }

    #[test]
    fn ai_plays_whole_games() {
        let mut g = Hex::new(2, 2, 6, 21);
        for _ in 0..3000 {
            let Status::Active(p) = g.status() else { break };
            let m = g.ai(1).unwrap();
            g.play(p, &m).unwrap_or_else(|e| panic!("ai move `{m}`: {e}"));
        }
        assert!(!matches!(g.status(), Status::Active(_)), "the game finishes within its rounds");
    }
}
