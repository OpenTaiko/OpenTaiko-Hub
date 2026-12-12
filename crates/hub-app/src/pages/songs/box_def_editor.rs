//! box.def form.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IndexPath, Sizable as _,
        color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
        h_flex,
        input::{Input, InputEvent, InputState},
        searchable_list::SearchableListItem,
        select::{Select, SelectEvent, SelectState},
        v_flex,
    },
    div,
    prelude::*,
    px, rgb,
};
use hub_model::boxdef::{BOX_LANGS, BoxDefDoc, as_color};

use crate::{
    components::{ButtonKind, hub_button},
    i18n::t,
    theme::{HubThemeExt as _, Palette},
};

/// Colour directives and their labels.
const COLORS: [(&str, &str); 4] = [
    ("#BOXCOLOR", "songs.box.box_color"),
    ("#BACKCOLOR", "songs.box.back_color"),
    ("#BGCOLOR", "songs.box.bg_color"),
    ("#FORECOLOR", "songs.box.fore_color"),
];

/// Number directives and their labels.
const NUMBERS: [(&str, &str); 3] = [
    ("#BOXTYPE", "songs.box.box_type"),
    ("#BGTYPE", "songs.box.bg_type"),
    ("#BOXCHARA", "songs.box.box_chara"),
];

/// Language shown first under "Translated names".
const DEFAULT_LANG: &str = "JA";

/// Directives the form covers; the rest are listed read-only.
fn covered() -> HashSet<String> {
    let mut keys: HashSet<String> = [
        "#TITLE",
        "#GENRE",
        "#BOXEXPLANATION1",
        "#BOXEXPLANATION2",
        "#BOXEXPLANATION3",
    ]
    .into_iter()
    .chain(COLORS.iter().map(|c| c.0))
    .chain(NUMBERS.iter().map(|n| n.0))
    .map(str::to_string)
    .collect();
    for lang in BOX_LANGS {
        keys.insert(format!("#TITLE{}", lang.code));
        for n in 1..=3 {
            keys.insert(format!("#BOXEXPLANATION{}{n}", lang.code));
        }
    }
    keys
}

/// Directives of `doc` the form does not cover, in file order.
pub fn other_directives(doc: &BoxDefDoc) -> Vec<(String, String)> {
    let covered = covered();
    doc.directives()
        .into_iter()
        .filter(|(key, _)| !covered.contains(*key))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// A `#rrggbb` value as a colour.
pub fn hex_color(value: &str) -> Option<Hsla> {
    let hex = as_color(value)?;
    u32::from_str_radix(&hex[1..], 16).ok().map(|n| rgb(n).into())
}

/// Characters a number field takes while typing.
fn number_chars(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
}

/// A number field's value as saved: the trimmed text when it is a number, else empty.
pub fn number_value(text: &str) -> &str {
    let trimmed = text.trim();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some(("", fraction)) => digits(fraction),
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    if mantissa_ok && exponent_ok { trimmed } else { "" }
}

/// A colour as `#rrggbb`.
pub fn color_hex(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgba.r), byte(rgba.g), byte(rgba.b))
}

/// What the owner tells the form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxDefProps {
    /// raw file text; None while it loads
    pub text: Option<String>,
    pub file_exists: bool,
    pub saving: bool,
    pub read_only: bool,
}

/// The form asks for the file to be written.
#[derive(Clone, Debug, PartialEq)]
pub enum BoxDefEditorEvent {
    Save(String),
}

/// One text field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Title,
    Genre,
    Line(u8),
    Number(usize),
    Scene,
    LangTitle,
    LangLine(u8),
}

impl Field {
    const ALL: [Field; 13] = [
        Field::Title,
        Field::Genre,
        Field::Line(1),
        Field::Line(2),
        Field::Line(3),
        Field::Number(0),
        Field::Number(1),
        Field::Number(2),
        Field::Scene,
        Field::LangTitle,
        Field::LangLine(1),
        Field::LangLine(2),
        Field::LangLine(3),
    ];

