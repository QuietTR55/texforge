//! Robustness helpers that don't need the GPU: GPU memory estimates, input limits, log
//! rotation and the crash-recovery decision. Everything here is plain data and plain files.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Largest texture resolution a project may declare (and a sane upper bound for imports).
pub const MAX_RESOLUTION: u32 = 16384;
/// Largest width or height of an image that is decoded for a fill or a map import.
pub const MAX_IMAGE_DIM: u32 = 16384;
/// Largest mesh triangle count we accept before refusing the file.
pub const MAX_TRIANGLES: usize = 16_000_000;
/// Default GPU memory budget for the warning dialog. wgpu doesn't expose VRAM size.
pub const DEFAULT_GPU_BUDGET: u64 = 6 << 30;

/// Bytes per texel of one paint layer: A RGBA8 + B RGBA8 + H RG16F + E RGBA8 + O RG8 +
/// N RGBA8 + mask R8 = 23.
pub const LAYER_BYTES_PER_TEXEL: u64 = 23;
/// Composite ping-pong targets (two buffers of three RGBA16F materials and one RG16F normal)
/// plus mips (+1/3).
pub const COMPOSITE_BYTES_PER_TEXEL: u64 = 2 * (3 * 8 + 4) * 4 / 3;
/// Baked mesh maps (AO, thickness, position, normal, curvature) and the stroke mask.
pub const BAKE_BYTES_PER_TEXEL: u64 = 16;

/// Estimated GPU memory of a project: per-layer textures, composite targets, bakes and the
/// undo budget. Linear in `layers`, quadratic in `res`.
pub fn estimate_bytes(res: u32, layers: usize, undo_budget: u64) -> u64 {
    let texels = res as u64 * res as u64;
    let per_texel = LAYER_BYTES_PER_TEXEL * layers as u64 + COMPOSITE_BYTES_PER_TEXEL + BAKE_BYTES_PER_TEXEL;
    texels * per_texel + undo_budget
}

/// Checks a declared project resolution.
pub fn check_resolution(res: u32) -> Result<()> {
    if res == 0 || res > MAX_RESOLUTION {
        bail!("project resolution {res} is outside 1..={MAX_RESOLUTION}");
    }
    Ok(())
}

/// Reads an image's dimensions without decoding it and refuses empty or huge images.
pub fn check_image_bytes(bytes: &[u8]) -> Result<(u32, u32)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("unknown image format")?;
    let (w, h) = reader.into_dimensions().or_else(|_| tga_dimensions(bytes)).context("reading image size")?;
    check_image_dims(w, h)?;
    Ok((w, h))
}

/// Refuses an image of `w`×`h` if it is empty or larger than `MAX_IMAGE_DIM`.
pub fn check_image_dims(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 {
        bail!("image is empty ({w}×{h})");
    }
    if w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        bail!("image is too large ({w}×{h}, the limit is {MAX_IMAGE_DIM}×{MAX_IMAGE_DIM})");
    }
    Ok(())
}

/// TGA has no magic number, so `ImageReader` can't always size it; read the 18-byte header.
fn tga_dimensions(bytes: &[u8]) -> Result<(u32, u32), image::ImageError> {
    if bytes.len() < 18 {
        return Err(image::ImageError::Unsupported(image::error::UnsupportedError::from_format_and_kind(
            image::error::ImageFormatHint::Unknown,
            image::error::UnsupportedErrorKind::GenericFeature("short header".into()),
        )));
    }
    let w = u16::from_le_bytes([bytes[12], bytes[13]]) as u32;
    let h = u16::from_le_bytes([bytes[14], bytes[15]]) as u32;
    Ok((w, h))
}

/// Rotates `texforge.log` → `texforge.1.log` → `texforge.2.log`, keeping `keep` files in
/// total (the current one included). The current log is gone afterwards.
pub fn rotate_logs(dir: &Path, keep: usize) -> std::io::Result<()> {
    if keep == 0 {
        return Ok(());
    }
    let name = |i: usize| if i == 0 { dir.join("texforge.log") } else { dir.join(format!("texforge.{i}.log")) };
    // Drop the oldest, then shift each file one step older.
    let _ = std::fs::remove_file(name(keep - 1));
    for i in (1..keep).rev() {
        let src = name(i - 1);
        if src.exists() {
            std::fs::rename(&src, name(i))?;
        }
    }
    Ok(())
}

/// Whether the startup recovery offer should be shown. An autosave is only worth offering
/// if the last session did not exit cleanly (crash, kill, or a panic that we logged).
pub fn should_offer_recovery(has_autosave: bool, unclean_exit: bool, panic_marker: bool) -> bool {
    has_autosave && (unclean_exit || panic_marker)
}

