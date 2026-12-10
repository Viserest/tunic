//! Sudoku: solver (backtracking, fewest-candidates first), generator with a unique solution, and
//! validator. A game is a puzzle plus the player's progress.
//!
//! Moves: `r c d` (row, column, digit, all 1-9; digit 0 clears), e.g. `5 3 7`.

use element::{Element, table};
use utils::{Value, json_obj};

use crate::{GameState, Rng, Status};

pub type Grid = [u8; 81];

fn candidates(g: &Grid, i: usize) -> u16 {
    let (r, c) = (i / 9, i % 9);
    let mut used = 0u16;
    for k in 0..9 {
        used |= 1 << g[r * 9 + k];
        used |= 1 << g[k * 9 + c];
    }
    let (br, bc) = (r / 3 * 3, c / 3 * 3);
    for dr in 0..3 {
        for dc in 0..3 {
            used |= 1 << g[(br + dr) * 9 + bc + dc];
        }
    }
    !used & 0b11_1111_1110
}

/// Search for solutions, calling `found` for each until it returns false. `order` shuffles digit
/// order (for generation).
fn search(g: &mut Grid, rng: &mut Option<Rng>, found: &mut dyn FnMut(&Grid) -> bool) -> bool {
    // pick the empty cell with the fewest candidates
    let mut best: Option<(usize, u16, u32)> = None;
    for i in 0..81 {
        if g[i] == 0 {
            let c = candidates(g, i);
            let n = c.count_ones();
            if n == 0 {
                return true; // dead end, keep searching elsewhere
            }
            if best.is_none_or(|(_, _, bn)| n < bn) {
                best = Some((i, c, n));
                if n == 1 {
                    break;
                }
            }
        }
    }
    let Some((i, cands, _)) = best else {
        return found(g);
    };
    let mut digits: Vec<u8> = (1..=9).filter(|d| cands & (1 << d) != 0).collect();
    if let Some(r) = rng {
        r.shuffle(&mut digits);
    }
    for d in digits {
        g[i] = d;
        let keep_going = search(g, rng, found);
        g[i] = 0;
        if !keep_going {
            return false;
        }
    }
    true
}

/// One solution, if any.
pub fn solve(puzzle: &Grid) -> Option<Grid> {
    if !conflicts(puzzle).is_empty() {
        return None;
    }
    let mut g = *puzzle;
    let mut out = None;
    search(&mut g, &mut None, &mut |s| {
        out = Some(*s);
        false
    });
    out
}

/// How many solutions the puzzle has, counting up to `limit`.
pub fn count_solutions(puzzle: &Grid, limit: usize) -> usize {
    if !conflicts(puzzle).is_empty() {
        return 0;
    }
    let mut g = *puzzle;
    let mut n = 0;
    search(&mut g, &mut None, &mut |_| {
        n += 1;
        n < limit
    });
    n
}

/// Cells (indices) that repeat a digit within their row, column or box.
pub fn conflicts(g: &Grid) -> Vec<usize> {
    let mut bad = vec![];
    for i in 0..81 {
        let d = g[i];
        if d == 0 {
            continue;
        }
        let (r, c) = (i / 9, i % 9);
        let clash = (0..81).any(|j| {
            j != i && g[j] == d && (j / 9 == r || j % 9 == c || (j / 9 / 3 == r / 3 && j % 9 / 3 == c / 3))
        });
        if clash {
            bad.push(i);
        }
    }
    bad
}

pub fn is_solved(g: &Grid) -> bool {
    g.iter().all(|d| *d != 0) && conflicts(g).is_empty()
}

/// A puzzle with exactly one solution and about `clues` given digits (never fewer than 17).
pub fn generate(seed: u64, clues: usize) -> (Grid, Grid) {
    let mut rng = Some(Rng::new(seed));
    let mut g = [0u8; 81];
    let mut solution = None;
    search(&mut g, &mut rng, &mut |s| {
        solution = Some(*s);
        false
    });
    let solution = solution.expect("an empty grid is always solvable");
    let mut puzzle = solution;
    let mut order: Vec<usize> = (0..81).collect();
    let mut r = Rng::new(seed ^ 0xdead_beef);
    r.shuffle(&mut order);
    let mut left = 81;
    for i in order {
        if left <= clues.max(17) {
            break;
        }
        let keep = puzzle[i];
        puzzle[i] = 0;
        if count_solutions(&puzzle, 2) != 1 {
            puzzle[i] = keep;
        } else {
            left -= 1;
        }
    }
    (puzzle, solution)
}

fn to_text(g: &Grid) -> String {
    g.iter().map(|d| char::from(b'0' + d)).collect()
}

fn from_text(s: &str) -> Result<Grid, String> {
    let cs: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if cs.len() != 81 {
        return Err("a sudoku has 81 cells".into());
    }
    let mut g = [0u8; 81];
    for (i, c) in cs.iter().enumerate() {
        g[i] = match c {
            '.' | '0' => 0,
            '1'..='9' => *c as u8 - b'0',
            _ => return Err(format!("bad cell `{c}`")),
        };
    }
    Ok(g)
}

