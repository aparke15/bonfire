//! The overlay's window on Windows.
//!
//! A layered popup with per-pixel transparency, made and shown without ever
//! being activated:
//! - `WS_EX_NOACTIVATE` and `SW_SHOWNOACTIVATE`: it never takes the focus,
//!   so a fullscreen game under it doesn't minimize.
//! - `WS_EX_TRANSPARENT` with `WS_EX_LAYERED`: the mouse goes through it to
//!   the window underneath.
//! - `WS_EX_TOOLWINDOW`: no taskbar button and no place in Alt+Tab.
//! - `WS_EX_TOPMOST`: above a borderless or windowed game. A game in
//!   exclusive fullscreen draws over every window, this one too.
//!
//! It lives on a thread of its own, started with the first notice, so it
//! doesn't need the app's window or its event loop. The window exists only
//! while a notice shows; in between the thread waits for the next one.

use super::{
    Notice,
    render::{Image, Renderer},
};
use std::{
    sync::{
        OnceLock,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetMonitorInfoW, HBITMAP, HDC, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
        SelectObject,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW,
            RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_MOUSEACTIVATE,
            WM_NCHITTEST, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

/// From the corner of the screen, in points.
const MARGIN: f32 = 24.0;
/// A banner's height, as a share of the screen's.
const BANNER_HEIGHT: f32 = 0.16;
const FADE_IN: Duration = Duration::from_millis(80);
const FADE_OUT: Duration = Duration::from_millis(250);
/// Between steps of a fade.
const FADE_STEP: Duration = Duration::from_millis(15);
/// The longest the window goes without reading its messages.
const MESSAGE_STEP: Duration = Duration::from_millis(100);

/// `Bonfire overlay`, as the window's class and title.
const NAME: &[u16] = &{
    let text = b"Bonfire overlay\0";
    let mut wide = [0u16; 16];
    let mut index = 0;
    while index < text.len() {
        wide[index] = text[index] as u16;
        index += 1;
    }
    wide
};

/// Queues `notice` for the overlay thread, starting it on first use.
pub fn show(notice: Notice) {
    static SENDER: OnceLock<Option<Sender<Notice>>> = OnceLock::new();
    let sender = SENDER.get_or_init(|| {
        let (sender, inbox) = mpsc::channel();
        std::thread::Builder::new()
            .name("overlay".into())
            .spawn(move || run(&inbox))
            .ok()
            .map(|_| sender)
    });
    if let Some(sender) = sender {
        let _ = sender.send(notice);
    }
}

fn run(inbox: &Receiver<Notice>) {
    // SAFETY: plain Win32 call with a valid constant. It makes this thread
    // see real pixels on every monitor, whatever the rest of the process is.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut renderer = Renderer::with_system_fonts();
    let mut showing: Option<Showing> = None;
    loop {
        let wait = showing.as_ref().map(Showing::next_step);
        let mut notice = match wait {
            None => match inbox.recv() {
                Ok(notice) => Some(notice),
                Err(_) => return,
            },
            Some(wait) => match inbox.recv_timeout(wait) {
                Ok(notice) => Some(notice),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
        };
        // Only the latest counts: notices replace each other.
        while let Ok(newer) = inbox.try_recv() {
            notice = Some(newer);
        }
        if let Some(notice) = notice {
            // The window in front is the game when a hotkey was pressed.
            let screen = Screen::in_front();
            let (image, position) = match notice.banner {
                Some(banner) => {
                    let (width, height) = screen.banner_size();
                    let image = renderer.banner(banner, width, height);
                    let position = screen.middle(&image);
                    (image, position)
                }
                None => {
                    let image = renderer.render(&notice, screen.scale);
                    let position = screen.corner(&image);
                    (image, position)
                }
            };
            let window = match showing.take() {
                Some(showing) => Some(showing.window),
                None => Window::create(),
            };
            showing = window.and_then(|mut window| {
                window.set_image(&image, position)?;
                Some(Showing {
                    window,
                    since: Instant::now(),
                    shown_for: notice.shown_for(),
                    opacity: None,
                })
            });
        }
        if let Some(current) = &mut showing {
            current.window.read_messages();
            if !current.step() {
                // Dropping it closes the window.
                showing = None;
            }
        }
    }
}

/// A notice on the screen.
struct Showing {
    window: Window,
    since: Instant,
    /// At full strength, between the fades.
    shown_for: Duration,
    /// What the window was last drawn with; `None` before it is first shown.
    opacity: Option<u8>,
}

/// How strongly a notice `age` old shows, 0 to 255; `None` when it is over.
fn opacity_at(age: Duration, shown_for: Duration) -> Option<u8> {
    let fade_out_at = FADE_IN + shown_for;
    let share = if age < FADE_IN {
        age.as_secs_f32() / FADE_IN.as_secs_f32()
    } else if age < fade_out_at {
        1.0
    } else if age < fade_out_at + FADE_OUT {
        1.0 - (age - fade_out_at).as_secs_f32() / FADE_OUT.as_secs_f32()
    } else {
        return None;
    };
    // Never 0 while it shows, so the first step is visible.
    Some((share * 255.0).round().clamp(16.0, 255.0) as u8)
}

impl Showing {
    /// How long until the opacity next changes or messages are due.
    fn next_step(&self) -> Duration {
        let age = self.since.elapsed();
        let fade_out_at = FADE_IN + self.shown_for;
        if age < FADE_IN || age >= fade_out_at {
            FADE_STEP
        } else {
            (fade_out_at - age).min(MESSAGE_STEP)
        }
    }

    /// Brings the window up to date. False when the notice is over.
    fn step(&mut self) -> bool {
        let Some(opacity) = opacity_at(self.since.elapsed(), self.shown_for) else {
            return false;
        };
        if self.opacity != Some(opacity) {
            let first = self.opacity.is_none();
            self.opacity = Some(opacity);
            if !self.window.draw(opacity) {
                return false;
            }
            if first {
                self.window.show();
            }
        }
        true
    }
}

/// The monitor a notice goes on.
struct Screen {
    /// In pixels of the whole desktop.
    bounds: RECT,
    /// Pixels per point: 1.5 at 150%.
    scale: f32,
}

impl Screen {
    /// The monitor of the window that has the focus, or the primary one.
    fn in_front() -> Self {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            // SAFETY: plain data; all zeroes is valid.
            ..unsafe { std::mem::zeroed() }
        };
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        // SAFETY: plain Win32 calls. `MonitorFromWindow` takes any window
        // handle, null too, and always returns a monitor with this flag; the
        // out pointers are to locals that outlive the calls.
        unsafe {
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &mut info);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        }
        Self {
            bounds: info.rcMonitor,
            scale: (dpi_x as f32 / 96.0).clamp(1.0, 4.0),
        }
    }

    /// Where `image`'s top left corner goes: the top right of the screen,
    /// which the games' own displays leave free.
    fn corner(&self, image: &Image) -> POINT {
        let margin = (MARGIN * self.scale).round() as i32;
        POINT {
            x: self.bounds.right - margin - image.width as i32,
            y: self.bounds.top + margin,
        }
    }

    /// The width and height in pixels a banner has on this screen: all the
    /// way across, and [`BANNER_HEIGHT`] of the way down.
    fn banner_size(&self) -> (usize, usize) {
        let width = (self.bounds.right - self.bounds.left).max(1) as f32;
        let height = (self.bounds.bottom - self.bounds.top).max(1) as f32;
        (width as usize, (height * BANNER_HEIGHT).round() as usize)
    }

    /// Where a banner's top left corner goes: the left edge, halfway down.
    fn middle(&self, image: &Image) -> POINT {
        let height = self.bounds.bottom - self.bounds.top;
        POINT {
            x: self.bounds.left,
            y: self.bounds.top + (height - image.height as i32) / 2,
        }
    }
}

struct Window {
    handle: HWND,
    picture: Option<Picture>,
}

/// The image the window shows, as GDI wants it, and where.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    /// What `dc` held before `bitmap`, to put back before deleting it.
    previous: *mut core::ffi::c_void,
    position: POINT,
    size: SIZE,
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the handles are this picture's own, made in `set_image`.
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl Window {
    /// A hidden window with no size yet. `None` if Windows refuses.
    fn create() -> Option<Self> {
        // SAFETY: standard window creation. The class is registered once;
        // registering it again fails harmlessly. `NAME` is NUL-terminated
        // and static, and the procedure lives for the whole program.
        let handle = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: NAME.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&class);
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                NAME.as_ptr(),
                NAME.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                std::ptr::null(),
            )
        };
        (!handle.is_null()).then_some(Self {
            handle,
            picture: None,
        })
    }

    /// Replaces what the window shows, and where, from the next
    /// [`Self::draw`]. `None` if Windows has no memory for it.
    fn set_image(&mut self, image: &Image, position: POINT) -> Option<()> {
        self.picture = None;
        let size = SIZE {
            cx: image.width as i32,
            cy: image.height as i32,
        };
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size.cx,
            // Negative: rows from the top, as in `image`.
            biHeight: -size.cy,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            // SAFETY: plain data; all zeroes is valid.
            ..unsafe { std::mem::zeroed() }
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            // SAFETY: as above.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: a memory DC and a bitmap of `image`'s size made for it.
        // `bits` points at width × height × 4 bytes owned by the bitmap,
        // which is exactly `image.bgra`'s length. Whatever was made is
        // deleted again if a later step fails.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            std::ptr::copy_nonoverlapping(image.bgra.as_ptr(), bits.cast::<u8>(), image.bgra.len());
            let previous = SelectObject(dc, bitmap);
            self.picture = Some(Picture {
                dc,
                bitmap,
                previous,
                position,
                size,
            });
        }
        Some(())
    }

    /// Puts the picture on the screen at `opacity` (0 to 255) of its own
    /// transparency. False if Windows refuses.
    fn draw(&self, opacity: u8) -> bool {
        let Some(picture) = &self.picture else {
            return false;
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the window and the picture's DC are alive, and the
        // pointers are to values that outlive the call.
        unsafe {
            UpdateLayeredWindow(
                self.handle,
                std::ptr::null_mut(),
                &picture.position,
                &picture.size,
                picture.dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }

    /// Shows the window above the others, without activating it.
    fn show(&self) {
        // SAFETY: plain Win32 calls on this thread's own window.
        unsafe {
            ShowWindow(self.handle, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.handle,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Answers what Windows has sent the window, so that programs that send
    /// every window a message (a settings change, say) aren't kept waiting.
    fn read_messages(&self) {
        // SAFETY: a standard message loop for this thread's window, which
        // stops as soon as the queue is empty.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.picture = None;
        // SAFETY: the window is this thread's own.
        unsafe { DestroyWindow(self.handle) };
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The styles already keep the mouse and the focus away; these say
        // the same to anything that asks.
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // SAFETY: passes the message on unchanged.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_fades_in_stays_and_fades_out() {
        let at = |ms| opacity_at(Duration::from_millis(ms), Duration::from_millis(1500));
        assert!(at(0).is_some_and(|opacity| opacity > 0));
        assert!(at(40) < at(79));
        assert_eq!(at(80), Some(255));
        assert_eq!(at(1579), Some(255));
        assert!(at(1700) < Some(255) && at(1700) > at(1800));
        assert_eq!(at(1830), None);
    }

    #[test]
    fn the_window_shows_without_taking_the_focus_or_a_place_in_alt_tab() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongW, IsWindowVisible,
        };
        // Without a desktop (a service session) there is no window to make.
        let Some(mut window) = Window::create() else {
            return;
        };
        // SAFETY (here and below): plain Win32 calls on this test's window.
        let styles = unsafe { GetWindowLongW(window.handle, GWL_EXSTYLE) } as u32;
        for style in [
            WS_EX_NOACTIVATE,
            WS_EX_TRANSPARENT,
            WS_EX_LAYERED,
            WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST,
        ] {
            assert_eq!(styles & style, style, "{style:#x} in {styles:#x}");
        }
        assert_eq!(unsafe { IsWindowVisible(window.handle) }, 0);

        // A dim two by two square in a corner, for as long as the test takes.
        let image = Image {
            width: 2,
            height: 2,
            bgra: vec![40; 16],
        };
        let screen = Screen::in_front();
        assert!(screen.scale >= 1.0);
        if window.set_image(&image, screen.corner(&image)).is_none() || !window.draw(255) {
            return;
        }
        window.show();
        window.read_messages();
        assert_ne!(unsafe { IsWindowVisible(window.handle) }, 0);
        assert_ne!(unsafe { GetForegroundWindow() }, window.handle);
    }

    #[test]
    fn a_notice_goes_in_the_corner_of_its_screen_and_a_banner_across_the_middle() {
        // A second monitor above and to the right of the first, at 150%.
        let screen = Screen {
            bounds: RECT {
                left: 1815,
                top: -1080,
                right: 3735,
                bottom: 0,
            },
            scale: 1.5,
        };
        let image = Image {
            width: 200,
            height: 54,
            bgra: Vec::new(),
        };
        let place = screen.corner(&image);
        assert_eq!((place.x, place.y), (3735 - 36 - 200, -1080 + 36));

        // A banner runs across the same screen, halfway down it.
        assert_eq!(screen.banner_size(), (1920, 173));
        let banner = Image {
            width: 1920,
            height: 173,
            bgra: Vec::new(),
        };
        let place = screen.middle(&banner);
        assert_eq!((place.x, place.y), (1815, -1080 + (1080 - 173) / 2));
    }
}
