//! Windows 11: the Snap Layouts flyout over our own maximise button.
//!
//! The system shows it over whatever a window's `WM_NCHITTEST` calls `HTMAXBUTTON`. Answering
//! that turns the button into non-client area: winit stops hearing about the pointer there, and a
//! click would be the system's to handle. So a window subclass watches the non-client messages and
//! hands egui the same moves, presses and releases it would have had, and the button lights and
//! clicks as any other. A press there is never passed on to Windows, or the window would be
//! maximised twice.
//!
//! The button says where it is each frame ([`record`]) and that is published for the window
//! procedure when the frame ends, unless the button was not drawn or something is over it. On
//! Windows 10, which has no flyout, none of this is installed.
//!
//! The bookkeeping is apart from the Windows code, where any platform can test it.

use egui::{Context, Event, LayerId, PointerButton, Pos2, Rect};

/// A rectangle in the window's physical client pixels: left, top, right, bottom.
pub type Area = [i32; 4];

/// Whether `area` holds the point. The right and bottom edges are outside it.
pub fn inside(area: Option<Area>, x: i32, y: i32) -> bool {
    area.is_some_and(|[left, top, right, bottom]| {
        (left..right).contains(&x) && (top..bottom).contains(&y)
    })
}

/// Whether the build number is Windows 11's.
pub fn has_snap_layouts(build: &str) -> bool {
    build.trim().parse::<u32>().is_ok_and(|b| b >= 22000)
}

/// A position or press still to be given to egui, in client pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Move(i32, i32),
    Press(i32, i32, bool),
    Gone,
}

/// The pointer as far as the non-client messages tell it.
#[derive(Debug, Default)]
pub struct Pointer {
    /// Where it is while it is over the button, or held down from it.
    over: Option<(i32, i32)>,
    pressed: bool,
    /// It left the button, and whatever winit says this frame is newer than that.
    left: bool,
    queued: Vec<Input>,
}

impl Pointer {
    /// The pointer moved over the button. `false` if that is nothing new.
    pub fn over_button(&mut self, x: i32, y: i32) -> bool {
        if self.over == Some((x, y)) {
            return false;
        }
        self.over = Some((x, y));
        self.left = false;
        self.queued.push(Input::Move(x, y));
        true
    }

    /// The pointer left the button for somewhere non-client, or the window altogether. `false`
    /// if it was not on the button, or the button is held, when the release says where it went.
    pub fn left_button(&mut self) -> bool {
        if self.pressed || self.over.take().is_none() {
            return false;
        }
        if self.queued.iter().any(|i| matches!(i, Input::Press(..))) {
            self.queued.push(Input::Gone);
        } else {
            self.queued.clear();
            self.left = true;
        }
        true
    }

    /// A client-area move. `true` while the button is held, when the move is ours to report and
    /// winit must not see it; otherwise winit reports it, and we step out of its way.
    pub fn client_move(&mut self, x: i32, y: i32) -> bool {
        if self.pressed {
            self.over = Some((x, y));
            self.queued.push(Input::Move(x, y));
            return true;
        }
        if self.over.take().is_some() {
            self.queued.retain(|i| !matches!(i, Input::Move(..)));
        }
        self.left = false;
        false
    }

    pub fn press(&mut self, x: i32, y: i32) {
        self.over = Some((x, y));
        self.pressed = true;
        self.left = false;
        self.queued.push(Input::Move(x, y));
        self.queued.push(Input::Press(x, y, true));
    }

    /// The button came up. `false` if the press was not ours.
    pub fn release(&mut self, x: i32, y: i32, area: Option<Area>, in_client: bool) -> bool {
        if !std::mem::take(&mut self.pressed) {
            return false;
        }
        self.queued.push(Input::Move(x, y));
        self.queued.push(Input::Press(x, y, false));
        self.over = inside(area, x, y).then_some((x, y));
        if !in_client {
            self.over = None;
            self.queued.push(Input::Gone);
        }
        true
    }

    /// Something took the mouse while the button was held: let go without clicking.
    pub fn cancel(&mut self) -> bool {
        if !std::mem::take(&mut self.pressed) {
            return false;
        }
        self.over = None;
        // Released far from where it was pressed, which no widget takes for a click.
        self.queued.push(Input::Move(-10_000, -10_000));
        self.queued.push(Input::Press(-10_000, -10_000, false));
        self.queued.push(Input::Gone);
        true
    }

