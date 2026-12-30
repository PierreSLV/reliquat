// SPDX-License-Identifier: GPL-3.0-or-later
//! Each quota cache has one interprocess lock and a retry schedule.
//! The lock is held through the fetch and atomic cache replacement.
use chrono::{DateTime, Utc};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// A file whose advisory lock is held until this value is dropped.
pub(crate) struct Held(pub fs::File);

impl Drop for Held {
    /// Closing the file is not enough: a command being started by another
    /// thread shares it for a moment and would keep the lock.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) struct Gate {
    _lock: Held,
    schedule: PathBuf,
}
impl Gate {
    pub fn enter(
        cache: &Path,
        now: DateTime<Utc>,
        next: &mut Option<DateTime<Utc>>,
        failures: &mut u32,
    ) -> io::Result<Option<Self>> {
        if next.is_some_and(|at| at > now && at - now <= chrono::Duration::hours(6)) {
            return Ok(None);
        }
        let Some(gate) = Self::lock(cache)? else {
            *next = Some(now + chrono::Duration::seconds(5));
            return Ok(None);
        };
        if let Some((at, n)) = gate.schedule(now) {
            *failures = n;
            if at > now {
                *next = Some(at);
                return Ok(None);
            }
        }
        Ok(Some(gate))
    }

    pub fn lock(cache: &Path) -> io::Result<Option<Self>> {
        let parent = cache
            .parent()
            .ok_or_else(|| io::Error::other("no cache directory"))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        let lock = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(cache.with_added_extension("lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                _lock: Held(lock),
                schedule: cache.with_added_extension("schedule"),
            })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e),
        }
    }

    pub fn schedule(&self, now: DateTime<Utc>) -> Option<(DateTime<Utc>, u32)> {
        Self::read_schedule(&self.schedule, now)
    }

    pub fn read_schedule(schedule: &Path, now: DateTime<Utc>) -> Option<(DateTime<Utc>, u32)> {
        let bytes = fs::read(schedule).ok()?;
        let (stamp, failures) = serde_json::from_slice::<(i64, u32)>(&bytes).ok()?;
        let at = DateTime::from_timestamp_millis(stamp)?;
        (at - now <= chrono::Duration::hours(6)).then_some((at, failures))
    }

    pub fn recent(captured: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        captured
            .filter(|t| *t <= now && now - *t < MIN_INTERVAL)
            .map(|t| t + MIN_INTERVAL)
    }
    pub fn finish(&self, next: Option<DateTime<Utc>>, failures: u32) -> io::Result<()> {
        if let Some(at) = next {
            let bytes = serde_json::to_vec(&(at.timestamp_millis(), failures))?;
            write_private(&self.schedule, &bytes)?;
        }
        Ok(())
    }
}

pub(crate) const MIN_INTERVAL: chrono::Duration = chrono::Duration::minutes(5);

/// 5, 10, 20, 40, 60, 60... minutes for the 1st, 2nd, 3rd... failure.
pub(crate) fn backoff(failures: u32) -> chrono::Duration {
    let factor = 1i64 << failures.saturating_sub(1).min(10);
    (MIN_INTERVAL * factor as i32).min(chrono::Duration::hours(1))
}

/// Atomic write: temporary file (0600) in the same directory, then rename.
/// The directory is created with 0700.
pub(crate) fn write_private(file: &Path, content: &[u8]) -> std::io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("cache");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = (|| {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        out.write_all(content)?;
        out.sync_all()?;
        std::fs::rename(&tmp, file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_gate_is_free_even_while_commands_start() {
        let folder = tempfile::tempdir().unwrap();
        let cache = folder.path().join("cache.json");
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = std::process::Command::new("/bin/true").status();
                    }
                });
            }
            let held = (0..5000)
                .filter(|_| Gate::lock(&cache).unwrap().is_none())
                .count();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(held, 0);
        });
    }
}
