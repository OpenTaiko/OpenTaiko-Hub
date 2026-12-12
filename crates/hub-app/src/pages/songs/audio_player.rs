//! Song preview player.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui_kit::{
    AsyncWindowContext, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        Icon, h_flex,
        slider::{Slider, SliderEvent, SliderState},
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use hub_model::{
    repos::{SOUNDTRACK_REPO, raw_url},
    titles::{localized_subtitle, localized_title},
    types::SoundtrackEntry,
};

use crate::{
    audio::{AudioData, LoadError, TrackState, audio},
    components::{Toast, push_toast},
    errors::error_toast,
    i18n::{t, t_args},
    runtime,
    theme::{HubThemeExt as _, rgb},
};

/// How often the position is shown while playing.
const POLL: Duration = Duration::from_millis(150);
/// Seconds an arrow key moves.
const KEY_STEP: f64 = 5.;

/// What to play for one song.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SongAudio {
    /// catalog entry: plays its preview and shows its localized title
    pub catalog: Option<Arc<SoundtrackEntry>>,
    /// shown without a catalog entry
    pub title: String,
    pub subtitle: Option<String>,
    /// the installed chart's own audio file
    pub local: Option<PathBuf>,
}

/// What the engine was given.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Preview(String),
    Local(PathBuf),
}

/// `m:ss`, `...` for an unknown time.
pub fn format_time(secs: f64) -> String {
    if !secs.is_finite() {
        return "...".into();
    }
    let secs = secs.max(0.);
    let minutes = (secs / 60.).floor() as u64;
    let seconds = (secs % 60.).floor() as u64;
    format!("{minutes}:{seconds:02}")
}

/// The player.
pub struct AudioPlayer {
    song: Option<SongAudio>,
    /// the preview that could not be played, so the file on disk plays instead
    preview_failed: Option<String>,
    /// source the engine holds under `track`
    loaded: Option<Source>,
    track: u64,
    paused: bool,
    time: f64,
    duration: f64,
    /// a preview is being fetched; a click cancels it
    fetching: bool,
    dragging: bool,
    slider: Entity<SliderState>,
    fetch: Option<Task<()>>,
    poll: Option<Task<()>>,
    _subscription: Subscription,
}

