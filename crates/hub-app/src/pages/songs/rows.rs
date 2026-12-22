//! Library list rows.

use std::collections::HashSet;

use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, button::Button, h_flex, v_flex},
    div, img,
    prelude::*,
    px, relative,
};
use hub_model::{
    format::format_size,
    levels::format_level,
    library::{CollectionKind, EntryStatus, LibraryEntry, LibraryFolder, vault_slots},
    types::Course,
};

use super::SongsPage;
use crate::{
    components::{ButtonKind, hub_button, pressable, tip},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, Palette, rgb},
};

/// Indent per nesting level.
const INDENT: f32 = 14.;
/// Width of the state column.
const STATE_W: f32 = 144.;
/// Width of a level cell.
const CELL_W: f32 = 34.;
const CELL_GAP: f32 = 2.;
/// The five level columns.
const CELLS_W: f32 = 5. * CELL_W + 4. * CELL_GAP;

/// What a collection bar shows of its folder.
#[derive(Clone, Debug)]
pub struct CollectionInfo {
    pub rel_path: String,
    pub label: String,
    pub raw_name: String,
    pub kind: CollectionKind,
    pub installed_count: usize,
    pub total_count: usize,
    pub pending_count: usize,
    pub pending_mb: f64,
    pub exists_locally: bool,
    pub official: bool,
    /// No entries and no subfolders in the current view.
    pub empty: bool,
}

impl CollectionInfo {
    pub fn of(node: &LibraryFolder) -> Self {
        Self {
            rel_path: node.rel_path.clone(),
            label: node.label.clone(),
            raw_name: node.name.clone(),
            kind: node.kind,
            installed_count: node.installed_count,
            total_count: node.total_count,
            pending_count: node.pending_count,
            pending_mb: node.pending_mb,
            exists_locally: node.exists_locally,
            official: node.official,
            empty: node.entries.is_empty() && node.children.is_empty(),
        }
    }
}

/// One line of the flattened library.
#[derive(Clone, Debug)]
pub enum Row {
    Collection {
        info: CollectionInfo,
        depth: usize,
        open: bool,
    },
    /// An open folder with nothing to show.
    Empty {
        rel_path: String,
        depth: usize,
    },
    /// Course labels above a folder's songs.
    Header {
        rel_path: String,
        depth: usize,
    },
    Song {
        entry: Box<LibraryEntry>,
        depth: usize,
    },
    AddFolder,
}

impl Row {
    /// Stable identity, with what changes the row's height.
    pub fn key(&self) -> String {
        match self {
            Row::Collection { info, .. } => {
                format!("c\u{1}{}\u{1}{}", info.rel_path, info.raw_name != info.label)
            }
            Row::Empty { rel_path, .. } => format!("e\u{1}{rel_path}"),
            Row::Header { rel_path, .. } => format!("h\u{1}{rel_path}"),
            Row::Song { entry, .. } => {
                format!("s\u{1}{}\u{1}{}", entry.key, entry.subtitle.is_some())
            }
            Row::AddFolder => "add".into(),
        }
    }
}

// only one top collection is open; nested ones by `sub_open`
pub fn build_rows(view: &LibraryFolder, open: Option<&str>, sub_open: &HashSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    for node in view.sorted_children() {
        let is_open = open == Some(node.rel_path.as_str());
        push_collection(&mut rows, node, 0, is_open, sub_open);
    }
    rows.push(Row::AddFolder);
    push_songs(&mut rows, view, 0);
    rows
}

fn push_collection(rows: &mut Vec<Row>, node: &LibraryFolder, depth: usize, open: bool, sub_open: &HashSet<String>) {
    let info = CollectionInfo::of(node);
    let empty = info.empty;
    rows.push(Row::Collection { info, depth, open });
    if !open {
        return;
    }
    if empty {
        rows.push(Row::Empty {
            rel_path: node.rel_path.clone(),
            depth: depth + 1,
        });
    }
    for child in node.sorted_children() {
        let child_open = sub_open.contains(&child.rel_path);
        push_collection(rows, child, depth + 1, child_open, sub_open);
    }
    push_songs(rows, node, depth + 1);
}

