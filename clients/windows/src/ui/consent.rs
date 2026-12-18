//! Drive mode consent modal & safety confirmation modal (`confirm.request`).
//!
//! Enforces the 0.5 s settle window against agent-injected input so Freefall
//! can never approve its own confirmation dialog.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer, RegisterClassW,
    SW_SHOWNOACTIVATE, SetTimer, ShowWindow, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
    WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::w;

use super::components::{HitList, paint_drop_mark, paint_primary_button, paint_secondary_button};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame,
    window_outer_size, with_d2d, work_area,
};
use super::state::active_theme_mode;
use super::theme::{TypeStyle, palette, radius, resolve_dark};

#[derive(Debug, Clone)]
pub enum ConsentKind {
    DriveEnable,
    /// Turning "ask before sending, deleting, paying" off.
    ConfirmationsOff,
    SafetyAction {
        confirm_id: String,
        summary: String,
        countdown_s: f64,
        shown_at: std::time::Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalHit {
    Approve,
    /// Allow this one and stop asking from now on.
    Always,
    Deny,
}

/// How a modal ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Approve,
    /// Approve, and stop asking before risky actions (the Safety switch).
    Always,
    Deny,
}

impl Answer {
    pub fn approved(self) -> bool {
        matches!(self, Answer::Approve | Answer::Always)
    }
}

struct ModalData {
    kind: ConsentKind,
    hovered: Option<ModalHit>,
    hits: HitList<ModalHit>,
    on_result: Box<dyn FnMut(Answer)>,
}

thread_local! {
    static MODAL: RefCell<Option<ModalData>> = const { RefCell::new(None) };
    static MODAL_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
}

pub fn show_drive_consent(mut on_result: impl FnMut(bool, bool) + 'static) {
    open_modal(ConsentKind::DriveEnable, move |a| on_result(a.approved(), false));
}

pub fn show_confirmations_off(mut on_result: impl FnMut(bool, bool) + 'static) {
    open_modal(ConsentKind::ConfirmationsOff, move |a| on_result(a.approved(), false));
}

pub fn show_confirm_modal(
    confirm_id: String,
    summary: String,
    countdown_s: f64,
    on_result: impl FnMut(Answer) + 'static,
) {
    open_modal(
        ConsentKind::SafetyAction {
            confirm_id,
            summary,
            countdown_s: countdown_s.max(1.0),
            shown_at: std::time::Instant::now(),
        },
        on_result,
    );
}

pub fn close_modal() {
    // As in finish_modal: WM_DESTROY borrows MODAL_HWND, so release it first.
    let hwnd = MODAL_HWND.with(|h| h.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    MODAL.with(|m| *m.borrow_mut() = None);
}

fn open_modal(kind: ConsentKind, on_result: impl FnMut(Answer) + 'static) {
    close_modal();
    MODAL.with(|m| {
        *m.borrow_mut() = Some(ModalData {
            kind,
            hovered: None,
            hits: HitList::default(),
            on_result: Box::new(on_result),
        });
    });

    unsafe {
        let class = w!("FreefallConsentModal");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(modal_wndproc),
            lpszClassName: class,
            hCursor: crate::ui::d2d::arrow_cursor(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        // Never takes the keyboard: the action being confirmed must still land in the app the user was in.
        let ex = WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let (w, h) = window_outer_size(450, 215, style, ex);
        let wa = work_area();
        let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        if let Ok(hwnd) = CreateWindowExW(
            ex,
            class,
            w!("Freefall for Windows (GPU edition) — Confirmation"),
            style,
            px,
            py,
            w,
            h,
            None,
            None,
            None,
            None,
        ) {
            style_window_frame(hwnd, resolve_dark(active_theme_mode()));
            apply_window_icon(hwnd);
            // Kept out of screen capture like the other Freefall windows: the
            // model saw this window in its screenshot, took it for an
            // unexpected change and re-planned instead of pressing the key
            // that was being confirmed.
            if std::env::var_os("FREEFALL_UI_SHOW_IN_CAPTURE").is_none() {
                use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY};
                let _ = SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(0x11));
            }
            MODAL_HWND.with(|cell| *cell.borrow_mut() = Some(hwnd));
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(Some(hwnd), 1, 200, None);
        }
    }
}

fn paint_modal(canvas: &Canvas, w: f32, h: f32, dark: bool) {
    canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
    MODAL.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(ref mut data) = *borrow else {
            return;
        };
        data.hits.clear();

        paint_drop_mark(canvas, 20.0, 18.0, 22.0, dark);
        let (title, body, approve_lbl, deny_lbl, remaining) = match &data.kind {
            ConsentKind::DriveEnable => (
                "Allow Drive mode?",
                "Drive uses your real mouse and keyboard to act across Windows apps. Move the pointer or press Esc twice at any time to stop immediately.",
                "Allow Drive",
                "Keep Safe Mode",
                None,
            ),
            ConsentKind::ConfirmationsOff => (
                "Stop asking before risky actions?",
                "Freefall will send messages, delete things, pay and enter passwords without asking you first. These cannot be undone, and what it does is your responsibility.",
                "Turn Off",
                "Keep Asking",
                None,
            ),
            ConsentKind::SafetyAction {
                summary,
                countdown_s,
                shown_at,
                ..
            } => {
                let rem = (countdown_s - shown_at.elapsed().as_secs_f64()).max(0.0);
                (
                    "Confirm action",
                    summary.as_str(),
                    "Just this once",
                    "Cancel",
                    Some(rem),
                )
            }
        };

        canvas.draw_text(
            title,
            50.0,
            18.0,
            w - 70.0,
            24.0,
            TypeStyle::Title,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        if let Some(rem) = remaining {
            let secs = rem.ceil() as i32;
            canvas.fill_round_rect(w - 86.0, 18.0, 66.0, 22.0, 11.0, palette::HOLD.resolve(dark).with_alpha(0.16));
            canvas.draw_text(
                &format!("in {secs} s"),
                w - 86.0,
                18.0,
                66.0,
                22.0,
                TypeStyle::MonoStrong,
                palette::HOLD_DEEP.resolve(dark),
                AlignH::Center,
                AlignV::Center,
                false,
            );
        }

        canvas.fill_round_rect(20.0, 56.0, w - 40.0, 82.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.draw_text(
            body,
            32.0,
            66.0,
            w - 64.0,
            64.0,
            TypeStyle::Body,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Top,
            true,
        );

        let by = h - 46.0;
        if matches!(data.kind, ConsentKind::SafetyAction { .. }) {
            // A risky action, left to right: not this one, this one only,
            // this one and every later one (the Safety switch in Settings
            // goes off, and can be turned back on there).
            let bw = (w - 40.0 - 16.0) / 3.0;
            let (x1, x2, x3) = (20.0, 20.0 + bw + 8.0, 20.0 + 2.0 * (bw + 8.0));
            paint_secondary_button(canvas, x1, by, bw, 28.0, deny_lbl, data.hovered == Some(ModalHit::Deny), dark);
            data.hits.push(x1, by, bw, 28.0, ModalHit::Deny);
            paint_primary_button(canvas, x2, by, bw, 28.0, approve_lbl, data.hovered == Some(ModalHit::Approve), dark);
            data.hits.push(x2, by, bw, 28.0, ModalHit::Approve);
            paint_secondary_button(canvas, x3, by, bw, 28.0, "Always allow", data.hovered == Some(ModalHit::Always), dark);
            data.hits.push(x3, by, bw, 28.0, ModalHit::Always);
        } else {
            paint_secondary_button(canvas, w - 236.0, by, 104.0, 28.0, deny_lbl, data.hovered == Some(ModalHit::Deny), dark);
            data.hits.push(w - 236.0, by, 104.0, 28.0, ModalHit::Deny);
            paint_primary_button(canvas, w - 124.0, by, 104.0, 28.0, approve_lbl, data.hovered == Some(ModalHit::Approve), dark);
            data.hits.push(w - 124.0, by, 104.0, 28.0, ModalHit::Approve);
        }
    });
}

fn finish_modal(answer: Answer) {
    // 0.5 s settle window against agent-injected key/click events
    let settle_blocked = MODAL.with(|cell| {
        let borrow = cell.borrow();
        if !answer.approved() {
            return false;
        }
        if let Some(ModalData {
            kind: ConsentKind::SafetyAction { shown_at, .. },
            ..
        }) = *borrow
        {
            return shown_at.elapsed().as_secs_f64() < 0.5;
        }
        false
    });
    if settle_blocked {
        return;
    }

    let mut cb = MODAL.with(|cell| cell.borrow_mut().take());
    // DestroyWindow delivers WM_DESTROY before it returns, and that handler
    // borrows MODAL_HWND: take the handle out and release the borrow first.
    // (Held across the call, this aborted the app whenever a confirmation
    // closed: approve, deny or timeout.)
    let hwnd = MODAL_HWND.with(|h| h.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    if let Some(ref mut data) = cb {
        (data.on_result)(answer);
    }
}

extern "system" fn modal_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let expired = MODAL.with(|cell| {
                if let Some(ModalData {
                    kind: ConsentKind::SafetyAction {
                        countdown_s,
                        shown_at,
                        ..
                    },
                    ..
                }) = *cell.borrow()
                {
                    shown_at.elapsed().as_secs_f64() >= countdown_s
                } else {
                    false
                }
            });
            if expired {
                finish_modal(Answer::Deny);
                return LRESULT(0);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let changed = MODAL.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(ref mut d) = *b {
                    let h = d.hits.hit(x, y);
                    if h != d.hovered {
                        d.hovered = h;
                        return true;
                    }
                }
                false
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = MODAL.with(|cell| cell.borrow().as_ref().and_then(|d| d.hits.hit(x, y)));
            match hit {
                Some(ModalHit::Approve) => finish_modal(Answer::Approve),
                Some(ModalHit::Always) => finish_modal(Answer::Always),
                Some(ModalHit::Deny) => finish_modal(Answer::Deny),
                None => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                // Esc denies
                finish_modal(Answer::Deny);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let _ = with_d2d(|ctx| {
                    let surf = LayeredSurface::new(ctx, w, h)?;
                    let dark = resolve_dark(active_theme_mode());
                    surf.paint_to_hdc(hdc, |canvas| paint_modal(canvas, w as f32, h as f32, dark))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
            }
            let cb = MODAL.with(|cell| cell.borrow_mut().take());
            MODAL_HWND.with(|h| {
                *h.borrow_mut() = None;
            });
            if let Some(mut data) = cb {
                (data.on_result)(Answer::Deny);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
