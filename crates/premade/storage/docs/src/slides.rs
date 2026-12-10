//! The presentation: slides are markdown separated by a line holding `---`.

use element::{Element, heading, section};

use crate::markdown::to_elements;

pub const MAX_SLIDES: usize = 500;

/// Split the stored form into slides (empty slides are dropped).
pub fn parse(content: &str) -> Result<Vec<String>, String> {
    let mut slides = vec![String::new()];
    for line in content.lines() {
        if line.trim() == "---" {
            slides.push(String::new());
        } else {
            let last = slides.last_mut().unwrap();
            last.push_str(line);
            last.push('\n');
        }
    }
    slides.retain(|s| !s.trim().is_empty());
    if slides.len() > MAX_SLIDES {
        return Err(format!("more than {MAX_SLIDES} slides"));
    }
    Ok(slides)
}

/// Title of a slide: its first heading, else its first line.
pub fn title_of(slide: &str) -> String {
    let first = slide.lines().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("");
    first.trim_start_matches('#').trim().to_string()
}

/// One slide as an element (numbered, for the deck view).
pub fn to_element(n: usize, slide: &str) -> Element {
    let mut kids = vec![heading(3, format!("Slide {n}"))];
    kids.extend(to_elements(slide));
    section(kids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_title() {
        let s = parse("# One\n- a\n---\n\n---\nsecond slide\n---\n").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(title_of(&s[0]), "One");
        assert_eq!(title_of(&s[1]), "second slide");
        assert!(to_element(1, &s[0]).to_html().contains("<li>a</li>"));
        assert!(parse(&"x\n---\n".repeat(MAX_SLIDES + 1)).is_err());
    }
}
