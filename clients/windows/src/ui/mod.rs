//! Freefall Native Windows UI (`freefall-ui`):
//! Direct2D + DirectWrite + Layered Overlay + System Tray + Popover + Onboarding
//! + Settings + History + Share + DPAPI Keys + Real Windows Backends.

pub mod app_notes;
pub mod app_picker;
pub mod audio_win;
pub mod buddy_paint;
pub mod chatgpt_plan;
pub mod components;
pub mod consent;
pub mod d2d;
pub mod demo_stage;
pub mod dpapi_keys;
pub mod draw_paint;
pub mod history;
pub mod hotkeys;
pub mod i18n;
pub mod onboarding;
pub mod onboarding_agent;
pub mod onboarding_art;
pub mod onboarding_style;
pub mod onboarding_voice;
pub mod overlay;
pub mod owner;
pub mod popover;
pub mod self_test;
pub mod session_bridge;
mod local_model;
pub mod settings;
pub mod share;
pub mod shortcut_recorder;
pub mod speech_model;
pub mod state;
pub mod theme;
pub mod tray;
pub mod tts_win;
pub mod updater;
pub mod view_state;

use std::cell::RefCell;

use freefall_client_core::buddy::BuddyState;
use freefall_client_core::draw::{DrawCommand, DrawItem, parse_draw_line};
use freefall_client_core::draw_geometry::{place, polyline_duration};
use freefall_protocol::{Mode, NackScope};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
    PostQuitMessage, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::w;

use self::audio_win::{MicRecorder, play_pcm};
use self::consent::{show_confirm_modal, show_drive_consent};
use self::demo_stage::show_demo_window;
use self::history::{HistoryCallbacks, open_history, refresh_history};
use self::hotkeys::{HOTKEY_OPEN_ID, HOTKEY_TALK_ID, register_global, unregister_global};
use self::onboarding::{OnboardingCallbacks, open_onboarding, refresh_onboarding};
use self::overlay::OverlayManager;
use self::popover::{
    PopoverAction, PopoverHostEvent, PopoverSnapshot, clear_edit_text, create_popover,
    show_popover, toggle_popover, update_popover,
};
use self::session_bridge::{BridgeConfig, BridgeHandle, BridgeToUi, UiToBridge, WM_BRIDGE_EVENT};
use self::settings::{SettingsCallbacks, SettingsTab, open_settings_at};
use self::state::{AppState, CaptureScopeMode, new_uuid, set_active_theme_mode};
use self::tray::{TrayAction, TrayIcon, WM_TRAY};
use self::view_state::ConnectionStatus;

struct UiController {
    msg_hwnd: HWND,
    state: AppState,
    overlay: OverlayManager,
    tray: TrayIcon,
    bridge: BridgeHandle,
    mic: Option<MicRecorder>,
}

thread_local! {
    static APP: RefCell<Option<UiController>> = const { RefCell::new(None) };
}

