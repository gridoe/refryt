//! Windows: Previous, Play/Pause and Next under the taskbar thumbnail, and the song's progress on
//! the taskbar button, both through `ITaskbarList3`.
//!
//! Windows makes the taskbar button when the window is first shown, and again after Explorer
//! restarts or the window comes back from the tray. Each time it says so with the
//! `TaskbarButtonCreated` message, which a window subclass catches to add the buttons and put the
//! progress back. A click arrives there too, as `WM_COMMAND`, and goes to the app through the
//! tray's queue, so it works while the window is minimised.
//!
//! What to show and when is decided outside the Windows code, where any platform can test it.

use std::time::{Duration, Instant};

/// A button under the thumbnail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Previous = 0x5201,
    PlayPause,
    Next,
}

impl Button {
    pub const ALL: [Button; 3] = [Button::Previous, Button::PlayPause, Button::Next];

    /// The button a `WM_COMMAND`'s `wParam` reports as clicked: its id in the low word,
    /// `THBN_CLICKED` in the high one.
    pub fn clicked(wparam: usize) -> Option<Button> {
        const THBN_CLICKED: usize = 0x1800;
        if (wparam >> 16) & 0xFFFF != THBN_CLICKED {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|b| *b as usize == wparam & 0xFFFF)
    }
}

/// The progress bar is in thousandths: finer than a taskbar button is wide.
pub const PROGRESS_SCALE: u64 = 1000;

/// The least time between two moves of the progress bar. A little under a second, so the app's
/// once-a-second frames are not each put off by a few milliseconds.
const PROGRESS_EVERY: Duration = Duration::from_millis(900);

/// What the taskbar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// There is a song for the buttons to act on.
    pub has_track: bool,
    /// The middle button reads Pause.
    pub playing: bool,
    /// Progress in thousandths, or `None` for no bar.
    pub progress: Option<u64>,
}

impl Status {
    /// `started` is whether anything has been played: a queue restored from the last run is not
    /// playing, so it gets working buttons and no bar.
    pub fn new(has_track: bool, started: bool, paused: bool, position: f64, duration: f64) -> Self {
        let progress = (has_track && started && duration > 0.0).then(|| {
            ((position / duration).clamp(0.0, 1.0) * PROGRESS_SCALE as f64).round() as u64
        });
        Self {
            has_track,
            playing: has_track && started && !paused,
            progress,
        }
    }

    /// Whether going from `self` to `next` only moves the bar along.
    fn only_moves(self, next: Status) -> bool {
        self.has_track == next.has_track
            && self.playing == next.playing
            && self.progress.is_some() == next.progress.is_some()
    }
}

/// What to do about the latest [`Status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Hand it to Windows.
    Send,
    /// Too soon after the last move: look again after this long.
    Wait(Duration),
    /// Windows already shows it.
    Nothing,
}

/// Holds the progress bar to about one move a second. Anything else (play, pause, a new or
/// vanished song) goes out at once.
#[derive(Default)]
pub struct Throttle {
    sent: Option<(Status, Instant)>,
}

impl Throttle {
    pub fn step(&mut self, next: Status, now: Instant) -> Step {
        if let Some((last, at)) = self.sent {
            if last == next {
                return Step::Nothing;
            }
            let since = now.saturating_duration_since(at);
            if last.only_moves(next) && since < PROGRESS_EVERY {
                return Step::Wait(PROGRESS_EVERY - since);
            }
        }
        self.sent = Some((next, now));
        Step::Send
    }

    /// What Windows was last told, to tell it again when the taskbar button is remade.
    pub fn sent(&self) -> Status {
        self.sent.map(|(s, _)| s).unwrap_or_default()
    }
}

/// A button's picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Previous,
    Play,
    Pause,
    Next,
}

/// The side of a button's icon in pixels: sharp up to 200% scaling, and shrinks cleanly below.
pub const ICON_PX: u32 = 32;

