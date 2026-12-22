//! Layout checks on painted frames, with the DirectWrite text system. No image is drawn.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    rc::Rc,
    sync::{Arc, Barrier, Mutex, OnceLock},
    time::Duration,
};

use gpui_kit::{
    App, AppContext as _, AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, ElementId, Entity, Font, FontId,
    FontMetrics, FontRun, GlyphId, HeadlessAppContext, Hsla, InputEvent as _, LineLayout, MouseMoveEvent, Pixels,
    PlatformAtlas, PlatformHeadlessRenderer, PlatformTextSystem, Point, RenderGlyphParams, Result, ScaledPixels,
    Scene as Painted, Size, Task, TextRenderingMode, TileId, Window, WindowHandle,
    component::{Root, WindowExt as _},
    point, px, size,
    test::{TestQueryExt as _, TestWindowExt as _},
};
use hub_model::{
    assets::{AssetCatalog, AssetInfo},
    types::{BuildOption, GitHubRelease, SoundtrackEntry},
};
use serde_json::json;

use crate::{
    assets::AppAssets,
    components::{self, Toast, ToastAction, push_toast},
    i18n,
    instances::InstanceStore,
    pages::{
        home::{HomePage, HomeTabs},
        songs::SongsPage,
    },
    shell::{Shell, Tile},
    state::Backend,
    test_support, theme,
};

// app.rs window_min_size
const MIN_SIZE: (f32, f32) = (1130., 648.);

// -- text system

/// The platform text system, noting which text each glyph came from.
struct Recorder {
    inner: Arc<dyn PlatformTextSystem>,
    fonts: Mutex<HashMap<FontId, Font>>,
    glyphs: Mutex<HashMap<(FontId, GlyphId), String>>,
    registered: Mutex<bool>,
    /// families asked for and not installed
    missing: Mutex<Vec<String>>,
}

/// One for the process: font ids stay valid across apps.
fn recorder() -> Arc<Recorder> {
    static RECORDER: OnceLock<Arc<Recorder>> = OnceLock::new();
    RECORDER
        .get_or_init(|| {
            // the headless platform has no text system; this one opens no window on screen
            let inner = gpui_kit::platform::current_platform(false).text_system();
            Arc::new(Recorder {
                inner,
                fonts: Mutex::default(),
                glyphs: Mutex::default(),
                registered: Mutex::default(),
                missing: Mutex::default(),
            })
        })
        .clone()
}

impl PlatformTextSystem for Recorder {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let mut registered = self.registered.lock().unwrap();
        if *registered {
            return Ok(());
        }
        *registered = true;
        self.inner.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let mut asked = descriptor.clone();
        // the system font follows the Windows language; one font keeps the widths the same
        if asked.family == crate::fonts::SYSTEM_UI {
            asked.family = "Segoe UI".into();
        }
        let id = match self.inner.font_id(&asked) {
            Ok(id) => id,
            Err(error) => {
                self.missing.lock().unwrap().push(asked.family.to_string());
                return Err(error);
            }
        };
        self.fonts.lock().unwrap().insert(id, descriptor.clone());
        Ok(id)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, Vec::new()))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let line = self.inner.layout_line(text, font_size, runs);
        let mut placed: Vec<_> = line
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter().map(|glyph| (glyph.index, run.font_id, glyph.id)))
            .collect();
        placed.sort_by_key(|(index, ..)| *index);
        let mut glyphs = self.glyphs.lock().unwrap();
        for (i, (index, font, glyph)) in placed.iter().enumerate() {
            let end = placed.get(i + 1).map_or(text.len(), |next| next.0);
            if let Some(source) = text.get(*index..end) {
                glyphs.entry((*font, *glyph)).or_insert_with(|| source.to_string());
            }
        }
        line
    }

    fn recommended_rendering_mode(&self, _: FontId, _: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}

// -- painted frame

/// Atlas without textures: tile ids lead back to what was painted.
#[derive(Default)]
struct Tiles {
    keys: Mutex<Vec<AtlasKey>>,
    tiles: Mutex<HashMap<AtlasKey, AtlasTile>>,
}

impl PlatformAtlas for Tiles {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let mut tiles = self.tiles.lock().unwrap();
        if let Some(tile) = tiles.get(&key) {
            return Ok(Some(*tile));
        }
        let Some((size, _)) = build()? else {
            return Ok(None);
        };
        let mut keys = self.keys.lock().unwrap();
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: key.texture_kind(),
            },
            tile_id: TileId(keys.len() as u32),
            padding: 0,
            bounds: Bounds {
                origin: Point::default(),
                size,
            },
        };
        keys.push(key.clone());
        tiles.insert(key, tile);
        Ok(Some(tile))
    }

    // ids stay valid for the frames already read
    fn remove(&self, _: &AtlasKey) {}

    fn remove_where(&self, _: &mut dyn FnMut(&AtlasKey) -> bool) {}

    fn texture_bytes(&self, _: AtlasTextureId) -> usize {
        0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn meet(&self, other: &Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Rect {
            x,
            y,
            w: (self.right().min(other.right()) - x).max(0.),
            h: (self.bottom().min(other.bottom()) - y).max(0.),
        }
    }

    fn join(&self, other: &Rect) -> Rect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }
}

// the window runs at scale 1: scaled, device and logical pixels are the same
fn scaled(bounds: Bounds<ScaledPixels>) -> Rect {
    Rect {
        x: bounds.origin.x.0,
        y: bounds.origin.y.0,
        w: bounds.size.width.0,
        h: bounds.size.height.0,
    }
}

/// A filled or bordered box.
#[derive(Clone, Debug)]
struct Quad {
    rect: Rect,
    clip: Rect,
    fill: Option<Hsla>,
    border: Hsla,
    /// top, right, bottom, left
    border_widths: [f32; 4],
    radius: f32,
    order: u32,
}

/// Glyphs on one baseline with one size and colour.
#[derive(Clone, Debug)]
struct Text {
    text: String,
    ink: Rect,
    clip: Rect,
    /// pen position of the first glyph
    x: f32,
    baseline: f32,
    size: f32,
    weight: f32,
    color: Hsla,
    order: u32,
}

/// An element with an id and `.test_support()`.
#[derive(Clone, Debug)]
struct Node {
    id: String,
    button: bool,
    /// in the open dialog
    in_dialog: bool,
    rect: Rect,
    visible: bool,
}

/// What one frame painted, in window pixels.
#[derive(Clone, Debug, Default)]
struct Frame {
    width: f32,
    height: f32,
    quads: Vec<Quad>,
    texts: Vec<Text>,
    images: Vec<Rect>,
    /// solid inset shadows: the focus ring of a pressable
    rings: Vec<Rect>,
    nodes: Vec<Node>,
}

