//! Wordle with two rulesets (`ruleset` option):
//!
//! * `original`: every guessed letter is green (right place), yellow (in the word elsewhere) or grey
//!   (not in the word, or already used up by duplicates).
//! * `harder`: only the *counts* of greens, yellows and greys are told, not which letter is which.
//!
//! Moves are guesses: any five letters (there is no dictionary check). Six guesses.

use element::{Element, table};
use utils::{Value, json_obj};

use crate::{GameState, Rng, Status};

pub const MAX_GUESSES: usize = 6;

/// Answer words (a small built-in list).
pub const WORDS: &[&str] = &[
    "about", "above", "actor", "adult", "after", "again", "agree", "ahead", "alarm", "album", "alert", "alive", "allow", "alone", "along",
    "angle", "angry", "apple", "apply", "arena", "argue", "arise", "array", "aside", "audio", "avoid", "award", "aware", "badge", "baker",
    "basic", "beach", "began", "begin", "being", "below", "bench", "birth", "black", "blame", "blank", "blind", "block", "blood", "board",
    "boost", "brain", "brand", "bread", "break", "brick", "brief", "bring", "broad", "brown", "build", "built", "cabin", "candy", "carry",
    "catch", "cause", "chain", "chair", "chart", "chase", "cheap", "check", "chess", "chest", "chief", "child", "civil", "claim", "class",
    "clean", "clear", "click", "climb", "clock", "close", "cloud", "coach", "coast", "could", "count", "court", "cover", "craft", "crash",
    "cream", "crowd", "daily", "dance", "death", "delay", "depth", "dozen", "draft", "drama", "dream", "dress", "drink", "drive", "early",
    "earth", "eight", "elite", "empty", "enemy", "enjoy", "enter", "entry", "equal", "error", "event", "every", "exact", "exist", "extra",
    "faith", "false", "fault", "field", "fifth", "fifty", "fight", "final", "first", "flame", "flash", "floor", "focus", "force", "frame",
    "fresh", "front", "fruit", "funny", "giant", "given", "glass", "globe", "grace", "grade", "grand", "grant", "grass", "great", "green",
    "group", "guard", "guess", "guest", "guide", "happy", "heart", "heavy", "horse", "hotel", "house", "human", "ideal", "image", "index",
    "inner", "input", "issue", "joint", "judge", "knife", "known", "label", "large", "laser", "later", "laugh", "layer", "learn", "least",
    "leave", "legal", "level", "light", "limit", "local", "logic", "loose", "lower", "lucky", "lunch", "magic", "major", "maker", "march",
    "match", "maybe", "mayor", "meant", "media", "metal", "might", "minor", "model", "money", "month", "moral", "motor", "mount", "mouse",
    "mouth", "movie", "music", "needs", "never", "newly", "night", "noise", "north", "novel", "nurse", "ocean", "offer", "often", "order",
    "other", "ought", "paint", "panel", "paper", "party", "peace", "phase", "phone", "photo", "piece", "pilot", "pitch", "place", "plain",
    "plane", "plant", "plate", "point", "pound", "power", "press", "price", "pride", "prime", "print", "prior", "prize", "proof", "proud",
    "prove", "queen", "quick", "quiet", "quite", "radio", "raise", "range", "rapid", "ratio", "reach", "ready", "refer", "right", "river",
    "rough", "round", "route", "royal", "rural", "scale", "scene", "scope", "score", "sense", "serve", "seven", "shall", "shape", "share",
    "sharp", "sheet", "shelf", "shell", "shift", "shirt", "shock", "shoot", "short", "shown", "sight", "since", "skill", "sleep", "slide",
    "small", "smart", "smile", "smoke", "solid", "solve", "sorry", "sound", "south", "space", "spare", "speak", "speed", "spend", "split",
    "sport", "staff", "stage", "stand", "start", "state", "steam", "steel", "stick", "still", "stock", "stone", "store", "storm", "story",
    "strip", "study", "stuff", "style", "sugar", "suite", "super", "sweet", "table", "taken", "taste", "teach", "thank", "their", "theme",
    "there", "these", "thick", "thing", "think", "third", "those", "three", "throw", "tight", "title", "today", "topic", "total", "touch",
    "tough", "tower", "track", "trade", "train", "treat", "trend", "trial", "tribe", "trick", "tried", "truck", "truly", "trust", "truth",
    "twice", "under", "union", "unity", "until", "upper", "upset", "urban", "usage", "usual", "valid", "value", "video", "virus", "visit",
    "vital", "voice", "waste", "watch", "water", "wheel", "where", "which", "while", "white", "whole", "whose", "woman", "world", "worry",
    "worse", "worst", "worth", "would", "wound", "write", "wrong", "young", "youth",
];