/// A glyph in one grey level `tone`, as premultiplied BGRA rows from the top, which is what a
/// 32-bit icon bitmap holds.
pub fn rasterise(glyph: Glyph, tone: u8) -> Option<Vec<u8>> {
    use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

    let mut path = PathBuilder::new();
    let triangle = |path: &mut PathBuilder, back: f32, tip: f32, top: f32, bottom: f32| {
        path.move_to(back, top);
        path.line_to(tip, (top + bottom) / 2.0);
        path.line_to(back, bottom);
        path.close();
    };
    let bar = |path: &mut PathBuilder, x, y, w, h| {
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            path.push_rect(rect);
        }
    };
    match glyph {
        // Nudged right, where the eye puts its middle.
        Glyph::Play => triangle(&mut path, 10.0, 25.0, 6.0, 26.0),
        Glyph::Pause => {
            bar(&mut path, 8.5, 6.5, 5.0, 19.0);
            bar(&mut path, 18.5, 6.5, 5.0, 19.0);
        }
        Glyph::Previous => {
            bar(&mut path, 6.5, 7.5, 3.5, 17.0);
            triangle(&mut path, 24.5, 11.5, 7.5, 24.5);
        }
        Glyph::Next => {
            triangle(&mut path, 7.5, 20.5, 7.5, 24.5);
            bar(&mut path, 22.0, 7.5, 3.5, 17.0);
        }
    }
    let mut pixmap = Pixmap::new(ICON_PX, ICON_PX)?;
    let mut paint = Paint::default();
    paint.set_color_rgba8(tone, tone, tone, 255);
    paint.anti_alias = true;
    pixmap.fill_path(
        &path.finish()?,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    // Grey, so swapping red and blue changes nothing and the bytes are BGRA as they stand.
    Some(pixmap.take())
}

#[cfg(target_os = "windows")]
pub use win::{install, publish};