pub fn parse_grid(s: &str) -> Result<Grid, String> {
    from_text(s)
}
pub fn grid_text(g: &Grid) -> String {
    to_text(g)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sudoku {
    pub puzzle: Grid,
    pub current: Grid,
}

impl GameState for Sudoku {
    const KIND: &'static str = "sudoku";
    const NAME: &'static str = "Sudoku";
    const HELP: &'static str = "`row column digit` with 1-9, e.g. `5 3 7`; digit 0 clears a cell you filled. Options: `clues` (default 36), `seed`, or `puzzle` (81 characters, `.` or `0` for empty).";

    fn player_range() -> (usize, usize) {
        (1, 1)
    }
    fn create(opts: &Value, _players: usize) -> Result<Sudoku, String> {
        let puzzle = match opts.get("puzzle").and_then(|p| p.as_str()) {
            Some(p) => {
                let g = from_text(p)?;
                if count_solutions(&g, 2) == 0 {
                    return Err("that puzzle has no solution".into());
                }
                g
            }
            None => {
                let clues = opts.get("clues").and_then(|c| c.as_u64()).unwrap_or(36).clamp(17, 80) as usize;
                let seed = opts.get("seed").and_then(|s| s.as_u64()).unwrap_or_else(utils::random_u64);
                generate(seed, clues).0
            }
        };
        Ok(Sudoku { puzzle, current: puzzle })
    }
    fn encode(&self) -> String {
        format!("{} {}", to_text(&self.puzzle), to_text(&self.current))
    }
    fn decode(s: &str) -> Result<Sudoku, String> {
        let (a, b) = s.split_once(' ').ok_or("bad sudoku state")?;
        Ok(Sudoku { puzzle: from_text(a)?, current: from_text(b)? })
    }
    fn play(&mut self, _player: usize, mv: &str) -> Result<(), String> {
        let n: Vec<usize> = mv.split_whitespace().map(|x| x.parse::<usize>().map_err(|_| format!("`{x}` is not a number"))).collect::<Result<_, _>>()?;
        let [r, c, d] = n[..] else { return Err("write `row column digit`".into()) };
        if !(1..=9).contains(&r) || !(1..=9).contains(&c) || d > 9 {
            return Err("row and column are 1-9, digit 0-9".into());
        }
        let i = (r - 1) * 9 + c - 1;
        if self.puzzle[i] != 0 {
            return Err("that cell is given".into());
        }
        self.current[i] = d as u8;
        Ok(())
    }
    fn status(&self) -> Status {
        if is_solved(&self.current) { Status::Won(0) } else { Status::Active(0) }
    }
    fn json(&self, _viewer: Option<usize>) -> Value {
        let bad: Vec<Value> = conflicts(&self.current).into_iter().map(|i| Value::from(i as f64)).collect();
        json_obj! {"puzzle" => to_text(&self.puzzle), "current" => to_text(&self.current), "conflicts" => bad, "solved" => is_solved(&self.current)}
    }
    fn render(&self, _viewer: Option<usize>) -> Element {
        let bad = conflicts(&self.current);
        let rows: Vec<Vec<String>> = (0..9)
            .map(|r| {
                let mut row = vec![(r + 1).to_string()];
                row.extend((0..9).map(|c| {
                    let i = r * 9 + c;
                    let d = self.current[i];
                    let mut s = if d == 0 { "·".to_string() } else { d.to_string() };
                    if self.puzzle[i] != 0 {
                        s = format!("[{s}]");
                    } else if bad.contains(&i) {
                        s = format!("{s}!");
                    }
                    s
                }));
                row
            })
            .collect();
        table(["", "1", "2", "3", "4", "5", "6", "7", "8", "9"], rows)
    }
    /// A hint: one empty cell with its correct digit.
    fn ai(&self, _level: u32) -> Option<String> {
        let sol = solve(&self.puzzle)?;
        let i = (0..81).find(|i| self.current[*i] != sol[*i])?;
        Some(format!("{} {} {}", i / 9 + 1, i % 9 + 1, sol[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUZZLE: &str = "530070000600195000098000060800060003400803001700020006060000280000419005000080079";
    const SOLUTION: &str = "534678912672195348198342567859761423426853791713924856961537284287419635345286179";

    #[test]
    fn solves_and_validates() {
        let p = from_text(PUZZLE).unwrap();
        assert_eq!(to_text(&solve(&p).unwrap()), SOLUTION);
        assert_eq!(count_solutions(&p, 5), 1);
        assert!(is_solved(&from_text(SOLUTION).unwrap()));
        let mut bad = p;
        bad[2] = 5; // second 5 in row 1
        assert!(conflicts(&bad).contains(&0) && conflicts(&bad).contains(&2));
        assert!(solve(&bad).is_none());
        // an empty grid has many solutions
        assert_eq!(count_solutions(&[0; 81], 3), 3);
    }

    #[test]
    fn generator_makes_unique_puzzles() {
        let (p, s) = generate(7, 30);
        assert_eq!(count_solutions(&p, 2), 1);
        assert!(is_solved(&s));
        assert!(p.iter().filter(|d| **d != 0).count() <= 40);
        for i in 0..81 {
            assert!(p[i] == 0 || p[i] == s[i]);
        }
        assert_eq!(generate(7, 30).0, p, "seeded");
        assert_ne!(generate(8, 30).0, p);
    }

    #[test]
    fn playing() {
        let mut g = Sudoku::create(&json_obj! {"puzzle" => PUZZLE}, 1).unwrap();
        assert!(g.play(0, "1 1 9").is_err(), "given cell");
        assert!(g.play(0, "1 3 x").is_err());
        assert!(g.play(0, "10 1 1").is_err());
        g.play(0, "1 3 5").unwrap(); // conflict with the given 5
        assert!(g.json(None).get("conflicts").unwrap().as_array().unwrap().len() >= 2);
        g.play(0, "1 3 0").unwrap();
        while let Some(h) = g.ai(1) {
            g.play(0, &h).unwrap();
        }
        assert_eq!(g.status(), Status::Won(0));
        assert_eq!(Sudoku::decode(&g.encode()).unwrap(), g);
    }
}
