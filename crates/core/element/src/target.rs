//! One page, every device: [`Page::render`] turns the same element tree into html for the web, a
//! [`NativeView`] (a toolkit independent widget tree a native client draws) for Linux, Windows,
//! macOS, iOS and Android, or CRE Web markup.
//!
//! The native client itself (egui, UIKit, Compose, ...) lives in `apps/client`; this module is the
//! contract between the elements and it.

use crate::{Element, Node, Page};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Linux,
    Windows,
    MacOs,
    Ios,
    Android,
    HtmlWeb,
    /// <https://github.com/Viserest/brewster.git>; not implemented yet.
    CreWeb,
}

impl Target {
    pub const ALL: [Target; 7] = [Target::Linux, Target::Windows, Target::MacOs, Target::Ios, Target::Android, Target::HtmlWeb, Target::CreWeb];

    pub fn is_native(&self) -> bool {
        !matches!(self, Target::HtmlWeb | Target::CreWeb)
    }
    pub fn name(&self) -> &'static str {
        match self {
            Target::Linux => "linux",
            Target::Windows => "windows",
            Target::MacOs => "macos",
            Target::Ios => "ios",
            Target::Android => "android",
            Target::HtmlWeb => "html-web",
            Target::CreWeb => "cre-web",
        }
    }
    pub fn parse(s: &str) -> Option<Target> {
        Target::ALL.into_iter().find(|t| t.name() == s.to_ascii_lowercase())
    }
}

/// A widget of a native toolkit.
#[derive(Clone, Debug, PartialEq)]
pub enum Widget {
    Heading { level: u8, text: String },
    Text(String),
    Link { href: String, label: String },
    Button { label: String },
    Input { name: String, label: String, value: String, multiline: bool },
    Form { action: String, children: Vec<Widget> },
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    List(Vec<Widget>),
    Code(String),
    Image { src: String, alt: String },
    Group(Vec<Widget>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeView {
    pub title: String,
    pub platform: Target,
    pub widgets: Vec<Widget>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rendered {
    Html(String),
    Native(NativeView),
}

fn text_of(nodes: &[Node]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Node::Text(t) => s.push_str(t),
            Node::Element(e) => s.push_str(&text_of(&e.children)),
            Node::Raw(_) => {}
        }
    }
    s
}

fn attr<'a>(e: &'a Element, k: &str) -> &'a str {
    e.attrs.iter().find(|(n, _)| n == k).map(|x| x.1.as_str()).unwrap_or("")
}

fn contains_input(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| matches!(n, Node::Element(e) if matches!(e.tag.as_str(), "input" | "textarea" | "label" | "button") || contains_input(&e.children)))
}

fn convert(n: &Node, out: &mut Vec<Widget>) {
    let Node::Element(e) = n else {
        if let Node::Text(t) = n {
            if !t.trim().is_empty() {
                out.push(Widget::Text(t.clone()));
            }
        }
        return;
    };
    let group = |e: &Element| {
        let mut v = vec![];
        for c in &e.children {
            convert(c, &mut v);
        }
        v
    };
    match e.tag.as_str() {
        t @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => out.push(Widget::Heading { level: t[1..].parse().unwrap_or(1), text: text_of(&e.children) }),
        "p" if !contains_input(&e.children) => out.push(Widget::Text(text_of(&e.children))),
        "a" => out.push(Widget::Link { href: attr(e, "href").into(), label: text_of(&e.children) }),
        "button" => out.push(Widget::Button { label: text_of(&e.children) }),
        "label" => {
            let label = text_of(&e.children.iter().filter(|c| !matches!(c, Node::Element(x) if matches!(x.tag.as_str(), "input" | "textarea"))).cloned().collect::<Vec<_>>()).trim().to_string();
            for c in &e.children {
                if let Node::Element(i) = c {
                    match i.tag.as_str() {
                        "input" => out.push(Widget::Input { name: attr(i, "name").into(), label: label.clone(), value: attr(i, "value").into(), multiline: false }),
                        "textarea" => out.push(Widget::Input { name: attr(i, "name").into(), label: label.clone(), value: text_of(&i.children), multiline: true }),
                        _ => {}
                    }
                }
            }
        }
        "input" if attr(e, "type") == "submit" => out.push(Widget::Button { label: attr(e, "value").into() }),
        "input" => out.push(Widget::Input { name: attr(e, "name").into(), label: String::new(), value: attr(e, "value").into(), multiline: false }),
        "form" => out.push(Widget::Form { action: attr(e, "action").into(), children: group(e) }),
        "table" => {
            let (mut headers, mut rows) = (vec![], vec![]);
            for r in &e.children {
                let Node::Element(tr) = r else { continue };
                let cells: Vec<(bool, String)> = tr.children.iter().filter_map(|c| if let Node::Element(c) = c { Some((c.tag == "th", text_of(&c.children))) } else { None }).collect();
                if cells.iter().all(|c| c.0) && headers.is_empty() {
                    headers = cells.into_iter().map(|c| c.1).collect();
                } else {
                    rows.push(cells.into_iter().map(|c| c.1).collect());
                }
            }
            out.push(Widget::Table { headers, rows });
        }
        "pre" => out.push(Widget::Code(text_of(&e.children))),
        "ul" | "ol" => out.push(Widget::List(e.children.iter().map(|li| { let mut v = vec![]; convert(li, &mut v); Widget::Group(v) }).collect())),
        "img" => out.push(Widget::Image { src: attr(e, "src").into(), alt: attr(e, "alt").into() }),
        _ => out.extend(group(e)),
    }
}

