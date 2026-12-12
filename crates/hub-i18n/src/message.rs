//! Message syntax: arguments, plural, select, number, apostrophe quoting.

use crate::plural::{self, Category};
use crate::Arg;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Lit(String),
    Arg(String),
    // `{n, number}`, `{d, date}`, `{d, time}`
    Number(String),
    Raw(String),
    Pound,
    Plural {
        name: String,
        offset: f64,
        options: Vec<(String, Vec<Node>)>,
    },
    Select {
        name: String,
        options: Vec<(String, Vec<Node>)>,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Parent {
    Top,
    Plural,
    Select,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

type PResult<T> = Result<T, String>;

pub(crate) fn parse(src: &str) -> PResult<Vec<Node>> {
    let mut p = Parser {
        chars: src.chars().collect(),
        pos: 0,
    };
    p.nodes(Parent::Top)
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<char> {
        self.chars.get(self.pos + off).copied()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, c: char) -> PResult<()> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{c}' at {}", self.pos))
        }
    }

    fn ident(&mut self) -> PResult<String> {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, ',' | '{' | '}'))
        {
            self.pos += 1;
        }
        if start == self.pos {
            return Err(format!("name expected at {}", self.pos));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    // text and arguments up to a closing brace (branches) or the end (top level)
    fn nodes(&mut self, parent: Parent) -> PResult<Vec<Node>> {
        let mut out = Vec::new();
        let mut lit = String::new();
        let flush = |lit: &mut String, out: &mut Vec<Node>| {
            if !lit.is_empty() {
                out.push(Node::Lit(std::mem::take(lit)));
            }
        };
        while let Some(c) = self.peek() {
            match c {
                '\'' => match self.peek_at(1) {
                    Some('\'') => {
                        lit.push('\'');
                        self.pos += 2;
                    }
                    Some('{' | '}' | '<') => self.quoted(&mut lit),
                    Some('#') if parent == Parent::Plural => self.quoted(&mut lit),
                    _ => {
                        lit.push('\'');
                        self.pos += 1;
                    }
                },
                '{' => {
                    flush(&mut lit, &mut out);
                    self.pos += 1;
                    out.push(self.argument()?);
                }
                '}' => {
                    if parent == Parent::Top {
                        lit.push('}');
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                '#' if parent == Parent::Plural => {
                    flush(&mut lit, &mut out);
                    out.push(Node::Pound);
                    self.pos += 1;
                }
                _ => {
                    lit.push(c);
                    self.pos += 1;
                }
            }
        }
        flush(&mut lit, &mut out);
        Ok(out)
    }

    // quoted run; the opening apostrophe is at `pos`
    fn quoted(&mut self, lit: &mut String) {
        self.pos += 1;
        while let Some(c) = self.peek() {
            if c == '\'' {
                if self.peek_at(1) == Some('\'') {
                    lit.push('\'');
                    self.pos += 2;
                } else {
                    self.pos += 1;
                    return;
                }
            } else {
                lit.push(c);
                self.pos += 1;
            }
        }
    }

    // after the opening brace
    fn argument(&mut self) -> PResult<Node> {
        self.skip_ws();
        let name = self.ident()?;
        self.skip_ws();
        match self.peek() {
            Some('}') => {
                self.pos += 1;
                Ok(Node::Arg(name))
            }
            Some(',') => {
                self.pos += 1;
                self.skip_ws();
                let kind = self.ident()?;
                self.skip_ws();
                match kind.as_str() {
                    "number" | "date" | "time" => {
                        if self.peek() == Some(',') {
                            self.pos += 1;
                            while self.peek().is_some_and(|c| c != '}') {
                                self.pos += 1;
                            }
                        }
                        self.expect('}')?;
                        Ok(if kind == "number" {
                            Node::Number(name)
                        } else {
                            Node::Raw(name)
                        })
                    }
                    "plural" | "selectordinal" => {
                        self.expect(',')?;
                        self.skip_ws();
                        let offset = self.offset()?;
                        let options = self.options(Parent::Plural)?;
                        Ok(Node::Plural { name, offset, options })
                    }
                    "select" => {
                        self.expect(',')?;
                        let options = self.options(Parent::Select)?;
                        Ok(Node::Select { name, options })
                    }
                    other => Err(format!("unknown argument type '{other}'")),
                }
            }
            _ => Err(format!("bad argument at {}", self.pos)),
        }
    }

    fn offset(&mut self) -> PResult<f64> {
        const KEY: &str = "offset:";
        let rest: String = self.chars[self.pos..].iter().take(KEY.len()).collect();
        if rest != KEY {
            return Ok(0.0);
        }
        self.pos += KEY.len();
        self.skip_ws();
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse().map_err(|_| "bad plural offset".to_string())
    }

    // `selector {message}` pairs up to the closing brace of the argument
    fn options(&mut self, parent: Parent) -> PResult<Vec<(String, Vec<Node>)>> {
        let mut options: Vec<(String, Vec<Node>)> = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some('}') => {
                    self.pos += 1;
                    break;
                }
                None => return Err("unclosed argument".into()),
                _ => {}
            }
            let selector = self.ident()?;
            self.skip_ws();
            self.expect('{')?;
            let body = self.nodes(parent)?;
            self.expect('}')?;
            options.push((selector, body));
        }
        if !options.iter().any(|(s, _)| s == "other") {
            return Err("missing 'other' branch".into());
        }
        Ok(options)
    }
}

