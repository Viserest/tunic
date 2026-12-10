//! The "for you" page maths. Pure functions over sparse topic matrices (`topic -> weight`).
//!
//! * A post gets a topic matrix from its hashtags and text ([`topics_of`]).
//! * A user has an average view time. Watching longer than average pushes the post's matrix into the
//!   user's matrix, watching shorter pushes it away: `user = user + post * scalar` ([`learn`]).
//!   The scalar is `duration / average - 1` clamped to `[-1, 1]`; outliers (more than [`OUTLIER_HIGH`] or
//!   less than [`OUTLIER_LOW`] times the average) are skipped ([`scalar`]).
//! * The user may provide a matrix of their own. `sway` says how far the provided matrix overrides the
//!   learned one: `used = (1 - sway) * learned + sway * provided`, so 100% = provided only and 0% =
//!   provided ignored ([`used_matrix`]).
//! * Posts are ranked by the dot product of the used matrix and the post matrix ([`score`]).

use std::collections::BTreeMap;

pub type Matrix = BTreeMap<String, f64>;

/// Longer than this many times the average view time is an outlier (left the tab open).
pub const OUTLIER_HIGH: f64 = 8.0;
/// Shorter than this fraction of the average is an outlier (scrolled past by accident).
pub const OUTLIER_LOW: f64 = 0.02;
/// Hashtags weigh this much more than a plain word.
const TAG_WEIGHT: f64 = 5.0;

const STOP: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "have", "from", "your", "you", "are", "was", "but", "not", "they", "his", "her", "she", "will", "all",
    "can", "had", "has", "just", "about", "what", "when", "which", "their", "there", "been", "would", "could", "into", "than", "then", "them", "these",
];

/// Topic matrix of a post: hashtags (`#rust`) weigh [`TAG_WEIGHT`], words of 4+ letters weigh 1 per use.
/// The result has a length (L2 norm) of 1, so long posts do not outweigh short ones.
pub fn topics_of(text: &str, tags: &[String]) -> Matrix {
    let mut m = Matrix::new();
    let mut add = |k: String, w: f64| {
        if !k.is_empty() {
            *m.entry(k).or_insert(0.0) += w;
        }
    };
    for t in tags {
        add(clean(t), TAG_WEIGHT);
    }
    for tok in text.split(|c: char| !(c.is_alphanumeric() || c == '#' || c == '_')) {
        if let Some(tag) = tok.strip_prefix('#') {
            add(clean(tag), TAG_WEIGHT);
        } else {
            let w = clean(tok);
            if w.chars().count() >= 4 && !STOP.contains(&w.as_str()) {
                add(w, 1.0);
            }
        }
    }
    normalize(&mut m);
    m
}

