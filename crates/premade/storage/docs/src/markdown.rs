//! A very small markdown subset rendered to elements: `#`..`###` headings, `-`/`*` bullets, fenced
//! code blocks and paragraphs. No inline formatting; text is always escaped by the renderer.

use element::{Element, code, heading, list, text};

pub fn to_elements(md: &str) -> Vec<Element> {
    let mut out = vec![];
    let mut para: Vec<&str> = vec![];
    let mut items: Vec<String> = vec![];
    let mut fence: Option<Vec<&str>> = None;

    fn flush(out: &mut Vec<Element>, para: &mut Vec<&str>, items: &mut Vec<String>) {
        if !para.is_empty() {
            out.push(text(para.join(" ")));
            para.clear();
        }
        if !items.is_empty() {
            out.push(list(items.drain(..).collect::<Vec<_>>()));
        }
    }

    for line in md.lines() {
        if let Some(f) = fence.as_mut() {
            if line.trim_start().starts_with("```") {
                out.push(code(f.join("\n")));
                fence = None;
            } else {
                f.push(line);
            }
            continue;
        }
        let t = line.trim();
        if t.starts_with("```") {
            flush(&mut out, &mut para, &mut items);
            fence = Some(vec![]);
        } else if t.is_empty() {
            flush(&mut out, &mut para, &mut items);
        } else if let Some((lvl, rest)) = heading_of(t) {
            flush(&mut out, &mut para, &mut items);
            out.push(heading(lvl, rest));
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            if !para.is_empty() {
                flush(&mut out, &mut para, &mut items);
            }
            items.push(rest.trim().to_string());
        } else {
            if !items.is_empty() {
                flush(&mut out, &mut para, &mut items);
            }
            para.push(t);
        }
    }
    if let Some(f) = fence {
        out.push(code(f.join("\n")));
    }
    flush(&mut out, &mut para, &mut items);
    out
}

fn heading_of(t: &str) -> Option<(u8, &str)> {
    let n = t.chars().take_while(|c| *c == '#').count();
    if (1..=3).contains(&n) && t[n..].starts_with(' ') {
        Some((n as u8, t[n..].trim()))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_blocks() {
        let html: String = to_elements("# Title\n\nsome\ntext <b>\n\n- a\n- b\n\n```\nlet x = 1;\n```\n").iter().map(|e| e.to_html()).collect();
        assert!(html.contains("<h1>Title</h1>"), "{html}");
        assert!(html.contains("<p>some text &lt;b&gt;</p>"), "{html}");
        assert!(html.contains("<li>a</li>") && html.contains("<li>b</li>"), "{html}");
        assert!(html.contains("let x = 1;"), "{html}");
    }
}