/// Reads each scene instead of drawing it.
struct Reader {
    tiles: Arc<Tiles>,
    text: Arc<Recorder>,
    out: Rc<RefCell<Frame>>,
}

impl Reader {
    fn read(&self, scene: &Painted, device: Size<DevicePixels>) -> Frame {
        let keys = self.tiles.keys.lock().unwrap();
        let chars = self.text.glyphs.lock().unwrap();
        let fonts = self.text.fonts.lock().unwrap();
        let mut frame = Frame {
            width: device.width.0 as f32,
            height: device.height.0 as f32,
            ..Frame::default()
        };
        for quad in &scene.quads {
            frame.quads.push(Quad {
                rect: scaled(quad.bounds),
                clip: scaled(quad.content_mask.bounds),
                fill: quad.background.as_solid().filter(|c| c.a > 0.),
                border: quad.border_color,
                border_widths: [
                    quad.border_widths.top.0,
                    quad.border_widths.right.0,
                    quad.border_widths.bottom.0,
                    quad.border_widths.left.0,
                ],
                radius: quad.corner_radii.top_left.0,
                order: quad.order,
            });
        }
        for shadow in scene.shadows.iter().filter(|s| s.inset.as_bool() && s.color.a == 1.) {
            frame.rings.push(scaled(shadow.bounds));
        }
        let mut glyphs = Vec::new();
        for sprite in &scene.monochrome_sprites {
            // the others are icons
            let AtlasKey::Glyph(params) = &keys[sprite.tile.tile_id.0 as usize] else {
                continue;
            };
            let raster = self.text.inner.glyph_raster_bounds(params).unwrap_or_default();
            let ink = scaled(sprite.bounds);
            let source = chars.get(&(params.font_id, params.glyph_id));
            glyphs.push(Text {
                text: source.map_or("\u{fffd}", |text| text.trim_end()).to_string(),
                x: ink.x - raster.origin.x.0 as f32 + params.subpixel_variant.x as f32 / 4.,
                baseline: ink.y - raster.origin.y.0 as f32,
                ink,
                clip: scaled(sprite.content_mask.bounds),
                size: params.font_size.into(),
                weight: fonts.get(&params.font_id).map_or(0., |f| f.weight.0),
                color: sprite.color,
                order: sprite.order,
            });
        }
        frame.images = scene.polychrome_sprites.iter().map(|s| scaled(s.bounds)).collect();
        frame.texts = lines(glyphs);
        frame
    }
}

/// Joins glyphs into runs of text.
fn lines(mut glyphs: Vec<Text>) -> Vec<Text> {
    let key = |g: &Text| {
        let c = g.color;
        (
            g.baseline.round() as i32,
            (g.size * 100.) as i32,
            [c.h, c.s, c.l, c.a].map(|v| (v * 1000.) as i32),
            [g.clip.x, g.clip.y, g.clip.w, g.clip.h].map(|v| v as i32),
        )
    };
    glyphs.sort_by(|a, b| key(a).cmp(&key(b)).then(a.x.total_cmp(&b.x)));
    let mut out: Vec<Text> = Vec::new();
    let mut last = None;
    for glyph in glyphs {
        let at = key(&glyph);
        if last == Some(at)
            && let Some(text) = out.last_mut()
        {
            let gap = glyph.ink.x - text.ink.right();
            if gap < glyph.size * 0.62 {
                if gap > glyph.size * 0.2 {
                    text.text.push(' ');
                }
                text.text.push_str(&glyph.text);
                text.ink = text.ink.join(&glyph.ink);
                text.order = text.order.max(glyph.order);
                continue;
            }
        }
        last = Some(at);
        out.push(glyph);
    }
    out.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x.total_cmp(&b.x)));
    out
}

impl PlatformHeadlessRenderer for Reader {
    fn render_scene_to_image(&mut self, scene: &Painted, size: Size<DevicePixels>) -> Result<image::RgbaImage> {
        *self.out.borrow_mut() = self.read(scene, size);
        Ok(image::RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _: &Painted, _: Size<DevicePixels>) -> Result<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.tiles.clone()
    }
}

// -- fixtures

/// What the test Hub folder holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setup {
    /// first run
    Empty,
    /// a 0.6.1 instance, an experimental one, a library, saves
    Full,
}

const SAVES: &[u8] = include_bytes!("pages/saves/fixture.db3");
/// Families GPUI tries by itself after a missing one.
const GPUI_FALLBACKS: [&str; 10] = [
    ".ZedMono",
    ".ZedSans",
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];
const SHA: &str = "4f2c9d1a7b3e5f60718293a4b5c6d7e8f9012345";

/// Songs of the shared library and its catalog.
// folder, catalog id, title, subtitle, levels, state
type Chart = (
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
    &'static [(&'static str, u8)],
    State,
);

#[derive(Clone, Copy, PartialEq)]
enum State {
    Local,
    /// the upstream copy differs
    Outdated,
    /// not downloaded
    Remote,
}

const FOUR: &[(&str, u8)] = &[("Easy", 3), ("Normal", 5), ("Hard", 7), ("Oni", 9)];
const FIVE: &[(&str, u8)] = &[("Easy", 3), ("Normal", 5), ("Hard", 7), ("Oni", 9), ("Edit", 10)];
const TITLE_JA: &str = "夏の終わりに君と見た花火がまだ胸の奥で鳴り止まないからもう一度だけ走り出す";

#[rustfmt::skip]
const CHARTS: &[Chart] = &[
    ("01 Pop/Adulation", Some("pop-adulation"), "Adulation", "KitsuneBeats feat. A Rather Long Artist Name And Friends", FIVE, State::Local),
    ("01 Pop/Natsu no Owari", Some("pop-natsu"), "Natsu no Owari ni Kimi to Mita Hanabi ga Mada Mune no Oku de Nariyamanai kara Mou Ichido", "東方Project アレンジ「幻想郷の四季」より", FIVE, State::Local),
    ("01 Pop/Outdated Song", Some("pop-outdated"), "Outdated Song", "", FOUR, State::Outdated),
    ("01 Pop/Pop Song 1", Some("pop-1"), "Pop Song 1", "", FOUR, State::Local),
    ("01 Pop/Pop Song 2", Some("pop-2"), "Pop Song 2", "Various Artists", FOUR, State::Remote),
    ("01 Pop/Pop Song 3", Some("pop-3"), "Pop Song 3", "", FOUR, State::Remote),
    ("02 Classical/Sonata", Some("sonata"), "Sonata No. 1", "", FOUR, State::Remote),
    ("S1 Dan-i Dojo/01. Dan 1", Some("dan-1"), "1. Dan", "", &[("Dan", 1)], State::Local),
    ("S2 Taiko Towers/Tower A", Some("tower-a"), "Tower of Drums", "", &[("Tower", 7)], State::Local),
    ("X2 Vault/Sealed", Some("vault-a"), "Sealed Memory", "", &[("Oni", 11), ("Edit", 12)], State::Local),
    ("My Charts/First Try", None, "First Try", "Me", &[("Hard", 7), ("Oni", 9)], State::Local),
    ("My Charts/Deep/Nested Chart", None, "Nested Chart", "Me", &[("Oni", 9)], State::Local),
];

