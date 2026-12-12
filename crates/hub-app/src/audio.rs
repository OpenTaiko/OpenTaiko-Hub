//! Audio playback (rodio) on a thread of its own; one track plays at a time.

use std::{
    fs::File,
    io::{Cursor, ErrorKind},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use rodio::{
    CpalError, CpalErrorKind, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source, decoder::DecoderError,
};

/// How often the position is read while a track plays.
const TICK: Duration = Duration::from_millis(50);
/// How long a paused track keeps the device open.
const IDLE: Duration = Duration::from_secs(10);

/// Encoded audio (ogg, mp3, wav, flac).
#[derive(Clone, Debug)]
pub enum AudioData {
    /// in memory; `hint` is the file extension when known
    Bytes {
        bytes: Arc<[u8]>,
        hint: Option<String>,
    },
    File(PathBuf),
}

/// Why a track could not start.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    #[error("the file is gone")]
    Missing,
    #[error("{0}")]
    Read(String),
    #[error("{0}")]
    Decode(String),
    #[error("{0}")]
    Device(String),
}

/// Where a track stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackState {
    Loading,
    Ready,
    Failed(LoadError),
}

/// What the player does with one track; `paused` and position 0 after its end.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackStatus {
    pub state: TrackState,
    pub paused: bool,
    pub position: Duration,
    pub duration: Option<Duration>,
}

impl TrackStatus {
    fn loading(paused: bool) -> Self {
        Self {
            state: TrackState::Loading,
            paused,
            position: Duration::ZERO,
            duration: None,
        }
    }
}

/// A decoded source and its length when the file tells it.
pub type Decoded = (Box<dyn Source + Send>, Option<Duration>);

fn decode_error(error: DecoderError) -> LoadError {
    match error {
        DecoderError::IoError(message) => LoadError::Read(message),
        other => LoadError::Decode(other.to_string()),
    }
}

/// Opens and decodes `data`; no sound device involved.
pub fn decode(data: &AudioData) -> Result<Decoded, LoadError> {
    let source: Box<dyn Source + Send> = match data {
        AudioData::Bytes { bytes, hint } => {
            let mut builder = Decoder::builder()
                .with_data(Cursor::new(bytes.clone()))
                .with_byte_len(bytes.len() as u64)
                .with_seekable(true);
            if let Some(hint) = hint {
                builder = builder.with_hint(hint);
            }
            Box::new(builder.build().map_err(decode_error)?)
        }
        AudioData::File(path) => {
            let file = File::open(path).map_err(|error| match error.kind() {
                ErrorKind::NotFound => LoadError::Missing,
                _ => LoadError::Read(error.to_string()),
            })?;
            Box::new(Decoder::try_from(file).map_err(decode_error)?)
        }
    };
    let duration = source.total_duration();
    Ok((source, duration))
}

enum Command {
    Load {
        track: u64,
        data: AudioData,
        play: bool,
    },
    Play(u64),
    Pause(u64),
    Seek(u64, Duration),
    Volume(f32),
    Stop(u64),
    /// the stream of sink `sink` died
    DeviceLost {
        sink: u64,
        error: String,
    },
}

/// Stream errors after which the device needs reopening.
fn is_fatal(kind: CpalErrorKind) -> bool {
    !matches!(
        kind,
        CpalErrorKind::Xrun | CpalErrorKind::RealtimeDenied | CpalErrorKind::DeviceChanged
    )
}

/// Status of the track that holds the player.
#[derive(Default)]
struct Shared {
    track: u64,
    status: Option<TrackStatus>,
}

/// Handle to the playback thread.
pub struct Audio {
    tx: mpsc::Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    next: AtomicU64,
}

/// The app's player; the thread starts on first use, the device on first load.
pub fn audio() -> &'static Audio {
    static AUDIO: OnceLock<Audio> = OnceLock::new();
    AUDIO.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let engine = Engine::new(shared.clone(), tx.clone());
        thread::Builder::new()
            .name("hub-audio".into())
            .spawn(move || engine.run(rx))
            .expect("audio thread starts");
        Audio {
            tx,
            shared,
            next: AtomicU64::new(1),
        }
    })
}