pub fn run_ui() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--self-test") {
        match self_test::run_self_test() {
            Ok(lines) => {
                for l in lines {
                    println!("{l}");
                }
                return 0;
            }
            Err(e) => {
                eprintln!("self-test failed: {e}");
                return 1;
            }
        }
    }

    if let Err(e) = crate::win::init() {
        eprintln!("windows init failed: {e}");
        return 1;
    }

    // One Freefall at a time. A second copy had its own brain (on the same
    // port) and its own settings in memory, and saving from it overwrote the
    // first one's model choice. It now hands its request to the running app.
    {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, PostMessageW};
        let what = if args.iter().any(|a| a == "--settings-keys") {
            1
        } else if args.iter().any(|a| a == "--settings-voice") {
            2
        } else if args.iter().any(|a| a == "--settings") {
            3
        } else if args.iter().any(|a| a == "--preview-confirm") {
            4
        } else {
            0
        };
        // SAFETY: a lookup of this app's own message window, and a post to it.
        unsafe {
            if let Ok(running) = FindWindowExW(Some(HWND_MESSAGE), None, w!("FreefallMessageHost"), w!("FreefallHost"))
                && !running.is_invalid()
            {
                let _ = PostMessageW(Some(running), WM_SECOND_INSTANCE, WPARAM(what), LPARAM(0));
                return 0;
            }
        }
    }

    unsafe {
        let class = w!("FreefallMessageHost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_wndproc),
            lpszClassName: class,
            hCursor: crate::ui::d2d::arrow_cursor(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let Ok(msg_hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("FreefallHost"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) else {
            return 1;
        };

        let state = AppState::load_default();
        set_active_theme_mode(state.settings.theme_mode());
        let overlay = OverlayManager::new();
        if let Err(e) = overlay.show() {
            eprintln!("overlay failed: {e}");
        }
        overlay.set_visible_to_capture(state.settings.let_model_see_freefall);
        {
            let mut ost = overlay.state.borrow_mut();
            ost.theme_mode = state.settings.theme_mode();
            ost.buddy.visible = state.settings.show_buddy;
            ost.buddy.follow_pointer = state.settings.follow_cursor;
            ost.buddy.speed = state.settings.buddy_speed();
        }

        let tray = match TrayIcon::install(msg_hwnd, BuddyState::Idle, "Freefall for Windows (GPU) — Ready") {
            Ok(t) => t,
            Err(e) => {
                eprintln!("tray failed: {e}");
                return 1;
            }
        };
        let bridge = BridgeHandle::spawn(msg_hwnd);

        let _ = register_global(msg_hwnd, HOTKEY_OPEN_ID, &state.settings.open_hotkey);
        let _ = register_global(msg_hwnd, HOTKEY_TALK_ID, &state.settings.talk_hotkey);

        if let Err(e) = create_popover(|ev| handle_popover_event(ev)) {
            eprintln!("popover failed: {e}");
        }
        popover::set_saved_pos(state.settings.popover_pos);
        popover::set_visible_to_capture(state.settings.let_model_see_freefall);

        let open_demo = args.iter().any(|a| a == "--demo");
        let open_ob = args.iter().any(|a| a == "--onboarding") || !state.settings.onboarded;
        let open_set_voice = args.iter().any(|a| a == "--settings-voice");
        let open_set_keys = args.iter().any(|a| a == "--settings-keys");
        let open_set = args.iter().any(|a| a == "--settings");

        let cfg = make_bridge_config(&state);
        bridge.send(UiToBridge::Connect(cfg));

        let snap = PopoverSnapshot::from_state(&state);
        APP.with(|c| {
            *c.borrow_mut() = Some(UiController {
                msg_hwnd,
                state,
                overlay,
                tray,
                bridge,
                mic: None,
            });
        });

        wire_overlay_callbacks();
        update_popover(snap);

        if open_demo {
            let _ = show_demo_window();
        } else if open_set_voice {
            trigger_settings_tab(Some(SettingsTab::VoiceShortcuts));
        } else if open_set_keys {
            trigger_settings_tab(Some(SettingsTab::BrainKeys));
        } else if open_set {
            trigger_settings();
        } else if open_ob {
            trigger_onboarding();
        } else {
            show_popover();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        tts_win::stop();
        APP.with(|c| {
            if let Some(ctrl) = c.borrow_mut().take() {
                unregister_global(ctrl.msg_hwnd, HOTKEY_OPEN_ID);
                unregister_global(ctrl.msg_hwnd, HOTKEY_TALK_ID);
                ctrl.bridge.send(UiToBridge::Shutdown);
                ctrl.overlay.hide();
            }
        });
    }
    0
}

fn wire_overlay_callbacks() {
    APP.with(|c| {
        let b = c.borrow();
        let Some(ref ctrl) = *b else {
            return;
        };
        let mut ost = ctrl.overlay.state.borrow_mut();
        ost.callbacks.on_stop = Some(Box::new(|| {
            stop_active_run();
        }));
        ost.callbacks.on_confirm = Some(Box::new(|cid, approved| {
            APP.with(|c| {
                if let Some(ref ctrl) = *c.borrow() {
                    ctrl.bridge.send(UiToBridge::ConfirmReply { confirm_id: cid, approved, always: false });
                }
            });
        }));
        ost.callbacks.on_copy_text = Some(Box::new(|txt| {
            copy_to_clipboard(&txt);
        }));
        ost.drawing.on_event = Some(Box::new(|ev| {
            APP.with(|c| {
                if let Some(ref ctrl) = *c.borrow() {
                    ctrl.bridge.send(UiToBridge::DrawFeedback(ev));
                }
            });
        }));
    });
}

fn make_bridge_config(st: &AppState) -> BridgeConfig {
    BridgeConfig {
        brain_url: st.settings.brain_url.clone(),
        mode: st.settings.mode,
        scope_mode: st.settings.capture_mode,
        private_app: st.settings.private_app.clone(),
        drive_consent: st.settings.drive_consent,
        confirm_risky: st.settings.confirm_risky,
        drawing_on: st.settings.drawing_on,
        draw_visible: st.settings.let_model_see_freefall,
        auto_start_brain: st.settings.auto_start_brain,
        provider: st.settings.provider.clone(),
        decider: st.settings.decider.clone(),
        stt: st.settings.stt.clone(),
        stt_language: st.settings.stt_language.clone(),
        base_urls: st.settings.base_urls.clone(),
    }
}

fn sync_ui() {
    APP.with(|c| {
        let b = c.borrow();
        let Some(ref ctrl) = *b else {
            return;
        };
        set_active_theme_mode(ctrl.state.settings.theme_mode());
        update_popover(PopoverSnapshot::from_state(&ctrl.state));
        refresh_history(ctrl.state.tasks.clone());
        refresh_onboarding(
            ctrl.state.settings.capture_mode,
            ctrl.state.settings.private_app.clone(),
            ctrl.state.settings.provider.clone(),
            ctrl.state.settings.voice_on,
            ctrl.state.settings.stt.clone(),
            ctrl.state.settings.tts_engine.clone(),
            ctrl.state.settings.tts_voice.clone(),
            ctrl.state.settings.tts_rate.clone(),
            ctrl.state.settings.tts_server_url.clone(),
            ctrl.state.settings.talk_hotkey.clone(),
            ctrl.state.settings.open_hotkey.clone(),
        );
        let act = ctrl.state.menu_activity();
        let disp = act.display_label();
        let tip = if disp == BuddyState::Idle {
            "Freefall for Windows (GPU) — Ready".to_string()
        } else {
            format!("Freefall for Windows (GPU) — {}", disp.word())
        };
        let mut ost = ctrl.overlay.state.borrow_mut();
        ost.theme_mode = ctrl.state.settings.theme_mode();
        ost.buddy.visible = ctrl.state.settings.show_buddy;
        ost.buddy.follow_pointer = ctrl.state.settings.follow_cursor;
        ost.buddy.speed = ctrl.state.settings.buddy_speed();
        ost.buddy.task_title = PopoverSnapshot::from_state(&ctrl.state).active_title.unwrap_or_default();
        drop(ost);
        ctrl.overlay.set_visible_to_capture(ctrl.state.settings.let_model_see_freefall);
        popover::set_visible_to_capture(ctrl.state.settings.let_model_see_freefall);
        drop(b);
        APP.with(|c2| {
            if let Some(ref mut ctrl) = *c2.borrow_mut() {
                ctrl.tray.update(disp, &tip);
            }
        });
    });
}

fn stop_active_run() {
    tts_win::stop();
    APP.with(|c| {
        // Shared borrow: clearing the drawings calls back into APP.
        if let Some(ref ctrl) = *c.borrow() {
            ctrl.bridge.send(UiToBridge::Stop { scope: NackScope::Escape });
            let mut ost = ctrl.overlay.state.borrow_mut();
            let now = ost.now_s();
            ost.buddy.set_state(BuddyState::Paused, Some("Paused".into()), now);
            ost.drawing.clear(true);
        }
    });
    sync_ui();
}

/// Push to talk: the shortcut going down starts the microphone, and letting
/// go of its key stops it and sends what was said. Windows reports only the
/// press of a registered shortcut, so the release is read from the key itself
/// while the microphone is open.
const TALK_TIMER_ID: usize = 0x7A1C;

fn mic_open() -> bool {
    APP.with(|c| c.borrow().as_ref().is_some_and(|ctrl| ctrl.mic.is_some()))
}

fn talk_down(hwnd: HWND) {
    // As the Mac app (`guard !listening, !live`): in Live the microphone is
    // already open and streaming, so the shortcut records nothing of its own;
    // it only silences Freefall.
    if APP.with(|c| c.borrow().as_ref().is_some_and(|ctrl| ctrl.state.live)) {
        tts_win::stop();
        return;
    }
    if mic_open() {
        return; // already listening: the release ends it
    }
    toggle_mic();
    if mic_open() {
        // SAFETY: a timer on this app's own message window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(hwnd), TALK_TIMER_ID, 30, None);
        }
    }
}

fn talk_poll(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let key = APP.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|ctrl| self::hotkeys::parse_hotkey(&ctrl.state.settings.talk_hotkey))
            .map(|k| k.vk)
    });
    // SAFETY: reads the state of one key.
    let held = key.is_some_and(|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0);
    if held && mic_open() {
        return;
    }
    // SAFETY: the timer set in talk_down.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TALK_TIMER_ID);
    }
    if mic_open() {
        toggle_mic(); // stops, and sends the recording
    }
}