fn write(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn write_charts(songs: &Path) {
    for (folder, id, title, subtitle, levels, _) in CHARTS.iter().filter(|c| c.5 != State::Remote) {
        let courses: String = levels
            .iter()
            .map(|(course, level)| format!("COURSE:{course}\nLEVEL:{level}\n#START\n1111,\n#END\n"))
            .collect();
        let text = format!("TITLE:{title}\nSUBTITLE:--{subtitle}\nBPM:120\nWAVE:song.ogg\n{courses}");
        write(&songs.join(folder).join("song.tja"), text);
        if let Some(id) = id {
            write(
                &songs.join(folder).join("uniqueID.json"),
                json!({ "id": id }).to_string(),
            );
        }
    }
    for (folder, title) in [
        ("01 Pop", "Pop"),
        ("S1 Dan-i Dojo", "Dan-i Dojo"),
        ("My Charts", "My Charts"),
    ] {
        write(
            &songs.join(folder).join("box.def"),
            format!(
                "#TITLE:{title}\n#GENRE:{title}\n#BOXEXPLANATION1:The first line\n#BOXEXPLANATION2:\n#BOXEXPLANATION3:\n\
                 #BOXCOLOR:#4A7FC1\n#BGCOLOR:#1D3F5C\n#FORECOLOR:#FFFFFF\n#BGTYPE:1\n#BOXTYPE:1\n#CUSTOMTAG:kept\n"
            ),
        );
    }
}

/// The catalog of [`CHARTS`]; `scanned` gives the hashes of the files on disk.
fn catalog(scanned: &[hub_model::types::ScannedSong]) -> Vec<SoundtrackEntry> {
    let entry = |(folder, id, title, subtitle, levels, state): &Chart| {
        let id = (*id)?;
        let folder = folder.replace('/', "\\");
        let on_disk = scanned.iter().find(|s| s.unique_id.as_deref() == Some(id));
        let hash = on_disk
            .filter(|_| *state == State::Local)
            .map_or("other", |s| s.tja_md5s[0].as_str());
        let levels: BTreeMap<_, _> = levels.iter().copied().collect();
        let makers: BTreeMap<_, _> = levels.keys().map(|course| (*course, "0auBSQ & Komi")).collect();
        let titles = if id == "pop-natsu" {
            json!({ "JA": TITLE_JA })
        } else {
            json!({})
        };
        let value = json!({
            "uniqueId": id, "tjaFolderPath": folder, "tjaFilesPath": [format!("{folder}\\song.tja")],
            "tjaGenreFolder": folder.split('\\').next(), "tjaMD5": hash, "chartSize": 12.4,
            "chartTitle": title, "chartTitles": titles, "chartSubtitle": subtitle,
            "chartDifficulties": levels, "chartMakers": makers,
            "chartAudioFilePath": format!("{folder}\\song.ogg"),
        });
        Some(serde_json::from_value(value).unwrap())
    };
    CHARTS.iter().filter_map(entry).collect()
}

fn write_instances(paths: &hub_core::HubPaths) {
    let root = paths.hub_root.clone().unwrap();
    let game = root.join("OpenTaiko-00000000-0000-4000-8000-000000000001");
    write(&game.join("version.json"), r#"{"version":"0.6.1.2"}"#);
    write(&game.join("Saves.db3"), SAVES);
    write(&game.join("docs").join("index.html"), "<h1>OpenTaiko</h1>");
    for n in 1..=3 {
        write(
            &game
                .join("Songs")
                .join("Local")
                .join(format!("Song {n}"))
                .join("song.tja"),
            format!("TITLE:Local {n}\nBPM:120\nCOURSE:Oni\nLEVEL:8\n#START\n#END\n"),
        );
    }
    let indev = root.join("OpenTaiko-00000000-0000-4000-8000-000000000002");
    write(&indev.join("version.json"), r#"{"version":"0.6.1.0"}"#);
    let list = json!({ "version": 1, "activeId": "a", "instances": [
        { "id": "a", "name": "OpenTaiko", "path": game, "channel": "stable", "experimental": null, "createdAt": "2026-01-01T00:00:00Z" },
        { "id": "b", "name": "OpenTaiko InDev for testing characters", "path": indev, "channel": "experimental",
          "experimental": { "kind": "indev", "branch": "0.6.1-skinning-characters", "label": "InDev 0.6.1", "sha": SHA },
          "createdAt": "2026-01-01T00:00:00Z" },
    ]});
    write(&paths.instances_file(), list.to_string());
}

// -- the app under test

/// The whole app in a headless window.
struct Hub {
    cx: HeadlessAppContext,
    window: WindowHandle<Root>,
    shell: Entity<Shell>,
    out: Rc<RefCell<Frame>>,
    _dir: tempfile::TempDir,
}

impl Hub {
    fn open(setup: Setup) -> Self {
        let text = recorder();
        let out: Rc<RefCell<Frame>> = Rc::default();
        let mut cx = {
            let (text, out) = (text.clone(), out.clone());
            HeadlessAppContext::with_platform(text.clone(), Arc::new(AppAssets), move || {
                Ok(Some(Box::new(Reader {
                    tiles: Arc::default(),
                    text: text.clone(),
                    out: out.clone(),
                }) as Box<dyn PlatformHeadlessRenderer>))
            })
        };
        cx.allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let store = cx.update(|cx| {
            let paths = hub_core::HubPaths::under(dir.path());
            if setup == Setup::Full {
                write_charts(&paths.global_songs().unwrap());
                write_instances(&paths);
            }
            // after the fixtures: the guard reads the instance list once
            Backend::new(paths, None).install(cx);
            crate::app::init(cx);
            cx.set_reduce_motion(true);
            let store = InstanceStore::global(cx);
            store.update(cx, |store, cx| {
                store.load_blocking();
                cx.notify();
            });
            store
        });
        let mut shell = None;
        let window = cx
            .open_window(size(px(MIN_SIZE.0), px(MIN_SIZE.1)), |window, cx| {
                let view = cx.new(|cx| Shell::new(window, cx));
                shell = Some(view.clone());
                cx.new(|cx| Root::new(view, window, cx))
            })
            .unwrap();
        cx.simulate_window_scale_factor_change(window.into(), 1.);
        let mut hub = Self {
            cx,
            window,
            shell: shell.unwrap(),
            out,
            _dir: dir,
        };
        if setup == Setup::Full {
            hub.wait("the instance version", |cx| {
                store.read(cx).version_read("a").is_some() && HomeTabs::from_store(cx) == HomeTabs::ALL
            });
        }
        hub
    }

    /// Runs until `ready`, for work on other threads.
    fn wait(&mut self, what: &str, mut ready: impl FnMut(&App) -> bool) {
        for _ in 0..2000 {
            self.cx.run_until_parked();
            if self.cx.update(|cx| ready(cx)) {
                self.cx.run_until_parked();
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("{what} did not finish");
    }

    fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let out = self
            .cx
            .update_window(self.window.into(), |_, window, cx| f(window, cx))
            .unwrap();
        self.cx.run_until_parked();
        out
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.act(|window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        });
    }

    fn point_at(&mut self, x: f32, y: f32) {
        let position = point(px(x), px(y));
        self.act(|window, cx| {
            window.render_frame(cx);
            let moved = MouseMoveEvent {
                position,
                ..MouseMoveEvent::default()
            };
            window.dispatch_event(moved.to_platform_input(), cx);
        });
    }

    /// The painted frame, once measured lists settled.
    fn frame(&mut self) -> Frame {
        for _ in 0..2 {
            self.act(|window, cx| window.render_frame(cx));
        }
        let nodes = self.act(|window, _| {
            window.render_to_image().unwrap();
            window
                .elements()
                .iter()
                .map(|e| Node {
                    id: e.path().last().map(|id| id.to_string()).unwrap_or_default(),
                    in_dialog: e.path().iter().any(|id| id == &ElementId::from("surface")),
                    button: e.role() == Some(gpui_kit::Role::Button) && e.disabled() != Some(true),
                    rect: scaled(e.bounds().scale(1.)),
                    visible: e.visible(),
                })
                .collect()
        });
        let mut frame = self.out.borrow().clone();
        frame.nodes = nodes;
        frame
    }

    fn close_layers(&mut self) {
        self.act(|window, cx| {
            window.close_all_dialogs(cx);
            window.clear_notifications(cx);
        });
        // they fade out first
        self.cx.advance_clock(Duration::from_secs(1));
        self.cx.run_until_parked();
    }

    /// Presses Tab until the focus comes round; the outline drawn at each stop.
    fn tab_through(&mut self) -> Vec<Rect> {
        self.point_at(0., 0.);
        let mut stops: Vec<Rect> = Vec::new();
        for _ in 0..150 {
            self.act(|window, cx| {
                window.press("tab", cx);
                window.render_frame(cx);
                window.render_to_image().unwrap();
            });
            let Some(ring) = self.out.borrow().focus_ring() else {
                continue;
            };
            if stops.first() == Some(&ring) {
                break;
            }
            stops.push(ring);
        }
        stops
    }

    /// Runs until an element whose id starts with `id` is laid out.
    fn wait_node(&mut self, id: &str) {
        for _ in 0..500 {
            if self.frame().nodes.iter().any(|n| n.id.starts_with(id)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let frame = self.frame();
        let texts: Vec<_> = frame.texts.iter().map(|t| t.text.as_str()).collect();
        let ids: Vec<_> = frame.nodes.iter().map(|n| n.id.as_str()).collect();
        panic!("{id} was not painted; ids {ids:?}, texts {texts:?}");
    }

    fn show(&mut self, tile: Tile) {
        let shell = self.shell.clone();
        self.act(|window, cx| shell.update(cx, |shell, cx| shell.select(tile, window, cx)));
        if tile == Tile::Songs {
            let songs = shell_songs(&mut self.cx, &self.shell);
            self.wait("the song scan", |cx| !songs.read(cx).scanning());
        }
    }

    fn home(&mut self) -> Entity<HomePage> {
        let shell = self.shell.clone();
        self.cx.update(|cx| shell.read(cx).home().unwrap().clone())
    }

    /// As if this release was fetched.
    fn set_release(&mut self, tag: &str) {
        let home = self.home();
        let release = GitHubRelease {
            tag_name: tag.into(),
            prerelease: false,
            draft: false,
            assets: Vec::new(),
        };
        self.act(|_, cx| {
            let overview = home.read(cx).overview().clone();
            overview.update(cx, |o, cx| o.set_latest(Some(release), cx));
        });
    }

    /// The song library with its catalog.
    fn songs(&mut self) -> Entity<SongsPage> {
        self.show(Tile::Songs);
        let songs = shell_songs(&mut self.cx, &self.shell);
        let list = catalog(&self.scan().songs);
        self.act(|_, cx| {
            songs.update(cx, |page, cx| {
                page.set_catalog(list);
                cx.notify();
            })
        });
        songs
    }

    fn scan(&mut self) -> hub_model::types::ScanResult {
        let (guard, songs) = self.cx.update(|cx| {
            let backend = crate::state::backend(cx);
            (backend.guard.clone(), backend.paths.global_songs().unwrap())
        });
        crate::runtime::block_on(
            async move { hub_core::scan::scan_songs(&guard, &songs, false, Arc::new(|_| {})).await },
        )
        .unwrap()
    }

    fn theme(&mut self, id: &str, dark: bool) {
        self.act(|_, cx| theme::apply(theme::theme_def(id), dark, cx));
    }

    fn locale(&mut self, code: &str) {
        self.act(|_, cx| assert!(i18n::set_locale(code, cx)));
    }
}

fn shell_songs(cx: &mut HeadlessAppContext, shell: &Entity<Shell>) -> Entity<SongsPage> {
    cx.update(|cx| shell.read(cx).songs().expect("the Songs page").clone())
}

// -- scenes

fn overview(hub: &mut Hub) {
    hub.show(Tile::Home);
    hub.click("home-tab-0");
}

fn select_instance(hub: &mut Hub, id: &'static str) {
    hub.act(|_, cx| {
        let store = InstanceStore::global(cx);
        let change = store.update(cx, |store, cx| store.set_active(id, cx));
        cx.spawn(async move |_| change.await).detach();
    });
    hub.wait("the selection", |cx| {
        let store = InstanceStore::global(cx).read(cx);
        store.active_id() == Some(id) && store.version_read(id).is_some()
    });
}

/// Opens a top collection; `search` keeps the others out of the way.
fn open_collection(hub: &mut Hub, folder: &'static str, search: &str) -> Entity<SongsPage> {
    let songs = hub.songs();
    if !search.is_empty() {
        hub.act(|_, cx| songs.update(cx, |page, cx| page.set_search(search.into(), cx)));
    }
    hub.act(|window, cx| {
        songs.update(cx, |page, cx| page.select_folder(folder.into(), window, cx));
        window.render_frame(cx);
    });
    let id = format!("collection-open-{folder}");
    let open = |hub: &mut Hub| {
        let rows = hub.frame();
        rows.nodes
            .iter()
            .any(|n| n.id.starts_with(&format!("song-row-{folder}")))
    };
    if !open(hub) {
        hub.act(|window, cx| {
            window.render_frame(cx);
            window.click(gpui_kit::SharedString::from(id), cx);
        });
    }
    songs
}

fn pick_song(hub: &mut Hub, folder: &'static str, key: &'static str) -> Entity<SongsPage> {
    let songs = open_collection(hub, folder, "");
    hub.act(|window, cx| songs.update(cx, |page, cx| page.select_entry(key, window, cx)));
    songs
}

fn stable_overview(hub: &mut Hub) {
    overview(hub);
    hub.set_release("0.6.1.2");
}

fn pick_build(hub: &mut Hub) {
    overview(hub);
    hub.act(|window, cx| {
        let picker = components::open_build_picker(window, cx, |_, _, _| Task::ready(()), |_, _| {});
        let options = vec![
            BuildOption::Indev {
                branch: "dev".into(),
                label: "InDev 0.6.1".into(),
            },
            BuildOption::Prerelease {
                tag: "0.6.1.0-rc2".into(),
                label: "0.6.1.0-rc2".into(),
            },
        ];
        picker.update(cx, |picker, _| picker.loaded(Some("0.6.0.83".into()), options));
    });
}

fn show_toasts(hub: &mut Hub) {
    stable_overview(hub);
    hub.act(|window, cx| {
        let args = [("error", i18n::t("errors.offline").to_string().into())];
        let failed = Toast::error(i18n::t_args("home.error.fetch_release", &args));
        push_toast(window, cx, failed.action(ToastAction::open_log_folder()));
        push_toast(window, cx, Toast::warning(i18n::t("home.error.already_downloading")));
        push_toast(window, cx, Toast::success(i18n::t("home.success.unzipping")));
    });
    // to the front one, which spreads the stack, then up to the error
    for front in [true, false] {
        let notes = hub.frame().nodes.into_iter().filter(|n| n.id == "notification");
        let mut notes: Vec<Rect> = notes.map(|n| n.rect).collect();
        notes.sort_by(|a, b| a.bottom().total_cmp(&b.bottom()));
        let to = notes[if front { notes.len() - 1 } else { 0 }];
        hub.point_at(to.x + to.w / 2., to.bottom() - 4.);
    }
}

fn outdated_hub(hub: &mut Hub) {
    stable_overview(hub);
    let shell = hub.shell.clone();
    hub.act(|window, cx| {
        let check = shell.read(cx).hub_version().unwrap().clone();
        check.update(cx, |check, cx| check.set_latest(Ok("9.9.9".into()), window, cx));
    });
}

fn hall_of_fame(hub: &mut Hub) {
    // a short title: the crown stays in view
    let songs = pick_song(hub, "01 Pop", "01 Pop/Outdated Song");
    hub.act(|_, cx| songs.update(cx, |page, cx| page.set_hof(cx)));
    hub.wait_node("songs-detail-crown");
    let frame = hub.frame();
    let crown = frame
        .nodes
        .iter()
        .find_map(|n| n.id.strip_prefix("songs-detail-crown-"));
    hub.click(("songs-detail-crown", crown.unwrap().parse::<usize>().unwrap()));
}

fn asset_table(hub: &mut Hub) {
    stable_overview(hub);
    hub.click("home-tab-1");
    let entry = |name: &str, folder: &str, version: &str| AssetInfo {
        name: name.into(),
        folder: folder.into(),
        version: version.into(),
        resolution: Some("1920x1080".into()),
        creator: Some("0auBSQ, Komi & cien".into()),
        size: 412.5,
        files_path: Vec::new(),
    };
    let catalog = AssetCatalog {
        skins: vec![
            entry("Open-World Memories", "owm", "0.6.1.0"),
            entry("Future Skin", "future", "0.7.0.0"),
        ],
        ..AssetCatalog::default()
    };
    let home = hub.home();
    hub.act(|_, cx| {
        let assets = home.read(cx).assets().unwrap().clone();
        assets.update(cx, |assets, cx| assets.set_catalog(catalog, cx));
    });
    hub.wait_node("asset-download-owm");
}

fn running_install(hub: &mut Hub) {
    stable_overview(hub);
    let home = hub.home();
    hub.act(|_, cx| {
        let instance = InstanceStore::active_instance(cx).unwrap();
        let log = vec![
                "  OpenTaiko.Core -> C:\\hub\\tmp\\ab12cd34\\s\\bin\\Release\\net8.0\\win-x64\\OpenTaiko.Core.dll"
                    .into();
                30
            ];
        let overview = home.read(cx).overview().clone();
        overview.update(cx, |o, cx| o.set_running(instance, Some(40.), log, cx));
    });
}

type Scene = (&'static str, Setup, fn(&mut Hub));

/// States of the pages.
const SCENES: &[Scene] = &[
    ("first-run", Setup::Empty, |hub| hub.show(Tile::Home)),
    ("songs-start", Setup::Empty, |hub| drop(hub.songs())),
    ("home-stable", Setup::Full, stable_overview),
    ("home-update", Setup::Full, |hub| {
        overview(hub);
        hub.set_release("0.7.0.0");
    }),
    ("home-indev", Setup::Full, |hub| {
        select_instance(hub, "b");
        overview(hub);
    }),
    ("home-running", Setup::Full, running_install),
    ("assets", Setup::Full, asset_table),
    ("hof", Setup::Full, hall_of_fame),
    ("docs", Setup::Full, |hub| {
        hub.click("home-tab-4");
        hub.wait_node("docs-open");
    }),
    ("saves", Setup::Full, |hub| {
        hub.click("home-tab-5");
        hub.wait_node("saves-row");
    }),
    ("build-picker", Setup::Full, pick_build),
    ("instance-manager", Setup::Full, |hub| hub.click("instance-manage")),
    ("songs-list", Setup::Full, |hub| {
        pick_song(hub, "01 Pop", "01 Pop/Natsu no Owari");
    }),
    ("songs-outdated", Setup::Full, |hub| {
        pick_song(hub, "01 Pop", "01 Pop/Outdated Song");
    }),
    ("songs-custom", Setup::Full, |hub| {
        pick_song(hub, "My Charts", "My Charts/First Try");
    }),
    ("songs-vault", Setup::Full, |hub| {
        open_collection(hub, "X2 Vault", "Sealed");
    }),
    ("songs-dan", Setup::Full, |hub| {
        open_collection(hub, "S1 Dan-i Dojo", "Dan");
    }),
    ("songs-folder", Setup::Full, |hub| {
        open_collection(hub, "My Charts", "");
        hub.wait_node("box-title");
    }),
    ("name-prompt", Setup::Full, |hub| {
        let songs = hub.songs();
        hub.act(|window, cx| songs.update(cx, |page, cx| page.new_folder(String::new(), window, cx)));
    }),
    ("confirm-delete", Setup::Full, |hub| {
        let songs = hub.songs();
        hub.act(|window, cx| songs.update(cx, |page, cx| page.delete_folder("My Charts", window, cx)));
    }),
    ("migration", Setup::Full, |hub| {
        hub.songs();
        hub.wait_node("songs-migrate-open-0");
        hub.click(("songs-migrate-open", 0usize));
        hub.wait_node("migrate-apply");
    }),
    ("tools", Setup::Full, |hub| hub.show(Tile::Tools)),
    ("secrets", Setup::Full, |hub| hub.show(Tile::Secrets)),
    ("information", Setup::Full, |hub| {
        hub.show(Tile::Information);
        hub.click("info-tab-2");
    }),
    ("links", Setup::Full, |hub| hub.show(Tile::Links)),
    ("themes", Setup::Full, |hub| hub.show(Tile::Themes)),
    ("toasts", Setup::Full, show_toasts),
    ("hub-outdated", Setup::Full, outdated_hub),
];

// -- checks

/// Locales with the longest words, and one without spaces.
const LOCALES: [&str; 5] = ["en", "de", "fr", "ru", "ja"];

/// One scene in one locale at the minimum size.
struct Shot {
    scene: &'static str,
    locale: &'static str,
    frame: Frame,
    /// what the Tab key reached, in order; one locale
    tabbed: Vec<Rect>,
}

/// Dialogs and toasts keep the text they were opened with: opened again for each locale.
const REOPENED: [&str; 3] = ["name-prompt", "confirm-delete", "toasts"];
/// One scene per kind of page, for the Tab key.
const TABBED: [&str; 11] = [
    "home-stable",
    "assets",
    "saves",
    "instance-manager",
    "songs-list",
    "tools",
    "secrets",
    "information",
    "links",
    "themes",
    "toasts",
];

/// Every scene in every locale, drawn once for all the checks.
fn shots() -> &'static [Shot] {
    static SHOTS: OnceLock<std::result::Result<Vec<Shot>, Vec<String>>> = OnceLock::new();
    let drawn = SHOTS.get_or_init(|| {
        test_support::switch_locale_alone();
        let before = hub_i18n::locale();
        // the test runner's own limit, when one is set
        let limit = std::env::var("RUST_TEST_THREADS").ok().and_then(|n| n.parse().ok());
        let threads = limit.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
        // the locale is process-wide: the threads change it together
        let (step, done) = (Barrier::new(threads), Mutex::new((Vec::new(), Vec::new())));
        hub_i18n::set_locale(LOCALES[0]);
        std::thread::scope(|scope| {
            for first in 0..threads {
                let (step, done) = (&step, &done);
                scope.spawn(move || draw(SCENES.iter().skip(first).step_by(threads), step, done));
            }
        });
        hub_i18n::set_locale(before);
        let (mut shots, broken) = done.into_inner().unwrap();
        shots.sort_by_key(|shot: &Shot| shot.scene);
        if broken.is_empty() { Ok(shots) } else { Err(broken) }
    });
    drawn
        .as_ref()
        .unwrap_or_else(|broken| panic!("scenes that did not open or draw: {broken:?}"))
}

/// Opens some scenes, then draws them in each locale. A scene that panics is noted and left
/// out: its thread has to reach every barrier.
fn draw<'a>(scenes: impl Iterator<Item = &'a Scene>, step: &Barrier, done: &Mutex<(Vec<Shot>, Vec<String>)>) {
    let guarded = |scene: &str, work: &mut dyn FnMut()| {
        let ok = catch_unwind(AssertUnwindSafe(work)).is_ok();
        if !ok {
            done.lock().unwrap().1.push(scene.to_string());
        }
        ok
    };
    let mut hubs = Vec::new();
    for (scene, setup, run) in scenes {
        guarded(scene, &mut || {
            let mut hub = Hub::open(*setup);
            hub.theme("legacy", true);
            run(&mut hub);
            hubs.push((*scene, run, hub));
        });
    }
    for locale in LOCALES {
        step.wait();
        hub_i18n::set_locale(locale);
        step.wait();
        hubs.retain_mut(|(scene, run, hub)| {
            guarded(scene, &mut || {
                hub.locale(locale);
                if REOPENED.contains(scene) {
                    hub.close_layers();
                    run(hub);
                }
                let frame = hub.frame();
                let walk = locale == LOCALES[0] && TABBED.contains(scene);
                let tabbed = if walk { hub.tab_through() } else { Vec::new() };
                done.lock().unwrap().0.push(Shot {
                    scene,
                    locale,
                    frame,
                    tabbed,
                });
            })
        });
    }
}

fn shot(scene: &str, locale: &str) -> &'static Frame {
    &shots()
        .iter()
        .find(|shot| shot.scene == scene && shot.locale == locale)
        .unwrap()
        .frame
}

/// Runs `check` on every shot; the problems name their scene and locale.
fn check_shots(check: impl Fn(&Shot, &mut Vec<String>)) {
    let mut all = Vec::new();
    for shot in shots() {
        let mut found = Vec::new();
        check(shot, &mut found);
        let place = |problem| format!("{} {}: {problem}", shot.scene, shot.locale);
        all.extend(found.into_iter().map(place));
    }
    report(all);
}

/// Fails with one line per problem.
fn report(problems: Vec<String>) {
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

fn holds(outer: &Rect, x: f32, y: f32) -> bool {
    outer.x <= x && x <= outer.right() && outer.y <= y && y <= outer.bottom()
}

impl Quad {
    fn is_opaque(&self) -> bool {
        self.fill.is_some_and(|c| c.a > 0.9)
    }

    fn is_control(&self) -> bool {
        self.is_opaque() && self.rect.h > 14. && self.rect.h < 60. && self.rect.w > 14. && self.rect.w < 400.
    }
}

impl Frame {
    /// Paint order of the dialog overlay; below it nothing is checked.
    fn front(&self) -> u32 {
        self.quads
            .iter()
            .filter(|q| q.rect.w >= self.width - 1. && q.rect.h >= self.height - 60.)
            .filter(|q| q.fill.is_some_and(|c| c.a > 0.2 && c.a < 0.99))
            .map(|q| q.order)
            .max()
            .unwrap_or(0)
    }

    /// Texts of the front layer that no opaque box covers.
    fn shown_texts(&self) -> Vec<&Text> {
        let front = self.front();
        self.texts
            .iter()
            .filter(|t| t.order >= front && t.color.a > 0.)
            .filter(|t| {
                let (x, y) = (t.ink.x + t.ink.w / 2., t.ink.y + t.ink.h / 2.);
                !self
                    .quads
                    .iter()
                    .any(|q| q.is_opaque() && q.order > t.order && holds(&q.rect.meet(&q.clip), x, y))
            })
            .collect()
    }

    /// Box of the focused element, from the outline around it.
    fn focus_ring(&self) -> Option<Rect> {
        let buttons = self
            .quads
            .iter()
            .filter(|q| q.border_widths == [3.; 4] && q.border.a > 0.);
        let mut inner = buttons.map(|q| Rect {
            x: q.rect.x + 3.,
            y: q.rect.y + 3.,
            w: q.rect.w - 6.,
            h: q.rect.h - 6.,
        });
        self.rings.first().copied().or(inner.next_back())
    }

    /// The smallest box a text starts in.
    fn box_of(&self, text: &Text) -> Option<&Quad> {
        let (x, y) = (text.ink.x + 2., text.ink.y + text.ink.h / 2.);
        let under = || {
            self.quads
                .iter()
                .filter(|q| q.order <= text.order && holds(&q.rect.meet(&q.clip), x, y))
        };
        let ground = under().filter(|q| q.is_opaque()).map(|q| q.order).max().unwrap_or(0);
        under()
            .filter(|q| q.order >= ground && q.rect.w > 12. && q.rect.h > 10.)
            .filter(|q| q.fill.is_some() || q.border_widths.iter().any(|w| *w > 0.))
            .min_by(|a, b| (a.rect.w * a.rect.h).total_cmp(&(b.rect.w * b.rect.h)))
    }

    fn text(&self, wanted: &str) -> &Text {
        self.texts
            .iter()
            .find(|t| t.text == wanted)
            .unwrap_or_else(|| panic!("no text {wanted:?}"))
    }
}

#[test]
fn text_stays_inside_its_box() {
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        for text in frame.shown_texts() {
            let mut add = |what: &str, limit: f32| {
                let (name, right) = (&text.text, text.ink.right());
                problems.push(format!("{name:?} {what}, ends at {right}, limit {limit}"));
            };
            if text.ink.right() > text.clip.right() + 1. {
                add("is cut", text.clip.right());
            } else if let Some(quad) = frame.box_of(text)
                && text.ink.right() > quad.rect.right() + 1.
            {
                add("leaves its box", quad.rect.right());
            }
        }
    });
}

#[test]
fn text_does_not_overlap() {
    // toasts stack on purpose
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        if shot.scene == "toasts" {
            return;
        }
        let texts = frame.shown_texts();
        for (i, a) in texts.iter().enumerate() {
            for b in &texts[i + 1..] {
                let both = a.ink.meet(&b.ink);
                let least = (a.ink.w * a.ink.h).min(b.ink.w * b.ink.h);
                if both.w > 2. && both.h > 2. && both.w * both.h > least * 0.12 {
                    problems.push(format!("{:?} over {:?}", a.text, b.text));
                }
            }
        }
        let front = frame.front();
        for text in frame.texts.iter().filter(|t| t.order >= front) {
            let covered = frame.quads.iter().filter(|q| q.is_control() && q.order > text.order);
            for quad in covered {
                let both = text.ink.meet(&quad.rect);
                if both.w > 2. && both.h > 2. {
                    problems.push(format!("{:?} is under {:?}", text.text, quad.rect));
                }
            }
        }
    });
}

