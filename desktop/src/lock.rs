//! One writer at a time, across processes.
//!
//! The app and the headless scheduled run are separate processes that can
//! both want to record a snapshot. SQLite keeps the database consistent either
//! way, but two full scans racing for the disk help nobody, and the second
//! writer would fail on a lock timeout. So every long write (snapshot,
//! clean-up, compaction) first takes this lock: an exclusively locked file in
//! the data directory. The operating system releases it when the holder
//! exits, however it exits.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// File name inside the data directory.
pub const FILE_NAME: &str = "writer.lock";

/// Held while one process writes; dropping it releases the lock.
#[derive(Debug)]
pub struct WriterLock {
    _file: File,
}

impl WriterLock {
    /// Take the lock, or `None` right away if another process holds it.
    pub fn try_acquire(data_dir: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(data_dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data_dir.join(FILE_NAME))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Keep trying for up to `patience`, looking again every `pause`.
    pub fn acquire_within(
        data_dir: &Path,
        patience: Duration,
        pause: Duration,
    ) -> io::Result<Option<Self>> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(lock) = Self::try_acquire(data_dir)? {
                return Ok(Some(lock));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(pause);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_second_holder_is_turned_away_until_the_first_lets_go() {
        let td = TempDir::new().unwrap();
        let first = WriterLock::try_acquire(td.path()).unwrap();
        assert!(first.is_some());
        assert!(WriterLock::try_acquire(td.path()).unwrap().is_none());
        drop(first);
        assert!(WriterLock::try_acquire(td.path()).unwrap().is_some());
    }

    #[test]
    fn waiting_gives_up_after_its_patience() {
        let td = TempDir::new().unwrap();
        let _held = WriterLock::try_acquire(td.path()).unwrap().unwrap();
        let started = Instant::now();
        let got = WriterLock::acquire_within(
            td.path(),
            Duration::from_millis(120),
            Duration::from_millis(20),
        )
        .unwrap();
        assert!(got.is_none());
        assert!(started.elapsed() >= Duration::from_millis(120));
    }

    #[test]
    fn waiting_succeeds_once_the_lock_is_released() {
        let td = TempDir::new().unwrap();
        let held = WriterLock::try_acquire(td.path()).unwrap().unwrap();
        let dir = td.path().to_path_buf();
        let waiter = thread::spawn(move || {
            WriterLock::acquire_within(&dir, Duration::from_secs(5), Duration::from_millis(10))
        });
        thread::sleep(Duration::from_millis(60));
        drop(held);
        assert!(waiter.join().unwrap().unwrap().is_some());
    }

    #[test]
    fn creates_the_data_directory_when_it_is_missing() {
        let td = TempDir::new().unwrap();
        let dir = td.path().join("not-yet");
        assert!(WriterLock::try_acquire(&dir).unwrap().is_some());
        assert!(dir.join(FILE_NAME).exists());
    }
}