fn toggle_mic() {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ctrl) = *b else {
            return;
        };
        if let Some(mic) = ctrl.mic.take() {
            let pcm = mic.stop();
            ctrl.state.listening = false;
            if !pcm.is_empty() {
                ctrl.bridge.send(UiToBridge::AudioPcm(pcm));
            }
        } else {
            tts_win::stop();
            match MicRecorder::start() {
                Ok(m) => {
                    ctrl.mic = Some(m);
                    ctrl.state.listening = true;
                    let mut ost = ctrl.overlay.state.borrow_mut();
                    let now = ost.now_s();
                    ost.buddy.set_state(BuddyState::Listening, Some("Listening".into()), now);
                }
                Err(e) => {
                    ctrl.state.answer = Some(e);
                    ctrl.state.answer_is_problem = true;
                }
            }
        }
    });
    sync_ui();
}

fn handle_popover_event(ev: PopoverHostEvent) {
    match ev {
        PopoverHostEvent::Moved(x, y) => {
            APP.with(|c| {
                if let Some(ref mut ctrl) = *c.borrow_mut() {
                    ctrl.state.settings.popover_pos = Some((x, y));
                    ctrl.state.save_settings();
                }
            });
        }
        PopoverHostEvent::DraftChanged(txt) => {
            APP.with(|c| {
                if let Some(ref mut ctrl) = *c.borrow_mut() {
                    ctrl.state.draft = txt;
                }
            });
        }
        PopoverHostEvent::Action(act) => match act {
            PopoverAction::OpenSettings => trigger_settings(),
            PopoverAction::OpenHistory => trigger_history(),
            PopoverAction::OpenOnboarding => trigger_onboarding(),
            PopoverAction::ToggleMic => toggle_mic(),
            PopoverAction::SubmitAsk => {
                let text = APP.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(ref mut ctrl) = *b else {
                        return String::new();
                    };
                    let t = ctrl.state.draft.trim().to_string();
                    ctrl.state.draft.clear();
                    ctrl.state.answer = None;
                    if !t.is_empty() {
                        ctrl.bridge.send(UiToBridge::Ask { text: t.clone(), replay: false });
                    }
                    t
                });
                if !text.is_empty() {
                    clear_edit_text();
                    sync_ui();
                }
            }
            PopoverAction::ToggleLive => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        let next = !ctrl.state.live;
                        // Live runs on its own model, with its own key: say so
                        // here instead of switching on and failing quietly.
                        let vendor = match ctrl.state.settings.live_provider.split(':').next().unwrap_or("") {
                            "" | "gemini-live" | "gemini" => Some(("gemini", "Live needs a Gemini API key. Add it in Settings > Models.")),
                            "openai-realtime" | "realtime" | "openai" => Some(("openai", "Live needs an OpenAI API key. Add it in Settings > Models.")),
                            _ => None,
                        };
                        if next
                            && let Some((vendor, msg)) = vendor
                            && !dpapi_keys::KeyStore::default_store().has(vendor)
                        {
                            ctrl.state.live = false;
                            ctrl.state.live_detail = Some(msg.into());
                            return;
                        }
                        ctrl.state.live_detail = None;
                        ctrl.state.live = next;
                        // The companion goes with the switch: listening while
                        // Live is on, resting when it is off. Nothing on screen
                        // showed whether Live was really on.
                        {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            if next {
                                ost.buddy.set_state(BuddyState::Listening, Some("Listening".into()), now);
                            } else {
                                ost.buddy.set_state(BuddyState::Idle, None, now);
                            }
                        }
                        ctrl.bridge.send(UiToBridge::SetLive {
                            on: next,
                            provider: ctrl.state.settings.live_provider.clone(),
                            speak: ctrl.state.settings.voice_on,
                        });
                    }
                });
                sync_ui();
            }
            PopoverAction::SetMode(mode) => {
                popover::close_app_menu();
                let mut need_drive = false;
                let mut reconnect = false;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        if mode == Mode::Background {
                            // Background acts in one app. With none chosen (or the
                            // chosen one closed) take the app used last, so the
                            // button works; the row below it changes the app.
                            let apps = app_picker::shareable_apps_front_first();
                            let chosen = ctrl.state.settings.private_app.clone();
                            if !apps.iter().any(|a| a.exe_name.eq_ignore_ascii_case(&chosen)) {
                                ctrl.state.settings.private_app =
                                    apps.first().map(|a| a.exe_name.clone()).unwrap_or_default();
                            }
                            if !ctrl.state.settings.private_app.is_empty() {
                                ctrl.state.settings.capture_mode = CaptureScopeMode::App;
                            }
                        } else if ctrl.state.settings.mode == Mode::Background {
                            // Leaving Background: the other modes see the whole screen again.
                            ctrl.state.settings.capture_mode = CaptureScopeMode::Screen;
                        }
                        match ctrl.state.set_mode(mode) {
                            Ok(()) => reconnect = true,
                            Err(e) => {
                                if mode == Mode::Drive && !ctrl.state.settings.drive_consent {
                                    need_drive = true;
                                } else {
                                    ctrl.state.answer = Some(e);
                                    ctrl.state.answer_is_problem = true;
                                }
                            }
                        }
                    }
                });
                if need_drive {
                    prompt_drive_consent();
                } else if reconnect {
                    reconnect_bridge();
                }
                sync_ui();
            }
            PopoverAction::CyclePrivateApp => {
                popover::toggle_app_menu();
                sync_ui();
            }
            PopoverAction::PickPrivateApp(next) => {
                popover::close_app_menu();
                let mut changed = false;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut()
                        && !next.eq_ignore_ascii_case(&ctrl.state.settings.private_app)
                    {
                        ctrl.state.settings.private_app = next;
                        ctrl.state.settings.capture_mode = CaptureScopeMode::App;
                        ctrl.state.save_settings();
                        changed = true;
                    }
                });
                if changed {
                    reconnect_bridge();
                }
                sync_ui();
            }
            PopoverAction::StopTask => stop_active_run(),
            PopoverAction::CopyAnswer => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow()
                        && let Some(ref a) = ctrl.state.answer
                    {
                        copy_to_clipboard(a);
                    }
                });
            }
            PopoverAction::InsertAnswer => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut()
                        && let Some(ref a) = ctrl.state.answer
                    {
                        let cmd = format!("type \"{}\"", a.replace('"', "\\\""));
                        ctrl.bridge.send(UiToBridge::Ask { text: cmd, replay: false });
                    }
                });
            }
            PopoverAction::DismissAnswer => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.answer = None;
                    }
                });
                sync_ui();
            }
            PopoverAction::RetryConnect => reconnect_bridge(),
            PopoverAction::UseDemoModel => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.provider = "fake:demo".into();
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }
            PopoverAction::Quit => unsafe { PostQuitMessage(0) },
        },
    }
}