impl AudioPlayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.01));
        let subscription = cx.subscribe_in(
            &slider,
            window,
            |this: &mut Self, _, event: &SliderEvent, _, cx| match event {
                SliderEvent::Change(value) => {
                    this.dragging = true;
                    this.seek(f64::from(value.end()), cx);
                }
                SliderEvent::Release(value) => {
                    this.dragging = false;
                    this.seek(f64::from(value.end()), cx);
                }
            },
        );
        Self {
            song: None,
            preview_failed: None,
            loaded: None,
            track: 0,
            paused: true,
            time: 0.,
            duration: 0.,
            fetching: false,
            dragging: false,
            slider,
            fetch: None,
            poll: None,
            _subscription: subscription,
        }
    }

    /// The song to play; None stops playback.
    pub fn set_song(&mut self, song: Option<SongAudio>, window: &mut Window, cx: &mut Context<Self>) {
        if song == self.song {
            return;
        }
        let before = self.source();
        self.song = song;
        if self.source() != before {
            self.reset(window, cx);
        }
        cx.notify();
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Seconds played and the length (0 when unknown).
    pub fn times(&self) -> (f64, f64) {
        (self.time, self.duration)
    }

    fn preview_url(&self) -> Option<String> {
        let entry = self.song.as_ref()?.catalog.as_ref()?;
        Some(raw_url(&SOUNDTRACK_REPO, &entry.chart_audio_file_path))
    }

    fn local(&self) -> Option<PathBuf> {
        self.song.as_ref()?.local.clone()
    }

    /// The preview unless it failed, else the file on disk.
    fn source(&self) -> Option<Source> {
        match self.preview_url() {
            Some(url) if self.preview_failed.as_ref() != Some(&url) => Some(Source::Preview(url)),
            _ => self.local().map(Source::Local),
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_engine();
        self.fetch = None;
        self.poll = None;
        self.fetching = false;
        self.paused = true;
        self.time = 0.;
        self.duration = 0.;
        self.sync_slider(window, cx);
    }

    fn stop_engine(&mut self) {
        if self.loaded.take().is_some() {
            audio().stop(self.track);
        }
    }

    /// Play or pause (old `TogglePlay`).
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fetching {
            self.cancel_fetch(cx);
            return;
        }
        if !self.paused {
            audio().pause(self.track);
            self.paused = true;
            cx.notify();
            return;
        }
        let Some(source) = self.source() else {
            return;
        };
        let held = self.loaded.as_ref() == Some(&source)
            && audio()
                .status(self.track)
                .is_some_and(|s| !matches!(s.state, TrackState::Failed(_)));
        if held {
            audio().play(self.track);
            self.paused = false;
            self.start_poll(window, cx);
            cx.notify();
            return;
        }
        self.start(source, window, cx);
    }

    /// Drops the preview download; its result is ignored.
    fn cancel_fetch(&mut self, cx: &mut Context<Self>) {
        self.fetch = None;
        self.fetching = false;
        self.paused = true;
        cx.notify();
    }

    fn start(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_engine();
        self.track = audio().new_track();
        match source {
            Source::Preview(url) => {
                // shows Pause while it downloads
                self.fetching = true;
                self.paused = false;
                let fetch_url = url.clone();
                self.fetch = Some(runtime::spawn_on_window(
                    window,
                    cx,
                    async move { hub_core::http::get_bytes(&fetch_url).await },
                    move |this, result, window, cx| {
                        this.fetching = false;
                        // the song changed meanwhile
                        if this.source() != Some(Source::Preview(url.clone())) {
                            return;
                        }
                        match result.unwrap_or_else(|panic| Err(panic.to_string().into())) {
                            Ok(bytes) => {
                                let hint = url.rsplit('.').next().map(str::to_lowercase);
                                let data = AudioData::Bytes {
                                    bytes: bytes.into(),
                                    hint,
                                };
                                this.play_data(Source::Preview(url), data, window, cx);
                            }
                            Err(error) => {
                                log::warn!("Could not fetch the preview {url}: {error}");
                                this.preview_failed(window, cx);
                            }
                        }
                        cx.notify();
                    },
                ));
                cx.notify();
            }
            Source::Local(path) => {
                let data = AudioData::File(path.clone());
                self.play_data(Source::Local(path), data, window, cx);
            }
        }
    }

    fn play_data(&mut self, source: Source, data: AudioData, window: &mut Window, cx: &mut Context<Self>) {
        audio().load(self.track, data, true);
        self.loaded = Some(source);
        self.paused = false;
        self.time = 0.;
        self.start_poll(window, cx);
        cx.notify();
    }

    /// The preview could not play: the song on disk plays instead (old `PreviewFailed`).
    fn preview_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loaded = None;
        self.paused = true;
        let Some(url) = self.preview_url() else {
            return;
        };
        let Some(local) = self.local() else {
            return;
        };
        self.preview_failed = Some(url);
        self.start(Source::Local(local), window, cx);
    }

    /// A local file could not play.
    fn local_failed(&self, path: &std::path::Path, error: &LoadError, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let toast = match error {
            LoadError::Missing => Toast::error(t_args("songs.error.audio_missing", &[("name", name.into())]))
                .details(path.display().to_string()),
            other => error_toast("songs.error.audio_failed", &other.to_string().into()),
        };
        push_toast(window, cx, toast);
    }

    fn seek(&mut self, secs: f64, cx: &mut Context<Self>) {
        if self.duration <= 0. {
            self.time = 0.;
            return;
        }
        self.time = secs.clamp(0., self.duration);
        if self.loaded.is_some() {
            audio().seek(self.track, Duration::from_secs_f64(self.time));
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.duration <= 0. || event.keystroke.modifiers.modified() {
            return;
        }
        let target = match event.keystroke.key.as_str() {
            "left" | "down" => self.time - KEY_STEP,
            "right" | "up" => self.time + KEY_STEP,
            "home" => 0.,
            "end" => self.duration,
            _ => return,
        };
        cx.stop_propagation();
        self.seek(target, cx);
        self.sync_slider(window, cx);
    }

    fn sync_slider(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (time, max) = (self.time as f32, self.duration.max(0.) as f32);
        self.slider.update(cx, |slider, cx| {
            slider.set_max(if max > 0. { max } else { 1. }, window, cx);
            slider.set_value(time, window, cx);
        });
    }

    fn start_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll = Some(cx.spawn_in(
            window,
            async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| loop {
                cx.background_executor().timer(POLL).await;
                let keep = this
                    .update_in(cx, |this, window, cx| this.tick(window, cx))
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            },
        ));
    }

    /// Reads the engine; false once nothing more will change.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(source) = self.loaded.clone() else {
            return false;
        };
        let Some(status) = audio().status(self.track) else {
            // another player took the device
            self.loaded = None;
            self.paused = true;
            cx.notify();
            return false;
        };
        match status.state {
            TrackState::Loading => true,
            TrackState::Failed(error) => {
                self.loaded = None;
                self.paused = true;
                match (&source, &error) {
                    (_, LoadError::Device(_)) => push_toast(
                        window,
                        cx,
                        error_toast("songs.error.audio_failed", &error.to_string().into()),
                    ),
                    (Source::Preview(_), _) => {
                        log::warn!("The preview could not play: {error}");
                        self.preview_failed(window, cx);
                    }
                    (Source::Local(path), _) => self.local_failed(path, &error, window, cx),
                }
                cx.notify();
                false
            }
            TrackState::Ready => {
                self.duration = status.duration.map_or(0., |d| d.as_secs_f64());
                if !self.dragging {
                    self.time = status.position.as_secs_f64();
                }
                self.paused = status.paused;
                self.sync_slider(window, cx);
                cx.notify();
                !status.paused
            }
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop_engine();
    }
}

