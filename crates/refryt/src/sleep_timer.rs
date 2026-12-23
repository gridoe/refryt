//! Sleep timer: pauses playback after a chosen number of minutes (measured on the wall clock so
//! sleep/suspend counts sensibly), or stops at the end of the current song without advancing the
//! queue or repeating.
//!
//! A timed timer waits on a single background thread so it still fires while the window is
//! minimised or hidden to the tray without needing UI frames to be painted. It pauses mpv
//! directly through a shared handle and wakes the UI once so the indicator clears and the toast
//! appears. An idle window never schedules per-second repaints for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

/// The durations offered in the Sleep timer menu, matching refrify.
pub const SLEEP_MINUTES: [u64; 6] = [5, 10, 15, 30, 45, 60];

/// How long a timed watcher waits between wall-clock checks, so waking from suspend fires
/// promptly even on platforms where monotonic timers pause during sleep.
const MAX_WAIT_SLICE: Duration = Duration::from_secs(30);

/// Human label for one of [`SLEEP_MINUTES`].
pub fn minutes_label(minutes: u64) -> String {
    if minutes == 60 {
        "1 hour".to_owned()
    } else {
        format!("{minutes} minutes")
    }
}

/// Format a remaining duration for the quiet indicator's hover hint.
pub fn format_remaining(left: Duration) -> String {
    let secs = left.as_secs();
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600).div_ceil(60);
        if m == 60 {
            format!("{} h left", h + 1)
        } else if m == 0 {
            format!("{h} h left")
        } else {
            format!("{h} h {m} min left")
        }
    } else if secs >= 60 {
        let m = secs.div_ceil(60);
        format!("{m} min left")
    } else if secs > 0 {
        format!("{secs} s left")
    } else {
        "ending now".to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Pause when the wall clock reaches this instant.
    At(SystemTime),
    /// Stop when the current song finishes, without advancing or repeating.
    EndOfSong,
}

pub struct SleepTimer {
    mode: Option<Mode>,
    cancel: Option<mpsc::Sender<()>>,
    fired: Arc<AtomicBool>,
    mpv: Arc<Mutex<Option<Arc<libmpv2::Mpv>>>>,
}

impl Default for SleepTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SleepTimer {
    fn drop(&mut self) {
        self.stop_watcher();
    }
}

impl SleepTimer {
    pub fn new() -> Self {
        Self {
            mode: None,
            cancel: None,
            fired: Arc::new(AtomicBool::new(false)),
            mpv: Arc::new(Mutex::new(None)),
        }
    }

    /// Keep the watcher's mpv handle current when `Player::handle` is created lazily.
    pub fn set_mpv(&self, mpv: Option<Arc<libmpv2::Mpv>>) {
        if let Ok(mut slot) = self.mpv.lock() {
            *slot = mpv;
        }
    }

    /// Arm a timed timer for `minutes` from `now`, without spawning a thread (for unit tests).
    pub fn set_minutes(&mut self, minutes: u64, now: SystemTime) -> SystemTime {
        self.stop_watcher();
        self.fired.store(false, Ordering::SeqCst);
        let deadline = now + Duration::from_secs(minutes * 60);
        self.mode = Some(Mode::At(deadline));
        deadline
    }