fn reconnect_bridge() {
    APP.with(|c| {
        if let Some(ref ctrl) = *c.borrow() {
            ctrl.bridge.send(UiToBridge::Connect(make_bridge_config(&ctrl.state)));
        }
    });
}

fn prompt_drive_consent() {
    show_drive_consent(|approved, _| {
        if approved {
            APP.with(|c| {
                if let Some(ref mut ctrl) = *c.borrow_mut() {
                    ctrl.state.settings.drive_consent = true;
                    ctrl.state.settings.mode = Mode::Drive;
                    ctrl.state.save_settings();
                }
            });
            settings::set_drive_allowed(Mode::Drive);
            reconnect_bridge();
            sync_ui();
        }
    });
}

fn trigger_settings() {
    trigger_settings_tab(None);
}

fn trigger_settings_tab(initial_tab: Option<SettingsTab>) {
    let cur = APP.with(|c| c.borrow().as_ref().map(|x| x.state.settings.clone()));
    let Some(s) = cur else {
        return;
    };
    open_settings_at(
        s,
        initial_tab,
        SettingsCallbacks {
            on_changed: Box::new(|new_settings| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        let old_open = ctrl.state.settings.open_hotkey.clone();
                        let old_talk = ctrl.state.settings.talk_hotkey.clone();
                        // The settings window holds a copy from when it opened:
                        // where the ask window was dragged since then stays.
                        let pos = ctrl.state.settings.popover_pos;
                        ctrl.state.settings = new_settings;
                        ctrl.state.settings.popover_pos = pos;
                        ctrl.state.save_settings();
                        if ctrl.state.settings.open_hotkey != old_open {
                            let _ = register_global(ctrl.msg_hwnd, HOTKEY_OPEN_ID, &ctrl.state.settings.open_hotkey);
                        }
                        if ctrl.state.settings.talk_hotkey != old_talk {
                            let _ = register_global(ctrl.msg_hwnd, HOTKEY_TALK_ID, &ctrl.state.settings.talk_hotkey);
                        }
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_request_drive_consent: Box::new(|| prompt_drive_consent()),
            on_request_confirm_off: Box::new(|| {
                consent::show_confirmations_off(|approved, _| {
                    if approved {
                        APP.with(|c| {
                            if let Some(ref mut ctrl) = *c.borrow_mut() {
                                ctrl.state.settings.confirm_risky = false;
                                ctrl.state.save_settings();
                            }
                        });
                        settings::set_confirm_risky(false);
                        reconnect_bridge();
                        sync_ui();
                    }
                });
            }),
        },
    );
}

fn trigger_history() {
    let tasks = APP.with(|c| c.borrow().as_ref().map(|x| x.state.tasks.clone()).unwrap_or_default());
    open_history(
        tasks,
        HistoryCallbacks {
            on_replay: Box::new(|title| {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        ctrl.bridge.send(UiToBridge::Ask { text: title, replay: true });
                    }
                });
            }),
            on_clear: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.tasks.clear();
                        ctrl.state.save_history();
                    }
                });
                sync_ui();
            }),
            on_copy: Box::new(|txt| copy_to_clipboard(&txt)),
        },
    );
}

