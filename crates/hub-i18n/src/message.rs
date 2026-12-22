//! Message syntax: `{name}` arguments and `{count, plural, ..}`.

use hub_model::format::format_number;

use crate::plural;
use crate::Arg;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Lit(String),
    Arg(String),
    // `#` in a plural branch
    Pound,
    Plural {
        name: String,
        options: Vec<(String, Vec<Node>)>,
    },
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
    p.nodes(false)
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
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

    // text and arguments up to the end, or to a closing brace in a plural branch
    fn nodes(&mut self, in_plural: bool) -> PResult<Vec<Node>> {
        let mut out = Vec::new();
        let mut lit = String::new();
        let flush = |lit: &mut String, out: &mut Vec<Node>| {
            if !lit.is_empty() {
                out.push(Node::Lit(std::mem::take(lit)));
            }
        };
        while let Some(c) = self.peek() {
            match c {
                '}' if in_plural => break,
                '{' => {
                    flush(&mut lit, &mut out);
                    self.pos += 1;
                    out.push(self.argument()?);
                }
                '#' if in_plural => {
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

    // after the opening brace
    fn argument(&mut self) -> PResult<Node> {
        self.skip_ws();
        let name = self.ident()?;
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Node::Arg(name));
        }
        self.expect(',')?;
        self.skip_ws();
        let kind = self.ident()?;
        if kind != "plural" {
            return Err(format!("unknown argument type '{kind}'"));
        }
        self.skip_ws();
        self.expect(',')?;
        let options = self.options()?;
        Ok(Node::Plural { name, options })
    }

    // `selector {message}` pairs up to the closing brace of the argument
    fn options(&mut self) -> PResult<Vec<(String, Vec<Node>)>> {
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
            let body = self.nodes(true)?;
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

pub(crate) fn render(nodes: &[Node], locale: &str, args: &[(&str, Arg)]) -> String {
    let mut out = String::new();
    write(nodes, locale, args, 0.0, &mut out);
    out
}

// `count`: value of the plural around `nodes`
fn write(nodes: &[Node], locale: &str, args: &[(&str, Arg)], count: f64, out: &mut String) {
    for node in nodes {
        match node {
            Node::Lit(s) => out.push_str(s),
            Node::Arg(name) => match find(args, name) {
                Some(Arg::Str(s)) => out.push_str(s),
                Some(Arg::Num(n)) => out.push_str(&n.to_string()),
                None => out.push_str(&format!("{{{name}}}")),
            },
            // counts are whole numbers
            Node::Pound => out.push_str(&format_number(count, 0, locale)),
            Node::Plural { name, options } => {
                let n = find(args, name).and_then(as_number).unwrap_or(0.0);
                let exact = format!("={n}");
                let category = plural::category(locale, n).name();
                let branch = [exact.as_str(), category, "other"]
                    .iter()
                    .find_map(|wanted| options.iter().find(|(s, _)| s == wanted));
                if let Some((_, body)) = branch {
                    write(body, locale, args, n, out);
                }
            }
        }
    }
}

// sample value for every argument of a message, plural counts first
#[cfg(test)]
pub(crate) fn sample_args(nodes: &[Node], out: &mut Vec<(String, Arg)>) {
    for node in nodes {
        match node {
            Node::Arg(n) => out.push((n.clone(), Arg::Str("X".into()))),
            Node::Plural { name, options } => {
                out.insert(0, (name.clone(), Arg::Num(2.0)));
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
            Node::Arg(n) => {
                out.insert(n.clone());
            }
            Node::Plural { name, options } => {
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
    fn apostrophes_and_a_stray_pound_are_text() {
        assert_eq!(fmt("fr", "l'instance {x}", &[("x", "A".into())]), "l'instance A");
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
    fn html_is_text() {
        assert_eq!(fmt("en", "a<br>b", &[]), "a<br>b");
    }

    #[test]
    fn bad_messages_do_not_parse() {
        assert!(parse("{n, plural, one {x}}").is_err());
        assert!(parse("{n").is_err());
        assert!(parse("{n, plural, other {x}").is_err());
        // syntax the locale files do not use
        assert!(parse("{kind, select, other {x}}").is_err());
    }
}