#[test]
fn button_labels_are_whole() {
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        for text in frame.shown_texts().into_iter().filter(|t| t.text.ends_with('…')) {
            if frame.box_of(text).is_some_and(Quad::is_control) {
                problems.push(format!("{:?}", text.text));
            }
        }
    });
}

#[test]
fn song_levels_sit_under_their_course() {
    let frame = shot("songs-list", "en");
    let middle = |t: &Text| t.ink.x + t.ink.w / 2.;
    let mut problems = Vec::new();
    for (course, level) in [("EZ", "3"), ("NM", "5"), ("HD", "7"), ("EX", "9")] {
        let head = middle(frame.text(course));
        // cells only: the panel shows levels too
        let cells = frame.texts.iter().filter(|t| t.text == level && t.weight == 700.);
        for cell in cells.filter(|t| (middle(t) - head).abs() > 2.) {
            problems.push(format!("{level} at {}, {course} at {head}", middle(cell)));
        }
    }
    report(problems);
}

#[test]
fn the_song_library_fits_the_window() {
    let mut problems = Vec::new();
    for scene in ["songs-list", "songs-custom", "songs-vault", "songs-dan", "songs-folder"] {
        let frame = shot(scene, "en");
        let panel = |q: &&Quad| q.is_opaque() && q.rect.w > 300. && q.rect.w < frame.width && q.rect.h > 200.;
        assert!(frame.quads.iter().any(|q| panel(&q)), "{scene}: no panel");
        for quad in frame.quads.iter().filter(panel) {
            // cut by its own scroll area: fine
            if quad.rect.bottom() > frame.height && quad.clip.bottom() >= frame.height {
                problems.push(format!("{scene}: a panel ends at {}", quad.rect.bottom()));
            }
        }
    }
    problems.dedup();
    report(problems);
}

