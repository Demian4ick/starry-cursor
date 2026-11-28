//! Short-lived hotkey helpers coordinate through the private session runtime.
//! Delay single taps so a double tap never flashes the settings window.
use anyhow::{Result, ensure};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
    time::Duration,
};

const DOUBLE_TAP_NS: u64 = 300_000_000;

#[derive(Debug, PartialEq)]
pub enum Action {
    Gui,
    Toggle,
    None,
}

fn now_ns() -> Result<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    ensure!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0,
        "Не удалось прочитать монотонные часы"
    );
    Ok(ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64)
}

fn press(pending: Option<u64>, now: u64) -> (Option<u64>, Action) {
    if pending.is_some_and(|deadline| now <= deadline) {
        (None, Action::Toggle)
    } else {
        (Some(now + DOUBLE_TAP_NS), Action::None)
    }
}

fn edit<T>(path: &Path, update: impl FnOnce(Option<u64>) -> Result<(Option<u64>, T)>) -> Result<T> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0,
        "Не удалось заблокировать состояние горячей клавиши"
    );
    let pending = if file.metadata()?.len() == 8 {
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        Some(u64::from_le_bytes(bytes))
    } else {
        None
    };
    let (next, result) = update(pending)?;
    file.set_len(0)?;
    if let Some(deadline) = next {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&deadline.to_le_bytes())?;
    }
    // Closing releases flock before waiting or performing either action.
    Ok(result)
}

pub fn detect(runtime: &Path) -> Result<Action> {
    let path = runtime.join("hotkey.state");
    let (deadline, action) = edit(&path, |pending| {
        let (next, action) = press(pending, now_ns()?);
        Ok((next, (next, action)))
    })?;
    let Some(deadline) = deadline else {
        return Ok(action);
    };
    std::thread::sleep(Duration::from_nanos(deadline.saturating_sub(now_ns()?)));
    edit(&path, |pending| {
        if pending == Some(deadline) {
            Ok((None, Action::Gui))
        } else {
            Ok((pending, Action::None))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_tap_cancels_pending_gui() {
        let (pending, action) = press(None, 100);
        assert_eq!(action, Action::None);
        assert_eq!(press(pending, 100_000_100), (None, Action::Toggle));
        assert_eq!(press(pending, 300_000_100), (None, Action::Toggle));
    }

    #[test]
    fn late_tap_starts_new_window() {
        assert_eq!(
            press(Some(300_000_100), 300_000_101),
            (Some(600_000_101), Action::None)
        );
    }

    #[test]
    fn triple_tap_is_one_toggle_then_pending_gui() {
        let (first, _) = press(None, 0);
        let (second, action) = press(first, 50_000_000);
        assert_eq!(action, Action::Toggle);
        assert_eq!(
            press(second, 100_000_000),
            (Some(400_000_000), Action::None)
        );
    }
}