fn clean(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

pub fn norm(m: &Matrix) -> f64 {
    m.values().map(|v| v * v).sum::<f64>().sqrt()
}

pub fn normalize(m: &mut Matrix) {
    let n = norm(m);
    if n > 0.0 {
        for v in m.values_mut() {
            *v /= n;
        }
    }
}

/// Matrix times a number.
pub fn scale(m: &Matrix, k: f64) -> Matrix {
    m.iter().map(|(t, v)| (t.clone(), v * k)).collect()
}

/// `a + b`; entries that cancel out are dropped.
pub fn add(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = a.clone();
    for (t, v) in b {
        *out.entry(t.clone()).or_insert(0.0) += v;
    }
    out.retain(|_, v| v.abs() > 1e-12);
    out
}

pub fn dot(a: &Matrix, b: &Matrix) -> f64 {
    let (small, big) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    small.iter().map(|(t, v)| v * big.get(t).copied().unwrap_or(0.0)).sum()
}

/// How a view of `duration` seconds changes the user's matrix, given their `average` view time.
/// `None` for outliers and when there is no average yet.
pub fn scalar(duration: f64, average: f64) -> Option<f64> {
    if !(duration.is_finite() && average.is_finite()) || duration < 0.0 || average <= 0.0 {
        return None;
    }
    let ratio = duration / average;
    if ratio > OUTLIER_HIGH || ratio < OUTLIER_LOW {
        return None;
    }
    Some((ratio - 1.0).clamp(-1.0, 1.0))
}

/// `user + post * scalar` (the user matrix is returned unchanged for an outlier view).
pub fn learn(user: &Matrix, post: &Matrix, duration: f64, average: f64) -> Matrix {
    match scalar(duration, average) {
        Some(s) => add(user, &scale(post, s)),
        None => user.clone(),
    }
}

/// New running average of view time after one more view; outliers do not count. `views` is the number
/// of views averaged so far.
pub fn next_average(average: f64, views: u64, duration: f64) -> (f64, u64) {
    if !duration.is_finite() || duration < 0.0 {
        return (average, views);
    }
    if views == 0 || average <= 0.0 {
        return (duration, 1);
    }
    let ratio = duration / average;
    if ratio > OUTLIER_HIGH || ratio < OUTLIER_LOW {
        return (average, views);
    }
    ((average * views as f64 + duration) / (views + 1) as f64, views + 1)
}

/// The matrix used for ranking: `sway` (0..=1) of the way from the learned matrix to the provided one.
pub fn used_matrix(learned: &Matrix, provided: &Matrix, sway: f64) -> Matrix {
    let s = sway.clamp(0.0, 1.0);
    if s == 0.0 {
        return learned.clone();
    }
    if s == 1.0 {
        return provided.clone();
    }
    add(&scale(learned, 1.0 - s), &scale(provided, s))
}

/// Relevance of a post to a user.
pub fn score(used: &Matrix, post: &Matrix) -> f64 {
    dot(used, post)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: &[(&str, f64)]) -> Matrix {
        v.iter().map(|(k, x)| (k.to_string(), *x)).collect()
    }

    #[test]
    fn topics_weigh_hashtags_and_are_unit_length() {
        let t = topics_of("Learning #Rust today, rust rust and the borrow checker", &["systems".into()]);
        assert!((norm(&t) - 1.0).abs() < 1e-9);
        assert!(t["rust"] > t["borrow"], "hashtag + words beat one word");
        assert!(t["systems"] > t["borrow"]);
        assert!(!t.contains_key("the") && !t.contains_key("and"));
        assert!(topics_of("a b c", &[]).is_empty());
    }

    #[test]
    fn scalar_direction_and_outliers() {
        assert_eq!(scalar(20.0, 10.0), Some(1.0));
        assert_eq!(scalar(15.0, 10.0), Some(0.5));
        assert_eq!(scalar(10.0, 10.0), Some(0.0));
        assert_eq!(scalar(5.0, 10.0), Some(-0.5));
        assert_eq!(scalar(0.5, 10.0), Some(-0.95));
        assert_eq!(scalar(0.21, 10.0).map(|x| (x * 1000.0).round()), Some(-979.0));
        assert_eq!(scalar(1000.0, 10.0), None, "left open");
        assert_eq!(scalar(0.01, 10.0), None, "scrolled past");
        assert_eq!(scalar(5.0, 0.0), None, "no average yet");
        assert_eq!(scalar(f64::NAN, 10.0), None);
    }

    #[test]
    fn learning_adds_and_subtracts() {
        let user = m(&[("rust", 1.0)]);
        let post = m(&[("rust", 0.5), ("cats", 0.5)]);
        let up = learn(&user, &post, 20.0, 10.0);
        assert_eq!(up["rust"], 1.5);
        assert_eq!(up["cats"], 0.5);
        let down = learn(&user, &post, 5.0, 10.0);
        assert_eq!(down["rust"], 0.75);
        assert_eq!(down["cats"], -0.25);
        assert_eq!(learn(&user, &post, 9999.0, 10.0), user, "outlier skipped");
        // cancelling entries disappear
        assert!(!learn(&m(&[("x", 0.5)]), &m(&[("x", 1.0)]), 5.0, 10.0).contains_key("x"));
    }

    #[test]
    fn average_ignores_outliers() {
        let (a, n) = next_average(0.0, 0, 10.0);
        assert_eq!((a, n), (10.0, 1));
        let (a, n) = next_average(a, n, 20.0);
        assert_eq!((a, n), (15.0, 2));
        assert_eq!(next_average(a, n, 5000.0), (15.0, 2));
        assert_eq!(next_average(a, n, f64::INFINITY), (15.0, 2));
    }

    #[test]
    fn sway_blends_between_learned_and_provided() {
        let learned = m(&[("a", 1.0)]);
        let provided = m(&[("b", 1.0)]);
        assert_eq!(used_matrix(&learned, &provided, 0.0), learned);
        assert_eq!(used_matrix(&learned, &provided, 1.0), provided);
        let half = used_matrix(&learned, &provided, 0.25);
        assert_eq!((half["a"], half["b"]), (0.75, 0.25));
        assert_eq!(used_matrix(&learned, &provided, 7.0), provided, "clamped");
    }

    #[test]
    fn ranking_prefers_matching_posts() {
        let used = m(&[("rust", 1.0)]);
        let a = topics_of("#rust compilers", &[]);
        let b = topics_of("#cooking pasta", &[]);
        assert!(score(&used, &a) > score(&used, &b));
        assert_eq!(score(&used, &b), 0.0);
    }
}
