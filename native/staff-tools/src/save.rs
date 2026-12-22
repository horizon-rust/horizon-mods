//! Saving off the tick threads: a hook hands over a snapshot and one thread writes the latest.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

type Write<T> = dyn Fn(&T) -> io::Result<()> + Send + Sync;

struct Slot<T> {
    next: Option<T>,
    closed: bool,
}

struct Shared<T> {
    slot: Mutex<Slot<T>>,
    wake: Condvar,
    failed: AtomicBool,
    write: Box<Write<T>>,
}

impl<T> Shared<T> {
    fn slot(&self) -> MutexGuard<'_, Slot<T>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self) {
        loop {
            let mut slot = self.slot();
            while slot.next.is_none() && !slot.closed {
                slot = self.wake.wait(slot).unwrap_or_else(|e| e.into_inner());
            }
            let Some(next) = slot.next.take() else {
                return;
            };
            drop(slot);
            if let Err(error) = (self.write)(&next) {
                eprintln!("[staff-tools] saving: {error}");
                self.failed.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// Snapshots waiting to be written are replaced by newer ones. Dropping it writes the last.
pub struct Saver<T> {
    shared: Arc<Shared<T>>,
    thread: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Saver<T> {
    pub fn new(write: impl Fn(&T) -> io::Result<()> + Send + Sync + 'static) -> Self {
        Self {
            shared: Arc::new(Shared {
                slot: Mutex::new(Slot {
                    next: None,
                    closed: false,
                }),
                wake: Condvar::new(),
                failed: AtomicBool::new(false),
                write: Box::new(write),
            }),
            thread: None,
        }
    }

    /// Never waits for the disk.
    pub fn save(&mut self, snapshot: T) {
        self.shared.slot().next = Some(snapshot);
        if self.thread.is_none() {
            let shared = self.shared.clone();
            match std::thread::Builder::new()
                .name("staff-tools-save".into())
                .spawn(move || shared.run())
            {
                Ok(thread) => self.thread = Some(thread),
                Err(error) => {
                    eprintln!("[staff-tools] saving: {error}");
                    self.shared.failed.store(true, Ordering::Relaxed);
                }
            }
        }
        self.shared.wake.notify_one();
    }

    /// Whether a write failed since the last call: the caller saves again.
    pub fn take_failed(&self) -> bool {
        self.shared.failed.swap(false, Ordering::Relaxed)
    }
}

impl<T> Drop for Saver<T> {
    fn drop(&mut self) {
        self.shared.slot().closed = true;
        self.shared.wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_stalled_disk_holds_up_no_save_and_the_latest_snapshot_is_written() {
        let (started, writing) = mpsc::channel();
        let (release, stalled) = mpsc::channel::<()>();
        let stalled = Mutex::new(stalled);
        let written = Arc::new(Mutex::new(Vec::new()));
        let seen = written.clone();
        let mut saver = Saver::new(move |&n: &u32| {
            let _ = started.send(());
            let _ = stalled.lock().unwrap().recv_timeout(Duration::from_secs(5));
            seen.lock().unwrap().push(n);
            Ok(())
        });
        saver.save(1);
        writing.recv_timeout(Duration::from_secs(5)).unwrap();
        saver.save(2);
        saver.save(3);
        assert!(written.lock().unwrap().is_empty(), "a save waited");
        drop(release);
        drop(saver);
        assert_eq!(*written.lock().unwrap(), [1, 3]);
    }
}