#[test]
fn tool_pictures_fit_their_frame() {
    let frame = shot("tools", "en");
    let mut problems = Vec::new();
    // the page background is a picture too
    let pictures: Vec<_> = frame.images.iter().filter(|r| r.w < frame.width / 2.).collect();
    assert!(!pictures.is_empty(), "no picture was drawn");
    for picture in pictures {
        let framed = frame
            .quads
            .iter()
            .any(|q| q.fill.is_some_and(|c| c.l == 0. && c.a < 0.6) && q.rect.meet(picture) == *picture);
        if !framed {
            problems.push(format!("{picture:?}"));
        }
    }
    report(problems);
}

#[test]
fn buttons_keep_their_size() {
    use crate::theme::{ButtonKind, HubTheme};
    let hub = HubTheme::new(theme::theme_def("legacy"), true);
    let fills =
        [ButtonKind::Blue, ButtonKind::Green, ButtonKind::Gray, ButtonKind::Red].map(|kind| hub.button(kind).bg);
    let seen = Cell::new(0);
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        for node in frame.nodes.iter().filter(|n| n.button) {
            // round corners: active tabs and tiles have the same fill
            let filled =
                |q: &&Quad| q.rect == node.rect && q.radius == 8. && q.fill.is_some_and(|fill| fills.contains(&fill));
            if !frame.quads.iter().any(|q| filled(&q)) {
                continue;
            }
            seen.set(seen.get() + 1);
            if node.rect.h != 28. || node.rect.w < 40. {
                problems.push(format!("{} {:?}", node.id, node.rect));
            }
        }
    });
    // several on most scenes
    assert!(seen.get() > shots().len(), "{} buttons", seen.get());
}