fn trigger_onboarding() {
    let snap = APP.with(|c| {
        c.borrow().as_ref().map(|x| {
            (
                x.state.settings.capture_mode,
                x.state.settings.private_app.clone(),
                x.state.settings.provider.clone(),
                x.state.settings.voice_on,
                x.state.settings.stt.clone(),
                x.state.settings.tts_engine.clone(),
                x.state.settings.tts_voice.clone(),
                x.state.settings.tts_rate.clone(),
                x.state.settings.tts_server_url.clone(),
                x.state.settings.talk_hotkey.clone(),
                x.state.settings.open_hotkey.clone(),
            )
        })
    });
    let Some((cm, pa, prov, von, stt, engine, voice, rate, s_url, thk, ohk)) = snap else {
        return;
    };
    open_onboarding(
        cm,
        pa,
        prov,
        von,
        stt,
        engine,
        voice,
        rate,
        s_url,
        thk,
        ohk,
        OnboardingCallbacks {
            on_select_scope: Box::new(|scope, app| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.capture_mode = scope;
                        ctrl.state.settings.private_app = app;
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_select_provider: Box::new(|p| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.provider = p;
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_toggle_voice: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.voice_on = !ctrl.state.settings.voice_on;
                        ctrl.state.save_settings();
                    }
                });
                sync_ui();
            }),
            on_open_key_settings: Box::new(|| trigger_settings_tab(Some(SettingsTab::BrainKeys))),
            on_open_voice_settings: Box::new(|| trigger_settings_tab(Some(SettingsTab::VoiceShortcuts))),
            on_finish: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.onboarded = true;
                        ctrl.state.save_settings();
                    }
                });
                show_popover();
                sync_ui();
            }),
        },
    );
}