/// Feedback for one letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Grey,
    Yellow,
    Green,
}

/// Per-letter feedback of the original ruleset. Duplicate letters are handled the usual way: greens
/// first, then yellows only while the answer still has unmatched copies of that letter.
pub fn score(answer: &str, guess: &str) -> Vec<Mark> {
    let a: Vec<char> = answer.chars().collect();
    let g: Vec<char> = guess.chars().collect();
    let mut marks = vec![Mark::Grey; g.len()];
    let mut left: Vec<char> = vec![];
    for i in 0..g.len() {
        if a.get(i) == Some(&g[i]) {
            marks[i] = Mark::Green;
        } else if let Some(c) = a.get(i) {
            left.push(*c);
        }
    }
    for i in 0..g.len() {
        if marks[i] != Mark::Green {
            if let Some(p) = left.iter().position(|c| *c == g[i]) {
                left.remove(p);
                marks[i] = Mark::Yellow;
            }
        }
    }
    marks
}

/// `(green, yellow, grey)` counts, what the harder ruleset reveals.
pub fn counts(answer: &str, guess: &str) -> (usize, usize, usize) {
    let m = score(answer, guess);
    let n = |x| m.iter().filter(|y| **y == x).count();
    (n(Mark::Green), n(Mark::Yellow), n(Mark::Grey))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wordle {
    pub answer: String,
    pub harder: bool,
    pub guesses: Vec<String>,
}

impl Wordle {
    pub fn solved(&self) -> bool {
        self.guesses.last() == Some(&self.answer)
    }
    pub fn finished(&self) -> bool {
        self.solved() || self.guesses.len() >= MAX_GUESSES
    }
    fn mark_text(&self, guess: &str) -> String {
        if self.harder {
            let (g, y, x) = counts(&self.answer, guess);
            format!("{g} green, {y} yellow, {x} grey")
        } else {
            score(&self.answer, guess)
                .iter()
                .map(|m| match m {
                    Mark::Green => 'G',
                    Mark::Yellow => 'Y',
                    Mark::Grey => '-',
                })
                .collect()
        }
    }
}

impl GameState for Wordle {
    const KIND: &'static str = "wordle";
    const NAME: &'static str = "Wordle";
    const HELP: &'static str = "Type a five letter word. Original: G = right place, Y = elsewhere, - = not in the word. Harder: you only get how many of each. Options: `ruleset` (original|harder), `seed`, `answer`.";

    fn player_range() -> (usize, usize) {
        (1, 1)
    }
    fn create(opts: &Value, _players: usize) -> Result<Wordle, String> {
        let harder = match opts.get("ruleset").and_then(|r| r.as_str()).unwrap_or("original") {
            "original" => false,
            "harder" => true,
            o => return Err(format!("unknown ruleset `{o}` (original or harder)")),
        };
        let answer = match opts.get("answer").and_then(|a| a.as_str()) {
            Some(a) if a.len() == 5 && a.chars().all(|c| c.is_ascii_alphabetic()) => a.to_lowercase(),
            Some(_) => return Err("`answer` must be five letters".into()),
            None => {
                let seed = opts.get("seed").and_then(|s| s.as_u64()).unwrap_or_else(utils::random_u64);
                WORDS[Rng::new(seed).below(WORDS.len())].to_string()
            }
        };
        Ok(Wordle { answer, harder, guesses: vec![] })
    }
    fn encode(&self) -> String {
        format!("{} {} {}", self.answer, if self.harder { "harder" } else { "original" }, self.guesses.join(","))
    }
    fn decode(s: &str) -> Result<Wordle, String> {
        let mut it = s.split(' ');
        let answer = it.next().ok_or("bad wordle state")?.to_string();
        let harder = it.next() == Some("harder");
        let guesses = it.next().unwrap_or("").split(',').filter(|g| !g.is_empty()).map(String::from).collect();
        Ok(Wordle { answer, harder, guesses })
    }
    fn play(&mut self, _player: usize, mv: &str) -> Result<(), String> {
        if self.finished() {
            return Err("the game is over".into());
        }
        let g = mv.trim().to_lowercase();
        if g.chars().count() != 5 || !g.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err("a guess is five letters".into());
        }
        self.guesses.push(g);
        Ok(())
    }
    fn status(&self) -> Status {
        if self.solved() {
            Status::Won(0)
        } else if self.finished() {
            Status::Failed
        } else {
            Status::Active(0)
        }
    }
    fn json(&self, _viewer: Option<usize>) -> Value {
        let rows: Vec<Value> = self
            .guesses
            .iter()
            .map(|g| {
                let mut o = json_obj! {"guess" => g.as_str()};
                if self.harder {
                    let (gr, ye, gy) = counts(&self.answer, g);
                    o.set("green", gr);
                    o.set("yellow", ye);
                    o.set("grey", gy);
                } else {
                    o.set("marks", self.mark_text(g));
                }
                o
            })
            .collect();
        let mut o = json_obj! {"ruleset" => if self.harder { "harder" } else { "original" }, "guesses" => rows, "remaining" => MAX_GUESSES - self.guesses.len().min(MAX_GUESSES)};
        if self.finished() {
            o.set("answer", self.answer.as_str());
        }
        o
    }
    fn render(&self, _viewer: Option<usize>) -> Element {
        let rows: Vec<Vec<String>> = self.guesses.iter().map(|g| vec![g.to_uppercase(), self.mark_text(g)]).collect();
        table(["Guess", if self.harder { "Counts" } else { "Marks" }], rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mark::*;

    #[test]
    fn duplicate_letters() {
        assert_eq!(score("crane", "crane"), vec![Green; 5]);
        // answer has one `e`: only the green one counts; the `r` is elsewhere
        assert_eq!(score("crane", "eerie"), vec![Grey, Grey, Yellow, Grey, Green]);
        // answer `abbey`, guess `babes`: b yellow, a yellow, b green, e green, s grey
        assert_eq!(score("abbey", "babes"), vec![Yellow, Yellow, Green, Green, Grey]);
        // two `l` in guess, one in answer, in the right place
        assert_eq!(score("lemon", "llama"), vec![Green, Grey, Grey, Yellow, Grey]);
        assert_eq!(counts("abbey", "babes"), (2, 2, 1));
    }

    #[test]
    fn rulesets_and_hidden_answer() {
        let mut g = Wordle::create(&json_obj! {"answer" => "crane", "ruleset" => "harder"}, 1).unwrap();
        g.play(0, "slate").unwrap();
        let j = g.json(None);
        assert!(j.get("answer").is_none(), "answer is hidden while playing");
        let row = &j.get("guesses").unwrap().as_array().unwrap()[0];
        assert_eq!(row.get("green").unwrap().as_i64(), Some(2)); // a and e
        assert!(row.get("marks").is_none(), "harder gives only counts");
        assert!(g.play(0, "toolong").is_err());
        assert!(g.play(0, "ab1de").is_err());
        g.play(0, "CRANE").unwrap();
        assert_eq!(g.status(), Status::Won(0));
        assert!(g.json(None).get("answer").is_some());
        assert!(g.play(0, "slate").is_err());
        let o = Wordle::create(&json_obj! {"answer" => "crane"}, 1).unwrap();
        assert!(o.encode().contains("original"));
        assert_eq!(Wordle::decode(&g.encode()).unwrap(), g);
    }

    #[test]
    fn six_guesses_then_failed() {
        let mut g = Wordle::create(&json_obj! {"answer" => "crane"}, 1).unwrap();
        for _ in 0..6 {
            g.play(0, "slate").unwrap();
        }
        assert_eq!(g.status(), Status::Failed);
        assert!(WORDS.iter().all(|w| w.len() == 5 && w.chars().all(|c| c.is_ascii_lowercase())));
        assert!(Wordle::create(&json_obj! {"ruleset" => "x"}, 1).is_err());
    }
}