#[cfg(target_os = "windows")]
mod win {
    use std::cell::RefCell;
    use std::time::Instant;

    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND as ComHwnd;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{
        ITaskbarList3, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
        THBF_DISABLED, THBF_ENABLED, THUMBBUTTON, TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::HICON as ComIcon;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject,
    };
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, CreateIconIndirect, DestroyIcon, HICON, ICONINFO,
        MSGFLT_ALLOW, RegisterWindowMessageW, WM_COMMAND, WM_NCDESTROY, WM_SETTINGCHANGE,
    };

    use super::{Button, Glyph, ICON_PX, PROGRESS_SCALE, Status, Step, Throttle};
    use crate::tray::TrayAction;

    /// Tells this subclass apart from the others on the window.
    const SUBCLASS_ID: usize = 2;

    /// Everything the window procedure needs. All of it lives on the UI thread, which owns the
    /// window.
    struct Taskbar {
        hwnd: HWND,
        ctx: egui::Context,
        list: ITaskbarList3,
        icons: Icons,
        /// The registered `TaskbarButtonCreated` message.
        created: u32,
        /// Whether the current taskbar button has the three buttons.
        added: bool,
        throttle: Throttle,
    }

    thread_local! {
        static TASKBAR: RefCell<Option<Taskbar>> = const { RefCell::new(None) };
    }

    /// Run `f` on the taskbar state, if there is one and nobody is already using it. COM calls can
    /// let further window messages in, so they are made outside this.
    fn with<R>(f: impl FnOnce(&mut Taskbar) -> R) -> Option<R> {
        TASKBAR.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
    }

    /// Watch the app's window. Call once, on the UI thread, before the window is first shown.
    /// Failing only costs the buttons and the bar.
    pub fn install(handles: &impl HasWindowHandle, ctx: &egui::Context) {
        let Some(RawWindowHandle::Win32(handle)) = handles.window_handle().ok().map(|h| h.as_raw())
        else {
            return;
        };
        let hwnd = handle.hwnd.get() as HWND;
        // SAFETY: plain COM setup on this thread. winit has usually done it already, which is
        // reported and harmless.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // SAFETY: as above.
        let list: windows::core::Result<ITaskbarList3> = unsafe {
            CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                .and_then(|list: ITaskbarList3| list.HrInit().map(|()| list))
        };
        let list = match list {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(%e, "taskbar: no ITaskbarList3");
                return;
            }
        };
        let Some(icons) = Icons::new(light_taskbar()) else {
            tracing::warn!("taskbar: could not draw the button icons");
            return;
        };
        let name: Vec<u16> = "TaskbarButtonCreated\0".encode_utf16().collect();
        // SAFETY: a nul-terminated name, and eframe's live window on the thread that owns it.
        let created = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        TASKBAR.set(Some(Taskbar {
            hwnd,
            ctx: ctx.clone(),
            list,
            icons,
            created,
            added: false,
            throttle: Throttle::default(),
        }));
        unsafe {
            // Explorer's message has to get through even if the app runs as administrator.
            ChangeWindowMessageFilterEx(hwnd, created, MSGFLT_ALLOW, std::ptr::null_mut());
            if SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, 0) == 0 {
                tracing::warn!("taskbar: could not watch the window");
                TASKBAR.set(None);
            }
        }
    }

    /// Show `status`. Cheap to call every frame: Windows is only told about changes, and the bar
    /// only about once a second.
    pub fn publish(status: Status) {
        let Some((step, ctx)) = with(|t| {
            let before = t.throttle.sent();
            let step = t.throttle.step(status, Instant::now());
            let buttons = (before.has_track, before.playing) != (status.has_track, status.playing);
            ((step, buttons), t.ctx.clone())
        }) else {
            return;
        };
        match step {
            (Step::Send, buttons) => {
                if buttons {
                    show_buttons();
                }
                show_progress();
            }
            // A pause or a seek may be the last thing to happen for a while, so ask for the frame
            // that sends it.
            (Step::Wait(after), _) => ctx.request_repaint_after(after),
            (Step::Nothing, _) => {}
        }
    }

    /// Give the taskbar button its three buttons.
    fn add_buttons() {
        let Some((list, hwnd, buttons)) =
            with(|t| (t.list.clone(), ComHwnd(t.hwnd as _), t.buttons()))
        else {
            return;
        };
        // SAFETY: a live window and icons, on the thread that owns them.
        match unsafe { list.ThumbBarAddButtons(hwnd, &buttons) } {
            Ok(()) => {
                with(|t| t.added = true);
            }
            Err(e) => tracing::debug!(%e, "taskbar: could not add the buttons"),
        }
    }

    fn show_buttons() {
        let Some((list, hwnd, buttons)) = with(|t| {
            t.added
                .then(|| (t.list.clone(), ComHwnd(t.hwnd as _), t.buttons()))
        })
        .flatten() else {
            return;
        };
        // SAFETY: as in `add_buttons`.
        if let Err(e) = unsafe { list.ThumbBarUpdateButtons(hwnd, &buttons) } {
            tracing::debug!(%e, "taskbar: could not update the buttons");
        }
    }

    fn show_progress() {
        let Some((list, hwnd, status)) =
            with(|t| (t.list.clone(), ComHwnd(t.hwnd as _), t.throttle.sent()))
        else {
            return;
        };
        // SAFETY: a live window on its own thread. Both fail while it is hidden in the tray and
        // has no taskbar button, which is fine: it is told again when the button is remade.
        unsafe {
            match status.progress {
                Some(done) => {
                    let _ = list.SetProgressValue(hwnd, done, PROGRESS_SCALE);
                    let state = if status.playing {
                        TBPF_NORMAL
                    } else {
                        TBPF_PAUSED
                    };
                    let _ = list.SetProgressState(hwnd, state);
                }
                None => {
                    let _ = list.SetProgressState(hwnd, TBPF_NOPROGRESS);
                }
            }
        }
    }

    impl Taskbar {
        fn buttons(&self) -> [THUMBBUTTON; 3] {
            let status = self.throttle.sent();
            Button::ALL.map(|button| {
                let (icon, tip) = match button {
                    Button::Previous => (self.icons.previous, "Previous"),
                    Button::PlayPause if status.playing => (self.icons.pause, "Pause"),
                    Button::PlayPause => (self.icons.play, "Play"),
                    Button::Next => (self.icons.next, "Next"),
                };
                let mut out = THUMBBUTTON {
                    dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    iId: button as u32,
                    hIcon: ComIcon(icon as _),
                    dwFlags: if status.has_track {
                        THBF_ENABLED
                    } else {
                        THBF_DISABLED
                    },
                    ..Default::default()
                };
                // The array is zeroed and far longer than any tip, so it stays terminated.
                for (slot, unit) in out.szTip.iter_mut().zip(tip.encode_utf16()) {
                    *slot = unit;
                }
                out
            })
        }
    }

    unsafe extern "system" fn subclass(
        h: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if msg == WM_COMMAND
            && let Some(button) = Button::clicked(wparam)
            && let Some(ctx) = with(|t| t.ctx.clone())
        {
            let action = match button {
                Button::Previous => TrayAction::Previous,
                Button::PlayPause => TrayAction::PlayPause,
                Button::Next => TrayAction::Next,
            };
            crate::tray::inject(&ctx, action);
            return 0;
        }
        if msg == WM_NCDESTROY {
            // SAFETY: removing this procedure from the window it is running on.
            unsafe { RemoveWindowSubclass(h, Some(subclass), SUBCLASS_ID) };
            TASKBAR.set(None);
        } else if msg == WM_SETTINGCHANGE {
            retheme();
        } else if with(|t| msg == t.created && msg != 0) == Some(true) {
            with(|t| t.added = false);
            add_buttons();
            show_progress();
        }
        // SAFETY: the arguments as they came in.
        unsafe { DefSubclassProc(h, msg, wparam, lparam) }
    }

    /// Redraw the icons if the taskbar changed between light and dark.
    fn retheme() {
        let light = light_taskbar();
        if with(|t| t.icons.light != light) != Some(true) {
            return;
        }
        let Some(icons) = Icons::new(light) else {
            return;
        };
        // The old ones are destroyed only after the taskbar has the new ones.
        let old = with(|t| std::mem::replace(&mut t.icons, icons));
        show_buttons();
        drop(old);
    }

    /// Whether the taskbar and its previews are light: the system's half of the light or dark
    /// choice, which need not match the apps' half or the app's own theme.
    fn light_taskbar() -> bool {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let value = wide("SystemUsesLightTheme");
        let mut data = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: nul-terminated names, and a buffer of the size passed with it.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &mut size,
            )
        };
        status == 0 && data != 0
    }

    /// The four button icons, in the tone that reads on the taskbar.
    struct Icons {
        light: bool,
        previous: HICON,
        play: HICON,
        pause: HICON,
        next: HICON,
    }

    impl Icons {
        fn new(light: bool) -> Option<Self> {
            let tone = if light { 24 } else { 255 };
            // Zero is no icon, which `drop` skips, so a failure part way frees the rest.
            let draw = |glyph| icon(glyph, tone).unwrap_or(0);
            let icons = Self {
                light,
                previous: draw(Glyph::Previous),
                play: draw(Glyph::Play),
                pause: draw(Glyph::Pause),
                next: draw(Glyph::Next),
            };
            [icons.previous, icons.play, icons.pause, icons.next]
                .iter()
                .all(|&i| i != 0)
                .then_some(icons)
        }
    }

    impl Drop for Icons {
        fn drop(&mut self) {
            for icon in [self.previous, self.play, self.pause, self.next] {
                if icon != 0 {
                    // SAFETY: an icon this struct made and owns.
                    unsafe { DestroyIcon(icon) };
                }
            }
        }
    }

    fn icon(glyph: Glyph, tone: u8) -> Option<HICON> {
        let pixels = super::rasterise(glyph, tone)?;
        let side = ICON_PX as i32;
        // SAFETY: the bitmap is `side` by `side` at 32 bits, so it holds exactly `pixels.len()`
        // bytes. Both bitmaps are copied into the icon and freed here.
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = side;
            // Negative: rows from the top, as the pixels are.
            info.bmiHeader.biHeight = -side;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB as _;
            let mut bits = std::ptr::null_mut();
            let colour = CreateDIBSection(0, &info, DIB_RGB_COLORS, &mut bits, 0, 0);
            if colour == 0 {
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
            // The mask is not used where the colour has alpha, but must be given.
            let blank = [0u8; (ICON_PX * ICON_PX / 8) as usize];
            let mask = CreateBitmap(side, side, 1, 1, blank.as_ptr().cast());
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: colour,
            });
            DeleteObject(colour);
            DeleteObject(mask);
            (icon != 0).then_some(icon)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_told_from_other_commands() {
        for button in Button::ALL {
            assert_eq!(Button::clicked(0x1800_0000 | button as usize), Some(button));
            // The same id from a menu (high word zero) is not a thumbnail click.
            assert_eq!(Button::clicked(button as usize), None);
        }
        assert_eq!(Button::clicked(0x1800_0000 | 7), None);
    }

    #[test]
    fn the_bar_shows_only_for_a_song_that_has_started() {
        let restored = Status::new(true, false, false, 30.0, 180.0);
        assert!(restored.has_track && !restored.playing);
        assert_eq!(restored.progress, None);
        assert_eq!(Status::new(false, true, false, 0.0, 0.0), Status::default());
        let paused = Status::new(true, true, true, 45.0, 180.0);
        assert!(!paused.playing);
        assert_eq!(paused.progress, Some(250));
        assert_eq!(
            Status::new(true, true, false, 200.0, 180.0).progress,
            Some(PROGRESS_SCALE)
        );
        assert_eq!(Status::new(true, true, false, 1.0, 0.0).progress, None);
    }

    #[test]
    fn the_bar_moves_once_a_second_and_the_rest_goes_at_once() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let playing = |position| Status::new(true, true, false, position, 100.0);

        assert_eq!(throttle.step(playing(1.0), at(0)), Step::Send);
        assert_eq!(throttle.step(playing(1.0), at(5000)), Step::Nothing);
        assert_eq!(throttle.step(playing(2.0), at(5000)), Step::Send);
        assert_eq!(
            throttle.step(playing(50.0), at(5400)),
            Step::Wait(Duration::from_millis(500))
        );
        // Held back, not forgotten.
        assert_eq!(throttle.sent(), playing(2.0));
        assert_eq!(throttle.step(playing(50.0), at(5900)), Step::Send);
        let paused = Status::new(true, true, true, 50.0, 100.0);
        assert_eq!(throttle.step(paused, at(5901)), Step::Send);
        assert_eq!(throttle.step(Status::default(), at(5902)), Step::Send);
    }

    #[test]
    fn every_glyph_draws_and_keeps_a_clear_edge() {
        for glyph in [Glyph::Previous, Glyph::Play, Glyph::Pause, Glyph::Next] {
            let pixels = rasterise(glyph, 255).expect("the glyph draws");
            assert_eq!(pixels.len(), (ICON_PX * ICON_PX * 4) as usize);
            let alpha = |x: u32, y: u32| pixels[((y * ICON_PX + x) * 4 + 3) as usize];
            assert!((0..ICON_PX).any(|x| alpha(x, ICON_PX / 2) == 255));
            assert!((0..ICON_PX).all(|i| alpha(i, 0) == 0 && alpha(0, i) == 0));
        }
    }
}