fn process_bridge_events() {
    let events = APP.with(|c| {
        c.borrow()
            .as_ref()
            .map(|ctrl| ctrl.bridge.drain())
            .unwrap_or_default()
    });
    if events.is_empty() {
        return;
    }
    for ev in events {
        match ev {
            BridgeToUi::Status { status, detail } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.status = match status.as_str() {
                            "connecting" => ConnectionStatus::Connecting,
                            "connected" => ConnectionStatus::Connected,
                            "unreachable" => ConnectionStatus::Unreachable(detail.clone()),
                            _ => ConnectionStatus::Off,
                        };
                        if !detail.is_empty() {
                            ctrl.state.brain_note = Some(detail);
                        } else if status == "connected" {
                            ctrl.state.brain_note = None;
                        }
                    }
                });
            }
            BridgeToUi::SessionCreated { session, provider } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.brain_session = Some(session);
                        ctrl.state.brain_provider = provider;
                    }
                });
            }
            BridgeToUi::Label { label, detail } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.label = BuddyState::from_label(&label);
                        // The brain reports "listening" between tasks even
                        // with the microphone closed. The companion then
                        // animated its listening rings forever, which
                        // repainted the whole display 60 times a second.
                        // It listens only while this app holds the mic open.
                        let mic_open = ctrl.state.listening || ctrl.state.live;
                        let resting = ctrl.state.label == BuddyState::Listening && !mic_open;
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        if resting {
                            ost.buddy.set_state(BuddyState::Idle, None, now);
                        } else {
                            ost.buddy.set_label(&label, detail.as_deref(), now);
                        }
                    }
                });
            }
            BridgeToUi::Say(text) => {
                let mut speak_cfg: Option<(String, String, String, String)> = None;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.answer = Some(text.clone());
                        ctrl.state.answer_is_problem = false;
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.say(&text, now);
                        if ctrl.state.settings.voice_on && !ctrl.state.live {
                            speak_cfg = Some((
                                ctrl.state.settings.tts_engine.clone(),
                                ctrl.state.settings.tts_voice.clone(),
                                ctrl.state.settings.tts_rate.clone(),
                                ctrl.state.settings.tts_server_url.clone(),
                            ));
                        }
                    }
                });
                if let Some((engine, voice, rate, url)) = speak_cfg {
                    tts_win::speak(&text, &engine, &voice, &rate, &url);
                }
            }
            BridgeToUi::TaskUpdated(t) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_task_updated(&t);
                    }
                });
            }
            BridgeToUi::CommandDone { cmd_id, line, ok, via } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_command_done(&cmd_id, &line, ok, &via);
                    }
                });
            }
            BridgeToUi::ClockReport(cr) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_clock_report(&cr);
                    }
                });
            }
            BridgeToUi::ConfirmRequest { confirm_id, summary, countdown_s, .. } => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.request_confirm(confirm_id.clone(), summary.clone(), countdown_s, now);
                    }
                });
                let cid = confirm_id.clone();
                show_confirm_modal(confirm_id, summary, countdown_s, move |answer| {
                    let (approved, stop_all) = (answer.approved(), false);
                    let always = answer == consent::Answer::Always;
                    APP.with(|c| {
                        if let Some(ref mut ctrl) = *c.borrow_mut() {
                            if always {
                                // "Always allow": the Safety switch goes off
                                // and is saved, as if set in Settings.
                                ctrl.state.settings.confirm_risky = false;
                                ctrl.state.save_settings();
                            }
                            ctrl.bridge.send(UiToBridge::ConfirmReply {
                                confirm_id: cid.clone(),
                                approved,
                                always,
                            });
                            if stop_all {
                                ctrl.bridge.send(UiToBridge::Stop { scope: NackScope::Escape });
                            }
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.answer_confirm(approved, None, None, now);
                        }
                    });
                    if always {
                        settings::set_confirm_risky(false);
                    }
                    sync_ui();
                });
            }
            BridgeToUi::SafetyStarted(ev) => {
                if let Some(t) = ev.target {
                    APP.with(|c| {
                        // In Drive the real pointer goes to the target itself: the
                        // companion stays where it is and only shows the status.
                        // (It flew to every click being checked, so it seemed to
                        // chase the pointer.) The other modes move no pointer, so
                        // there it still shows where the action lands.
                        if let Some(ref ctrl) = *c.borrow()
                            && ctrl.state.settings.mode != Mode::Drive
                            // And in every mode it stays put unless the user
                            // turned on "Follow my cursor": by default the
                            // companion is a status light, not a pointer.
                            && ctrl.state.settings.follow_cursor
                        {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.preview([t.x, t.y], now);
                        }
                    });
                }
            }
            BridgeToUi::SafetyFinished(ev) => {
                if ev.withdrawn == Some(true) {
                    APP.with(|c| {
                        if let Some(ref ctrl) = *c.borrow() {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.cancel_preview(None, now);
                        }
                    });
                }
            }
            BridgeToUi::DrawLine { line, mapping, element_rect } => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow()
                        && let Ok(Some(cmd)) = parse_draw_line(&line)
                    {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        match cmd {
                            DrawCommand::Clear => ost.drawing.clear(false),
                            DrawCommand::Draw(spec) => {
                                if spec.shape == freefall_client_core::draw::DrawShape::Erase {
                                    if let Some(ref id) = spec.id {
                                        ost.drawing.erase_name(id);
                                    } else if let Some(p) = place(&spec, mapping.as_ref(), element_rect, None) {
                                        ost.drawing.erase_touching(p.rect);
                                    }
                                    return;
                                }
                                let bounds = ost.panels.first().map(|p| p.bounds);
                                let placed = place(&spec, mapping.as_ref(), element_rect, bounds).unwrap_or_else(|| {
                                    let b = bounds.unwrap_or([0.0, 0.0, 1280.0, 800.0]);
                                    freefall_client_core::draw_geometry::DrawPlacement::new(
                                        [b[0] + b[2] - 400.0, b[1] + 60.0, 380.0, 120.0],
                                        vec![],
                                        Some([b[0] + b[2] - 400.0, b[1] + 60.0]),
                                    )
                                });
                                let draw_t = if spec.shape.paced() {
                                    polyline_duration(&placed.points, spec.speed.unwrap_or(700) as f64)
                                } else {
                                    0.45
                                };
                                if spec.shape.is_ink() {
                                    ost.buddy.trace(placed.points.clone(), draw_t, now);
                                }
                                let mut item = DrawItem::new(new_uuid(), spec, placed, now, draw_t);
                                item.on_element = element_rect.is_some();
                                let _ = ost.drawing.add(item, now);
                            }
                        }
                    }
                });
            }
            BridgeToUi::PointAt { x, y, label, mapping } => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let gx_gy = if let Some(m) = mapping {
                            m.to_global(x as i64, y as i64).unwrap_or((x, y))
                        } else {
                            (x, y)
                        };
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.point([gx_gy.0, gx_gy.1], 6.0, now);
                        if !label.is_empty() {
                            ost.buddy.say(&label, now);
                        }
                    }
                });
            }
            BridgeToUi::LiveState(ls) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        // Off by the brain's word (no key, a dropped connection):
                        // the companion stops listening with it.
                        if ctrl.state.live && !ls.on {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.set_state(BuddyState::Idle, None, now);
                        }
                        ctrl.state.live = ls.on;
                        ctrl.state.live_detail = ls.error;
                    }
                });
            }
            BridgeToUi::LiveTranscript(lt) => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.transcript(&lt.text, now);
                    }
                });
            }
            BridgeToUi::LiveActivity(_) => {}
            BridgeToUi::VoiceAudio(pcm) => {
                let speak = APP.with(|c| c.borrow().as_ref().is_some_and(|x| x.state.settings.voice_on));
                if speak {
                    std::thread::spawn(move || play_pcm(&pcm));
                }
            }
            BridgeToUi::UserEscapeOnce => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        ost.drawing.clear(true);
                        ost.buddy.clear_trace();
                    }
                });
            }
            BridgeToUi::UserEscapeTwice => {
                tts_win::stop();
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.set_state(BuddyState::Paused, Some("Paused".into()), now);
                        ost.drawing.clear(true);
                    }
                });
            }
            BridgeToUi::BrainNote(n) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.brain_note = Some(n);
                    }
                });
            }
            BridgeToUi::Error(e) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.answer = Some(e.clone());
                        ctrl.state.answer_is_problem = true;
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.show_error(&e, now);
                    }
                });
            }
        }
    }
    sync_ui();
}

