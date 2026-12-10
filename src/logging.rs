//! Editor logging: stderr (through env_logger, `RUST_LOG` respected, INFO by default) and
//! `texforge.log` in the app's storage directory. The file is rotated at startup.

use std::fs::File;
use std::io::Write;
use std::sync::Mutex;

struct Tee {
    stderr: env_logger::Logger,
    file: Option<Mutex<File>>,
}

impl log::Log for Tee {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.stderr.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !self.stderr.matches(record) {
            return;
        }
        self.stderr.log(record);
        if let Some(file) = &self.file {
            if let Ok(mut f) = file.lock() {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let _ = writeln!(f, "[{secs}] {:5} {}: {}", record.level(), record.target(), record.args());
            }
        }
    }

    fn flush(&self) {
        if let Some(file) = &self.file {
            if let Ok(mut f) = file.lock() {
                let _ = f.flush();
            }
        }
    }
}

/// Installs the logger. Call once, first thing in the editor's `main`. Falls back to
/// stderr only when the storage directory is unavailable or can't be written.
pub fn init() {
    let stderr = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let max = stderr.filter();
    let file = crate::robust::data_dir().and_then(|dir| {
        std::fs::create_dir_all(&dir).ok()?;
        let _ = crate::robust::rotate_logs(&dir, 3);
        File::create(dir.join("texforge.log")).ok().map(Mutex::new)
    });
    if log::set_boxed_logger(Box::new(Tee { stderr, file })).is_ok() {
        log::set_max_level(max);
    }
}

/// Where the log files live (for "Open log folder").
pub fn log_dir() -> Option<std::path::PathBuf> {
    crate::robust::data_dir()
}

/// Records panics in the log and leaves a marker so the next launch offers recovery, then
/// runs the default hook (stderr message and backtrace).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let msg = format!("panic: {info}\n{backtrace}");
        log::error!("{msg}");
        if let Some(dir) = crate::robust::data_dir() {
            crate::robust::write_panic_marker(&dir, &msg);
        }
        previous(info);
    }));
}