    fn key(self, lang: &str) -> String {
        match self {
            Field::Title => "#TITLE".into(),
            Field::Genre => "#GENRE".into(),
            Field::Line(n) => format!("#BOXEXPLANATION{n}"),
            Field::Number(i) => NUMBERS[i].0.into(),
            Field::Scene => "#SCENEPRESET".into(),
            Field::LangTitle => format!("#TITLE{lang}"),
            Field::LangLine(n) => format!("#BOXEXPLANATION{lang}{n}"),
        }
    }

    fn is_lang(self) -> bool {
        matches!(self, Field::LangTitle | Field::LangLine(_))
    }

    fn id(self) -> SharedString {
        match self {
            Field::Title => "box-title".into(),
            Field::Genre => "box-genre".into(),
            Field::Line(n) => format!("box-line-{n}").into(),
            Field::Number(i) => format!("box-number-{i}").into(),
            Field::Scene => "box-scene".into(),
            Field::LangTitle => "box-lang-title".into(),
            Field::LangLine(n) => format!("box-lang-line-{n}").into(),
        }
    }
}

/// A language of the translation picker.
#[derive(Clone)]
struct LangItem {
    code: &'static str,
    title: SharedString,
}

impl SearchableListItem for LangItem {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.code
    }
}

/// The box.def form.
pub struct BoxDefEditor {
    props: BoxDefProps,
    doc: Option<BoxDefDoc>,
    /// text the form was last parsed from
    loaded_from: Option<String>,
    show_langs: bool,
    show_raw: bool,
    genre_help: bool,
    lang: &'static str,
    inputs: Vec<(Field, Entity<InputState>)>,
    colors: Vec<Entity<ColorPickerState>>,
    lang_select: Entity<SelectState<Vec<LangItem>>>,
    /// placeholders last given to the inputs
    placeholders: HashMap<Field, SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BoxDefEditorEvent> for BoxDefEditor {}

impl BoxDefEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = Vec::new();
        let mut inputs = Vec::new();
        for field in Field::ALL {
            let is_number = matches!(field, Field::Number(_));
            let input = cx.new(|cx| {
                let state = InputState::new(window, cx);
                if is_number {
                    state.validate(|text, _| number_chars(text))
                } else {
                    state
                }
            });
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this: &mut Self, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value().to_string();
                        // type=number parity: no number, no directive
                        let value = if is_number { number_value(&value) } else { &value };
                        let key = field.key(this.lang);
                        this.set(&key, value, cx);
                    }
                },
            ));
            inputs.push((field, input));
        }
        let mut colors = Vec::new();
        for (key, _) in COLORS {
            let picker = cx.new(|cx| ColorPickerState::new(window, cx));
            subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                move |this: &mut Self, _, event: &ColorPickerEvent, _, cx| {
                    let ColorPickerEvent::Change(color) = event;
                    let value = color.map(color_hex).unwrap_or_default();
                    this.set(key, &value, cx);
                },
            ));
            colors.push(picker);
        }
        let items: Vec<LangItem> = BOX_LANGS
            .iter()
            .map(|l| LangItem {
                code: l.code,
                title: format!("{} ({})", l.code, l.name).into(),
            })
            .collect();
        let selected = items.iter().position(|l| l.code == DEFAULT_LANG).map(IndexPath::new);
        let lang_select = cx.new(|cx| SelectState::new(items, selected, window, cx));
        subscriptions.push(cx.subscribe_in(
            &lang_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<LangItem>>, window, cx| {
                if let SelectEvent::Confirm(Some(code)) = event {
                    this.lang = code;
                    this.fill(true, window, cx);
                    cx.notify();
                }
            },
        ));
        Self {
            props: BoxDefProps::default(),
            doc: None,
            loaded_from: None,
            show_langs: false,
            show_raw: false,
            genre_help: false,
            lang: DEFAULT_LANG,
            inputs,
            colors,
            lang_select,
            placeholders: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// New props; a changed file text reloads the form.
    pub fn set_props(&mut self, props: BoxDefProps, window: &mut Window, cx: &mut Context<Self>) {
        if props == self.props {
            return;
        }
        let reload = props
            .text
            .as_ref()
            .is_some_and(|text| self.loaded_from.as_ref() != Some(text));
        self.props = props;
        if reload {
            self.reload(window, cx);
        }
        cx.notify();
    }

    /// Drops the edits: the form shows the file text again.
    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.props.text.is_some() {
            self.reload(window, cx);
            cx.notify();
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.props.text.clone() else {
            return;
        };
        self.doc = Some(BoxDefDoc::parse(&text));
        self.loaded_from = Some(text);
        self.fill(false, window, cx);
    }

    /// Edits the file would lose.
    pub fn is_dirty(&self) -> bool {
        match (&self.doc, &self.props.text) {
            (Some(doc), Some(text)) => doc.serialize() != *text,
            _ => false,
        }
    }

    /// Edits a new selection would throw away (old `unsavedBoxDef`).
    pub fn is_unsaved(&self) -> bool {
        self.is_dirty() && !self.props.read_only
    }

    /// The file text the form would save.
    pub fn text(&self) -> Option<String> {
        self.doc.as_ref().map(BoxDefDoc::serialize)
    }

    /// Sets a directive (key with its '#'); empty removes it.
    pub fn set(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if self.props.read_only {
            return;
        }
        if let Some(doc) = &mut self.doc {
            doc.set(key, value);
            cx.notify();
        }
    }

    /// Puts the document's values into the inputs (`lang_only`: the translation ones).
    fn fill(&mut self, lang_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else {
            return;
        };
        for (field, input) in &self.inputs {
            if lang_only && !field.is_lang() {
                continue;
            }
            let value = doc.get(&field.key(self.lang)).to_string();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        if lang_only {
            return;
        }
        for ((key, _), picker) in COLORS.iter().zip(&self.colors) {
            let color = hex_color(doc.get(key));
            picker.update(cx, |state, cx| match color {
                Some(color) => state.set_value(color, window, cx),
                None => state.clear_value(window, cx),
            });
        }
    }

    /// Placeholders that follow the document and the language.
    fn sync_placeholders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else {
            return;
        };
        let line = |n: u8| crate::i18n::t_args("songs.box.line", &[("n", u32::from(n).into())]);
        let mut wanted: Vec<(Field, SharedString)> = Vec::new();
        for n in 1..=3u8 {
            wanted.push((Field::Line(n), line(n)));
            let main = doc.get(&format!("#BOXEXPLANATION{n}"));
            let lang = if main.is_empty() {
                line(n)
            } else {
                main.to_string().into()
            };
            wanted.push((Field::LangLine(n), lang));
        }
        wanted.push((Field::LangTitle, doc.get("#TITLE").to_string().into()));
        for (field, text) in wanted {
            if self.placeholders.get(&field) == Some(&text) {
                continue;
            }
            if let Some((_, input)) = self.inputs.iter().find(|(f, _)| *f == field) {
                let placeholder = text.clone();
                input.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
            }
            self.placeholders.insert(field, text);
        }
    }

    fn input(&self, field: Field) -> AnyElement {
        let state = self
            .inputs
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, input)| input.clone())
            .expect("every field has an input");
        div()
            .id(field.id())
            .w_full()
            .child(Input::new(&state).small().disabled(self.props.read_only))
            .test_support()
            .into_any_element()
    }

    fn label(text: SharedString) -> AnyElement {
        div().text_size(px(11.5)).opacity(0.8).child(text).into_any_element()
    }

    fn group(legend: SharedString, body: impl IntoElement, cx: &Context<Self>) -> AnyElement {
        let border = cx.hub_theme().shade(Palette::Surface, 500).opacity(0.25);
        v_flex()
            .gap(px(5.))
            .px(px(9.))
            .pt(px(7.))
            .pb(px(9.))
            .border_1()
            .border_color(border)
            .rounded(px(6.))
            .child(div().text_size(px(11.)).opacity(0.75).child(legend))
            .child(body)
            .into_any_element()
    }

    fn disclose(
        id: &'static str,
        open: bool,
        text: SharedString,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> AnyElement {
        h_flex()
            .id(id)
            .items_center()
            .gap(px(6.))
            .py(px(2.))
            .text_size(px(12.))
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.))
                .text_color(cx.hub_theme().text().opacity(0.6)),
            )
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                cx.notify();
            }))
            .test_support()
            .into_any_element()
    }

    fn swatch(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let (key, label) = COLORS[index];
        let current = self.doc.as_ref().and_then(|doc| as_color(doc.get(key)));
        let read_only = self.props.read_only;
        let hub = cx.hub_theme();
        let picker: AnyElement = if read_only {
            div()
                .size(px(26.))
                .flex_none()
                .rounded(px(5.))
                .border_1()
                .border_color(hub.shade(Palette::Surface, 500).opacity(0.4))
                .bg(current.as_deref().and_then(hex_color).unwrap_or(rgb(0x000000).into()))
                .opacity(0.6)
                .into_any_element()
        } else {
            ColorPicker::new(&self.colors[index])
                .small()
                .accessibility_label(t(label))
                .into_any_element()
        };
        h_flex()
            .id(SharedString::from(format!("box-color-{index}")))
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .text_size(px(11.5))
            .child(picker)
            .child(div().truncate().min_w_0().child(t(label)))
            .when(current.is_some() && !read_only, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("box-color-clear-{index}")))
                        .text_size(px(11.))
                        .opacity(0.5)
                        .hover(|s| s.opacity(1.))
                        .cursor_pointer()
                        .child(Icon::new(IconName::Close).size(px(11.)))
                        .tooltip(|window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(t("songs.box.clear")).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set(key, "", cx);
                            this.colors[index].update(cx, |state, cx| state.clear_value(window, cx));
                        }))
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element()
    }
}