fn push_songs(rows: &mut Vec<Row>, node: &LibraryFolder, depth: usize) {
    if node.entries.is_empty() {
        return;
    }
    rows.push(Row::Header {
        rel_path: node.rel_path.clone(),
        depth,
    });
    for entry in &node.entries {
        rows.push(Row::Song {
            entry: Box::new(entry.clone()),
            depth,
        });
    }
}

/// Range of `old` to replace and the count of new items, keeping the shared ends.
pub fn splice_range(old: &[String], new: &[String]) -> (std::ops::Range<usize>, usize) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    (prefix..old.len() - suffix, new.len() - prefix - suffix)
}

/// Light or dark shade of a fixed colour.
pub fn ld(light: u32, dark: u32, cx: &App) -> Hsla {
    rgb(if cx.hub_theme().is_dark() { dark } else { light })
}

/// Background and text of a level cell (the game's difficulty colours).
pub fn course_colors(course: Option<Course>, vault: bool, cx: &App) -> (Hsla, Hsla) {
    let (lb, lf, db, df) = if vault {
        (0x5fc8c8, 0x1f5050, 0x1f5050, 0x5fc8c8)
    } else {
        match course {
            Some(Course::Easy) => (0xcfe9fd, 0x0b3c63, 0x1d3f5c, 0xcfe9fd),
            Some(Course::Normal) => (0xd4f5dd, 0x10401f, 0x1d4a2c, 0xd4f5dd),
            Some(Course::Hard) => (0xfdeec2, 0x4a3705, 0x4d3c0c, 0xfdeec2),
            Some(Course::Oni) => (0xfbd5d8, 0x6b0b18, 0x5a1220, 0xfbd5d8),
            Some(Course::Edit) => (0xe6dcfb, 0x331263, 0x36225c, 0xe6dcfb),
            Some(Course::Tower) => (0xfddfb8, 0x6b3405, 0x5c3a0a, 0xffd9a6),
            Some(Course::Dan) => (0xccd5f5, 0x17265e, 0x1b2a63, 0xccd5f5),
            None => (0, 0, 0, 0),
        }
    };
    (ld(lb, db, cx), ld(lf, df, cx))
}

/// Translation key of a course name.
pub fn course_key(course: Course) -> &'static str {
    match course {
        Course::Easy => "songs.course.easy",
        Course::Normal => "songs.course.normal",
        Course::Hard => "songs.course.hard",
        Course::Oni => "songs.course.oni",
        Course::Edit => "songs.course.edit",
        Course::Tower => "songs.course.tower",
        Course::Dan => "songs.course.dan",
    }
}

/// Column label of a main course.
pub fn course_short(course: Course) -> &'static str {
    match course {
        Course::Easy => "EZ",
        Course::Normal => "NM",
        Course::Hard => "HD",
        Course::Oni => "EX",
        Course::Edit => "EXEX",
        Course::Tower => "Tower",
        Course::Dan => "Dan",
    }
}

fn kind_icon(kind: CollectionKind) -> IconName {
    match kind {
        CollectionKind::Chapter => IconName::BookOpen,
        CollectionKind::Dojo => IconName::Building2,
        CollectionKind::Collab => IconName::Handshake,
        CollectionKind::Event => IconName::Star,
        CollectionKind::Extra => IconName::Box,
        CollectionKind::Plain => IconName::Folder,
    }
}

/// Dot colour of a song's state.
pub fn mark_color(installed: bool, status: EntryStatus, cx: &App) -> Hsla {
    let hub = cx.hub_theme();
    if !installed {
        return hub.shade(Palette::Surface, 500).opacity(0.55);
    }
    match status {
        EntryStatus::Outdated => rgb(0xd97706),
        EntryStatus::Custom => hub.shade(Palette::Primary, 500),
        _ => rgb(0x16a34a),
    }
}