    /// Arm a timed timer and start the background watcher that pauses mpv directly on expiry.
    pub fn start_minutes(
        &mut self,
        minutes: u64,
        now: SystemTime,
        mpv: Option<Arc<libmpv2::Mpv>>,
        ctx: egui::Context,
    ) {
        let deadline = self.set_minutes(minutes, now);
        self.set_mpv(mpv);
        let (tx, rx) = mpsc::channel();
        let fired = Arc::clone(&self.fired);
        let mpv_slot = Arc::clone(&self.mpv);
        self.cancel = Some(tx);
        let spawned = std::thread::Builder::new()
            .name("sleep-timer".to_owned())
            .spawn(move || {
                watch_until(deadline, rx, fired, mpv_slot, move || {
                    ctx.request_repaint();
                });
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not spawn sleep timer thread");
            self.cancel = None;
        }
    }

    /// Arm the timer to stop at the end of the current song.
    pub fn set_end_of_song(&mut self) {
        self.stop_watcher();
        self.fired.store(false, Ordering::SeqCst);
        self.mode = Some(Mode::EndOfSong);
    }

    /// Cancel any active sleep timer.
    pub fn clear(&mut self) {
        self.stop_watcher();
        self.fired.store(false, Ordering::SeqCst);
        self.mode = None;
    }

    pub fn mode(&self) -> Option<Mode> {
        self.mode
    }

    pub fn is_active(&self) -> bool {
        self.mode.is_some()
    }

    pub fn remaining(&self, now: SystemTime) -> Option<Duration> {
        match self.mode {
            Some(Mode::At(deadline)) => Some(deadline.duration_since(now).unwrap_or_default()),
            _ => None,
        }
    }

    /// Tooltip text for the quiet indicator when active.
    pub fn hint(&self, now: SystemTime) -> String {
        match self.mode {
            Some(Mode::At(deadline)) => {
                let left = deadline.duration_since(now).unwrap_or_default();
                format!("Sleep timer: {}", format_remaining(left))
            }
            Some(Mode::EndOfSong) => "Sleep timer: end of song".to_owned(),
            None => "Sleep timer".to_owned(),
        }
    }

    /// Returns `true` once when a timed timer has expired (either detected here or already fired
    /// by the watcher thread while the window was hidden/minimised), clearing it.
    pub fn take_expired(&mut self, now: SystemTime) -> bool {
        let wall_expired = matches!(self.mode, Some(Mode::At(deadline)) if now >= deadline);
        let thread_fired = self.fired.swap(false, Ordering::SeqCst);
        if wall_expired || thread_fired {
            self.stop_watcher();
            self.mode = None;
            return true;
        }
        false
    }

    /// Returns `true` once when "End of song" was armed, clearing it so the caller stops without
    /// advancing the queue or repeating.
    pub fn take_end_of_song(&mut self) -> bool {
        if self.mode == Some(Mode::EndOfSong) {
            self.mode = None;
            return true;
        }
        false
    }

    fn stop_watcher(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }
}

fn watch_until(
    deadline: SystemTime,
    cancel_rx: mpsc::Receiver<()>,
    fired: Arc<AtomicBool>,
    mpv_slot: Arc<Mutex<Option<Arc<libmpv2::Mpv>>>>,
    wake: impl FnOnce(),
) {
    loop {
        let now = SystemTime::now();
        if now >= deadline {
            fired.store(true, Ordering::SeqCst);
            if let Ok(guard) = mpv_slot.lock()
                && let Some(mpv) = guard.as_ref()
            {
                let _ = mpv.set_property("pause", true);
            }
            wake();
            return;
        }
        let left = deadline.duration_since(now).unwrap_or_default();
        let wait = left.min(MAX_WAIT_SLICE);
        match cancel_rx.recv_timeout(wait) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_timer_expires_on_wall_clock_and_clears_once() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let mut timer = SleepTimer::new();
        let deadline = timer.set_minutes(15, t0);
        assert!(timer.is_active());
        assert_eq!(timer.remaining(t0), Some(Duration::from_secs(15 * 60)));
        assert!(!timer.take_expired(t0 + Duration::from_secs(14 * 60 + 59)));
        assert!(timer.is_active());
        // Jumping past the deadline (as across suspend) fires immediately and clears.
        assert!(timer.take_expired(deadline + Duration::from_secs(600)));
        assert!(!timer.is_active());
        assert!(!timer.take_expired(deadline + Duration::from_secs(601)));
    }

    #[test]
    fn end_of_song_is_consumed_once_and_ignores_wall_clock() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(500);
        let mut timer = SleepTimer::new();
        timer.set_end_of_song();
        assert!(timer.is_active());
        assert_eq!(timer.remaining(t0), None);
        assert!(!timer.take_expired(t0 + Duration::from_secs(86_400)));
        assert_eq!(timer.hint(t0), "Sleep timer: end of song");
        assert!(timer.take_end_of_song());
        assert!(!timer.is_active());
        assert!(!timer.take_end_of_song());
    }

    #[test]
    fn clear_and_replace_cancel_previous_mode() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let mut timer = SleepTimer::new();
        timer.set_minutes(5, t0);
        timer.set_end_of_song();
        assert!(!timer.take_expired(t0 + Duration::from_secs(600)));
        assert_eq!(timer.mode(), Some(Mode::EndOfSong));
        timer.clear();
        assert!(!timer.is_active());
        assert!(!timer.take_end_of_song());
    }

    #[test]
    fn watcher_fires_without_ui_frames_and_respects_cancel() {
        let (tx, rx) = mpsc::channel();
        let fired = Arc::new(AtomicBool::new(false));
        let woke = Arc::new(AtomicBool::new(false));
        let woke_thread = Arc::clone(&woke);
        let fired_thread = Arc::clone(&fired);
        let deadline = SystemTime::now() + Duration::from_millis(30);
        let handle = std::thread::spawn(move || {
            watch_until(
                deadline,
                rx,
                fired_thread,
                Arc::new(Mutex::new(None)),
                move || {
                    woke_thread.store(true, Ordering::SeqCst);
                },
            );
        });
        handle.join().unwrap();
        drop(tx);
        assert!(fired.load(Ordering::SeqCst));
        assert!(woke.load(Ordering::SeqCst));

        // Cancelling stops the thread without firing.
        let (tx, rx) = mpsc::channel();
        let fired = Arc::new(AtomicBool::new(false));
        let woke = Arc::new(AtomicBool::new(false));
        let woke_thread = Arc::clone(&woke);
        let fired_thread = Arc::clone(&fired);
        let deadline = SystemTime::now() + Duration::from_secs(60);
        let handle = std::thread::spawn(move || {
            watch_until(
                deadline,
                rx,
                fired_thread,
                Arc::new(Mutex::new(None)),
                move || {
                    woke_thread.store(true, Ordering::SeqCst);
                },
            );
        });
        tx.send(()).unwrap();
        handle.join().unwrap();
        assert!(!fired.load(Ordering::SeqCst));
        assert!(!woke.load(Ordering::SeqCst));
    }

    #[test]
    fn hints_and_labels_format_cleanly() {
        assert_eq!(minutes_label(15), "15 minutes");
        assert_eq!(minutes_label(60), "1 hour");
        assert_eq!(
            format_remaining(Duration::from_secs(14 * 60 + 1)),
            "15 min left"
        );
        assert_eq!(format_remaining(Duration::from_secs(60)), "1 min left");
        assert_eq!(format_remaining(Duration::from_secs(45)), "45 s left");
        assert_eq!(format_remaining(Duration::from_secs(3600)), "1 h left");
        assert_eq!(
            format_remaining(Duration::from_secs(3660)),
            "1 h 1 min left"
        );
    }
}