pub fn copy_to_clipboard(text: &str) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let bytes = wide.len() * 2;
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, Some(windows::Win32::Foundation::HANDLE(hmem.0))); // CF_UNICODETEXT = 13
                }
            }
            let _ = CloseClipboard();
        }
    }
}

/// Posted by a second copy of the app before it exits (wparam: what to open).
const WM_SECOND_INSTANCE: u32 = 0x8000 + 0x3A1;

extern "system" fn host_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SECOND_INSTANCE => {
            match wparam.0 {
                1 => trigger_settings_tab(Some(SettingsTab::BrainKeys)),
                2 => trigger_settings_tab(Some(SettingsTab::VoiceShortcuts)),
                3 => trigger_settings(),
                // `--preview-confirm`: the confirmation window as it looks,
                // with nothing behind it. No button does anything.
                4 => show_confirm_modal(
                    "preview".into(),
                    "Preview only: press enter would send the message in LINE. No button here does anything.".into(),
                    60.0,
                    |_| {},
                ),
                _ => show_popover(),
            }
            LRESULT(0)
        }
        WM_BRIDGE_EVENT => {
            process_bridge_events();
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_TIMER if wparam.0 == TALK_TIMER_ID => {
            talk_poll(hwnd);
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_OPEN_ID => toggle_popover(),
                HOTKEY_TALK_ID => talk_down(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                toggle_popover();
            } else if ev == WM_RBUTTONUP {
                // Read what the menu needs, release APP, then show it: brain
                // events and hotkeys arrive while the menu is open.
                let owner = APP.with(|c| c.borrow().as_ref().map(|ctrl| (ctrl.state.label.busy(), ctrl.tray.hwnd())));
                let act = owner.and_then(|(busy, hwnd)| tray::show_menu_for(hwnd, busy));
                if let Some(a) = act {
                    match a {
                        TrayAction::TogglePopover => toggle_popover(),
                        TrayAction::StopActive => stop_active_run(),
                        TrayAction::ClearDrawings => APP.with(|c| {
                            if let Some(ref ctrl) = *c.borrow() {
                                ctrl.overlay.state.borrow_mut().drawing.clear(true);
                            }
                        }),
                        TrayAction::OpenHistory => trigger_history(),
                        TrayAction::OpenSettings => trigger_settings(),
                        TrayAction::OpenOnboarding => trigger_onboarding(),
                        TrayAction::OpenDemo => {
                            let _ = show_demo_window();
                        }
                        TrayAction::Quit => unsafe { PostQuitMessage(0) },
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