/// A slim bar of `percent`.
pub fn mini_bar(percent: f64, height: f32, fill: Hsla, cx: &App) -> Div {
    div()
        .h(px(height))
        .rounded_full()
        .overflow_hidden()
        .bg(cx.hub_theme().shade(Palette::Surface, 500).opacity(0.35))
        .child(
            div()
                .h_full()
                .w(relative((percent.clamp(0., 100.) / 100.) as f32))
                .bg(fill),
        )
}

/// "Get" button with the download size in lighter type.
pub fn get_button(id: impl Into<ElementId>, label: SharedString, size_mb: f64, cx: &App) -> Button {
    let size = div()
        .flex_none()
        .opacity(0.85)
        .font_weight(FontWeight::NORMAL)
        .child(format_size(size_mb, hub_i18n::locale()));
    hub_button(id, ButtonKind::Green, cx)
        .icon(IconName::Download)
        .label(label)
        .child(size)
}

/// Indents a row; a block, so its content fills the list.
fn indented(depth: usize) -> Div {
    div().pl(px(INDENT * depth as f32))
}

fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(8.)).rounded_full().bg(color)
}

fn level_cell(id: SharedString, text: String, colors: (Hsla, Hsla), hint: SharedString) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .w(px(CELL_W))
        .py(px(1.))
        .rounded(px(4.))
        .bg(colors.0)
        .text_color(colors.1)
        .text_size(px(11.5))
        .font_weight(FontWeight::BOLD)
        .text_center()
        .child(text)
        .tooltip(tip(hint))
        .into_any_element()
}

fn blank_cell() -> AnyElement {
    div().flex_none().w(px(CELL_W)).into_any_element()
}

fn none_cell() -> AnyElement {
    div()
        .flex_none()
        .w(px(CELL_W))
        .text_center()
        .text_size(px(11.5))
        .opacity(0.3)
        .child("–")
        .into_any_element()
}

/// The five level cells of a song (Tower and Dan share the first).
pub fn level_cells(entry: &LibraryEntry, ix: usize, cx: &App) -> Vec<AnyElement> {
    let levels = &entry.levels;
    let id = |i: usize| SharedString::from(format!("song-level-{ix}-{i}"));
    let tower = levels.get(&Course::Tower).copied();
    let dan = levels.get(&Course::Dan).copied();
    if tower.is_some() || dan.is_some() {
        let (course, level) = match tower {
            Some(level) => (Course::Tower, level),
            None => (Course::Dan, dan.unwrap_or_default()),
        };
        let text = format_level(level);
        let tip = SharedString::from(format!("{} {text}", t(course_key(course))));
        return vec![level_cell(id(0), text, course_colors(Some(course), false, cx), tip)];
    }
    if entry.vault {
        let mut cells: Vec<AnyElement> = (0..3).map(|_| blank_cell()).collect();
        for (i, slot) in vault_slots(levels).into_iter().enumerate() {
            match slot {
                Some(chart) => {
                    let text = format_level(chart.level);
                    let shown = if i == 0 { Course::Oni } else { Course::Edit };
                    let tip = SharedString::from(format!("{} {text}", t(course_key(shown))));
                    cells.push(level_cell(id(3 + i), text, course_colors(None, true, cx), tip));
                }
                None => cells.push(blank_cell()),
            }
        }
        return cells;
    }
    Course::MAIN
        .iter()
        .enumerate()
        .map(|(i, course)| match levels.get(course) {
            None => none_cell(),
            Some(&level) => {
                let text = format_level(level);
                let tip = SharedString::from(format!("{} {text}", t(course_key(*course))));
                level_cell(id(i), text, course_colors(Some(*course), false, cx), tip)
            }
        })
        .collect()
}