impl Render for BoxDefEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.props.text.is_none() {
            return div()
                .id("box-editor")
                .text_size(px(12.))
                .opacity(0.7)
                .child(t("songs.folder.box_loading"))
                .test_support();
        }
        if self.doc.is_none() {
            return div().id("box-editor").test_support();
        }
        self.sync_placeholders(window, cx);
        let read_only = self.props.read_only;
        let dirty = self.is_dirty();
        let hub = cx.hub_theme();
        let surface = hub.shade(Palette::Surface, 500);
        let others = self.doc.as_ref().map(other_directives).unwrap_or_default();

        let titlebar = h_flex()
            .items_baseline()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::BOLD)
                    .child(t("songs.box.title")),
            )
            .when(!self.props.file_exists, |bar| {
                bar.child(
                    div()
                        .text_size(px(12.))
                        .opacity(0.7)
                        .child(t("songs.folder.box_missing")),
                )
            });

        let genre_label = h_flex()
            .items_center()
            .gap(px(4.))
            .child(Self::label(t("songs.box.genre")))
            .child(
                div()
                    .id("box-genre-help")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .rounded_full()
                    .border_1()
                    .border_color(hub.text())
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .opacity(0.65)
                    .hover(|s| s.opacity(1.))
                    .cursor_pointer()
                    .child("?")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.genre_help = !this.genre_help;
                        cx.notify();
                    }))
                    .test_support(),
            );

        let description = v_flex()
            .gap(px(5.))
            .children((1..=3).map(|n| self.input(Field::Line(n))));

        let swatches = div()
            .grid()
            .grid_cols(2)
            .gap(px(6.))
            .children((0..COLORS.len()).map(|i| self.swatch(i, cx)));

        let numbers = div()
            .grid()
            .grid_cols(2)
            .gap(px(6.))
            .children(NUMBERS.iter().enumerate().map(|(i, (_, label))| {
                v_flex()
                    .gap(px(2.))
                    .min_w_0()
                    .child(Self::label(t(label)))
                    .child(self.input(Field::Number(i)))
            }))
            .child(
                v_flex()
                    .col_span_full()
                    .gap(px(2.))
                    .child(Self::label(t("songs.box.scene")))
                    .child(self.input(Field::Scene)),
            );

        let langs = v_flex()
            .gap(px(5.))
            .pl(px(8.))
            .child(
                v_flex().gap(px(2.)).child(Self::label(t("songs.box.language"))).child(
                    Select::new(&self.lang_select)
                        .id("box-lang")
                        .small()
                        .disabled(read_only),
                ),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(Self::label(t("songs.box.name")))
                    .child(self.input(Field::LangTitle)),
            )
            .children((1..=3).map(|n| self.input(Field::LangLine(n))));

        let others_count = others.len();
        let others_list = v_flex()
            .gap(px(2.))
            .pl(px(8.))
            .children(others.into_iter().map(|(key, value)| {
                h_flex()
                    .gap(px(6.))
                    .text_size(px(11.5))
                    .child(div().flex_none().opacity(0.75).font_family("monospace").child(key))
                    .child(div().truncate().min_w_0().child(value))
            }));

        v_flex()
            .id("box-editor")
            .gap_2()
            .child(titlebar)
            .when(read_only, |this| {
                this.child(
                    div()
                        .text_size(px(12.))
                        .px(px(9.))
                        .py(px(6.))
                        .rounded(px(5.))
                        .bg(surface.opacity(0.16))
                        .child(t("songs.box.official_locked")),
                )
            })
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(Self::label(t("songs.box.name")))
                    .child(self.input(Field::Title)),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(genre_label)
                    .child(self.input(Field::Genre))
                    .when(self.genre_help, |this| {
                        this.child(div().text_size(px(12.)).opacity(0.75).child(t("songs.box.genre_help")))
                    }),
            )
            .child(Self::group(t("songs.box.description"), description, cx))
            .child(Self::group(t("songs.box.colors"), swatches, cx))
            .child(Self::group(t("songs.box.appearance"), numbers, cx))
            .child(Self::disclose(
                "box-langs-toggle",
                self.show_langs,
                t("songs.box.translations"),
                cx,
                |this| this.show_langs = !this.show_langs,
            ))
            .when(self.show_langs, |this| this.child(langs))
            .when(others_count > 0, |this| {
                this.child(Self::disclose(
                    "box-others-toggle",
                    self.show_raw,
                    crate::i18n::t_args("songs.box.others", &[("count", others_count.into())]),
                    cx,
                    |this| this.show_raw = !this.show_raw,
                ))
                .when(self.show_raw, |this| {
                    this.child(others_list)
                        .child(div().text_size(px(12.)).opacity(0.7).child(t("songs.box.others_note")))
                })
            })
            .when(!read_only, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            hub_button("box-save", ButtonKind::Green, cx)
                                .icon(IconName::Save)
                                .label(t("songs.folder.save_box"))
                                .disabled(!dirty || self.props.saving)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(text) = this.text() {
                                        cx.emit(BoxDefEditorEvent::Save(text));
                                    }
                                })),
                        )
                        .when(dirty, |row| {
                            row.child(div().text_size(px(12.)).opacity(0.7).child(t("songs.folder.unsaved")))
                        }),
                )
            })
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn colours_round_trip_through_hex() {
        for hex in ["#ffaa00", "#000000", "#ffffff", "#12ab9c"] {
            assert_eq!(color_hex(hex_color(hex).unwrap()), hex);
        }
        assert_eq!(hex_color("#FFF"), None);
        assert_eq!(color_hex(hex_color(" #FFAA00 ").unwrap()), "#ffaa00");
    }

    #[test]
    fn only_directives_the_form_lacks_are_listed() {
        let doc = BoxDefDoc::parse("#TITLE:A\n#TITLEJA:B\n#BOXEXPLANATIONEN2:x\n#FOO:1\n#BGCOLOR:#000000\n#BAR:2");
        assert_eq!(
            other_directives(&doc),
            vec![
                ("#FOO".to_string(), "1".to_string()),
                ("#BAR".to_string(), "2".to_string())
            ]
        );
    }

    #[test]
    fn number_fields_save_numbers_only() {
        for ok in ["0", "12", " 3 ", "-3", "1.5", ".5", "1e3", "2E-1"] {
            assert_eq!(number_value(ok), ok.trim());
        }
        for bad in ["", "abc", "1.", "-", "1e", "e3", "1.2.3", "+1", "1-2"] {
            assert_eq!(number_value(bad), "");
        }
        assert!(number_chars("-1.5e+3"));
        assert!(!number_chars("1a"));
    }

    #[gpui::test]
    fn number_fields_drop_what_is_not_a_number(cx: &mut TestAppContext) {
        let (handle, editor) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| BoxDefEditor::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |e, cx| e.set_props(props("#TITLE:A\n"), window, cx));
            window.render_frame(cx);
            window.click("box-number-0", cx);
            window.input("1x2", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let text = editor.read_with(cx, |e, _| e.text()).unwrap();
        assert!(text.contains("#BOXTYPE:12"), "{text}");
        cx.update_window(handle.into(), |_, window, cx| window.input("e", cx))
            .unwrap();
        cx.run_until_parked();
        let text = editor.read_with(cx, |e, _| e.text()).unwrap();
        assert!(!text.contains("#BOXTYPE"), "{text}");
    }

    fn props(text: &str) -> BoxDefProps {
        BoxDefProps {
            text: Some(text.into()),
            file_exists: true,
            saving: false,
            read_only: false,
        }
    }

    #[gpui::test]
    fn edits_mark_the_form_dirty_and_save_sends_the_text(cx: &mut TestAppContext) {
        let (handle, editor) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| BoxDefEditor::new(window, cx)));
        let saved = Rc::new(RefCell::new(Vec::new()));
        let sink = saved.clone();
        cx.update(|cx| {
            cx.subscribe(&editor, move |_, event: &BoxDefEditorEvent, _| {
                let BoxDefEditorEvent::Save(text) = event;
                sink.borrow_mut().push(text.clone());
            })
            .detach();
        });
        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |e, cx| e.set_props(props("#TITLE:Old\r\n#FOO:1\r\n"), window, cx));
            window.render_frame(cx);
            assert!(window.find("box-title").visible());
            assert!(window.find("box-save").visible());
        })
        .unwrap();
        let title = editor.read_with(cx, |e, cx| e.inputs[0].1.read(cx).value().to_string());
        assert_eq!(title, "Old");
        assert!(!editor.read_with(cx, |e, _| e.is_unsaved()));

        editor.update(cx, |e, cx| e.set("#TITLE", "New", cx));
        assert!(editor.read_with(cx, |e, _| e.is_unsaved()));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("box-save", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(saved.borrow().as_slice(), ["#TITLE:New\r\n#FOO:1\r\n"]);

        // the owner wrote it: the form is clean again
        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |e, cx| e.set_props(props("#TITLE:New\r\n#FOO:1\r\n"), window, cx));
        })
        .unwrap();
        assert!(!editor.read_with(cx, |e, _| e.is_unsaved()));
    }

    #[gpui::test]
    fn a_read_only_form_keeps_its_text(cx: &mut TestAppContext) {
        let (handle, editor) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| BoxDefEditor::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            let mut locked = props("#TITLE:Official");
            locked.read_only = true;
            editor.update(cx, |e, cx| e.set_props(locked, window, cx));
            window.render_frame(cx);
            assert!(window.try_find("box-save").is_none());
        })
        .unwrap();
        editor.update(cx, |e, cx| e.set("#TITLE", "Changed", cx));
        assert!(!editor.read_with(cx, |e, _| e.is_dirty()));
    }
}