    /// Add what was collected to the events egui is about to read.
    pub fn feed(&mut self, events: &mut Vec<Event>, pixels_per_point: f32) {
        let at = |x: i32, y: i32| Pos2::new(x as f32, y as f32) / pixels_per_point;
        if std::mem::take(&mut self.left) {
            // First, so that a move winit saw on the way out wins.
            events.insert(0, Event::PointerGone);
        }
        events.extend(self.queued.drain(..).map(|input| match input {
            Input::Move(x, y) => Event::PointerMoved(at(x, y)),
            Input::Press(x, y, pressed) => Event::PointerButton {
                pos: at(x, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
            Input::Gone => Event::PointerGone,
        }));
        // winit saw the pointer leave the client area for the button, and said it was gone.
        if let Some((x, y)) = self.over {
            let last = events
                .iter()
                .rev()
                .find(|e| matches!(e, Event::PointerGone | Event::PointerMoved(_)));
            if matches!(last, Some(Event::PointerGone)) {
                events.push(Event::PointerMoved(at(x, y)));
            }
        }
    }
}

fn record_id() -> egui::Id {
    egui::Id::new("refryt-snap-maximise")
}

/// The maximise button was drawn here this frame.
pub fn record(ui: &egui::Ui, button: &egui::Response) {
    if ui.is_enabled() && ui.is_rect_visible(button.rect) {
        let drawn = Some((button.layer_id, button.rect));
        ui.ctx().data_mut(|d| d.insert_temp(record_id(), drawn));
    }
}

/// Where the button is, for the frame just drawn: nowhere if it was not drawn, or a dialog or menu
/// lies over any part of it. Takes the record, so a frame without the button clears it.
pub fn published(ctx: &Context) -> Option<Area> {
    let (layer, rect) = ctx
        .data_mut(|d| d.remove_temp::<Option<(LayerId, Rect)>>(record_id()))
        .flatten()?;
    let edge = rect.shrink(1.0);
    let covered = [
        edge.center(),
        edge.left_top(),
        edge.right_top(),
        edge.left_bottom(),
        edge.right_bottom(),
    ]
    .into_iter()
    .any(|p| ctx.layer_id_at(p).is_some_and(|top| top != layer));
    let scale = ctx.pixels_per_point();
    let px = |v: f32| (v * scale).round() as i32;
    (!covered).then(|| {
        [
            px(rect.left()),
            px(rect.top()),
            px(rect.right()),
            px(rect.bottom()),
        ]
    })
}

#[cfg(target_os = "windows")]
pub use win::install;

#[cfg(target_os = "windows")]
mod win {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use egui::Context;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
    };
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, HTCLIENT, HTMAXBUTTON, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_CAPTURECHANGED, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
        WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONDOWN,
        WM_NCRBUTTONUP,
    };

    use super::{Area, Pointer, inside};

    /// Tells this subclass apart from the others on the window.
    const SUBCLASS_ID: usize = 3;

    struct Shared {
        area: Option<Area>,
        pointer: Pointer,
        /// To ask for the frame that shows what a message changed.
        ctx: Option<Context>,
    }

    static SHARED: Mutex<Shared> = Mutex::new(Shared {
        area: None,
        pointer: Pointer {
            over: None,
            pressed: false,
            left: false,
            queued: Vec::new(),
        },
        ctx: None,
    });

    /// Never held across a call into Windows that can send the window another message.
    fn shared() -> MutexGuard<'static, Shared> {
        SHARED.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs in every frame: the collected pointer events go in before it, and where the button
    /// ended up comes out after.
    struct Feed;

    impl egui::Plugin for Feed {
        fn debug_name(&self) -> &'static str {
            "snap-layouts"
        }