#[test]
fn table_cells_sit_under_their_title() {
    // scene, then a column title and a text of its first row
    const COLUMNS: [(&str, &str, &str); 12] = [
        ("instance-manager", "instances.col.name", "OpenTaiko"),
        ("instance-manager", "instances.col.channel", "Stable"),
        ("instance-manager", "instances.col.version", "0.6.1.2"),
        ("saves", "saves.col.player", "Alice"),
        ("saves", "saves.col.player", "Bob"),
        ("saves", "saves.col.uid", "01234567"),
        ("assets", "assets.col.asset", "Open-World Memories"),
        ("assets", "assets.col.resolution", "1920x1080"),
        ("assets", "assets.col.size", "413 MB"),
        ("hof", "hof.col.player", "0auBSQ"),
        ("hof", "hof.col.status", "Clear"),
        ("hof", "hof.col.good", "1100"),
    ];
    shots();
    // the titles are translated here
    test_support::hold_locale();
    let mut problems = Vec::new();
    for (scene, title, cell) in COLUMNS {
        let texts = shot(scene, "en").shown_texts();
        let title = hub_i18n::t(title);
        let x = |wanted: &str| {
            texts
                .iter()
                // a wide gap inside a number reads as a space
                .rfind(|t| t.text.replace(' ', "") == wanted.replace(' ', ""))
                .unwrap_or_else(|| panic!("{scene}: no {wanted}"))
                .x
        };
        if (x(&title) - x(cell)).abs() > 1. {
            problems.push(format!("{scene}: {title} at {}, {cell} at {}", x(&title), x(cell)));
        }
    }
    report(problems);
}