impl Audio {
    /// A new track id; each load takes one.
    pub fn new_track(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Replaces whatever plays with `data` under `track`.
    pub fn load(&self, track: u64, data: AudioData, play: bool) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.track = track;
            shared.status = Some(TrackStatus::loading(!play));
        }
        self.send(Command::Load { track, data, play });
    }

    /// Resumes `track`; from the start after its end.
    pub fn play(&self, track: u64) {
        self.send(Command::Play(track));
    }

    pub fn pause(&self, track: u64) {
        self.send(Command::Pause(track));
    }

    pub fn seek(&self, track: u64, position: Duration) {
        self.send(Command::Seek(track, position));
    }

    /// Volume for every track, 1.0 as recorded.
    pub fn set_volume(&self, volume: f32) {
        self.send(Command::Volume(volume.max(0.)));
    }

    /// Stops `track` when it still holds the player.
    pub fn stop(&self, track: u64) {
        self.send(Command::Stop(track));
    }

    /// Status of `track`; None once another track took the player or it stopped.
    pub fn status(&self, track: u64) -> Option<TrackStatus> {
        let shared = self.shared.lock().ok()?;
        (shared.track == track).then(|| shared.status.clone()).flatten()
    }

    fn send(&self, command: Command) {
        if self.tx.send(command).is_err() {
            log::error!("the audio thread is gone");
        }
    }
}

/// Owns the device and the player; lives on the audio thread.
// the device stays open only while a player exists
struct Engine {
    sink: Option<MixerDeviceSink>,
    /// id of the open sink, for its error callback
    sink_id: u64,
    player: Option<Player>,
    data: Option<AudioData>,
    track: u64,
    /// where the next player starts
    resume: Duration,
    /// when the player was first seen paused
    paused_at: Option<Instant>,
    volume: f32,
    shared: Arc<Mutex<Shared>>,
    tx: mpsc::Sender<Command>,
}

impl Engine {
    fn new(shared: Arc<Mutex<Shared>>, tx: mpsc::Sender<Command>) -> Self {
        Self {
            sink: None,
            sink_id: 0,
            player: None,
            data: None,
            track: 0,
            resume: Duration::ZERO,
            paused_at: None,
            volume: 1.,
            shared,
            tx,
        }
    }