fn find<'a>(args: &'a [(&str, Arg)], name: &str) -> Option<&'a Arg> {
    args.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
}

fn as_number(arg: &Arg) -> Option<f64> {
    match arg {
        Arg::Num(n) => Some(*n),
        Arg::Str(s) => s.trim().parse().ok(),
    }
}

fn as_text(arg: &Arg) -> String {
    match arg {
        Arg::Str(s) => s.clone(),
        Arg::Num(n) => plural::plain_number(*n),
    }
}

pub(crate) fn render(nodes: &[Node], locale: &str, args: &[(&str, Arg)]) -> String {
    let mut out = String::new();
    write(nodes, locale, args, None, &mut out);
    out
}

fn write(nodes: &[Node], locale: &str, args: &[(&str, Arg)], pound: Option<f64>, out: &mut String) {
    for node in nodes {
        match node {
            Node::Lit(s) => out.push_str(s),
            Node::Arg(name) => match find(args, name) {
                Some(a) => out.push_str(&as_text(a)),
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            },
            Node::Raw(name) => {
                if let Some(a) = find(args, name) {
                    out.push_str(&as_text(a));
                }
            }
            Node::Number(name) => match find(args, name) {
                Some(a) => match as_number(a) {
                    Some(n) => out.push_str(&plural::format_number(locale, n)),
                    None => out.push_str(&as_text(a)),
                },
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            },
            Node::Pound => match pound {
                Some(n) => out.push_str(&plural::format_number(locale, n)),
                None => out.push('#'),
            },
            Node::Plural { name, offset, options } => {
                let value = find(args, name).and_then(as_number).unwrap_or(0.0);
                let n = value - offset;
                let exact = format!("={}", plural::plain_number(value));
                let cat: Category = plural::category(locale, n);
                let branch = options
                    .iter()
                    .find(|(s, _)| *s == exact)
                    .or_else(|| options.iter().find(|(s, _)| s == cat.name()))
                    .or_else(|| options.iter().find(|(s, _)| s == "other"));
                if let Some((_, body)) = branch {
                    write(body, locale, args, Some(n), out);
                }
            }
            Node::Select { name, options } => {
                let value = find(args, name).map(as_text).unwrap_or_default();
                let branch = options
                    .iter()
                    .find(|(s, _)| *s == value)
                    .or_else(|| options.iter().find(|(s, _)| s == "other"));
                if let Some((_, body)) = branch {
                    write(body, locale, args, pound, out);
                }
            }
        }
    }
}

// sample value for every argument of a message, used by tests
#[cfg(test)]
pub(crate) fn sample_args(nodes: &[Node], out: &mut Vec<(String, Arg)>) {
    fn put(out: &mut Vec<(String, Arg)>, name: &str, v: Arg, force: bool) {
        if let Some(slot) = out.iter_mut().find(|(n, _)| n == name) {
            if force {
                slot.1 = v;
            }
        } else {
            out.push((name.to_string(), v));
        }
    }
    for node in nodes {
        match node {
            Node::Arg(n) | Node::Raw(n) => put(out, n, Arg::Str("X".into()), false),
            Node::Number(n) => put(out, n, Arg::Num(2.0), true),
            Node::Plural { name, options, .. } => {
                put(out, name, Arg::Num(2.0), true);
                for (_, body) in options {
                    sample_args(body, out);
                }
            }
            Node::Select { name, options } => {
                put(out, name, Arg::Str("other".into()), true);
                for (_, body) in options {
                    sample_args(body, out);
                }
            }
            Node::Lit(_) | Node::Pound => {}
        }
    }
}

