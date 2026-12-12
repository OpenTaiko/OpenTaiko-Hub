//! box.def as a document: edits rewrite only the line they own.

/// One physical line: a directive when it parsed as one, otherwise kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub raw: String,
    pub key: Option<String>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxDefDoc {
    pub lines: Vec<Line>,
    /// Line ending the file already used.
    pub eol: &'static str,
    /// The file had a UTF-8 BOM, which is preserved.
    pub bom: bool,
}

/// A language suffix of #TITLE and #BOXEXPLANATION and the language it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxLang {
    pub code: &'static str,
    pub name: &'static str,
}

pub const BOX_LANGS: [BoxLang; 10] = [
    BoxLang {
        code: "EN",
        name: "English",
    },
    BoxLang {
        code: "GB",
        name: "English (UK)",
    },
    BoxLang {
        code: "JA",
        name: "日本語",
    },
    BoxLang {
        code: "FR",
        name: "Français",
    },
    BoxLang {
        code: "ES",
        name: "Español",
    },
    BoxLang {
        code: "DE",
        name: "Deutsch",
    },
    BoxLang {
        code: "NL",
        name: "Nederlands",
    },
    BoxLang {
        code: "ZH",
        name: "中文",
    },
    BoxLang {
        code: "KO",
        name: "한국어",
    },
    BoxLang {
        code: "RU",
        name: "Русский",
    },
];

const BOM: char = '\u{feff}';

fn parse_line(raw: &str) -> Line {
    let trimmed = raw.trim();
    if trimmed.starts_with('#') {
        if let Some(colon) = trimmed.find(':') {
            return Line {
                raw: raw.to_string(),
                key: Some(trimmed[..colon].to_uppercase()),
                value: trimmed[colon + 1..].trim().to_string(),
            };
        }
    }
    Line {
        raw: raw.to_string(),
        key: None,
        value: String::new(),
    }
}

impl BoxDefDoc {
    pub fn parse(text: &str) -> BoxDefDoc {
        let bom = text.starts_with(BOM);
        let body = if bom { &text[BOM.len_utf8()..] } else { text };
        let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
        let pieces: Vec<&str> = body.split('\n').collect();
        let last = pieces.len() - 1;
        let lines = pieces
            .iter()
            .enumerate()
            .map(|(i, piece)| {
                // a "\r" closes a line only before its "\n"
                let raw = if i < last {
                    piece.strip_suffix('\r').unwrap_or(piece)
                } else {
                    piece
                };
                parse_line(raw)
            })
            .collect();
        BoxDefDoc { lines, eol, bom }
    }

    /// Value of a directive (key with its '#', e.g. "#TITLE"), empty when absent.
    pub fn get(&self, key: &str) -> &str {
        let upper = key.to_uppercase();
        self.lines
            .iter()
            .find(|l| l.key.as_deref() == Some(upper.as_str()))
            .map_or("", |l| l.value.as_str())
    }

    /// Sets a directive, or removes it when `value` is empty; other lines are untouched.
    pub fn set(&mut self, key: &str, value: &str) {
        let upper = key.to_uppercase();
        let clean = value.trim();
        let at = self.lines.iter().position(|l| l.key.as_deref() == Some(upper.as_str()));
        let line = || Line {
            raw: format!("{upper}:{clean}"),
            key: Some(upper.clone()),
            value: clean.to_string(),
        };
        match (at, clean.is_empty()) {
            (None, true) => {}
            (None, false) => self.lines.push(line()),
            (Some(at), true) => {
                self.lines.remove(at);
            }
            (Some(at), false) => self.lines[at] = line(),
        }
    }

    /// The file text; one that ended with a newline keeps ending with one.
    pub fn serialize(&self) -> String {
        let body = self
            .lines
            .iter()
            .map(|l| l.raw.as_str())
            .collect::<Vec<_>>()
            .join(self.eol);
        if self.bom {
            format!("{BOM}{body}")
        } else {
            body
        }
    }

    /// Every directive in the file as (key, value).
    pub fn directives(&self) -> Vec<(&str, &str)> {
        self.lines
            .iter()
            .filter_map(|l| l.key.as_deref().map(|k| (k, l.value.as_str())))
            .collect()
    }
}

/// A colour the game accepts (#rrggbb) in lowercase, or None.
pub fn as_color(value: &str) -> Option<String> {
    let v = value.trim();
    let hex = v.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| v.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}#TITLE:Dojo\r\n#TITLEJA:  道場\r\n// comment\r\n#BGTYPE:2\r\n";

    #[test]
    fn round_trips_a_file_exactly() {
        for text in [SAMPLE, "#A:1\n#B:2", "", "\n", "#A:1\r\n\r\n", "text\rwith lone cr"] {
            assert_eq!(BoxDefDoc::parse(text).serialize(), text, "{text:?}");
        }
    }

    #[test]
    fn reads_directives_case_insensitively() {
        let doc = BoxDefDoc::parse(SAMPLE);
        assert!(doc.bom);
        assert_eq!(doc.eol, "\r\n");
        assert_eq!(doc.get("#title"), "Dojo");
        assert_eq!(doc.get("#TITLEJA"), "道場");
        assert_eq!(doc.get("#BOXTYPE"), "");
        assert_eq!(
            doc.directives(),
            [("#TITLE", "Dojo"), ("#TITLEJA", "道場"), ("#BGTYPE", "2")]
        );
    }

    // the key keeps its '#', as the game writes it
    #[test]
    fn set_rewrites_only_the_line_it_owns() {
        let mut doc = BoxDefDoc::parse("#TITLE:Old\n// note\n#BGTYPE:2\n");
        doc.set("#title", "New");
        assert_eq!(doc.serialize(), "#TITLE:New\n// note\n#BGTYPE:2\n");
    }

    #[test]
    fn set_appends_a_missing_directive_and_removes_an_emptied_one() {
        let mut doc = BoxDefDoc::parse("#TITLE:Old");
        doc.set("#BOXTYPE", " 1 ");
        assert_eq!(doc.serialize(), "#TITLE:Old\n#BOXTYPE:1");
        doc.set("#TITLE", "  ");
        assert_eq!(doc.serialize(), "#BOXTYPE:1");
        doc.set("#MISSING", "");
        assert_eq!(doc.serialize(), "#BOXTYPE:1");
    }

    #[test]
    fn keeps_the_bom_and_line_ending_of_the_file() {
        let mut doc = BoxDefDoc::parse(SAMPLE);
        doc.set("#BGTYPE", "3");
        assert_eq!(doc.serialize(), SAMPLE.replace("#BGTYPE:2", "#BGTYPE:3"));
    }

    #[test]
    fn lines_without_a_directive_are_kept_verbatim() {
        let doc = BoxDefDoc::parse("  #NOCOLON\n#OK:1");
        assert_eq!(doc.lines[0].key, None);
        assert_eq!(doc.lines[0].raw, "  #NOCOLON");
        assert_eq!(doc.directives(), [("#OK", "1")]);
    }

    #[test]
    fn accepts_only_six_digit_hex_colours() {
        assert_eq!(as_color(" #FFaa00 ").as_deref(), Some("#ffaa00"));
        assert_eq!(as_color("#fff"), None);
        assert_eq!(as_color("ffaa00"), None);
        assert_eq!(as_color("#gggggg"), None);
        assert_eq!(as_color("#ffaa000"), None);
    }
}
