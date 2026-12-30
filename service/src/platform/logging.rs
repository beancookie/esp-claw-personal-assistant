//! Lightweight rotating file logging plus Windows console / message box helpers.
//!
//! Release builds use the Windows GUI subsystem (no console); logs go to
//! `<data_dir>/logs/tts.log` and rotate at about 2 MiB.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

struct Logger {
    dir: PathBuf,
    console: bool,
    lock: Mutex<()>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
static DEVICE_LOG_LOCK: Mutex<()> = Mutex::new(());

/// Whether the process was started with `--console` (or is a debug build).
pub fn console_mode() -> bool {
    cfg!(debug_assertions) || std::env::args().any(|arg| arg == "--console")
}

/// Initialize the global logger. Best effort: a read-only data directory must
/// not prevent the service from starting.
pub fn init(dir: PathBuf, console: bool) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = LOGGER.set(Logger {
        dir,
        console,
        lock: Mutex::new(()),
    });
}

pub fn log_path() -> Option<PathBuf> {
    LOGGER.get().map(|logger| logger.dir.join("tts.log"))
}

/// Append one log line. Safe to call before `init` (silently ignored).
pub fn log(level: &str, message: &str) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let clean = message.replace(['\r', '\n'], " ");
    let line = format!("{} [{level}] {clean}", now());
    let _guard = logger
        .lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = logger.dir.join("tts.log");
    if std::fs::metadata(&path)
        .map(|meta| meta.len() > MAX_LOG_BYTES)
        .unwrap_or(false)
    {
        let rotated = logger.dir.join("tts.log.1");
        let _ = std::fs::remove_file(&rotated);
        if std::fs::rename(&path, &rotated).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
    if logger.console {
        println!("{line}");
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogTail {
    pub lines: Vec<String>,
    pub file_bytes: u64,
    pub rotated_bytes: u64,
    pub truncated: bool,
}

fn read_tail_bytes(path: &Path, budget: u64) -> Option<(Vec<u8>, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return Some((Vec::new(), false));
    }
    let truncated = len > budget;
    let start = len.saturating_sub(budget);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut data = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut data).ok()?;
    if truncated && let Some(pos) = data.iter().position(|byte| *byte == b'\n') {
        data.drain(..=pos);
    }
    Some((data, truncated))
}

fn level_rank(line: &str) -> u8 {
    if line.contains("[ERROR]") {
        4
    } else if line.contains("[WARN]") {
        3
    } else if line.contains("[INFO]") {
        2
    } else {
        1
    }
}

fn requested_rank(level: &str) -> u8 {
    match level.trim().to_ascii_uppercase().as_str() {
        "ERROR" => 4,
        "WARN" | "WARNING" => 3,
        "INFO" => 2,
        _ => 0,
    }
}

fn read_tail_files(
    current: &Path,
    rotated: &Path,
    max_lines: usize,
    min_level: Option<&str>,
    query: Option<&str>,
) -> LogTail {
    const TAIL_BUDGET: u64 = 1024 * 1024;
    let file_bytes = std::fs::metadata(current)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let rotated_bytes = std::fs::metadata(rotated)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let mut truncated = false;
    let mut combined: Vec<u8> = Vec::new();
    if let Some((data, cut)) = read_tail_bytes(rotated, TAIL_BUDGET) {
        truncated |= cut;
        combined.extend_from_slice(&data);
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
    }
    if let Some((data, cut)) = read_tail_bytes(current, TAIL_BUDGET) {
        truncated |= cut;
        combined.extend_from_slice(&data);
    }
    let text = String::from_utf8_lossy(&combined);
    let min_rank = min_level.map(requested_rank).unwrap_or(0);
    let query = query
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    let mut matched: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter(|line| min_rank == 0 || level_rank(line) >= min_rank)
        .filter(|line| {
            query
                .as_ref()
                .map(|needle| line.to_lowercase().contains(needle))
                .unwrap_or(true)
        })
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    let max_lines = max_lines.clamp(1, 5000);
    if matched.len() > max_lines {
        let drain = matched.len() - max_lines;
        matched.drain(..drain);
        truncated = true;
    }
    LogTail {
        lines: matched,
        file_bytes,
        rotated_bytes,
        truncated,
    }
}