// argument names of a message, sorted
#[cfg(test)]
pub(crate) fn arg_names(nodes: &[Node], out: &mut std::collections::BTreeSet<String>) {
    for node in nodes {
        match node {
            Node::Arg(n) | Node::Raw(n) | Node::Number(n) => {
                out.insert(n.clone());
            }
            Node::Plural { name, options, .. } | Node::Select { name, options } => {
                out.insert(name.clone());
                for (_, body) in options {
                    arg_names(body, out);
                }
            }
            Node::Lit(_) | Node::Pound => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(locale: &str, src: &str, args: &[(&str, Arg)]) -> String {
        render(&parse(src).unwrap(), locale, args)
    }

    #[test]
    fn simple_argument() {
        assert_eq!(fmt("en", "Hi {name}!", &[("name", "Taiko".into())]), "Hi Taiko!");
        assert_eq!(fmt("en", "{n} left", &[("n", 3_i64.into())]), "3 left");
        assert_eq!(fmt("en", "{a}{b}", &[("a", "x".into())]), "x{b}");
    }

    #[test]
    fn apostrophes() {
        assert_eq!(fmt("fr", "l'instance {x}", &[("x", "A".into())]), "l'instance A");
        assert_eq!(fmt("en", "it''s", &[]), "it's");
        assert_eq!(fmt("en", "'{x}' stays", &[]), "{x} stays");
        assert_eq!(fmt("en", "a '{' b", &[]), "a { b");
        assert_eq!(
            fmt("en", "{n, plural, other {'#' is #}}", &[("n", 2_i64.into())]),
            "# is 2"
        );
        assert_eq!(fmt("en", "100 #", &[]), "100 #");
    }

    #[test]
    fn plural_en() {
        let m = "{count, plural, one {# song} other {# songs}}";
        assert_eq!(fmt("en", m, &[("count", 1_i64.into())]), "1 song");
        assert_eq!(fmt("en", m, &[("count", 0_i64.into())]), "0 songs");
        assert_eq!(fmt("en", m, &[("count", 5_i64.into())]), "5 songs");
        assert_eq!(fmt("en", m, &[("count", 1234_i64.into())]), "1,234 songs");
    }

    #[test]
    fn plural_zero_branch() {
        let m = "Delete \"{name}\"{count, plural, =0 {?} one { and the song in it?} other { and the # songs in it?}}";
        let a = |c: i64| [("name", Arg::from("Box")), ("count", c.into())];
        assert_eq!(fmt("en", m, &a(0)), "Delete \"Box\"?");
        assert_eq!(fmt("en", m, &a(1)), "Delete \"Box\" and the song in it?");
        assert_eq!(fmt("en", m, &a(3)), "Delete \"Box\" and the 3 songs in it?");
    }

    #[test]
    fn plural_fr() {
        let m = "{count, plural, one {# chanson} other {# chansons}}";
        assert_eq!(fmt("fr", m, &[("count", 0_i64.into())]), "0 chanson");
        assert_eq!(fmt("fr", m, &[("count", 1_i64.into())]), "1 chanson");
        assert_eq!(fmt("fr", m, &[("count", 2_i64.into())]), "2 chansons");
    }

    #[test]
    fn plural_ru() {
        let m = "{count, plural, one {# песня} few {# песни} many {# песен} other {# песни}}";
        let f = |n: i64| fmt("ru", m, &[("count", n.into())]);
        assert_eq!(f(1), "1 песня");
        assert_eq!(f(2), "2 песни");
        assert_eq!(f(5), "5 песен");
        assert_eq!(f(11), "11 песен");
        assert_eq!(f(21), "21 песня");
        assert_eq!(f(0), "0 песен");
    }

    #[test]
    fn plural_ja() {
        let m = "{count, plural, one {# 曲} other {# 曲}}";
        assert_eq!(fmt("ja", m, &[("count", 1_i64.into())]), "1 曲");
        assert_eq!(fmt("ja", m, &[("count", 4_i64.into())]), "4 曲");
    }

    #[test]
    fn plural_missing_category_uses_other() {
        let m = "{n, plural, one {# song} other {# songs}}";
        assert_eq!(fmt("ru", m, &[("n", 5_i64.into())]), "5 songs");
    }

    #[test]
    fn nested_arguments() {
        let m = "{count, plural, one {{who} has # song} other {{who} has # songs}}";
        let args = [("count", Arg::from(2_i64)), ("who", Arg::from("Don"))];
        assert_eq!(fmt("en", m, &args), "Don has 2 songs");
        let m = "{a, plural, one {{b, plural, one {# x} other {# xs}}} other {many}}";
        assert_eq!(fmt("en", m, &[("a", 1_i64.into()), ("b", 4_i64.into())]), "4 xs");
    }

    #[test]
    fn select_and_number() {
        let m = "{kind, select, a {Alpha} b {Beta} other {Other}}";
        assert_eq!(fmt("en", m, &[("kind", "b".into())]), "Beta");
        assert_eq!(fmt("en", m, &[("kind", "zzz".into())]), "Other");
        assert_eq!(fmt("en", "{n, number}", &[("n", 1234.5_f64.into())]), "1,234.5");
        assert_eq!(fmt("de", "{n, number}", &[("n", 1234.5_f64.into())]), "1.234,5");
    }

    #[test]
    fn plural_offset() {
        let m = "{n, plural, offset:1 =0 {nobody} =1 {one person} one {# other} other {# others}}";
        assert_eq!(fmt("en", m, &[("n", 0_i64.into())]), "nobody");
        assert_eq!(fmt("en", m, &[("n", 1_i64.into())]), "one person");
        assert_eq!(fmt("en", m, &[("n", 2_i64.into())]), "1 other");
        assert_eq!(fmt("en", m, &[("n", 4_i64.into())]), "3 others");
    }

    #[test]
    fn html_is_text() {
        assert_eq!(fmt("en", "a<br>b", &[]), "a<br>b");
    }

    #[test]
    fn bad_messages_do_not_parse() {
        assert!(parse("{n, plural, one {x}}").is_err());
        assert!(parse("{n").is_err());
        assert!(parse("{n, plural, other {x}").is_err());
    }
}