        fn input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
            let scale = ctx.pixels_per_point();
            shared().pointer.feed(&mut input.events, scale);
        }

        fn on_end_pass(&mut self, ui: &mut egui::Ui) {
            let area = super::published(ui.ctx());
            shared().area = area;
        }
    }

    /// Watch the app's window, on Windows 11. Call once, on the UI thread.
    pub fn install(handles: &impl HasWindowHandle, ctx: &Context) {
        if !windows_11() {
            return;
        }
        let Some(RawWindowHandle::Win32(handle)) = handles.window_handle().ok().map(|h| h.as_raw())
        else {
            return;
        };
        shared().ctx = Some(ctx.clone());
        // SAFETY: eframe's live window, on the thread that owns it.
        if unsafe { SetWindowSubclass(handle.hwnd.get() as HWND, Some(subclass), SUBCLASS_ID, 0) }
            == 0
        {
            tracing::warn!("snap layouts: could not watch the window");
            return;
        }
        // The window's client area was worked out before this was listening: have it done again.
        // SAFETY: the same window; nothing but the frame is touched.
        unsafe {
            SetWindowPos(
                handle.hwnd.get() as HWND,
                0,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        ctx.add_plugin(Feed);
    }

    fn windows_11() -> bool {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let value = wide("CurrentBuildNumber");
        let mut data = [0u16; 16];
        let mut size = size_of_val(&data) as u32;
        // SAFETY: nul-terminated names, and a buffer of the size passed with it.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let text = String::from_utf16_lossy(&data);
        status == 0 && super::has_snap_layouts(text.trim_end_matches('\0'))
    }

    /// The two signed 16-bit coordinates packed into an `lParam`.
    fn unpack(lparam: LPARAM) -> (i32, i32) {
        let low = lparam as u32;
        (
            i32::from(low as u16 as i16),
            i32::from((low >> 16) as u16 as i16),
        )
    }

    /// The same, for messages that give screen coordinates.
    unsafe fn client(h: HWND, lparam: LPARAM) -> (i32, i32) {
        let (x, y) = unpack(lparam);
        let mut point = POINT { x, y };
        unsafe { ScreenToClient(h, &mut point) };
        (point.x, point.y)
    }

    /// Ask for a frame if a message changed anything.
    fn changed(changed: bool) {
        if changed && let Some(ctx) = shared().ctx.clone() {
            ctx.request_repaint();
        }
    }

    /// Ask to hear when the pointer leaves the non-client area.
    unsafe fn track_leave(h: HWND) {
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | TME_NONCLIENT,
            hwndTrack: h,
            dwHoverTime: 0,
        };
        unsafe { TrackMouseEvent(&mut track) };
    }

    unsafe extern "system" fn subclass(
        h: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        // Whether a non-client message is about our button.
        let ours = wparam == HTMAXBUTTON as WPARAM;
        match msg {
            // winit moves a borderless window's client area down a pixel for a drop shadow, unless
            // it is maximised or fullscreen. The flyout never shows on a window whose client area
            // does not start at its top edge, so the pixel is taken back. The shadow stays: DWM
            // draws it for the frame `blur.rs` extends into the window.
            WM_NCCALCSIZE if wparam != 0 => {
                let params = lparam as *mut NCCALCSIZE_PARAMS;
                // SAFETY: with `wParam` set, `lParam` points to this for the length of the message.
                let window = unsafe { (*params).rgrc[0] };
                let result = unsafe { DefSubclassProc(h, msg, wparam, lparam) };
                let area = unsafe { &mut (*params).rgrc[0] };
                if area.top == window.top + 1 && area.bottom == window.bottom + 1 {
                    area.top = window.top;
                    area.bottom = window.bottom;
                }
                return result;
            }
            WM_NCHITTEST => {
                let hit = unsafe { DefSubclassProc(h, msg, wparam, lparam) };
                let (x, y) = unsafe { client(h, lparam) };
                return if hit == HTCLIENT as LRESULT && inside(shared().area, x, y) {
                    HTMAXBUTTON as LRESULT
                } else {
                    hit
                };
            }
            WM_NCMOUSEMOVE if ours => {
                let (x, y) = unsafe { client(h, lparam) };
                unsafe { track_leave(h) };
                let moved = shared().pointer.over_button(x, y);
                changed(moved);
            }
            WM_NCMOUSEMOVE | WM_NCMOUSELEAVE => {
                let left = shared().pointer.left_button();
                changed(left);
            }
            // Passed on to Windows, these would draw its own button and maximise by itself.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if ours => {
                let (x, y) = unsafe { client(h, lparam) };
                shared().pointer.press(x, y);
                // So that a release anywhere comes back here.
                unsafe { SetCapture(h) };
                changed(true);
                return 0;
            }
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP if ours => return 0,
            WM_NCLBUTTONUP | WM_LBUTTONUP => {
                let (x, y) = if msg == WM_NCLBUTTONUP {
                    unsafe { client(h, lparam) }
                } else {
                    unpack(lparam)
                };
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(h, &mut rect) };
                let in_client = inside(Some([0, 0, rect.right, rect.bottom]), x, y);
                let released = {
                    let shared = &mut *shared();
                    shared.pointer.release(x, y, shared.area, in_client)
                };
                if released {
                    unsafe { ReleaseCapture() };
                    changed(true);
                    return 0;
                }
                if msg == WM_NCLBUTTONUP && ours {
                    return 0;
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = unpack(lparam);
                let held = shared().pointer.client_move(x, y);
                if held {
                    changed(true);
                    return 0;
                }
            }
            // winit's own tracking, gone off because the pointer is on the button: while it is
            // held there is nothing to report.
            WM_MOUSELEAVE if shared().pointer.pressed => return 0,
            WM_CAPTURECHANGED => {
                let lost = shared().pointer.cancel();
                changed(lost);
            }
            // SAFETY: removing this procedure from the window it is running on.
            WM_NCDESTROY => unsafe {
                RemoveWindowSubclass(h, Some(subclass), SUBCLASS_ID);
                shared().ctx = None;
            },
            _ => {}
        }
        // SAFETY: the arguments as they came in.
        unsafe { DefSubclassProc(h, msg, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{RawInput, Sense, pos2, vec2};

    const AREA: Option<Area> = Some([200, 20, 264, 76]);

    /// A 32x28 button where [`AREA`] is at two pixels a point, clicked through egui.
    struct Window {
        ctx: Context,
        pointer: Pointer,
        area: Option<Area>,
        clicks: usize,
        hovered: bool,
        modal: bool,
        time: f64,
    }

    impl Window {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.set_pixels_per_point(2.0);
            let mut window = Self {
                ctx,
                pointer: Pointer::default(),
                area: None,
                clicks: 0,
                hovered: false,
                modal: false,
                time: 0.0,
            };
            window.frame(Vec::new());
            window.frame(Vec::new());
            window
        }

        /// One frame, with `events` standing for what winit reported.
        fn frame(&mut self, mut events: Vec<Event>) {
            self.time += 0.05;
            self.pointer.feed(&mut events, 2.0);
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let modal = self.modal;
            let (mut clicked, mut hovered) = (false, false);
            let mut output = self.ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(pos2(100.0, 10.0), vec2(32.0, 28.0));
                let button = ui.interact(rect, ui.id().with("max"), Sense::click());
                record(ui, &button);
                (clicked, hovered) = (button.clicked(), button.hovered());
                if modal {
                    egui::Modal::new("m".into()).show(ui.ctx(), |ui| ui.label("over it"));
                }
            });
            output.textures_delta.clear();
            self.clicks += usize::from(clicked);
            self.hovered = hovered;
            self.area = published(&self.ctx);
        }
    }

    #[test]
    fn the_area_is_published_in_pixels_and_cleared_when_covered() {
        let mut window = Window::new();
        assert_eq!(window.area, AREA);
        window.modal = true;
        window.frame(Vec::new());
        window.frame(Vec::new());
        assert_eq!(window.area, None);
        // A frame that never draws it leaves nothing behind.
        assert_eq!(published(&window.ctx), None);
    }

    #[test]
    fn hover_holds_after_winit_says_the_pointer_is_gone() {
        let mut window = Window::new();
        window.pointer.over_button(230, 40);
        window.frame(vec![Event::PointerGone]);
        window.frame(Vec::new());
        assert!(window.hovered);
        // And the other way round: winit's word comes a frame after ours.
        window.frame(vec![Event::PointerGone]);
        window.frame(Vec::new());
        assert!(window.hovered);
        window.pointer.left_button();
        window.frame(Vec::new());
        window.frame(Vec::new());
        assert!(!window.hovered);
    }

    #[test]
    fn moving_into_the_window_keeps_winits_position() {
        let mut window = Window::new();
        window.pointer.over_button(230, 40);
        window.frame(Vec::new());
        window.pointer.left_button();
        window.frame(vec![Event::PointerMoved(pos2(116.0, 20.0))]);
        window.frame(Vec::new());
        assert!(window.hovered);
    }

    #[test]
    fn one_press_and_release_is_one_click() {
        let mut window = Window::new();
        window.pointer.over_button(230, 40);
        window.frame(Vec::new());
        window.pointer.press(230, 40);
        window.frame(Vec::new());
        assert!(window.pointer.release(230, 40, AREA, true));
        assert!(!window.pointer.release(230, 40, AREA, true));
        window.frame(Vec::new());
        window.frame(Vec::new());
        assert_eq!(window.clicks, 1);
        assert!(window.hovered);
        // Both within one frame.
        window.pointer.press(230, 40);
        window.pointer.release(230, 40, AREA, true);
        window.frame(Vec::new());
        assert_eq!(window.clicks, 2);
    }

    #[test]
    fn moving_off_or_losing_the_mouse_does_not_click() {
        let mut window = Window::new();
        window.pointer.press(230, 40);
        window.frame(Vec::new());
        assert!(!window.pointer.left_button());
        assert!(window.pointer.client_move(100, 200));
        window.frame(Vec::new());
        window.pointer.release(100, 200, AREA, true);
        window.frame(Vec::new());
        assert_eq!(window.clicks, 0);
        assert!(!window.hovered);

        window.pointer.press(230, 40);
        window.frame(Vec::new());
        assert!(window.pointer.cancel());
        window.frame(Vec::new());
        assert_eq!(window.clicks, 0);
        assert!(!window.ctx.input(|i| i.pointer.primary_down()));
    }

    #[test]
    fn only_windows_11_has_the_flyout() {
        assert!(has_snap_layouts("22000"));
        assert!(has_snap_layouts("26100"));
        assert!(!has_snap_layouts("19045"));
        assert!(!has_snap_layouts(""));
    }
}