    fn run(mut self, rx: mpsc::Receiver<Command>) {
        loop {
            let command = match self.wait() {
                Some(timeout) => match rx.recv_timeout(timeout) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                },
            };
            if let Some(command) = command {
                self.handle(command);
            }
            self.refresh();
        }
    }

    /// How long to wait for a command; None blocks.
    fn wait(&self) -> Option<Duration> {
        let player = self.player.as_ref()?;
        if !player.is_paused() {
            return Some(TICK);
        }
        Some(self.paused_at.map_or(IDLE, |at| IDLE.saturating_sub(at.elapsed())))
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load { track, data, play } => {
                self.player = None;
                self.track = track;
                self.data = Some(data);
                self.resume = Duration::ZERO;
                if let Err(error) = self.start(!play) {
                    self.fail(error);
                }
            }
            Command::Play(track) if track == self.track => match &self.player {
                Some(player) => {
                    player.play();
                    self.write(|status| status.paused = false);
                }
                None if self.data.is_some() && self.ready() => {
                    if let Err(error) = self.start(false) {
                        self.fail(error);
                    }
                }
                None => {}
            },
            Command::Pause(track) if track == self.track => {
                if let Some(player) = &self.player {
                    player.pause();
                }
                self.write(|status| status.paused = true);
            }
            Command::Seek(track, position) if track == self.track => match &self.player {
                Some(player) => {
                    if let Err(error) = player.try_seek(position) {
                        log::warn!("audio seek failed: {error}");
                    }
                    self.write(|status| status.position = position);
                }
                // the next play starts there
                None if self.data.is_some() && self.ready() => {
                    self.resume = position;
                    self.write(|status| status.position = position);
                }
                None => {}
            },
            Command::Volume(volume) => {
                self.volume = volume;
                if let Some(player) = &self.player {
                    player.set_volume(volume);
                }
            }
            Command::Stop(track) if track == self.track => {
                self.player = None;
                self.sink = None;
                self.data = None;
                if let Ok(mut shared) = self.shared.lock()
                    && shared.track == track
                {
                    shared.status = None;
                }
            }
            Command::DeviceLost { sink, error } if sink == self.sink_id && self.sink.is_some() => {
                log::warn!("audio device lost: {error}");
                let position = self.player.as_ref().map_or(self.resume, Player::get_pos);
                self.park(position);
                self.write(|status| {
                    status.paused = true;
                    status.position = position;
                });
            }
            _ => {}
        }
    }

    /// Closes the device; the next play starts at `position`.
    fn park(&mut self, position: Duration) {
        self.resume = position;
        self.player = None;
        self.sink = None;
        self.paused_at = None;
    }

    /// Opens the default device; its fatal stream errors come back as `DeviceLost`.
    fn open_sink(&mut self) -> Result<MixerDeviceSink, LoadError> {
        self.sink_id += 1;
        let (sink, tx) = (self.sink_id, self.tx.clone());
        let device = |e: rodio::DeviceSinkError| LoadError::Device(e.to_string());
        let mut out = DeviceSinkBuilder::from_default_device()
            .map_err(device)?
            .with_error_callback(move |error: CpalError| {
                if is_fatal(error.kind()) {
                    let _ = tx.send(Command::DeviceLost {
                        sink,
                        error: error.to_string(),
                    });
                } else {
                    log::debug!("audio stream: {error}");
                }
            })
            .open_sink_or_fallback()
            .map_err(device)?;
        out.log_on_drop(false);
        Ok(out)
    }

    /// The current track decoded once already.
    fn ready(&self) -> bool {
        self.shared
            .lock()
            .ok()
            .and_then(|s| s.status.clone())
            .is_some_and(|s| s.state == TrackState::Ready)
    }

    /// Decodes the current data into a new player.
    fn start(&mut self, paused: bool) -> Result<(), LoadError> {
        let Some(data) = &self.data else {
            return Ok(());
        };
        let (source, duration) = decode(data)?;
        let sink = match self.sink.take() {
            Some(sink) => sink,
            None => self.open_sink()?,
        };
        let player = Player::connect_new(sink.mixer());
        self.sink = Some(sink);
        player.set_volume(self.volume);
        if paused {
            player.pause();
        }
        player.append(source);
        let position = std::mem::take(&mut self.resume);
        if !position.is_zero()
            && let Err(error) = player.try_seek(position)
        {
            log::warn!("audio seek failed: {error}");
        }
        self.player = Some(player);
        self.paused_at = None;
        self.write(|status| {
            *status = TrackStatus {
                state: TrackState::Ready,
                paused,
                position,
                duration,
            }
        });
        Ok(())
    }

    fn fail(&mut self, error: LoadError) {
        self.player = None;
        self.sink = None;
        self.data = None;
        self.write(|status| {
            status.state = TrackState::Failed(error);
            status.paused = true;
        });
    }

    /// Position, the end of the track, and the device once idle.
    fn refresh(&mut self) {
        let Some(player) = &self.player else {
            self.sink = None;
            self.paused_at = None;
            return;
        };
        if player.empty() {
            self.park(Duration::ZERO);
            self.write(|status| {
                status.paused = true;
                status.position = Duration::ZERO;
            });
            return;
        }
        let (position, paused) = (player.get_pos(), player.is_paused());
        self.write(|status| {
            status.position = position;
            status.paused = paused;
        });
        if !paused {
            self.paused_at = None;
        } else if self.paused_at.get_or_insert_with(Instant::now).elapsed() >= IDLE {
            self.park(position);
        }
    }

    /// Changes the status of the current track.
    fn write(&self, change: impl FnOnce(&mut TrackStatus)) {
        if let Ok(mut shared) = self.shared.lock() {
            if shared.track != self.track {
                return;
            }
            let status = shared.status.get_or_insert_with(|| TrackStatus::loading(true));
            change(status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit wav of `samples` silent samples at 8 kHz.
    fn wav(samples: u32) -> Vec<u8> {
        let data_len = samples * 2;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.resize(out.len() + data_len as usize, 0);
        out
    }

    #[test]
    fn wav_bytes_decode_with_their_length() {
        let data = AudioData::Bytes {
            bytes: wav(8000).into(),
            hint: Some("wav".into()),
        };
        let (_, duration) = decode(&data).expect("decodes");
        let duration = duration.expect("length known");
        assert!((duration.as_secs_f64() - 1.0).abs() < 0.01, "{duration:?}");
    }

    #[test]
    fn a_file_decodes_and_a_missing_one_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.wav");
        std::fs::write(&path, wav(4000)).unwrap();
        assert!(decode(&AudioData::File(path)).is_ok());
        let missing = decode(&AudioData::File(dir.path().join("gone.ogg")));
        assert_eq!(missing.err(), Some(LoadError::Missing));
    }

    #[test]
    fn garbage_is_a_decode_error() {
        let data = AudioData::Bytes {
            bytes: vec![7u8; 4096].into(),
            hint: None,
        };
        assert!(matches!(decode(&data), Err(LoadError::Decode(_) | LoadError::Read(_))));
    }

    fn engine() -> (Engine, Arc<Mutex<Shared>>) {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (tx, _rx) = mpsc::channel();
        (Engine::new(shared.clone(), tx), shared)
    }

    /// An engine holding `track` as decoded, with no device.
    fn ready_engine(track: u64) -> (Engine, Arc<Mutex<Shared>>) {
        let (mut engine, shared) = engine();
        engine.track = track;
        engine.data = Some(AudioData::Bytes {
            bytes: wav(8000).into(),
            hint: Some("wav".into()),
        });
        shared.lock().unwrap().track = track;
        shared.lock().unwrap().status = Some(TrackStatus {
            state: TrackState::Ready,
            paused: true,
            position: Duration::ZERO,
            duration: Some(Duration::from_secs(1)),
        });
        (engine, shared)
    }

    /// A player on no device, holding one source.
    fn detached_player() -> Player {
        let (player, _queue) = Player::new();
        player.append(rodio::source::Zero::new(
            1.try_into().unwrap(),
            8000.try_into().unwrap(),
        ));
        player
    }

    #[test]
    fn stream_hiccups_keep_the_device() {
        assert!(!is_fatal(CpalErrorKind::Xrun));
        assert!(!is_fatal(CpalErrorKind::DeviceChanged));
        assert!(is_fatal(CpalErrorKind::DeviceNotAvailable));
        assert!(is_fatal(CpalErrorKind::StreamInvalidated));
    }

    #[test]
    fn a_seek_without_a_player_waits_for_the_next_play() {
        let (mut engine, shared) = ready_engine(5);
        engine.handle(Command::Seek(5, Duration::from_millis(400)));
        assert!(engine.sink.is_none() && engine.player.is_none());
        assert_eq!(engine.resume, Duration::from_millis(400));
        assert_eq!(
            shared.lock().unwrap().status.clone().unwrap().position,
            Duration::from_millis(400)
        );
        // a new load starts from the top
        engine.handle(Command::Stop(5));
        assert!(engine.data.is_none() && shared.lock().unwrap().status.is_none());
    }

    #[test]
    fn a_paused_player_lets_the_device_go_after_a_while() {
        let (mut engine, shared) = ready_engine(2);
        let player = detached_player();
        player.pause();
        engine.player = Some(player);
        engine.refresh();
        assert!(engine.player.is_some());
        assert!(engine.wait().is_some_and(|wait| wait <= IDLE));
        engine.paused_at = Instant::now().checked_sub(IDLE);
        engine.refresh();
        assert!(engine.player.is_none() && engine.sink.is_none());
        assert_eq!(engine.wait(), None);
        let status = shared.lock().unwrap().status.clone().unwrap();
        assert_eq!(status.state, TrackState::Ready);
        assert!(status.paused);
    }

    #[test]
    fn a_playing_player_ticks() {
        let (mut engine, _) = ready_engine(2);
        engine.player = Some(detached_player());
        engine.paused_at = Instant::now().checked_sub(IDLE);
        engine.refresh();
        assert!(engine.player.is_some() && engine.paused_at.is_none());
        assert_eq!(engine.wait(), Some(TICK));
    }

    #[test]
    fn the_end_of_a_track_lets_the_device_go() {
        let (mut engine, shared) = ready_engine(2);
        let (player, _queue) = Player::new();
        engine.player = Some(player);
        engine.resume = Duration::from_secs(3);
        engine.refresh();
        assert!(engine.player.is_none() && engine.sink.is_none());
        assert_eq!(engine.resume, Duration::ZERO);
        assert!(shared.lock().unwrap().status.clone().unwrap().paused);
    }

    #[test]
    fn a_lost_device_pauses_and_an_old_sink_is_ignored() {
        let (mut engine, shared) = ready_engine(2);
        engine.player = Some(detached_player());
        shared.lock().unwrap().status.as_mut().unwrap().paused = false;
        // no sink open: the report is stale
        engine.handle(Command::DeviceLost {
            sink: engine.sink_id,
            error: "gone".into(),
        });
        assert!(engine.player.is_some());
        assert!(!shared.lock().unwrap().status.clone().unwrap().paused);
    }

    #[test]
    fn status_belongs_to_the_last_loaded_track() {
        let (mut engine, shared) = engine();
        shared.lock().unwrap().track = 3;
        shared.lock().unwrap().status = Some(TrackStatus::loading(false));
        engine.track = 3;
        engine.fail(LoadError::Missing);
        let status = shared.lock().unwrap().status.clone().unwrap();
        assert_eq!(status.state, TrackState::Failed(LoadError::Missing));
        assert!(status.paused);
        // a newer track is left alone
        shared.lock().unwrap().track = 4;
        engine.fail(LoadError::Read("x".into()));
        assert_eq!(
            shared.lock().unwrap().status.clone().unwrap().state,
            TrackState::Failed(LoadError::Missing)
        );
    }
}
