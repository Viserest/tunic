//! The illustrator: a list of shapes that renders to SVG.
//!
//! One shape per line (`#` starts a comment):
//!
//! ```text
//! canvas 400 300
//! rect 10 10 100 50 #ff0000 black
//! circle 200 150 40 blue none
//! line 0 0 400 300 #333
//! text 20 200 18 black Hello world
//! ```
//! Colors are `#rgb`, `#rrggbb`, a plain color name or `none`. Everything else is rejected, so a
//! drawing can never inject markup into the page that shows it.

use element::escape;

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect { x: f64, y: f64, w: f64, h: f64, fill: String, stroke: String },
    Circle { cx: f64, cy: f64, r: f64, fill: String, stroke: String },
    Line { x1: f64, y1: f64, x2: f64, y2: f64, stroke: String },
    Text { x: f64, y: f64, size: f64, fill: String, content: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub width: f64,
    pub height: f64,
    pub shapes: Vec<Shape>,
}

pub const MAX_SHAPES: usize = 5000;
const MAX_DIM: f64 = 100_000.0;

fn num(t: Option<&&str>, what: &str, line: usize) -> Result<f64, String> {
    let n: f64 = t.ok_or_else(|| format!("line {line}: missing {what}"))?.parse().map_err(|_| format!("line {line}: {what} must be a number"))?;
    if !n.is_finite() || n.abs() > MAX_DIM {
        return Err(format!("line {line}: {what} out of range"));
    }
    Ok(n)
}

fn color(t: Option<&&str>, default: &str, line: usize) -> Result<String, String> {
    let Some(t) = t else { return Ok(default.into()) };
    let ok = if let Some(h) = t.strip_prefix('#') {
        matches!(h.len(), 3 | 6) && h.chars().all(|c| c.is_ascii_hexdigit())
    } else {
        !t.is_empty() && t.len() <= 20 && t.chars().all(|c| c.is_ascii_alphabetic())
    };
    if ok { Ok(t.to_string()) } else { Err(format!("line {line}: `{t}` is not a color")) }
}

impl Drawing {
    pub fn parse(src: &str) -> Result<Drawing, String> {
        let mut d = Drawing { width: 400.0, height: 300.0, shapes: vec![] };
        for (i, raw) in src.lines().enumerate() {
            let n = i + 1;
            // `#` starts a comment only as the first character of a line (colors use `#` too)
            let line = if raw.trim_start().starts_with('#') { "" } else { raw };
            let t: Vec<&str> = line.split_whitespace().collect();
            let Some(cmd) = t.first() else { continue };
            let a = &t[1..];
            match *cmd {
                "canvas" => {
                    d.width = num(a.first(), "width", n)?.max(1.0);
                    d.height = num(a.get(1), "height", n)?.max(1.0);
                }
                "rect" => d.shapes.push(Shape::Rect {
                    x: num(a.first(), "x", n)?,
                    y: num(a.get(1), "y", n)?,
                    w: num(a.get(2), "width", n)?,
                    h: num(a.get(3), "height", n)?,
                    fill: color(a.get(4), "none", n)?,
                    stroke: color(a.get(5), "none", n)?,
                }),
                "circle" => d.shapes.push(Shape::Circle {
                    cx: num(a.first(), "cx", n)?,
                    cy: num(a.get(1), "cy", n)?,
                    r: num(a.get(2), "radius", n)?.max(0.0),
                    fill: color(a.get(3), "none", n)?,
                    stroke: color(a.get(4), "none", n)?,
                }),
                "line" => d.shapes.push(Shape::Line {
                    x1: num(a.first(), "x1", n)?,
                    y1: num(a.get(1), "y1", n)?,
                    x2: num(a.get(2), "x2", n)?,
                    y2: num(a.get(3), "y2", n)?,
                    stroke: color(a.get(4), "black", n)?,
                }),
                "text" => {
                    if a.len() < 5 {
                        return Err(format!("line {n}: text needs x y size fill content"));
                    }
                    d.shapes.push(Shape::Text {
                        x: num(a.first(), "x", n)?,
                        y: num(a.get(1), "y", n)?,
                        size: num(a.get(2), "size", n)?.max(1.0),
                        fill: color(a.get(3), "black", n)?,
                        content: a[4..].join(" "),
                    });
                }
                other => return Err(format!("line {n}: unknown shape `{other}`")),
            }
            if d.shapes.len() > MAX_SHAPES {
                return Err(format!("more than {MAX_SHAPES} shapes"));
            }
        }
        Ok(d)
    }

    pub fn to_svg(&self) -> String {
        let mut s = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">",
            w = self.width,
            h = self.height
        );
        for sh in &self.shapes {
            match sh {
                Shape::Rect { x, y, w, h, fill, stroke } => {
                    s += &format!("<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"{fill}\" stroke=\"{stroke}\"/>")
                }
                Shape::Circle { cx, cy, r, fill, stroke } => {
                    s += &format!("<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{r}\" fill=\"{fill}\" stroke=\"{stroke}\"/>")
                }
                Shape::Line { x1, y1, x2, y2, stroke } => {
                    s += &format!("<line x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\" stroke=\"{stroke}\"/>")
                }
                Shape::Text { x, y, size, fill, content } => {
                    s += &format!("<text x=\"{x}\" y=\"{y}\" font-size=\"{size}\" fill=\"{fill}\">{}</text>", escape(content))
                }
            }
        }
        s.push_str("</svg>");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_render() {
        let d = Drawing::parse("canvas 100 50\n# comment\nrect 1 2 3 4 #f00 black\ncircle 5 5 2 blue\nline 0 0 9 9\ntext 1 1 12 red a <b> & c\n").unwrap();
        assert_eq!((d.width, d.height, d.shapes.len()), (100.0, 50.0, 4));
        let svg = d.to_svg();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert!(svg.contains("<rect x=\"1\" y=\"2\" width=\"3\" height=\"4\" fill=\"#f00\" stroke=\"black\"/>"), "{svg}");
        assert!(svg.contains("a &lt;b&gt; &amp; c"), "text is escaped: {svg}");
    }

    #[test]
    fn rejects_bad_input() {
        assert!(Drawing::parse("rect 1 2 3").is_err());
        assert!(Drawing::parse("rect a b c d").is_err());
        assert!(Drawing::parse("rect 1 2 3 4 \"onload=x\"").is_err());
        assert!(Drawing::parse("rect 1 2 3 4 url(#x)").is_err());
        assert!(Drawing::parse("blob 1 2").is_err());
        assert!(Drawing::parse("circle 1e999 0 1").is_err());
        assert!(Drawing::parse("text 1 1 12 red").is_err());
        let many = "line 0 0 1 1\n".repeat(MAX_SHAPES + 1);
        assert!(Drawing::parse(&many).is_err());
    }
}