impl SongsPage {
    pub(super) fn render_row(&self, ix: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        match &self.rows[ix] {
            Row::Collection { info, depth, open } => self.collection(info, *depth, *open, ix, window, cx),
            Row::Empty { depth, .. } => indented(*depth)
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(12.8))
                        .opacity(0.6)
                        .child(t("songs.tree.nothing_here")),
                )
                .into_any_element(),
            Row::Header { depth, .. } => header_row(*depth, ix),
            Row::Song { entry, depth } => self.song(entry, *depth, ix, cx),
            Row::AddFolder => self.add_folder(ix, cx),
        }
    }

    /// Up and down go from row to row and scroll; tab leaves the list after the rows in view.
    pub(super) fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let down = match event.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return,
        };
        let Some(at) = self.row_focus.iter().position(|focus| focus.is_focused(window)) else {
            return;
        };
        let takes_focus = |ix: &usize| !matches!(self.rows[*ix], Row::Header { .. } | Row::Empty { .. });
        let next = if down {
            (at + 1..self.rows.len()).find(takes_focus)
        } else {
            (0..at).rev().find(takes_focus)
        };
        cx.stop_propagation();
        if let Some(next) = next {
            self.list.scroll_to_reveal_item(next);
            window.focus(&self.row_focus[next], cx);
            cx.notify();
        }
    }

    fn collection(
        &self,
        info: &CollectionInfo,
        depth: usize,
        open: bool,
        ix: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let hub = cx.hub_theme();
        let surface = hub.shade(Palette::Surface, 500);
        let primary = hub.shade(Palette::Primary, 500);
        let picked = self.selected_folder.as_deref() == Some(info.rel_path.as_str());
        let complete = info.total_count > 0 && info.installed_count == info.total_count;
        let percent = if info.total_count == 0 {
            0.
        } else {
            (info.installed_count as f64 / info.total_count as f64 * 100.).round()
        };
        let art_size = if depth > 0 { 28. } else { 40. };
        let art = super::art::genre_art_url(&info.rel_path).and_then(|url| self.art.get(&url));

        let open_button = h_flex()
            .id(SharedString::from(format!("collection-open-{}", info.rel_path)))
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12.))
                .text_color(hub.text().opacity(0.6)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(art_size))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(surface.opacity(0.22))
                    .child(
                        Icon::new(kind_icon(info.kind))
                            .size(px(14.))
                            .text_color(hub.text().opacity(0.55)),
                    )
                    .when_some(art, |this, art| {
                        this.child(
                            img(art)
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .object_fit(ObjectFit::Cover),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(14.7))
                            .truncate()
                            .child(info.label.clone()),
                    )
                    .when(info.raw_name != info.label, |this| {
                        this.child(
                            div()
                                .text_size(px(11.2))
                                .opacity(0.55)
                                .truncate()
                                .child(info.raw_name.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .ml_3()
                    .text_size(px(12.8))
                    .whitespace_nowrap()
                    .when(complete, |this| this.font_weight(FontWeight::BOLD))
                    .when(!complete, |this| this.opacity(0.9))
                    .child(t_args(
                        "songs.tree.installed_of",
                        &[
                            ("installed", info.installed_count.into()),
                            ("total", info.total_count.into()),
                        ],
                    )),
            );
        let rel = info.rel_path.clone();
        let toggle = cx.listener(move |this, _, window, cx| this.toggle_collection(&rel, depth, window, cx));
        let open_button = pressable(open_button, toggle, cx)
            .track_focus(&self.row_focus[ix])
            .test_support();

        let mut actions = h_flex().flex_none().gap_1();
        if info.pending_count > 0 {
            let rel = info.rel_path.clone();
            actions = actions.child(
                get_button(
                    SharedString::from(format!("collection-get-{}", info.rel_path)),
                    t_args("songs.tree.get_n", &[("count", info.pending_count.into())]),
                    info.pending_mb,
                    cx,
                )
                .disabled(self.bulk_disabled())
                .on_click(cx.listener(move |this, _, _, cx| this.download_view_folder(&rel, cx))),
            );
        }
        if info.exists_locally {
            let rel = info.rel_path.clone();
            actions = actions.child(
                hub_button(
                    SharedString::from(format!("collection-folder-{}", info.rel_path)),
                    ButtonKind::Blue,
                    cx,
                )
                .icon(IconName::FolderOpen)
                .tooltip(t("songs.tree.open_folder_tip"))
                .on_click(cx.listener(move |this, _, _, cx| this.open_genre_folder(&rel, cx))),
            );
        }

        let fill = if complete { rgb(0x16a34a) } else { primary };
        let bar = h_flex()
            .items_center()
            .gap_2()
            .px(px(10.))
            .py(px(7.))
            // full strength for the focus outline
            .when(!info.exists_locally && !self.row_focus[ix].is_focused(window), |this| {
                this.opacity(0.72)
            })
            .hover(move |s| s.bg(primary.opacity(0.08)).opacity(1.))
            .child(open_button)
            .child(actions);
        let track = mini_bar(percent, 5., fill, cx).mx(px(10.)).mb(px(6.));

        indented(depth)
            .id(("collection-row", ix))
            .py(px(3.))
            .child(
                v_flex()
                    .border_1()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_color(if picked {
                        primary.opacity(0.6)
                    } else {
                        surface.opacity(0.25)
                    })
                    .when(depth == 0, |this| this.bg(surface.opacity(0.06)))
                    .child(bar)
                    .child(track),
            )
            .into_any_element()
    }

    fn song(&self, entry: &LibraryEntry, depth: usize, ix: usize, cx: &Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        let primary = hub.shade(Palette::Primary, 500);
        let surface = hub.shade(Palette::Surface, 500);
        let selected = self.selected_key.as_deref() == Some(entry.key.as_str());
        let available = !entry.installed;
        let progress = entry
            .catalog
            .as_ref()
            .and_then(|c| self.progress.get(&c.unique_id).copied());

        let state: AnyElement = if let Some(percent) = progress {
            div()
                .id(("song-progress", ix))
                .w_full()
                .child(mini_bar(percent, 7., primary, cx))
                .tooltip(tip(format!("{}%", percent.round())))
                .into_any_element()
        } else if let (Some(catalog), EntryStatus::Available | EntryStatus::Outdated) = (&entry.catalog, entry.status) {
            let outdated = entry.status == EntryStatus::Outdated;
            let catalog = catalog.clone();
            hub_button(
                SharedString::from(format!("song-get-{}", entry.key)),
                ButtonKind::Green,
                cx,
            )
            .icon(if outdated {
                IconName::RefreshCw
            } else {
                IconName::Download
            })
            .label(if outdated {
                t("songs.button.update")
            } else {
                format_size(entry.download_mb, hub_i18n::locale()).into()
            })
            .disabled(self.rows_disabled())
            .on_click(cx.listener(move |this, _, _, cx| {
                // not the row's click too
                cx.stop_propagation();
                this.download_song(catalog.clone(), cx)
            }))
            .into_any_element()
        } else if entry.status == EntryStatus::Custom {
            div()
                .text_size(px(11.5))
                .opacity(0.7)
                .whitespace_nowrap()
                .child(t("songs.tree.custom"))
                .into_any_element()
        } else {
            h_flex()
                .gap_1()
                .items_center()
                .text_size(px(11.5))
                .whitespace_nowrap()
                .text_color(ld(0x15803d, 0x4ade80, cx))
                .child(Icon::new(IconName::Check).size(px(12.)))
                .child(t("songs.status.installed_short"))
                .into_any_element()
        };

        let row = h_flex()
            .id(SharedString::from(format!("song-row-{}", entry.key)))
            .w_full()
            .items_center()
            .gap(px(10.))
            .px_2()
            .py(px(5.))
            .rounded(px(6.))
            .border_1()
            .text_size(px(13.6))
            .map(|this| {
                if selected {
                    this.bg(primary.opacity(0.22)).border_color(primary.opacity(0.55))
                } else if available {
                    this.border_color(surface.opacity(0.45)).border_dashed()
                } else {
                    this.border_color(gpui_kit::transparent_black())
                }
            })
            .when(available && !selected, |this| this.opacity(0.62))
            .hover(move |s| s.bg(primary.opacity(0.12)).opacity(1.))
            .focus(|s| s.opacity(1.))
            .child(dot(mark_color(entry.installed, entry.status, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().line_height(px(17.)).truncate().child(entry.label.clone()))
                    .when_some(entry.subtitle.clone(), |this, sub| {
                        this.child(
                            div()
                                .text_size(px(11.5))
                                .line_height(px(14.))
                                .opacity(0.65)
                                .truncate()
                                .child(sub),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(CELLS_W))
                    .gap(px(CELL_GAP))
                    .items_center()
                    .children(level_cells(entry, ix, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(STATE_W))
                    .justify_end()
                    .items_center()
                    .child(state),
            );
        let key = entry.key.clone();
        let select = cx.listener(move |this, _, window, cx| this.select_entry(&key, window, cx));
        indented(depth)
            .child(
                pressable(row, select, cx)
                    .track_focus(&self.row_focus[ix])
                    .test_support(),
            )
            .into_any_element()
    }

    fn add_folder(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        let primary = hub.shade(Palette::Primary, 500);
        let button = h_flex()
            .id("songs-add-folder")
            .w_full()
            .justify_center()
            .items_center()
            .gap_2()
            .p_2()
            .rounded(px(8.))
            .border_2()
            .border_dashed()
            .border_color(hub.shade(Palette::Surface, 500).opacity(0.4))
            .text_size(px(13.1))
            .font_weight(FontWeight::BOLD)
            .opacity(0.8)
            .hover(move |s| s.opacity(1.).border_color(primary).bg(primary.opacity(0.1)))
            .focus(|s| s.opacity(1.))
            .child(Icon::new(IconName::Plus).size(px(14.)))
            .child(t("songs.folder.new_folder"));
        let add = cx.listener(|this, _, window, cx| this.new_folder(String::new(), window, cx));
        div()
            .py(px(3.))
            .child(
                pressable(button, add, cx)
                    .track_focus(&self.row_focus[ix])
                    .test_support(),
            )
            .into_any_element()
    }
}

/// Course labels above a list of songs.
fn header_row(depth: usize, ix: usize) -> AnyElement {
    let cells = Course::MAIN.iter().enumerate().map(|(i, course)| {
        div()
            .id(SharedString::from(format!("song-head-{ix}-{i}")))
            .flex_none()
            .w(px(CELL_W))
            .text_center()
            .child(course_short(*course))
            .tooltip(tip(t(course_key(*course))))
    });
    indented(depth)
        .child(
            h_flex()
                .w_full()
                .gap(px(10.))
                .px_2()
                .pt_1()
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .text_size(px(9.9))
                .font_weight(FontWeight::BOLD)
                .opacity(0.6)
                .child(dot(gpui_kit::transparent_black()))
                .child(div().flex_1())
                .child(h_flex().flex_none().gap(px(CELL_GAP)).children(cells))
                .child(div().flex_none().w(px(STATE_W))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn splices_only_the_middle() {
        let old = keys(&["a", "b", "c", "d"]);
        assert_eq!(splice_range(&old, &keys(&["a", "x", "y", "d"])), (1..3, 2));
        assert_eq!(splice_range(&old, &old), (4..4, 0));
        assert_eq!(splice_range(&old, &keys(&["a", "b"])), (2..4, 0));
        assert_eq!(splice_range(&keys(&["a"]), &keys(&["a", "a"])), (1..1, 1));
        assert_eq!(splice_range(&[], &keys(&["a"])), (0..0, 1));
    }
}
