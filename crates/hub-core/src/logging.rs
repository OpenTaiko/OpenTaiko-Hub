// logger: stderr and OpenTaiko-Hub.log

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::paths::LOG_FILE;

/// Size at which the log file is set aside and a new one started (2 MB).
const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;

/// Files kept, the current one included: one rotated file.
const KEEP_FILES: usize = 2;

struct FileTarget {
    dir: PathBuf,
    file: File,
    size: u64,
}

impl FileTarget {
    fn open(dir: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(dir.join(LOG_FILE))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            dir: dir.to_path_buf(),
            file,
            size,
        })
    }

    fn write(&mut self, line: &str) {
        if self.size > 0 && self.size + line.len() as u64 > MAX_FILE_SIZE {
            if let Ok(fresh) = rotate(&self.dir) {
                *self = fresh;
            }
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.size += line.len() as u64;
        }
    }
}

/// Sets the current file aside as `OpenTaiko-Hub_<date>_<time>.log`, removes the oldest
/// ones beyond KEEP_FILES, and opens a new file.
fn rotate(dir: &Path) -> std::io::Result<FileTarget> {
    let (date, time) = utc_parts(SystemTime::now());
    let stem = LOG_FILE.trim_end_matches(".log");
    let aside = dir.join(format!("{stem}_{date}_{}.log", time.replace(':', "-")));
    std::fs::rename(dir.join(LOG_FILE), &aside)?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| is_rotated_name(n, stem))
        })
        .collect();
    // dated names sort oldest first
    old.sort();
    let surplus = old.len().saturating_sub(KEEP_FILES - 1);
    for path in old.into_iter().take(surplus) {
        let _ = std::fs::remove_file(path);
    }
    FileTarget::open(dir)
}

fn is_rotated_name(name: &str, stem: &str) -> bool {
    name.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('_'))
        .is_some_and(|rest| rest.ends_with(".log"))
}

struct Logger {
    file: Mutex<Option<FileTarget>>,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_line(
            SystemTime::now(),
            record.target(),
            record.level(),
            &record.args().to_string(),
        );
        eprint!("{line}");
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            file.write(&line);
        }
    }

    fn flush(&self) {
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.file.flush();
        }
    }
}

/// Installs the logger. The file target is added only when `log_dir` can be written
/// (`paths::usable_log_dir`), so logging is never the reason the app fails to start.
/// Calling it twice does nothing the second time.
pub fn init(log_dir: Option<&Path>) {
    let file = log_dir.and_then(|dir| FileTarget::open(dir).ok());
    let logger = Box::new(Logger { file: Mutex::new(file) });
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// `[2026-01-31][12:34:56][target][INFO] message`
fn format_line(now: SystemTime, target: &str, level: log::Level, message: &str) -> String {
    let (date, time) = utc_parts(now);
    format!("[{date}][{time}][{target}][{level}] {message}\n")
}

/// `YYYY-MM-DD` and `HH:MM:SS` in UTC.
pub(crate) fn utc_parts(now: SystemTime) -> (String, String) {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        format!("{:02}:{:02}:{:02}", rest / 3600, rest % 3600 / 60, rest % 60),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_line_carries_the_utc_time_the_target_and_the_level() {
        let at = UNIX_EPOCH + Duration::from_secs(784_111_777);
        assert_eq!(
            format_line(at, "hub_core::game", log::Level::Info, "hi"),
            "[1994-11-06][08:49:37][hub_core::game][INFO] hi\n"
        );
        assert_eq!(
            utc_parts(UNIX_EPOCH + Duration::from_secs(1_835_438_400)).0,
            "2028-02-29"
        );
        assert_eq!(utc_parts(UNIX_EPOCH).0, "1970-01-01");
    }

    #[test]
    fn a_full_log_is_set_aside_and_only_the_previous_one_kept() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("OpenTaiko-Hub_2020-01-01_00-00-00.log"), "oldest").unwrap();
        std::fs::write(tmp.path().join("notes.log"), "mine").unwrap();
        std::fs::write(tmp.path().join(LOG_FILE), vec![b'x'; MAX_FILE_SIZE as usize]).unwrap();
        let mut target = FileTarget::open(tmp.path()).unwrap();
        target.write("next line\n");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(LOG_FILE)).unwrap(),
            "next line\n"
        );
        let mut names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&"notes.log".to_string()));
        assert!(!names.contains(&"OpenTaiko-Hub_2020-01-01_00-00-00.log".to_string()));
    }
}