/// Read the last `max_lines` lines from `tts.log` plus the rotated file,
/// optionally filtering by minimum level (`WARN` includes `ERROR`) and a
/// case-insensitive substring query.
pub fn read_tail(
    dir: &Path,
    max_lines: usize,
    min_level: Option<&str>,
    query: Option<&str>,
) -> LogTail {
    read_tail_files(
        &dir.join("tts.log"),
        &dir.join("tts.log.1"),
        max_lines,
        min_level,
        query,
    )
}

/// Append one device-reported log line to `device.log`, rotating at about
/// 2 MiB next to `device.log.1`.
pub fn append_device_log(dir: &Path, level: &str, message: &str) -> std::io::Result<()> {
    let _guard = DEVICE_LOG_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::fs::create_dir_all(dir)?;
    let clean = message.replace(['\r', '\n'], " ");
    let line = format!("{} [{level}] {clean}", now());
    let path = dir.join("device.log");
    if std::fs::metadata(&path)
        .map(|meta| meta.len() > MAX_LOG_BYTES)
        .unwrap_or(false)
    {
        let rotated = dir.join("device.log.1");
        let _ = std::fs::remove_file(&rotated);
        if std::fs::rename(&path, &rotated).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()
}

/// Read the last `max_lines` lines from `device.log` plus `device.log.1` with
/// the same level/text filters as the server log tail.
pub fn read_device_tail(
    dir: &Path,
    max_lines: usize,
    min_level: Option<&str>,
    query: Option<&str>,
) -> LogTail {
    read_tail_files(
        &dir.join("device.log"),
        &dir.join("device.log.1"),
        max_lines,
        min_level,
        query,
    )
}

/// Report a startup failure: log it, then show a message box in GUI mode or
/// print to stderr in console mode.
pub fn startup_error(title: &str, message: &str) {
    log("ERROR", message);
    if console_mode() {
        eprintln!("{title}: {message}");
        return;
    }
    #[cfg(windows)]
    message_box(title, message);
    #[cfg(not(windows))]
    eprintln!("{title}: {message}");
}

#[cfg(windows)]
pub fn message_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };

    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Attach to the console of the parent process and redirect standard output
/// and error to `CONOUT$` when launched from a terminal without redirected
/// handles.
#[cfg(windows)]
pub fn attach_console() {
    use std::ptr;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };

    unsafe {
        let existing = GetStdHandle(STD_OUTPUT_HANDLE);
        if !existing.is_null() && existing != INVALID_HANDLE_VALUE {
            // Output is already redirected to a pipe/file; keep it as-is.
            return;
        }
    }

    let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        let mut handle = CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            // No parent console (for example double-clicked): fall back to NUL
            // so `println!` cannot fail.
            let nul: Vec<u16> = "NUL\0".encode_utf16().collect();
            handle = CreateFileW(
                nul.as_ptr(),
                FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            );
        }
        if handle != INVALID_HANDLE_VALUE {
            SetStdHandle(STD_OUTPUT_HANDLE, handle);
            SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_console() {}

/// Write one line to a specific log file (used by startup paths before/without
/// the global data-dir logger, such as fatal bind failures).
pub fn append_to(dir: &Path, file_name: &str, level: &str, message: &str) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(file_name);
    let clean = message.replace(['\r', '\n'], " ");
    let line = format!("{} [{level}] {clean}\n", now());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(windows)]
fn now() -> String {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    let mut time: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut time) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds
    )
}

#[cfg(not(windows))]
fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format!("epoch {secs}")
}
