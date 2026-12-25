//! The icon next to the clock, and one running copy per user. Both hang on a small hidden
//! window: a second start finds it and asks it to show the app.

use nd_core::Severity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Check,
    Quit,
}

/// Words and color of the icon.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayLook {
    pub tip: String,
    pub open: &'static str,
    pub check: &'static str,
    pub quit: &'static str,
    pub severity: Severity,
}

#[cfg(windows)]
pub use win::{Tray, show_running};

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn new(_: &str) -> Option<(Self, async_channel::Receiver<TrayEvent>)> {
        None
    }

    pub fn show(&self, _: TrayLook) -> bool {
        false
    }

    pub fn hide(&self) {}
}

#[cfg(not(windows))]
pub fn show_running(_: &str) -> bool {
    false
}

#[cfg(windows)]
mod win {
    use super::*;
    use async_channel::{Receiver, Sender};
    use std::{cell::RefCell, rc::Rc, sync::OnceLock};
    use windows::{
        Win32::{
            Foundation::{
                ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
            },
            Graphics::Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection,
                DIB_RGB_COLORS, DeleteObject,
            },
            System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
            UI::{
                Shell::{
                    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                    NOTIFYICONDATAW, Shell_NotifyIconW,
                },
                WindowsAndMessaging::*,
            },
        },
        core::{HSTRING, PCWSTR, w},
    };

    const FROM_ICON: u32 = WM_APP + 1;
    const SHOW_APP: u32 = WM_APP + 2;
    const OPEN: usize = 1;
    const CHECK: usize = 2;
    const QUIT: usize = 3;
    const SIDE: usize = 32;

    struct State {
        events: Sender<TrayEvent>,
        look: Option<TrayLook>,
        icon: HICON,
        shown: bool,
    }

    pub struct Tray {
        window: HWND,
        state: Rc<RefCell<State>>,
    }

    /// Explorer sends this after it restarted and lost all icons.
    fn taskbar_created() -> u32 {
        static MESSAGE: OnceLock<u32> = OnceLock::new();
        // SAFETY: the name is a static string.
        *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
    }

    fn name(suffix: &str) -> HSTRING {
        HSTRING::from(format!("NetworkDoctor.Shell{suffix}"))
    }

    /// True when another copy runs; it was asked to come to the front.
    pub fn show_running(suffix: &str) -> bool {
        let name = name(suffix);
        // SAFETY: the name outlives the calls. The mutex is left open on purpose: it marks this
        // process as the running copy until it ends.
        unsafe {
            let mutex = CreateMutexW(None, false, &name);
            if mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
                return false;
            }
            if let Ok(window) = FindWindowW(&name, PCWSTR::null()) {
                let mut process = 0;
                GetWindowThreadProcessId(window, Some(&mut process));
                AllowSetForegroundWindow(process).ok();
                PostMessageW(Some(window), SHOW_APP, WPARAM(0), LPARAM(0)).ok();
            }
            true
        }
    }

    impl Tray {
        /// Must be made on the thread that runs the message loop.
        pub fn new(suffix: &str) -> Option<(Self, Receiver<TrayEvent>)> {
            let (events, received) = async_channel::unbounded();
            let state = Rc::new(RefCell::new(State {
                events,
                look: None,
                icon: HICON::default(),
                shown: false,
            }));
            let class = name(suffix);
            taskbar_created();
            // SAFETY: the class name outlives the calls, and the state outlives the window,
            // which is destroyed in `drop`.
            let window = unsafe {
                let module = GetModuleHandleW(None).ok()?;
                let definition = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: module.into(),
                    lpszClassName: PCWSTR(class.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&definition);
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    &class,
                    &class,
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(module.into()),
                    None,
                )
                .ok()?;
                SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&state) as isize);
                window
            };
            Some((Self { window, state }, received))
        }

        /// Shows or updates the icon. False when there is no taskbar to put it on.
        pub fn show(&self, look: TrayLook) -> bool {
            let mut state = self.state.borrow_mut();
            if state.shown && state.look.as_ref() == Some(&look) {
                return true;
            }
            let recolored = state.look.as_ref().map(|l| l.severity) != Some(look.severity);
            if (recolored || state.icon.is_invalid())
                && let Some(icon) = draw_icon(look.severity)
            {
                let old = std::mem::replace(&mut state.icon, icon);
                destroy(old);
            }
            state.look = Some(look);
            state.shown = notify(
                self.window,
                &state,
                if state.shown { NIM_MODIFY } else { NIM_ADD },
            );
            state.shown
        }

        pub fn hide(&self) {
            let mut state = self.state.borrow_mut();
            if state.shown {
                notify(self.window, &state, NIM_DELETE);
                state.shown = false;
            }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            self.hide();
            // SAFETY: the window was made by this thread. Its pointer to the state is cleared
            // before the state goes away.
            unsafe {
                SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
                DestroyWindow(self.window).ok();
            }
            destroy(self.state.borrow().icon);
        }
    }

    fn destroy(icon: HICON) {
        if !icon.is_invalid() {
            // SAFETY: the icon was made by `draw_icon` and is no longer in use.
            unsafe { DestroyIcon(icon).ok() };
        }
    }

    fn notify(
        window: HWND,
        state: &State,
        action: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE,
    ) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: FROM_ICON,
            hIcon: state.icon,
            ..Default::default()
        };
        if let Some(look) = &state.look {
            let room = data.szTip.len() - 1;
            for (to, from) in data.szTip[..room].iter_mut().zip(look.tip.encode_utf16()) {
                *to = from;
            }
        }
        // SAFETY: the structure is complete and lives through the call.
        unsafe { Shell_NotifyIconW(action, &data).as_bool() }
    }

    /// The icon of the app with a dot in the color of the state.
    fn draw_icon(severity: Severity) -> Option<HICON> {
        let mut pixels = include_bytes!("../assets/tray.rgba").to_vec();
        let dot = match severity {
            Severity::Good => None,
            Severity::Neutral => Some([0x8a, 0x90, 0x8c]),
            Severity::Warning => Some([0xf0, 0xa8, 0x20]),
            Severity::Error => Some([0xd8, 0x3a, 0x32]),
        };
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i % SIDE) as f32 + 0.5, (i / SIDE) as f32 + 0.5);
            if let Some(color) = dot {
                let away = ((x - 22.5).powi(2) + (y - 22.5).powi(2)).sqrt();
                let ring = (11.0 - away).clamp(0.0, 1.0);
                let inside = (8.5 - away).clamp(0.0, 1.0);
                for c in 0..3 {
                    let under = f32::from(pixel[c]) * (1.0 - ring) + 255.0 * ring;
                    pixel[c] = (under * (1.0 - inside) + color[c] as f32 * inside) as u8;
                }
                pixel[3] = pixel[3].max((ring * 255.0) as u8);
            }
            pixel.swap(0, 2);
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIDE as i32,
                biHeight: -(SIDE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the bitmap has room for exactly the pixels copied into it. The icon keeps
        // copies, so both bitmaps are deleted here.
        unsafe {
            let mut bits = std::ptr::null_mut();
            let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
            let mask = CreateBitmap(SIDE as i32, SIDE as i32, 1, 1, None);
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            });
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            icon.ok()
        }
    }

    fn menu(window: HWND, state: &Rc<RefCell<State>>) {
        let Some(look) = state.borrow().look.clone() else {
            return;
        };
        // SAFETY: plain menu calls; the strings are copied by the system.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let text = |text: &str| HSTRING::from(text.replace('&', "&&"));
            AppendMenuW(menu, MF_STRING, OPEN, &text(look.open)).ok();
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &text(&look.tip)).ok();
            AppendMenuW(menu, MF_STRING, CHECK, &text(look.check)).ok();
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()).ok();
            AppendMenuW(menu, MF_STRING, QUIT, &text(look.quit)).ok();
            SetMenuDefaultItem(menu, OPEN as u32, 0).ok();
            let mut at = POINT::default();
            GetCursorPos(&mut at).ok();
            // Without the focus the menu would not close when the user clicks elsewhere.
            let _ = SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None);
            DestroyMenu(menu).ok();
            chosen.0 as usize
        };
        let event = match chosen {
            OPEN => TrayEvent::Open,
            CHECK => TrayEvent::Check,
            QUIT => TrayEvent::Quit,
            _ => return,
        };
        state.borrow().events.try_send(event).ok();
    }

    /// The state behind the window, kept alive while a message is handled.
    fn state_of(window: HWND) -> Option<Rc<RefCell<State>>> {
        // SAFETY: the pointer was stored by `Tray::new` from a live `Rc` and is cleared before
        // that `Rc` is dropped, on this same thread.
        unsafe {
            let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const RefCell<State>;
            if pointer.is_null() {
                return None;
            }
            Rc::increment_strong_count(pointer);
            Some(Rc::from_raw(pointer))
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(state) = state_of(window) {
            let send = |event| {
                state.borrow().events.try_send(event).ok();
            };
            match message {
                FROM_ICON => {
                    match lparam.0 as u32 & 0xffff {
                        WM_LBUTTONUP | WM_LBUTTONDBLCLK => send(TrayEvent::Open),
                        WM_RBUTTONUP | WM_CONTEXTMENU => menu(window, &state),
                        _ => {}
                    }
                    return LRESULT(0);
                }
                SHOW_APP => {
                    send(TrayEvent::Open);
                    return LRESULT(0);
                }
                _ if message == taskbar_created() => {
                    if let Ok(state) = state.try_borrow()
                        && state.shown
                    {
                        notify(window, &state, NIM_ADD);
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        // SAFETY: forwards the arguments of the system unchanged.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }
}