impl Element {
    pub fn to_native(&self) -> Vec<Widget> {
        let mut v = vec![];
        convert(&Node::Element(self.clone()), &mut v);
        v
    }
}

impl Page {
    pub fn to_native(&self, platform: Target) -> NativeView {
        let mut widgets = vec![];
        for n in &self.body {
            convert(n, &mut widgets);
        }
        NativeView { title: self.title.clone(), platform, widgets }
    }

    /// Render for a device.
    ///
    /// # Panics
    /// [`Target::CreWeb`] is not implemented yet ([`render_cre_web`]).
    pub fn render(&self, target: Target) -> Rendered {
        match target {
            Target::HtmlWeb => Rendered::Html(self.to_html()),
            Target::CreWeb => Rendered::Html(render_cre_web(self)),
            native => Rendered::Native(self.to_native(native)),
        }
    }
}

/// CRE Web (<https://github.com/Viserest/brewster.git>) markup of a page.
pub fn render_cre_web(_page: &Page) -> String {
    unimplemented!("CRE Web rendering: https://github.com/Viserest/brewster.git")
}

/// The CRE Web page of a request for an element tree.
pub fn render_cre_web_element(_e: &Element) -> String {
    unimplemented!("CRE Web rendering: https://github.com/Viserest/brewster.git")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn page() -> Page {
        Page::new("T")
            .add(heading(2, "Hi"))
            .add(text("para"))
            .add(link("/x", "go"))
            .add(table(["A", "B"], vec![vec!["1", "2"]]))
            .add(form("/save", [field("Name", "n", "v"), area("Bio", "b", "text"), button("Save")]))
            .add(code("let x = 1;"))
            .add(list(["one", "two"]))
    }

    #[test]
    fn native_view_has_every_widget() {
        let v = page().to_native(Target::Linux);
        assert_eq!(v.widgets[0], Widget::Heading { level: 2, text: "Hi".into() });
        assert_eq!(v.widgets[1], Widget::Text("para".into()));
        assert_eq!(v.widgets[2], Widget::Link { href: "/x".into(), label: "go".into() });
        assert_eq!(v.widgets[3], Widget::Table { headers: vec!["A".into(), "B".into()], rows: vec![vec!["1".into(), "2".into()]] });
        let Widget::Form { action, children } = &v.widgets[4] else { panic!() };
        assert_eq!(action, "/save");
        assert_eq!(children[0], Widget::Input { name: "n".into(), label: "Name".into(), value: "v".into(), multiline: false });
        assert_eq!(children[1], Widget::Input { name: "b".into(), label: "Bio".into(), value: "text".into(), multiline: true });
        assert_eq!(children[2], Widget::Button { label: "Save".into() });
        assert_eq!(v.widgets[5], Widget::Code("let x = 1;".into()));
        assert!(matches!(&v.widgets[6], Widget::List(i) if i.len() == 2));
    }

    #[test]
    fn targets() {
        for t in Target::ALL {
            assert_eq!(Target::parse(t.name()), Some(t));
        }
        assert!(matches!(page().render(Target::HtmlWeb), Rendered::Html(h) if h.contains("<h2>Hi</h2>")));
        for t in [Target::Linux, Target::Windows, Target::MacOs, Target::Ios, Target::Android] {
            assert!(matches!(page().render(t), Rendered::Native(v) if v.platform == t));
        }
    }

    #[test]
    #[should_panic(expected = "CRE Web")]
    fn cre_web_is_not_implemented_yet() {
        page().render(Target::CreWeb);
    }
}