#[test]
fn dialogs_are_centred() {
    let seen = Cell::new(0);
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        for dialog in frame.nodes.iter().filter(|n| n.id == "surface") {
            seen.set(seen.get() + 1);
            let r = dialog.rect;
            let off = (r.x + r.w / 2. - frame.width / 2., r.y + r.h / 2. - frame.height / 2.);
            if off.0.abs() > 1. || off.1.abs() > 1. {
                problems.push(format!("off by {off:?}"));
            }
        }
    });
    // hall of fame, build picker, instance manager, new folder, delete, migration
    assert_eq!(seen.get(), 6 * LOCALES.len());
}

#[test]
fn every_page_was_walked_with_tab() {
    let walked: Vec<_> = shots().iter().filter(|s| s.tabbed.len() > 2).map(|s| s.scene).collect();
    let mut wanted = TABBED;
    wanted.sort();
    assert_eq!(walked, wanted);
}

#[test]
fn tab_reaches_every_button_in_reading_order() {
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        let tabbed = &shot.tabbed;
        if tabbed.is_empty() {
            return;
        }
        // behind a dialog nothing takes the focus
        let dialog = frame.nodes.iter().any(|n| n.in_dialog);
        let stop = |node: &Node| {
            tabbed
                .iter()
                .position(|r| (r.x - node.rect.x).abs() < 2. && (r.y - node.rect.y).abs() < 2.)
        };
        let mut last: HashMap<&str, (usize, &str)> = HashMap::new();
        // top to bottom, then left to right
        let wanted = || {
            let shown = frame.nodes.iter().filter(|n| n.button && n.visible);
            // the x of a notification comes with the mouse only
            shown.filter(|n| n.in_dialog == dialog && (shot.scene != "toasts" || n.id != "close"))
        };
        // the walk starts where the scene left the focus
        let start = wanted().find_map(stop).unwrap_or(0);
        for node in wanted() {
            let Some(at) = stop(node).map(|at| (at + tabbed.len() - start) % tabbed.len()) else {
                problems.push(format!("{} is never reached", node.id));
                continue;
            };
            let group = node.id.rsplit_once('-').map_or(node.id.as_str(), |(group, _)| group);
            if let Some((before, id)) = last.insert(group, (at, &node.id))
                && before > at
            {
                problems.push(format!("{} comes before {id}", node.id));
            }
        }
    });
}