/// Marker file written by the panic hook; holds the panic message.
pub const PANIC_MARKER: &str = "last_panic.txt";
/// Marker file present while a session runs. It holds `<pid> <heartbeat unix seconds>`; the
/// running editor refreshes the heartbeat every `HEARTBEAT_INTERVAL_SECS`.
pub const SESSION_LOCK: &str = "session.lock";
/// A lock whose heartbeat is older than this belongs to a crashed session.
pub const HEARTBEAT_STALE_SECS: u64 = 120;
/// How often the running editor refreshes its heartbeat.
pub const HEARTBEAT_INTERVAL_SECS: u64 = 30;

/// What the session lock says about the editor that wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockState {
    /// No lock file: the last session closed cleanly (or there never was one).
    Missing,
    /// Heartbeat is fresh and the process is alive: another editor is running.
    Live { pid: u32 },
    /// Heartbeat is old, unreadable, or the process is gone: the session crashed.
    Stale { pid: u32 },
}

/// Decides the state of a lock file's content at time `now` (unix seconds). Pure: the
/// process check is passed in. Old locks without a heartbeat count as stale.
pub fn lock_state(content: Option<&str>, now: u64, pid_alive: impl Fn(u32) -> bool) -> LockState {
    let Some(content) = content else { return LockState::Missing };
    let mut parts = content.split_whitespace();
    let Some(pid) = parts.next().and_then(|p| p.parse::<u32>().ok()) else {
        return LockState::Stale { pid: 0 };
    };
    let heartbeat = parts.next().and_then(|h| h.parse::<u64>().ok());
    match heartbeat {
        Some(hb) if now.saturating_sub(hb) <= HEARTBEAT_STALE_SECS && pid_alive(pid) => LockState::Live { pid },
        _ => LockState::Stale { pid },
    }
}

/// Whether a process with this id exists. Linux checks `/proc`; elsewhere we can't tell, so
/// the heartbeat alone decides (returns true).
pub fn pid_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(pid.to_string()).exists()
    } else {
        true
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn lock_content(pid: u32, now: u64) -> String {
    format!("{pid} {now}")
}

/// What the previous session left behind, read once at startup.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PreviousSession {
    /// The previous session crashed (its lock was stale).
    pub unclean_exit: bool,
    pub panic_message: Option<String>,
    /// Another editor with this process id is running right now. This session does not own
    /// the lock, must not autosave or offer recovery, and must not remove the lock.
    pub other_instance: Option<u32>,
}

impl PreviousSession {
    /// A status line for the UI when another editor is running.
    pub fn other_instance_note(&self) -> Option<String> {
        self.other_instance.map(|pid| format!("another instance running (pid {pid}): autosave is off in this window"))
    }
}

/// Reads the markers of the previous session and creates the lock for this one. If a live
/// editor holds the lock, the lock is left alone and `other_instance` is set.
pub fn begin_session(dir: &Path) -> PreviousSession {
    let _ = std::fs::create_dir_all(dir);
    let now = unix_now();
    let content = std::fs::read_to_string(dir.join(SESSION_LOCK)).ok();
    let state = lock_state(content.as_deref(), now, pid_alive);
    let (unclean_exit, other_instance) = match state {
        LockState::Missing => (false, None),
        LockState::Stale { .. } => (true, None),
        LockState::Live { pid } => (false, Some(pid)),
    };
    let panic_path = dir.join(PANIC_MARKER);
    let panic_message = std::fs::read_to_string(&panic_path).ok();
    let _ = std::fs::remove_file(&panic_path);
    if other_instance.is_none() {
        let _ = std::fs::write(dir.join(SESSION_LOCK), lock_content(std::process::id(), now));
    }
    PreviousSession { unclean_exit, panic_message, other_instance }
}

/// Refreshes this session's heartbeat. Does nothing if the lock belongs to another process.
pub fn heartbeat(dir: &Path) {
    let path = dir.join(SESSION_LOCK);
    let me = std::process::id();
    let owned = std::fs::read_to_string(&path).ok().and_then(|c| c.split_whitespace().next()?.parse::<u32>().ok()) == Some(me);
    if owned {
        let _ = std::fs::write(&path, lock_content(me, unix_now()));
    }
}

/// Removes the session lock on a normal exit, but only if this process wrote it.
pub fn end_session(dir: &Path) {
    let path = dir.join(SESSION_LOCK);
    let me = std::process::id();
    let owned = std::fs::read_to_string(&path).ok().and_then(|c| c.split_whitespace().next()?.parse::<u32>().ok()) == Some(me);
    if owned {
        let _ = std::fs::remove_file(path);
    }
}

/// Writes the panic marker (best effort; called from the panic hook).
pub fn write_panic_marker(dir: &Path, message: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(PANIC_MARKER), message);
}

/// Folder that holds the log files and markers, or None when the platform has no storage dir.
pub fn data_dir() -> Option<PathBuf> {
    eframe::storage_dir("TexForge")
}