impl Render for AudioPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let locale = Some(hub_i18n::locale());
        let (title, subtitle) = match &self.song {
            Some(SongAudio {
                catalog: Some(entry), ..
            }) => (localized_title(entry, locale), localized_subtitle(entry, locale)),
            Some(song) => (song.title.clone(), song.subtitle.clone().unwrap_or_default()),
            None => (String::new(), String::new()),
        };
        let icon_color = if hub.is_dark() { rgb(0x2E2E2E) } else { rgb(0xFFFFFF) };
        let label: SharedString = if self.paused {
            t("player.play")
        } else {
            t("player.pause")
        };
        let play = div()
            .id("audio-play")
            .flex_none()
            .size(px(40.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x73C1FC))
            .hover(|s| s.bg(rgb(0xB0DDFF)))
            .active(|s| s.bg(rgb(0x3BA5F7)))
            .cursor_pointer()
            .child(
                Icon::new(if self.paused { IconName::Play } else { IconName::Pause })
                    .size(px(20.))
                    .text_color(icon_color),
            )
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .test_support();
        let duration = if self.duration > 0. {
            format_time(self.duration)
        } else {
            "--:--".into()
        };
        let slider = div()
            .id("audio-position")
            .flex_1()
            .min_w_0()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
            .child(
                Slider::new(&self.slider)
                    .accessibility_label(t("player.position"))
                    .disabled(self.duration <= 0.),
            )
            .test_support();
        let _ = window;
        h_flex()
            .id("audio-player")
            .w_full()
            .items_center()
            .gap_4()
            .py(px(8.))
            .pl(px(8.))
            .pr(px(16.))
            .rounded(px(32.))
            .child(play)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(div().truncate().font_weight(FontWeight::BOLD).child(title))
                    .child(div().truncate().text_size(px(12.)).child(subtitle))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_size(px(11.)).child(format_time(self.time)))
                            .child(slider)
                            .child(div().text_size(px(11.)).child(duration)),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    #[test]
    fn times_read_like_before() {
        assert_eq!(format_time(0.), "0:00");
        assert_eq!(format_time(9.9), "0:09");
        assert_eq!(format_time(75.), "1:15");
        assert_eq!(format_time(f64::NAN), "...");
    }

    #[gpui::test]
    fn a_song_without_audio_does_not_play(cx: &mut TestAppContext) {
        let (handle, player) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| AudioPlayer::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            player.update(cx, |p, cx| {
                p.set_song(
                    Some(SongAudio {
                        title: "Own chart".into(),
                        subtitle: Some("me".into()),
                        ..Default::default()
                    }),
                    window,
                    cx,
                )
            });
            window.render_frame(cx);
            assert!(window.find("audio-player").visible());
            window.click("audio-play", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(player.read_with(cx, |p, _| p.is_paused()));
        assert_eq!(player.read_with(cx, |p, _| p.times()), (0., 0.));
    }

    #[gpui::test]
    fn a_click_during_the_download_cancels_it(cx: &mut TestAppContext) {
        let (handle, player) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| AudioPlayer::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            player.update(cx, |p, _| {
                // mid download, as start leaves it
                p.fetching = true;
                p.paused = false;
                p.fetch = Some(Task::ready(()));
            });
            window.render_frame(cx);
            window.click("audio-play", cx);
        })
        .unwrap();
        cx.run_until_parked();
        player.read_with(cx, |p, _| {
            assert!(p.is_paused());
            assert!(!p.fetching && p.fetch.is_none() && p.loaded.is_none());
        });
    }

    #[gpui::test]
    fn the_preview_comes_first_and_a_failed_one_hands_over(cx: &mut TestAppContext) {
        let (handle, player) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| AudioPlayer::new(window, cx)));
        let entry: SoundtrackEntry = serde_json::from_value(serde_json::json!({
            "uniqueId": "x",
            "tjaFolderPath": "Pop\\Song",
            "tjaFilesPath": [],
            "tjaGenreFolder": "Pop",
            "tjaMD5": "",
            "chartSize": 1.0,
            "chartTitle": "Song",
            "chartDifficulties": {},
            "chartMakers": {},
            "chartAudioFilePath": "Pop/Song/song.ogg"
        }))
        .expect("catalog entry");
        let local = PathBuf::from("song.ogg");
        cx.update_window(handle.into(), |_, window, cx| {
            player.update(cx, |p, cx| {
                p.set_song(
                    Some(SongAudio {
                        catalog: Some(Arc::new(entry)),
                        local: Some(local.clone()),
                        ..Default::default()
                    }),
                    window,
                    cx,
                );
                let url = raw_url(&SOUNDTRACK_REPO, "Pop/Song/song.ogg");
                assert_eq!(p.source(), Some(Source::Preview(url.clone())));
                p.preview_failed = Some(url);
                assert_eq!(p.source(), Some(Source::Local(local.clone())));
            });
        })
        .unwrap();
    }
}