#[test]
fn hovered_notifications_show_the_error_buttons() {
    check_shots(|shot, problems| {
        let frame = &shot.frame;
        if shot.scene != "toasts" {
            return;
        }
        for id in ["toast-action", "toast-copy", "close"] {
            let Some(button) = frame.nodes.iter().find(|n| n.id == id && n.visible) else {
                problems.push(format!("no {id}"));
                continue;
            };
            let over = |n: &&Node| {
                let both = n.rect.meet(&button.rect);
                n.id == "notification" && both.w > 0. && both.h > 0.
            };
            let window = Rect {
                w: frame.width,
                h: frame.height,
                ..Rect::default()
            };
            if frame.nodes.iter().filter(over).count() != 1 || button.rect.meet(&window) != button.rect {
                problems.push(format!("{id} {:?}", button.rect));
            }
        }
    });
}

#[test]
fn badges_hug_their_text() {
    let frame = shot("instance-manager", "en");
    let text = frame.text("Active");
    let quad = frame.box_of(text).unwrap();
    assert!(quad.rect.w < text.ink.w + 24., "{:?} around {:?}", quad.rect, text.ink);
}

#[test]
fn every_font_asked_for_exists() {
    shots();
    let mut missing = recorder().missing.lock().unwrap().clone();
    // gpui-kit asks for one that never exists
    missing.retain(|family| !GPUI_FALLBACKS.contains(&family.as_str()) && !family.starts_with("gpui-kit-"));
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "{missing:?}");
}

/// WCAG contrast ratio of two opaque colours.
fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (theme::luminance(a), theme::luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn theme_text_is_readable() {
    use crate::theme::{ButtonKind, HubTheme};
    // lowest value the themes were made with
    const LEAST: f32 = 3.;
    let mut problems = Vec::new();
    for def in hub_model::themes::themes() {
        for dark in [false, true] {
            let hub = HubTheme::new(def.clone(), dark);
            let mut pairs = vec![
                ("text", hub.text(), hub.card_bg()),
                ("link", hub.anchor(), hub.card_bg()),
                ("active tab", hub.active_text(), hub.active_bg()),
                ("tab hover", hub.tonal_primary().1, hub.tonal_primary().0),
            ];
            for kind in [ButtonKind::Blue, ButtonKind::Green, ButtonKind::Gray, ButtonKind::Red] {
                let style = hub.button(kind);
                pairs.push(("button", style.text, style.bg));
                pairs.push(("button hover", style.text, style.hover));
            }
            for (name, text, ground) in pairs {
                let ratio = contrast_ratio(text, ground);
                if ratio < LEAST {
                    problems.push(format!("{} dark={dark} {name}: {ratio:.2}", def.id));
                }
            }
        }
    }
    report(problems);
}
