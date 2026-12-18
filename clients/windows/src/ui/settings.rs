//! Tabbed Settings window:
//! General | Modes & Safety | Brain & Keys | Privacy | Drawings & Buddy | Voice & Shortcuts | Notes & Updates
//!
//! 1:1 port of `app/Sources/FreefallApp/SettingsView.swift`, with Windows DPAPI
//! encryption, custom OpenAI-compatible provider/base URL/model & custom key UI.

use std::cell::RefCell;
use std::sync::Mutex;

use freefall_client_core::buddy::BuddySpeed;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET,
    FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HFONT, HDC, InvalidateRect,
    PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, ES_AUTOHSCROLL, ES_PASSWORD, GetClientRect, GetWindowTextW,
    HMENU, PostMessageW, RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_CTLCOLOREDIT, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_SYSKEYDOWN,
    WM_PAINT, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{HSTRING, w};

use super::app_notes::AppNotesStore;
use super::app_picker::list_shareable_apps;
use super::chatgpt_plan::probe_agent_clis;
use super::components::{
    HitList, paint_canopy_switch, paint_primary_button, paint_secondary_button,
};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, rgba_to_colorref,
    set_edit_cue_banner, style_window_frame, window_outer_size, with_d2d, work_area,
};
use super::local_model;
use super::dpapi_keys::{
    CUSTOM_ENV_PREFIX, KEY_ENVS, KeyStore, default_base_url, is_valid_env_name, validate_base_url,
};
use super::session_bridge::find_python_for_brain;
use super::shortcut_recorder::ShortcutRecorder;
use super::speech_model::{SpeechModelStatus, run_speech_model_action, speech_model_status};
use super::state::{
    CaptureScopeMode, DEFAULT_PROVIDER_SPEC, DEFAULT_STT_SPEC, DEFAULT_TTS_SERVER_URL,
    DEFAULT_TTS_VOICE, Settings, set_active_theme_mode, split_provider_spec,
};
use super::theme::{Rgba, TypeStyle, palette, radius, resolve_dark};
use super::tts_win::{TtsStatus, install_edge_tts, test_speak, tts_status};
use super::updater::{UpdateStatus, check_for_updates};

const MODEL_INPUT_ID: usize = 6001;
const URL_INPUT_ID: usize = 6002;
const BRAIN_INPUT_ID: usize = 6003;
const KEY_INPUT_ID: usize = 6004;
const CUSTOM_ENV_INPUT_ID: usize = 6005;
const NOTE_APP_INPUT_ID: usize = 6006;
const NOTE_TEXT_INPUT_ID: usize = 6007;
const STT_INPUT_ID: usize = 6008;
const VOICE_INPUT_ID: usize = 6009;
const TTS_URL_INPUT_ID: usize = 6010;
const DECIDER_INPUT_ID: usize = 6011;

const WM_TTS_ASYNC_DONE: u32 = WM_APP + 241;
const WM_VOICE_STATUS_DONE: u32 = WM_APP + 242;
const WM_LOCAL_MODEL: u32 = WM_APP + 243;
/// Lines from the local-model install running on its worker thread: the text
/// to show, and once it has ended whether it worked.
static PENDING_LOCAL: Mutex<Vec<(String, Option<bool>)>> = Mutex::new(Vec::new());

fn post_local(hwnd_raw: isize, text: String, done: Option<bool>) {
    if let Ok(mut g) = PENDING_LOCAL.lock() {
        g.push((text, done));
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_LOCAL_MODEL, WPARAM(0), LPARAM(0));
    }
}
static PENDING_TTS_NOTE: Mutex<Option<String>> = Mutex::new(None);
static PENDING_VOICE_STATUS: Mutex<Option<(TtsStatus, SpeechModelStatus)>> = Mutex::new(None);

fn post_tts_note(hwnd_raw: isize, msg: String) {
    if let Ok(mut g) = PENDING_TTS_NOTE.lock() {
        *g = Some(msg);
    }
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_TTS_ASYNC_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

fn refresh_voice_statuses_async(hwnd: HWND) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let ts = tts_status();
        let py = find_python_for_brain();
        let ss = speech_model_status(py.as_deref());
        if let Ok(mut g) = PENDING_VOICE_STATUS.lock() {
            *g = Some((ts, ss));
        }
        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_VOICE_STATUS_DONE, WPARAM(0), LPARAM(0));
            }
        }
    });
}

const CUSTOM_VENDOR_ID: &str = "__custom__";
const EM_SETPASSWORDCHAR: u32 = 0x00CC;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Safety,
    BrainKeys,
    Privacy,
    Drawings,
    VoiceShortcuts,
    NotesUpdates,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetHit {
    Tab(SettingsTab),
    ToggleAutoStart,
    ToggleUpdateDaily,
    CycleTheme,
    CycleLanguage,
    ToggleConfirmRisky,
    CycleCountdown,
    ToggleDriveConsent,
    SelectVendor(String),
    ToggleShowKey,
    SaveKey,
    RemoveKey,
    SelectPreset(String),
    ApplyModelSpec,
    SaveBaseUrl,
    ResetBaseUrl,
    ApplyBrainUrl,
    SetCaptureScreen,
    SetCapturePrivate,
    CyclePrivateApp,
    ToggleShowBuddy,
    ToggleFollowCursor,
    ToggleDrawingOn,
    ToggleSeeFreefall,
    SetBuddySpeed(String),
    ToggleVoiceOn,
    SelectSttPreset(String),
    ApplySttSpec,
    SelectSttLang(String),
    OpenSttKey(String),
    SelectTtsEngine(String),
    SelectTtsVoice(String),
    ApplyVoiceSpec,
    SetTtsRate(String),
    ApplyTtsServerUrl,
    TestTtsVoice,
    SetupTts,
    ToggleMemory,
    RecordOpenHotkey,
    RecordTalkHotkey,
    ResetHotkeys,
    InstallSpeechModel,
    AddAppNote,
    RemoveAppNote(String),
    CheckUpdates,
    OpenReleases,
    RefreshClis,
    /// 0 automatic (the default), 1 the model typed in the field.
    SetDecider(u8),
    UseChatGptPlan,
    UseLocalModel(local_model::Tier),
    ToggleAdvanced,
}

pub struct SettingsCallbacks {
    pub on_changed: Box<dyn FnMut(Settings)>,
    pub on_request_drive_consent: Box<dyn FnMut()>,
    pub on_request_confirm_off: Box<dyn FnMut()>,
}

thread_local! {
    static WANT_CONFIRM_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The answer to the warning: show the switch as the app now has it.
pub fn set_confirm_risky(on: bool) {
    SET.with(|c| {
        if let Some(ref mut s) = *c.borrow_mut() {
            s.settings.confirm_risky = on;
            unsafe { let _ = InvalidateRect(Some(s.hwnd), None, false); }
        }
    });
}

struct SettingsUi {
    hwnd: HWND,
    model_edit: HWND,
    decider_edit: HWND,
    url_edit: HWND,
    brain_edit: HWND,
    key_edit: HWND,
    custom_env_edit: HWND,
    note_app_edit: HWND,
    note_text_edit: HWND,
    stt_edit: HWND,
    voice_edit: HWND,
    tts_url_edit: HWND,
    edit_font: HFONT,
    brush_light: HBRUSH,
    brush_dark: HBRUSH,
    tab: SettingsTab,
    settings: Settings,
    selected_vendor: String,
    show_key: bool,
    key_note: String,
    brain_note: String,
    speech_note: String,
    notes_msg: String,
    local_note: String,
    local_busy: bool,
    local_installed: [bool; 2],
    local_tier: local_model::Tier,
    advanced: bool,
    recorder: ShortcutRecorder,
    tts_status: TtsStatus,
    speech_status: SpeechModelStatus,
    update_status: UpdateStatus,
    cli_summary: Vec<String>,
    notes_store: AppNotesStore,
    hovered: Option<SetHit>,
    hits: HitList<SetHit>,
    cb: Option<SettingsCallbacks>,
}

thread_local! {
    static SET: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
}

pub fn open_settings(settings: Settings, cb: SettingsCallbacks) {
    open_settings_at(settings, None, cb);
}

pub fn open_settings_at(settings: Settings, initial_tab: Option<SettingsTab>, cb: SettingsCallbacks) {
    let mut cb_opt = Some(cb);
    let existing = SET.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.settings = settings.clone();
            st.cb = cb_opt.take();
            if let Some(t) = initial_tab {
                st.tab = t;
            }
            populate_brain_fields(st);
            populate_voice_fields(st);
            let want_voice = st.tab == SettingsTab::VoiceShortcuts;
            let dark = resolve_dark(st.settings.theme_mode());
            Some((st.hwnd, dark, want_voice))
        } else {
            None
        }
    });
    if let Some((hwnd, dark, want_voice)) = existing {
        SET.with(|c| {
            if let Some(ref st) = *c.borrow() {
                sync_child_controls(st);
            }
        });
        style_window_frame(hwnd, dark);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        if want_voice {
            refresh_voice_statuses_async(hwnd);
        }
        return;
    }
    SET.with(|c| {
        unsafe {
            let class = w!("FreefallSettings");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(settings_wndproc),
                lpszClassName: class,
                hCursor: crate::ui::d2d::arrow_cursor(),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_CLIPCHILDREN;
            let ex = WINDOW_EX_STYLE(0);
            let (w, h) = window_outer_size(740, 724, style, ex);
            let wa = work_area();
            let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
            let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
            if let Ok(hwnd) = CreateWindowExW(
                ex,
                class,
                w!("Freefall Settings"),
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
                let dark = resolve_dark(settings.theme_mode());
                style_window_frame(hwnd, dark);
                apply_window_icon(hwnd);

                let edit_font = CreateFontW(
                    -13,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    FONT_CHARSET(0),
                    FONT_OUTPUT_PRECISION(0),
                    FONT_CLIP_PRECISION(0),
                    FONT_QUALITY(0),
                    0,
                    w!("Segoe UI"),
                );

                let mk_edit = |id: usize, extra: u32, cue: &str| -> HWND {
                    let eh = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("EDIT"),
                        w!(""),
                        WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | extra),
                        0,
                        0,
                        100,
                        22,
                        Some(hwnd),
                        Some(HMENU(id as isize as *mut _)),
                        None,
                        None,
                    )
                    .unwrap_or_default();
                    SendMessageW(eh, WM_SETFONT, Some(WPARAM(edit_font.0 as usize)), Some(LPARAM(1)));
                    set_edit_cue_banner(eh, &super::i18n::tr(cue));
                    let _ = ShowWindow(eh, SW_HIDE);
                    eh
                };

                let model_edit = mk_edit(MODEL_INPUT_ID, 0, "vendor:model (e.g. openai-compatible:gpt-4o)");
                let decider_edit = mk_edit(DECIDER_INPUT_ID, 0, "e.g. openai:gpt-6.3-astra");
                let url_edit = mk_edit(URL_INPUT_ID, 0, "Custom https://.../v1 or http://localhost:.../v1");
                let brain_edit = mk_edit(BRAIN_INPUT_ID, 0, "ws://127.0.0.1:8765/v1/session");
                let key_edit = mk_edit(KEY_INPUT_ID, ES_PASSWORD as u32, "Paste secret API key…");
                let custom_env_edit = mk_edit(CUSTOM_ENV_INPUT_ID, 0, "Env var (e.g. GROQ_API_KEY)");
                let note_app_edit = mk_edit(NOTE_APP_INPUT_ID, 0, "App exe (e.g. notepad)");
                let note_text_edit = mk_edit(NOTE_TEXT_INPUT_ID, 0, "Instruction for this app…");
                let stt_edit = mk_edit(STT_INPUT_ID, 0, "groq:whisper-large-v3-turbo");
                let voice_edit = mk_edit(VOICE_INPUT_ID, 0, "en-US-ChristopherNeural");
                let tts_url_edit = mk_edit(TTS_URL_INPUT_ID, 0, "http://127.0.0.1:5050");

                let brush_light = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(false)));
                let brush_dark = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(true)));

                let init_vendor = vendor_for_provider(&settings.provider);
                let ui = SettingsUi {
                    hwnd,
                    model_edit,
                    decider_edit,
                    url_edit,
                    brain_edit,
                    key_edit,
                    custom_env_edit,
                    note_app_edit,
                    note_text_edit,
                    stt_edit,
                    voice_edit,
                    tts_url_edit,
                    edit_font,
                    brush_light,
                    brush_dark,
                    tab: initial_tab.unwrap_or(SettingsTab::General),
                    settings,
                    selected_vendor: init_vendor,
                    show_key: false,
                    key_note: String::new(),
                    brain_note: String::new(),
                    speech_note: String::new(),
                    notes_msg: String::new(),
                    local_note: String::new(),
                    local_busy: false,
                    local_installed: local_model::installed_tiers(),
                    local_tier: local_model::Tier::Fast,
                    advanced: false,
                    recorder: ShortcutRecorder::default(),
                    tts_status: TtsStatus::default(),
                    speech_status: SpeechModelStatus::default(),
                    update_status: UpdateStatus::default(),
                    cli_summary: Vec::new(),
                    notes_store: AppNotesStore::load(),
                    hovered: None,
                    hits: HitList::default(),
                    cb: cb_opt.take(),
                };
                populate_brain_fields(&ui);
                populate_voice_fields(&ui);
                let want_voice_refresh = ui.tab == SettingsTab::VoiceShortcuts;
                sync_child_controls(&ui);
                *c.borrow_mut() = Some(ui);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                if want_voice_refresh {
                    refresh_voice_statuses_async(hwnd);
                }
            }
        }
    });
}

fn vendor_for_provider(spec: &str) -> String {
    let (v, _) = split_provider_spec(spec);
    if KEY_ENVS.iter().any(|(k, _, _)| *k == v) {
        return v.to_string();
    }
    match v {
        "claude" => "anthropic".into(),
        "google" => "gemini".into(),
        "lmstudio" | "vllm" => "openai-compatible".into(),
        _ => "openrouter".into(),
    }
}

fn url_vendor_for_ui(spec: &str, selected_key_vendor: &str) -> String {
    let (v, _) = split_provider_spec(spec);
    if !v.is_empty() && v != "fake" && v != "chatgpt" {
        return v.to_string();
    }
    if selected_key_vendor != CUSTOM_VENDOR_ID && !selected_key_vendor.is_empty() {
        return selected_key_vendor.to_string();
    }
    "openai-compatible".to_string()
}

fn read_edit_string(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 2048];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
    }
}

fn set_edit_string(hwnd: HWND, val: &str) {
    let w = HSTRING::from(val);
    unsafe {
        let _ = SetWindowTextW(hwnd, &w);
    }
}

fn populate_brain_fields(st: &SettingsUi) {
    let model = if st.settings.provider.trim().is_empty() {
        DEFAULT_PROVIDER_SPEC
    } else {
        st.settings.provider.as_str()
    };
    set_edit_string(st.model_edit, model);
    // The decision model as the user typed it; empty while it is automatic.
    let typed = if st.settings.decider_manual {
        st.settings.decider.strip_prefix("structured:").unwrap_or(&st.settings.decider)
    } else {
        ""
    };
    set_edit_string(st.decider_edit, typed);

    let uv = url_vendor_for_ui(model, &st.selected_vendor);
    let url_val = st
        .settings
        .base_urls
        .get(&uv)
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or_else(|| default_base_url(&uv));
    set_edit_string(st.url_edit, url_val);

    let burl = if st.settings.brain_url.trim().is_empty() {
        freefall_protocol::DEFAULT_BRAIN_URL
    } else {
        st.settings.brain_url.as_str()
    };
    set_edit_string(st.brain_edit, burl);
}

fn populate_voice_fields(st: &SettingsUi) {
    let stt = if st.settings.stt.trim().is_empty() {
        DEFAULT_STT_SPEC
    } else {
        st.settings.stt.as_str()
    };
    set_edit_string(st.stt_edit, stt);

    let voice = if st.settings.tts_voice.trim().is_empty() {
        DEFAULT_TTS_VOICE
    } else {
        st.settings.tts_voice.as_str()
    };
    set_edit_string(st.voice_edit, voice);

    let srv = if st.settings.tts_server_url.trim().is_empty() {
        DEFAULT_TTS_SERVER_URL
    } else {
        st.settings.tts_server_url.as_str()
    };
    set_edit_string(st.tts_url_edit, srv);
}

fn sync_child_controls(st: &SettingsUi) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = (rc.right - rc.left).max(740);
    let side_w = 176;
    let x = side_w + 22;
    let rw = w - x - 22;

    let is_brain = st.tab == SettingsTab::BrainKeys;
    let is_voice = st.tab == SettingsTab::VoiceShortcuts;
    let is_notes = st.tab == SettingsTab::NotesUpdates;
    let show_custom_env = is_brain && st.selected_vendor == CUSTOM_VENDOR_ID;
    let show_tts_url = is_voice && st.settings.tts_engine == "viraj-server";

    unsafe {
        let move_edit = |eh: HWND, ex: i32, ey: i32, ew: i32, eh_px: i32, vis: bool| {
            let _ = SetWindowPos(eh, None, ex, ey, ew.max(40), eh_px, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = ShowWindow(eh, if vis { SW_SHOW } else { SW_HIDE });
        };
        // Card 1 in BrainKeys starts at y=44
        let (model_y, keys_y, adv_y) = models_layout(st.advanced);
        let (model_y, keys_y, adv_y) = (model_y as i32, keys_y as i32, adv_y as i32);
        let adv = is_brain && st.advanced;
        move_edit(st.model_edit, x + 98, model_y + 3, rw - 194, 22, is_brain);
        move_edit(st.decider_edit, x + 98 + 82, model_y + 37, rw - 194 - 82, 22, is_brain);
        move_edit(st.url_edit, x + 98, adv_y + 39, rw - 258, 22, adv);
        move_edit(st.brain_edit, x + 98, adv_y + 71, rw - 194, 22, adv);

        // Card 2 in BrainKeys starts at y=230
        move_edit(st.custom_env_edit, x + 132, keys_y + 93, 200, 22, show_custom_env);
        move_edit(st.key_edit, x + 16, keys_y + 129, rw - 254, 24, is_brain);

        // VoiceShortcuts edits
        move_edit(st.stt_edit, x + 80, 141, rw - 174, 20, is_voice);
        move_edit(st.voice_edit, x + 62, 361, rw - 224, 20, is_voice);
        move_edit(st.tts_url_edit, x + 64, 418, rw - 148, 18, show_tts_url);

        // NotesUpdates edits (fixed top row inside Card 1)
        move_edit(st.note_app_edit, x + 16, 102, 146, 22, is_notes);
        move_edit(st.note_text_edit, x + 174, 102, rw - 280, 22, is_notes);
    }
}

/// Where the moving parts of the Models page sit: the model field, the keys
/// card and the Advanced line. Shared by painting and by the edit boxes.
fn models_layout(advanced: bool) -> (f32, f32, f32) {
    let model_y = if advanced { 228.0 } else { 200.0 };
    let keys_y = model_y + 78.0; // the model line, then the "Checked by" line
    (model_y, keys_y, keys_y + 196.0)
}

fn paint_edit_frame(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, dark: bool) {
    canvas.fill_round_rect(x, y, w, h, 6.0, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.stroke_round_rect(x, y, w, h, 6.0, palette::HAIRLINE_STRONG.resolve(dark), 1.0);
}

fn paint_settings(canvas: &Canvas, w: f32, h: f32) {
    SET.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut st) = *b else {
            return;
        };
        st.hits.clear();
        let dark = resolve_dark(st.settings.theme_mode());
        canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));

        // Left sidebar tabs
        let side_w = 176.0;
        canvas.fill_rect(0.0, 0.0, side_w, h, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.fill_rect(side_w, 0.0, 1.0, h, palette::HAIRLINE.resolve(dark));

        let tabs = [
            (SettingsTab::General, "General"),
            (SettingsTab::Safety, "Safety"),
            (SettingsTab::BrainKeys, "Models"),
            (SettingsTab::Privacy, "Privacy"),
            (SettingsTab::Drawings, "Companion"),
            (SettingsTab::VoiceShortcuts, "Voice & Shortcuts"),
            (SettingsTab::NotesUpdates, "Notes & Updates"),
        ];
        for (i, (tab, name)) in tabs.iter().enumerate() {
            let ty = 18.0 + i as f32 * 36.0;
            let active = st.tab == *tab;
            let hov = st.hovered == Some(SetHit::Tab(*tab));
            if active {
                canvas.fill_round_rect(10.0, ty, side_w - 20.0, 30.0, radius::FIELD, palette::CANOPY_SOFT.resolve(dark));
            } else if hov {
                canvas.fill_round_rect(10.0, ty, side_w - 20.0, 30.0, radius::FIELD, palette::INK.resolve(dark).with_alpha(0.05));
            }
            let col = if active { palette::CANOPY.resolve(dark) } else { palette::INK.resolve(dark) };
            canvas.draw_text(name, 20.0, ty, side_w - 32.0, 30.0, TypeStyle::Label, col, AlignH::Left, AlignV::Center, false);
            st.hits.push(10.0, ty, side_w - 20.0, 30.0, SetHit::Tab(*tab));
        }

        let x = side_w + 22.0;
        let rw = w - x - 22.0;
        let mut y = 16.0;

        match st.tab {
            SettingsTab::General => {
                header(canvas, x, &mut y, "General", dark);
                row_button(canvas, x, y, rw, "Theme", &st.settings.theme, st.hovered == Some(SetHit::CycleTheme), dark, &mut st.hits, SetHit::CycleTheme);
                y += 46.0;
                row_button(canvas, x, y, rw, "Language", super::i18n::choice_label(&st.settings.ui_language), st.hovered == Some(SetHit::CycleLanguage), dark, &mut st.hits, SetHit::CycleLanguage);
                y += 46.0;
                row_switch(canvas, x, y, rw, "Start brain automatically", "Starts the local brain with your model and keys", st.settings.auto_start_brain, dark, &mut st.hits, SetHit::ToggleAutoStart);
                // "Remember task context" and "Check for updates daily" were
                // shown here but nothing read them: removed rather than left
                // as switches that do nothing.
            }
            SettingsTab::Safety => {
                header(canvas, x, &mut y, "Safety", dark);
                row_switch(canvas, x, y, rw, "Ask before sending, deleting, paying or passwords", if st.settings.confirm_risky { "Everything else runs without asking" } else { "Off: it sends, deletes and pays without asking. At your own risk." }, st.settings.confirm_risky, dark, &mut st.hits, SetHit::ToggleConfirmRisky);
                y += 58.0;
                // (The countdown row was removed: the brain sets the countdown
                // of each confirmation and never read this value.)
                row_switch(canvas, x, y, rw, "Allow Drive mode", "Drive uses your real mouse and keyboard; Esc twice stops.", st.settings.drive_consent, dark, &mut st.hits, SetHit::ToggleDriveConsent);
                y += 58.0;
                canvas.fill_round_rect(x, y, rw, 42.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text("Emergency Stop: Esc twice (always active)", x + 12.0, y, rw - 24.0, 42.0, TypeStyle::Label, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
            }
            SettingsTab::BrainKeys => {
                header(canvas, x, &mut y, "Models", dark);
                let card = |cy: f32, ch: f32, lit: bool| {
                    canvas.fill_round_rect(x, cy, rw, ch, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                    let edge = if lit { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) };
                    canvas.stroke_round_rect(x, cy, rw, ch, radius::CARD, edge, if lit { 1.25 } else { 0.75 });
                };
                let chip = |px: f32, py: f32, pw: f32, label: &str, sel: bool, hov: bool| {
                    let fill = if sel {
                        palette::CANOPY_SOFT.resolve(dark)
                    } else if hov {
                        palette::SURFACE.resolve(dark)
                    } else {
                        palette::SURFACE.resolve(dark).with_alpha(0.75)
                    };
                    canvas.fill_round_rect(px, py, pw, 24.0, 6.0, fill);
                    let edge = if sel { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) };
                    canvas.stroke_round_rect(px, py, pw, 24.0, 6.0, edge, if sel { 1.25 } else { 0.75 });
                    canvas.draw_text(label, px + 4.0, py, pw - 8.0, 24.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                };

                // Card 1: open models on this PC (y=46..128)
                let local_on = local_model::Tier::ALL.iter().any(|t| st.settings.provider == t.provider());
                card(46.0, 82.0, local_on);
                canvas.draw_text("Run on this PC", x + 12.0, 52.0, 300.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                let (local_sub, local_col) = if st.local_note.is_empty() {
                    (local_model::BLURB, palette::INK2.resolve(dark))
                } else {
                    (st.local_note.as_str(), palette::LANDED.resolve(dark))
                };
                canvas.draw_text(local_sub, x + 12.0, 72.0, rw - 24.0, 18.0, TypeStyle::Caption, local_col, AlignH::Left, AlignV::Center, false);
                let bw = (rw - 24.0 - 8.0) / 2.0;
                for (i, tier) in local_model::Tier::ALL.iter().enumerate() {
                    let bx = x + 12.0 + i as f32 * (bw + 8.0);
                    let on = st.settings.provider == tier.provider();
                    let busy = st.local_busy && st.local_tier == *tier;
                    let label = if busy {
                        format!("Working on {}…", tier.label())
                    } else if on {
                        format!("✓ In use: {}", tier.label())
                    } else if st.local_installed[i] {
                        format!("Use {}", tier.label())
                    } else {
                        format!("Install {} · {}", tier.label(), tier.size())
                    };
                    let hov = st.hovered == Some(SetHit::UseLocalModel(*tier));
                    if on || st.local_busy {
                        paint_secondary_button(canvas, bx, 95.0, bw, 26.0, &label, hov, dark);
                    } else {
                        paint_primary_button(canvas, bx, 95.0, bw, 26.0, &label, hov, dark);
                    }
                    st.hits.push(bx, 95.0, bw, 26.0, SetHit::UseLocalModel(*tier));
                }
                // Card 2: a cloud model
                let (model_y, keys_y, adv_y) = models_layout(st.advanced);
                card(136.0, model_y + 70.0 - 136.0, false);
                canvas.draw_text("Cloud model", x + 12.0, 142.0, 300.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                let presets = [
                    ("openrouter:anthropic/claude-haiku-5.5", "OpenRouter"),
                    ("openai:gpt-5.4", "OpenAI"),
                    ("anthropic:claude-sonnet-4-6", "Anthropic"),
                    ("gemini:gemini-3.5-flash-lite", "Gemini"),
                    ("deepseek:deepseek-chat", "DeepSeek"),
                    ("vercel:anthropic/claude-sonnet-4", "Vercel AI"),
                    ("ollama:freefall-planner", "Ollama"),
                    ("lmstudio:qwen2.5-vl-7b-instruct", "LM Studio"),
                    ("openai-compatible:gpt-4o", "Custom URL"),
                    ("fake:demo", "Demo"),
                ];
                let (cur_v, _) = split_provider_spec(&st.settings.provider);
                let pw = (rw - 24.0 - 4.0 * 6.0) / 5.0;
                // The five common providers; the rest show with Advanced open.
                let shown = if st.advanced { presets.len() } else { 5 };
                for (i, (spec, lbl)) in presets.iter().take(shown).enumerate() {
                    let px = x + 12.0 + (i % 5) as f32 * (pw + 6.0);
                    let py = 168.0 + (i / 5) as f32 * 28.0;
                    let (pv, _) = split_provider_spec(spec);
                    chip(px, py, pw, lbl, cur_v == pv, st.hovered == Some(SetHit::SelectPreset((*spec).into())));
                    st.hits.push(px, py, pw, 24.0, SetHit::SelectPreset((*spec).into()));
                }
                canvas.draw_text("Model", x + 12.0, model_y - 1.0, 82.0, 30.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 94.0, model_y, rw - 186.0, 28.0, dark);
                paint_primary_button(canvas, x + rw - 84.0, model_y + 1.0, 72.0, 26.0, "Apply", st.hovered == Some(SetHit::ApplyModelSpec), dark);
                st.hits.push(x + rw - 84.0, model_y + 1.0, 72.0, 26.0, SetHit::ApplyModelSpec);
                // The decision model: checks each risky step and whether the task is done.
                let dy = model_y + 36.0;
                canvas.draw_text("Checked by", x + 12.0, dy, 82.0, 24.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                // Two ways only: automatic (the default), or the model typed in the field.
                chip(x + 94.0, dy, 76.0, "Auto", !st.settings.decider_manual, st.hovered == Some(SetHit::SetDecider(0)));
                st.hits.push(x + 94.0, dy, 76.0, 24.0, SetHit::SetDecider(0));
                paint_edit_frame(canvas, x + 94.0 + 82.0, dy - 2.0, rw - 186.0 - 82.0, 28.0, dark);
                paint_secondary_button(canvas, x + rw - 84.0, dy - 1.0, 72.0, 26.0, "Apply", st.hovered == Some(SetHit::SetDecider(1)), dark);
                st.hits.push(x + rw - 84.0, dy - 1.0, 72.0, 26.0, SetHit::SetDecider(1));

                // Card 3: API keys
                let k = keys_y;
                card(k, 186.0, false);
                let ks = KeyStore::default_store();
                canvas.draw_text("API keys", x + 12.0, k + 6.0, 120.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Encrypted on this PC", x + rw - 212.0, k + 6.0, 200.0, 20.0, TypeStyle::Caption, palette::INK3.resolve(dark), AlignH::Right, AlignV::Center, false);
                let mut vendors: Vec<(&str, &str)> = KEY_ENVS.iter().map(|(v, _, _)| (*v, *v)).collect();
                vendors.push((CUSTOM_VENDOR_ID, "+ other"));
                let kw = (rw - 24.0 - 4.0 * 6.0) / 5.0;
                for (i, (vid, lbl)) in vendors.iter().enumerate() {
                    let kx = x + 12.0 + (i % 5) as f32 * (kw + 6.0);
                    let ky = k + 32.0 + (i / 5) as f32 * 28.0;
                    let tag = if *vid == CUSTOM_VENDOR_ID {
                        ""
                    } else {
                        match ks.source(vid) {
                            Some("app") => " ✓",
                            Some("env") => " •env",
                            _ => "",
                        }
                    };
                    let short = if *vid == "openai-compatible" { "compatible" } else { lbl };
                    chip(kx, ky, kw, &format!("{short}{tag}"), st.selected_vendor == *vid, st.hovered == Some(SetHit::SelectVendor((*vid).into())));
                    st.hits.push(kx, ky, kw, 24.0, SetHit::SelectVendor((*vid).into()));
                }

                // One line under the chips: the custom name, a message, or the key's state.
                if st.selected_vendor == CUSTOM_VENDOR_ID {
                    canvas.draw_text("Variable name:", x + 12.0, k + 90.0, 114.0, 28.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 128.0, k + 90.0, 208.0, 28.0, dark);
                } else {
                    let (line, col) = if !st.key_note.is_empty() {
                        (st.key_note.clone(), palette::INK2.resolve(dark))
                    } else if !st.brain_note.is_empty() {
                        (st.brain_note.clone(), palette::INK2.resolve(dark))
                    } else {
                        match ks.source(&st.selected_vendor) {
                            Some("app") => (format!("{}: key saved", st.selected_vendor), palette::LANDED.resolve(dark)),
                            Some("env") => (format!("{}: key taken from the Windows environment", st.selected_vendor), palette::LANDED.resolve(dark)),
                            _ => (format!("{}: no key yet. Paste it below and press Save key.", st.selected_vendor), palette::INK2.resolve(dark)),
                        }
                    };
                    canvas.draw_text(&line, x + 12.0, k + 92.0, rw - 24.0, 24.0, TypeStyle::Caption, col, AlignH::Left, AlignV::Center, false);
                }

                paint_edit_frame(canvas, x + 12.0, k + 126.0, rw - 246.0, 30.0, dark);
                let eye_lbl = if st.show_key { "Hide" } else { "Show" };
                paint_secondary_button(canvas, x + rw - 226.0, k + 127.0, 56.0, 28.0, eye_lbl, st.hovered == Some(SetHit::ToggleShowKey), dark);
                st.hits.push(x + rw - 226.0, k + 127.0, 56.0, 28.0, SetHit::ToggleShowKey);
                paint_primary_button(canvas, x + rw - 164.0, k + 127.0, 74.0, 28.0, "Save key", st.hovered == Some(SetHit::SaveKey), dark);
                st.hits.push(x + rw - 164.0, k + 127.0, 74.0, 28.0, SetHit::SaveKey);
                paint_secondary_button(canvas, x + rw - 84.0, k + 127.0, 72.0, 28.0, "Remove", st.hovered == Some(SetHit::RemoveKey), dark);
                st.hits.push(x + rw - 84.0, k + 127.0, 72.0, 28.0, SetHit::RemoveKey);

                // Advanced: closed until asked for.
                let a = adv_y;
                let adv_lbl = if st.advanced { "Advanced  ▾" } else { "Advanced  ▸" };
                let adv_col = if st.hovered == Some(SetHit::ToggleAdvanced) { palette::INK.resolve(dark) } else { palette::INK2.resolve(dark) };
                canvas.draw_text(adv_lbl, x, a, 120.0, 22.0, TypeStyle::Label, adv_col, AlignH::Left, AlignV::Center, false);
                st.hits.push(x, a, 120.0, 22.0, SetHit::ToggleAdvanced);
                if st.advanced {
                    card(a + 28.0, 72.0, false);
                    canvas.draw_text("Base URL", x + 12.0, a + 35.0, 82.0, 30.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 94.0, a + 36.0, rw - 250.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 148.0, a + 37.0, 72.0, 26.0, "Save URL", st.hovered == Some(SetHit::SaveBaseUrl), dark);
                    st.hits.push(x + rw - 148.0, a + 37.0, 72.0, 26.0, SetHit::SaveBaseUrl);
                    paint_secondary_button(canvas, x + rw - 70.0, a + 37.0, 58.0, 26.0, "Reset", st.hovered == Some(SetHit::ResetBaseUrl), dark);
                    st.hits.push(x + rw - 70.0, a + 37.0, 58.0, 26.0, SetHit::ResetBaseUrl);
                    canvas.draw_text("Brain URL", x + 12.0, a + 67.0, 82.0, 30.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 94.0, a + 68.0, rw - 186.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 84.0, a + 69.0, 72.0, 26.0, "Connect", st.hovered == Some(SetHit::ApplyBrainUrl), dark);
                    st.hits.push(x + rw - 84.0, a + 69.0, 72.0, 26.0, SetHit::ApplyBrainUrl);

                    paint_secondary_button(canvas, x, a + 110.0, 196.0, 28.0, "Detect Codex / Claude CLIs", st.hovered == Some(SetHit::RefreshClis), dark);
                    st.hits.push(x, a + 110.0, 196.0, 28.0, SetHit::RefreshClis);
                    paint_secondary_button(canvas, x + 206.0, a + 110.0, 168.0, 28.0, "Use ChatGPT Plan (Codex)", st.hovered == Some(SetHit::UseChatGptPlan), dark);
                    st.hits.push(x + 206.0, a + 110.0, 168.0, 28.0, SetHit::UseChatGptPlan);
                    for (i, line) in st.cli_summary.iter().take(3).enumerate() {
                        canvas.draw_text(line, x, a + 142.0 + i as f32 * 17.0, rw, 17.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                    }
                }
            }
            SettingsTab::Privacy => {
                header(canvas, x, &mut y, "What leaves your PC", dark);
                row_button(
                    canvas,
                    x,
                    y,
                    rw,
                    "Capture Scope",
                    if st.settings.capture_mode == CaptureScopeMode::App { "Private mode: one app" } else { "Whole screen" },
                    st.hovered == Some(SetHit::SetCaptureScreen) || st.hovered == Some(SetHit::SetCapturePrivate),
                    dark,
                    &mut st.hits,
                    if st.settings.capture_mode == CaptureScopeMode::App { SetHit::SetCaptureScreen } else { SetHit::SetCapturePrivate },
                );
                y += 48.0;
                let app_lbl = if st.settings.private_app.is_empty() { "Pick an app…".into() } else { st.settings.private_app.clone() };
                row_button(canvas, x, y, rw, "App to work in", &app_lbl, st.hovered == Some(SetHit::CyclePrivateApp), dark, &mut st.hits, SetHit::CyclePrivateApp);
                y += 56.0;
                canvas.draw_text(
                    "In Private mode, only that app's windows are captured and masked on black. Password fields (IsPassword) are never read or acted on.",
                    x,
                    y,
                    rw,
                    56.0,
                    TypeStyle::Callout,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Top,
                    true,
                );
            }
            SettingsTab::Drawings => {
                header(canvas, x, &mut y, "Companion and drawings", dark);
                row_switch(canvas, x, y, rw, "Show the companion", "Floating indicator that follows actions", st.settings.show_buddy, dark, &mut st.hits, SetHit::ToggleShowBuddy);
                y += 58.0;
                row_switch(canvas, x, y, rw, "Follow my cursor", "Rests beside your pointer when idle", st.settings.follow_cursor, dark, &mut st.hits, SetHit::ToggleFollowCursor);
                y += 58.0;
                row_switch(canvas, x, y, rw, "Let Freefall draw on screen", "Boxes, arrows, steps, notes and answer cards", st.settings.drawing_on, dark, &mut st.hits, SetHit::ToggleDrawingOn);
                y += 58.0;
                row_switch(canvas, x, y, rw, "Let the model see its drawings", "Includes the overlay in frames so it can verify marks", st.settings.let_model_see_freefall, dark, &mut st.hits, SetHit::ToggleSeeFreefall);
                y += 62.0;

                canvas.draw_text("Companion speed", x, y, 160.0, 20.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                y += 26.0;
                for (i, sp) in ["slow", "normal", "fast"].iter().enumerate() {
                    let sx = x + i as f32 * 96.0;
                    let sel = st.settings.cursor_speed == *sp;
                    canvas.fill_round_rect(sx, y, 88.0, 28.0, 6.0, if sel { palette::CANOPY.resolve(dark) } else { palette::SURFACE_SUNKEN.resolve(dark) });
                    canvas.draw_text(BuddySpeed::from_str(sp).as_str(), sx, y, 88.0, 28.0, TypeStyle::Label, if sel { Rgba::WHITE } else { palette::INK.resolve(dark) }, AlignH::Center, AlignV::Center, false);
                    st.hits.push(sx, y, 88.0, 28.0, SetHit::SetBuddySpeed((*sp).into()));
                }
            }
            SettingsTab::VoiceShortcuts => {
                header(canvas, x, &mut y, "Voice and shortcuts", dark);
                let ks = KeyStore::default_store();

                // Card 1: Whisper & Speech-to-Text (y = 46..218)
                canvas.fill_round_rect(x, 46.0, rw, 172.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, 46.0, rw, 172.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Speech to text", x + 12.0, 52.0, 290.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                let stt_vendor = split_provider_spec(&st.settings.stt).0;
                let key_vendor = match stt_vendor {
                    "openai" => "openai",
                    "deepgram" => "deepgram",
                    _ => "groq",
                };
                let has_key = ks.has(key_vendor);
                let key_btn = match (key_vendor, has_key) {
                    ("groq", true) => "Groq Key Ready ✓",
                    ("groq", false) => "Add Groq Key…",
                    ("openai", true) => "OpenAI Key Ready ✓",
                    ("openai", false) => "Add OpenAI Key…",
                    ("deepgram", true) => "Deepgram Key ✓",
                    _ => "Add STT Key…",
                };
                paint_secondary_button(canvas, x + rw - 178.0, 51.0, 166.0, 22.0, key_btn, st.hovered == Some(SetHit::OpenSttKey(key_vendor.into())), dark);
                st.hits.push(x + rw - 178.0, 51.0, 166.0, 22.0, SetHit::OpenSttKey(key_vendor.into()));

                let stt_presets = [
                    ("groq:whisper-large-v3-turbo", "Groq Whisper Turbo"),
                    ("groq:whisper-large-v3", "Groq Whisper v3"),
                    ("openai:gpt-4o-mini-transcribe", "OpenAI Transcribe"),
                    ("whisper-local:whisper-1", "Local Whisper (:8178)"),
                    ("parakeet:v3", "On-device Parakeet"),
                    ("google-free", "Free Google STT"),
                ];
                let pw = (rw - 24.0 - 12.0) / 3.0;
                for (i, (spec, label)) in stt_presets.iter().enumerate() {
                    let px = x + 12.0 + (i % 3) as f32 * (pw + 6.0);
                    let py = 78.0 + (i / 3) as f32 * 28.0;
                    let active = st.settings.stt == *spec;
                    let hov = st.hovered == Some(SetHit::SelectSttPreset((*spec).into()));
                    let fill = if active {
                        palette::CANOPY_SOFT.resolve(dark)
                    } else if hov {
                        palette::SURFACE.resolve(dark)
                    } else {
                        palette::SURFACE.resolve(dark).with_alpha(0.75)
                    };
                    canvas.fill_round_rect(px, py, pw, 24.0, 6.0, fill);
                    canvas.stroke_round_rect(
                        px,
                        py,
                        pw,
                        24.0,
                        6.0,
                        if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) },
                        if active { 1.25 } else { 0.75 },
                    );
                    canvas.draw_text(label, px + 6.0, py, pw - 12.0, 24.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                    st.hits.push(px, py, pw, 24.0, SetHit::SelectSttPreset((*spec).into()));
                }

                canvas.draw_text("Model", x + 12.0, 138.0, 62.0, 26.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 76.0, 138.0, rw - 166.0, 26.0, dark);
                paint_primary_button(canvas, x + rw - 82.0, 138.0, 70.0, 26.0, "Apply", st.hovered == Some(SetHit::ApplySttSpec), dark);
                st.hits.push(x + rw - 82.0, 138.0, 70.0, 26.0, SetHit::ApplySttSpec);

                canvas.draw_text("Lang:", x + 12.0, 173.0, 40.0, 24.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let langs = [("", "Auto", 52.0_f32), ("en", "English", 62.0_f32), ("zh", "中文", 62.0_f32)];
                let mut lx = x + 54.0;
                for (code, lbl, lw) in langs {
                    let active = st.settings.stt_language == code;
                    let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark).with_alpha(0.75) };
                    canvas.fill_round_rect(lx, 173.0, lw, 24.0, 6.0, fill);
                    canvas.stroke_round_rect(lx, 173.0, lw, 24.0, 6.0, if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if active { 1.25 } else { 0.75 });
                    canvas.draw_text(lbl, lx + 4.0, 173.0, lw - 8.0, 24.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                    st.hits.push(lx, 173.0, lw, 24.0, SetHit::SelectSttLang(code.into()));
                    lx += lw + 6.0;
                }
                if st.settings.stt == "parakeet:v3" {
                    let act_lbl = if st.speech_status.installed { "Remove ONNX" } else { "Install ONNX" };
                    paint_secondary_button(canvas, x + rw - 130.0, 173.0, 118.0, 24.0, act_lbl, st.hovered == Some(SetHit::InstallSpeechModel), dark);
                    st.hits.push(x + rw - 130.0, 173.0, 118.0, 24.0, SetHit::InstallSpeechModel);
                } else {
                    let stt_hint = match stt_vendor {
                        "groq" if has_key => "Groq Whisper Turbo ready",
                        "groq" => "Click 'Add Groq Key…' or switch to Free Google STT",
                        "google-free" | "viraj" => "Zero-key SpeechRecognition fallback active",
                        "whisper-local" => "Local server at 127.0.0.1:8178",
                        _ => "Ready when matching API key is saved",
                    };
                    let stt_col = if has_key || matches!(stt_vendor, "google-free" | "viraj" | "whisper-local") {
                        palette::LANDED.resolve(dark)
                    } else {
                        palette::INK2.resolve(dark)
                    };
                    canvas.draw_text(stt_hint, lx + 6.0, 173.0, (x + rw - 12.0) - (lx + 6.0), 24.0, TypeStyle::Caption, stt_col, AlignH::Right, AlignV::Center, false);
                }

                // Card 2: Spoken Replies & Viraj Neural TTS (y = 226..442)
                canvas.fill_round_rect(x, 226.0, rw, 216.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, 226.0, rw, 216.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Spoken replies", x + 12.0, 231.0, 260.0, 18.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Off by default. Answers are always written on screen too.", x + 12.0, 248.0, 300.0, 15.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);

                let tts_setup_lbl = if st.tts_status.edge_tts { "Edge-TTS Ready ✓" } else { "Setup Edge-TTS" };
                paint_secondary_button(canvas, x + rw - 188.0, 234.0, 130.0, 24.0, tts_setup_lbl, st.hovered == Some(SetHit::SetupTts), dark);
                st.hits.push(x + rw - 188.0, 234.0, 130.0, 24.0, SetHit::SetupTts);
                let sw = paint_canopy_switch(canvas, x + rw - 44.0, 236.0, st.settings.voice_on, dark);
                st.hits.push(sw[0], sw[1], sw[2], sw[3], SetHit::ToggleVoiceOn);

                let engines = [
                    ("edge", "Edge neural voices"),
                    ("viraj-server", "Local TTS server"),
                    ("system", "Windows built-in"),
                ];
                for (i, (eid, lbl)) in engines.iter().enumerate() {
                    let ex = x + 12.0 + i as f32 * (pw + 6.0);
                    let active = st.settings.tts_engine == *eid;
                    let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark).with_alpha(0.75) };
                    canvas.fill_round_rect(ex, 268.0, pw, 24.0, 6.0, fill);
                    canvas.stroke_round_rect(ex, 268.0, pw, 24.0, 6.0, if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if active { 1.25 } else { 0.75 });
                    canvas.draw_text(lbl, ex + 4.0, 268.0, pw - 8.0, 24.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                    st.hits.push(ex, 268.0, pw, 24.0, SetHit::SelectTtsEngine((*eid).into()));
                }

                let voices = [
                    ("en-US-ChristopherNeural", "EN Christopher (US)"),
                    ("en-US-AriaNeural", "EN Aria (US)"),
                    ("en-GB-SoniaNeural", "EN Sonia (UK)"),
                    ("zh-TW-HsiaoChenNeural", "中文 曉臻 (台灣)"),
                    ("zh-TW-YunJheNeural", "中文 雲哲 (台灣)"),
                    ("zh-CN-XiaoxiaoNeural", "中文 曉曉"),
                ];
                for (i, (vid, lbl)) in voices.iter().enumerate() {
                    let vx = x + 12.0 + (i % 3) as f32 * (pw + 6.0);
                    let vy = 298.0 + (i / 3) as f32 * 28.0;
                    let active = st.settings.tts_voice == *vid;
                    let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark).with_alpha(0.75) };
                    canvas.fill_round_rect(vx, vy, pw, 24.0, 6.0, fill);
                    canvas.stroke_round_rect(vx, vy, pw, 24.0, 6.0, if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if active { 1.25 } else { 0.75 });
                    canvas.draw_text(lbl, vx + 4.0, vy, pw - 8.0, 24.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                    st.hits.push(vx, vy, pw, 24.0, SetHit::SelectTtsVoice((*vid).into()));
                }

                canvas.draw_text("Voice", x + 12.0, 358.0, 44.0, 26.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 58.0, 358.0, rw - 216.0, 26.0, dark);
                paint_secondary_button(canvas, x + rw - 150.0, 358.0, 62.0, 26.0, "Save", st.hovered == Some(SetHit::ApplyVoiceSpec), dark);
                st.hits.push(x + rw - 150.0, 358.0, 62.0, 26.0, SetHit::ApplyVoiceSpec);
                paint_primary_button(canvas, x + rw - 82.0, 358.0, 70.0, 26.0, "▶ Test", st.hovered == Some(SetHit::TestTtsVoice), dark);
                st.hits.push(x + rw - 82.0, 358.0, 70.0, 26.0, SetHit::TestTtsVoice);

                canvas.draw_text("Speed:", x + 12.0, 390.0, 44.0, 22.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let rates = [("-20%", "Slow"), ("+0%", "Normal"), ("+20%", "Fast"), ("+35%", "Rapid")];
                for (i, (rval, lbl)) in rates.iter().enumerate() {
                    let rx = x + 58.0 + i as f32 * 64.0;
                    let active = st.settings.tts_rate == *rval;
                    let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark).with_alpha(0.75) };
                    canvas.fill_round_rect(rx, 390.0, 58.0, 22.0, 6.0, fill);
                    canvas.stroke_round_rect(rx, 390.0, 58.0, 22.0, 6.0, if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if active { 1.25 } else { 0.75 });
                    canvas.draw_text(lbl, rx + 2.0, 390.0, 54.0, 22.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Center, AlignV::Center, false);
                    st.hits.push(rx, 390.0, 58.0, 22.0, SetHit::SetTtsRate((*rval).into()));
                }

                let note_txt = if !st.speech_note.is_empty() {
                    st.speech_note.as_str()
                } else {
                    st.tts_status.detail.as_str()
                };
                if st.settings.tts_engine == "viraj-server" {
                    canvas.draw_text(note_txt, x + 318.0, 390.0, rw - 330.0, 22.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Right, AlignV::Center, false);
                    canvas.draw_text("Server", x + 12.0, 415.0, 46.0, 22.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 60.0, 415.0, rw - 140.0, 22.0, dark);
                    paint_secondary_button(canvas, x + rw - 72.0, 415.0, 60.0, 22.0, "Apply", st.hovered == Some(SetHit::ApplyTtsServerUrl), dark);
                    st.hits.push(x + rw - 72.0, 415.0, 60.0, 22.0, SetHit::ApplyTtsServerUrl);
                } else {
                    canvas.draw_text(note_txt, x + 12.0, 418.0, rw - 24.0, 18.0, TypeStyle::Caption, palette::LANDED.resolve(dark), AlignH::Left, AlignV::Center, false);
                }

                // Shortcuts (y = 450..566)
                let r1 = ShortcutRecorder::paint_row(canvas, x, 450.0, rw, "Open Freefall", &st.settings.open_hotkey, st.recorder.recording_open, dark);
                st.hits.push(r1[0], r1[1], r1[2], r1[3], SetHit::RecordOpenHotkey);
                let r2 = ShortcutRecorder::paint_row(canvas, x, 494.0, rw, "Hold to talk", &st.settings.talk_hotkey, st.recorder.recording_talk, dark);
                st.hits.push(r2[0], r2[1], r2[2], r2[3], SetHit::RecordTalkHotkey);
                paint_secondary_button(canvas, x, 540.0, 130.0, 26.0, "Restore Defaults", st.hovered == Some(SetHit::ResetHotkeys), dark);
                st.hits.push(x, 540.0, 130.0, 26.0, SetHit::ResetHotkeys);
                if st.recorder.recording_open || st.recorder.recording_talk {
                    canvas.draw_text("Press new shortcut now, or Esc to cancel.", x + 142.0, 540.0, rw - 142.0, 26.0, TypeStyle::Caption, palette::CANOPY.resolve(dark), AlignH::Left, AlignV::Center, false);
                    if let Some(ref why) = st.recorder.error {
                        canvas.draw_text(why, x, 572.0, rw, 34.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, true);
                    }
                }
            }
            SettingsTab::NotesUpdates => {
                header(canvas, x, &mut y, "Notes and updates", dark);

                // Card 1: Per-app notes (y=46..336)
                canvas.fill_round_rect(x, y, rw, 290.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, y, rw, 290.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Notes for one app", x + 12.0, y + 10.0, rw - 24.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                // Captions & input fields cleanly placed above saved notes
                canvas.draw_text("App exe", x + 12.0, 78.0, 146.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Instruction for Freefall", x + 170.0, 78.0, rw - 272.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 12.0, 99.0, 154.0, 28.0, dark);
                paint_edit_frame(canvas, x + 170.0, 99.0, rw - 272.0, 28.0, dark);
                paint_primary_button(canvas, x + rw - 94.0, 100.0, 82.0, 26.0, "Add Note", st.hovered == Some(SetHit::AddAppNote), dark);
                st.hits.push(x + rw - 94.0, 100.0, 82.0, 26.0, SetHit::AddAppNote);

                if !st.notes_msg.is_empty() {
                    canvas.draw_text(&st.notes_msg, x + 12.0, 134.0, rw - 24.0, 18.0, TypeStyle::Caption, palette::LANDED.resolve(dark), AlignH::Left, AlignV::Center, false);
                }

                if st.notes_store.notes.is_empty() {
                    canvas.draw_text("No per-app notes yet. Example: notepad -> Always save inside Documents.", x + 12.0, 158.0, rw - 24.0, 36.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                } else {
                    let mut ny = 158.0;
                    for (app, lines) in st.notes_store.notes.iter().take(6) {
                        canvas.draw_text(&format!("{app}: {}", lines.join("; ")), x + 12.0, ny, rw - 92.0, 22.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                        paint_secondary_button(canvas, x + rw - 74.0, ny, 62.0, 22.0, "Delete", st.hovered == Some(SetHit::RemoveAppNote(app.clone())), dark);
                        st.hits.push(x + rw - 74.0, ny, 62.0, 22.0, SetHit::RemoveAppNote(app.clone()));
                        ny += 26.0;
                    }
                }

                // Card 2: Updates (y=352..454)
                let uy = y + 306.0;
                canvas.fill_round_rect(x, uy, rw, 102.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text(&format!("Freefall for Windows v{}", st.update_status.current), x + 12.0, uy + 12.0, rw - 140.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text(&st.update_status.note, x + 12.0, uy + 38.0, rw - 140.0, 36.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                paint_secondary_button(canvas, x + rw - 122.0, uy + 12.0, 110.0, 26.0, "About updates", st.hovered == Some(SetHit::CheckUpdates), dark);
                st.hits.push(x + rw - 122.0, uy + 12.0, 110.0, 26.0, SetHit::CheckUpdates);
                paint_secondary_button(canvas, x + rw - 122.0, uy + 46.0, 110.0, 26.0, "Releases…", st.hovered == Some(SetHit::OpenReleases), dark);
                st.hits.push(x + rw - 122.0, uy + 46.0, 110.0, 26.0, SetHit::OpenReleases);
            }
        }
    });
}

fn header(canvas: &Canvas, x: f32, y: &mut f32, text: &str, dark: bool) {
    canvas.draw_text(text, x, *y, 460.0, 24.0, TypeStyle::Title, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
    *y += 30.0;
}

fn row_switch(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    sub: &str,
    on: bool,
    dark: bool,
    hits: &mut HitList<SetHit>,
    act: SetHit,
) {
    canvas.fill_round_rect(x, y, w, 50.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(title, x + 12.0, y + 8.0, w - 70.0, 18.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
    canvas.draw_text(sub, x + 12.0, y + 26.0, w - 70.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
    let sw = paint_canopy_switch(canvas, x + w - 44.0, y + 15.0, on, dark);
    hits.push(sw[0], sw[1], sw[2], sw[3], act);
}

fn row_button(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    value: &str,
    hovered: bool,
    dark: bool,
    hits: &mut HitList<SetHit>,
    act: SetHit,
) {
    let fill = if hovered {
        palette::CANOPY_SOFT.resolve(dark)
    } else {
        palette::SURFACE_SUNKEN.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, 38.0, radius::CARD, fill);
    canvas.draw_text(title, x + 12.0, y, w / 2.0, 38.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
    canvas.draw_text(value, x + w / 2.0, y, w / 2.0 - 12.0, 38.0, TypeStyle::Callout, palette::CANOPY.resolve(dark), AlignH::Right, AlignV::Center, false);
    hits.push(x, y, w, 38.0, act);
}

fn target_vendor_for_key_ops(st: &SettingsUi) -> Result<String, String> {
    if st.selected_vendor != CUSTOM_VENDOR_ID {
        return Ok(st.selected_vendor.clone());
    }
    let raw_env = read_edit_string(st.custom_env_edit).to_ascii_uppercase();
    if !is_valid_env_name(&raw_env) {
        return Err("Enter a valid uppercase env var name (e.g. GROQ_API_KEY).".into());
    }
    Ok(format!("{CUSTOM_ENV_PREFIX}{raw_env}"))
}

extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            SET.with(|c| {
                if let Some(ref st) = *c.borrow() {
                    sync_child_controls(st);
                }
            });
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SET.with(|c| {
                let b = c.borrow();
                let Some(ref st) = *b else {
                    return LRESULT(0);
                };
                let dark = resolve_dark(st.settings.theme_mode());
                let ink = palette::INK.resolve(dark);
                let bg = palette::SURFACE_SUNKEN.resolve(dark);
                unsafe {
                    let _ = SetTextColor(hdc, rgba_to_colorref(ink));
                    let _ = SetBkColor(hdc, rgba_to_colorref(bg));
                }
                let brush = if dark { st.brush_dark } else { st.brush_light };
                LRESULT(brush.0 as isize)
            })
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let ch = SET.with(|c| {
                if let Some(ref mut s) = *c.borrow_mut() {
                    let h = s.hits.hit(x, y);
                    if h != s.hovered {
                        s.hovered = h;
                        return true;
                    }
                }
                false
            });
            if ch {
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            }
            LRESULT(0)
        }
        // Alt+key arrives as WM_SYSKEYDOWN, so both are read while recording.
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u32;
            let (handled, notify_cb) = SET.with(|c| {
                let mut b = c.borrow_mut();
                let Some(ref mut s) = *b else {
                    return (false, None);
                };
                if !s.recorder.recording_open && !s.recorder.recording_talk {
                    return (false, None);
                }
                if vk == 0x1B {
                    s.recorder.recording_open = false;
                    s.recorder.recording_talk = false;
                    s.recorder.error = None;
                    return (true, None);
                }
                // Ctrl, Shift, Alt or Win on its own: still waiting for the key.
                if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
                    return (true, None);
                }
                let ctrl = unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) & (1 << 15) as i16) != 0 };
                let shift = unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) & (1 << 15) as i16) != 0 };
                let alt = unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x12) & (1 << 15) as i16) != 0 };
                if let Some(spec) = ShortcutRecorder::key_from_vk(ctrl, shift, alt, vk) {
                    if s.recorder.recording_open {
                        s.settings.open_hotkey = spec;
                    } else {
                        s.settings.talk_hotkey = spec;
                    }
                    s.recorder.recording_open = false;
                    s.recorder.recording_talk = false;
                    s.recorder.error = None;
                    let snap = s.settings.clone();
                    let cb = s.cb.take();
                    return (true, cb.map(|c| (c, snap)));
                }
                // Say why nothing happened instead of staying silent.
                let plain_key = matches!(vk, 0x20 | 0x0D | 0x30..=0x39 | 0x41..=0x5A);
                s.recorder.error = Some(
                    if plain_key && !ctrl && !shift && !alt {
                        "Hold Ctrl, Alt or Shift with it (for example Ctrl+Shift+C): a single key would fire while you type."
                    } else {
                        "That key cannot be used. Use a letter, a digit, Space, Return or F1 to F12."
                    }
                    .to_string(),
                );
                (true, None)
            });
            if let Some((mut cbs, snap)) = notify_cb {
                (cbs.on_changed)(snap);
                SET.with(|c| {
                    if let Some(ref mut s) = *c.borrow_mut() {
                        s.cb = Some(cbs);
                    }
                });
            }
            if handled {
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            } else if msg == WM_SYSKEYDOWN {
                // Not recording: Alt+F4 and the like stay Windows' own.
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // Keys go to the window with the focus: take it back from a text
            // field, or a shortcut being recorded never arrives here.
            unsafe { let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd)); }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = SET.with(|c| c.borrow().as_ref().and_then(|s| s.hits.hit(x, y)));
            if let Some(h) = hit {
                let (resync, theme_dark, consent_needed, taken_cb, snap) = SET.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(ref mut s) = *b else {
                        return (false, None, false, None, None);
                    };
                    let mut notify = true;
                    let mut resync = false;
                    let mut consent_needed = false;
                    match h.clone() {
                        SetHit::Tab(t) => {
                            s.tab = t;
                            if t == SettingsTab::BrainKeys {
                                s.local_installed = local_model::installed_tiers();
                            }
                            if t == SettingsTab::VoiceShortcuts {
                                refresh_voice_statuses_async(s.hwnd);
                            }
                            resync = true;
                            notify = false;
                        }
                        SetHit::CycleLanguage => {
                            s.settings.ui_language = super::i18n::next_choice(&s.settings.ui_language).to_string();
                            super::i18n::set(&s.settings.ui_language);
                        }
                        SetHit::CycleTheme => {
                            s.settings.theme = match s.settings.theme.as_str() {
                                "system" => "light".into(),
                                "light" => "dark".into(),
                                _ => "system".into(),
                            };
                            let tm = s.settings.theme_mode();
                            set_active_theme_mode(tm);
                        }
                        SetHit::ToggleAutoStart => s.settings.auto_start_brain = !s.settings.auto_start_brain,
                        SetHit::ToggleMemory => s.settings.memory_enabled = !s.settings.memory_enabled,
                        SetHit::ToggleUpdateDaily => s.settings.update_daily = !s.settings.update_daily,
                        SetHit::ToggleConfirmRisky => {
                            if s.settings.confirm_risky {
                                // Off only after the warning is accepted.
                                WANT_CONFIRM_OFF.with(|w| w.set(true));
                                consent_needed = true;
                                notify = false;
                            } else {
                                s.settings.confirm_risky = true;
                            }
                        }
                        SetHit::CycleCountdown => {
                            s.settings.countdown_s = match s.settings.countdown_s {
                                15 => 30,
                                30 => 60,
                                _ => 15,
                            };
                        }
                        SetHit::ToggleDriveConsent => {
                            if !s.settings.drive_consent {
                                consent_needed = true;
                                notify = false;
                            } else {
                                s.settings.drive_consent = false;
                            }
                        }
                        SetHit::ToggleAdvanced => {
                            s.advanced = !s.advanced;
                            resync = true;
                            notify = false;
                        }
                        SetHit::UseLocalModel(tier) => {
                            s.local_installed = local_model::installed_tiers();
                            if s.local_busy {
                                notify = false;
                            } else if s.local_installed[tier as usize] {
                                s.settings.provider = tier.provider();
                                if !s.settings.decider_manual {
                                    s.settings.decider = tier.decider();
                                }
                                s.selected_vendor = vendor_for_provider(&s.settings.provider);
                                populate_brain_fields(s);
                                resync = true;
                                s.local_note = format!("Now running on this PC: {}.", tier.label());
                            } else {
                                s.local_busy = true;
                                s.local_tier = tier;
                                s.local_note = "Starting…".into();
                                notify = false;
                                let raw = s.hwnd.0 as isize;
                                std::thread::spawn(move || match local_model::install(tier, &|m| post_local(raw, m, None)) {
                                    Ok(()) => post_local(raw, "Installed. Now running on this PC.".into(), Some(true)),
                                    Err(e) => post_local(raw, e, Some(false)),
                                });
                            }
                        }
                        SetHit::SetDecider(which) => {
                            let has_openai = KeyStore::default_store().has("openai");
                            let typed = read_edit_string(s.decider_edit).trim().to_string();
                            // What the brain takes as it is; any other vendor:model goes
                            // through its general route (structured:).
                            let own = ["openai:gpt-6-luna", "local"].contains(&typed.as_str())
                                || ["structured:", "jev", "nemotron"].iter().any(|p| typed.starts_with(p));
                            let pick = match which {
                                0 => Ok(local_model::decider_for(&s.settings.provider, has_openai)),
                                _ if own => Ok(typed.clone()),
                                _ if typed.is_empty() || !typed.contains(':') => Err("Type a model in the field first, like openai:gpt-6.3-astra, then press Apply."),
                                _ => Ok(format!("structured:{typed}")),
                            };
                            match pick {
                                Ok(spec) => {
                                    s.settings.decider_manual = which != 0;
                                    s.brain_note = format!("Checked by: {spec}");
                                    s.settings.decider = spec;
                                    populate_brain_fields(s);
                                    resync = true;
                                }
                                Err(e) => {
                                    s.brain_note = e.into();
                                    notify = false;
                                }
                            }
                            s.key_note.clear();
                        }
                        SetHit::SelectPreset(spec) => {
                            s.settings.provider = spec.clone();
                            if !s.settings.decider_manual {
                                s.settings.decider = local_model::decider_for(&spec, KeyStore::default_store().has("openai"));
                            }
                            s.local_note.clear();
                            s.selected_vendor = vendor_for_provider(&spec);
                            populate_brain_fields(s);
                            resync = true;
                            s.brain_note = format!("Selected {spec}");
                        }
                        SetHit::ApplyModelSpec => {
                            let spec = read_edit_string(s.model_edit);
                            if spec.is_empty() || !spec.contains(':') {
                                s.brain_note = "Use format vendor:model (e.g. openai-compatible:gpt-4o).".into();
                                notify = false;
                            } else {
                                s.settings.provider = spec.clone();
                                if !s.settings.decider_manual {
                                    s.settings.decider = local_model::decider_for(&spec, KeyStore::default_store().has("openai"));
                                }
                                let v = vendor_for_provider(&spec);
                                if s.selected_vendor != CUSTOM_VENDOR_ID {
                                    s.selected_vendor = v;
                                }
                                populate_brain_fields(s);
                                resync = true;
                                s.brain_note = format!("Applied model spec: {spec}");
                            }
                        }
                        SetHit::SaveBaseUrl => {
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            let raw = read_edit_string(s.url_edit);
                            match validate_base_url(&raw) {
                                Ok(clean) => {
                                    if clean.is_empty() {
                                        s.settings.base_urls.remove(&uv);
                                        s.brain_note = format!("Cleared custom Base URL for {uv} (using default).");
                                    } else {
                                        s.settings.base_urls.insert(uv.clone(), clean.clone());
                                        s.brain_note = format!("Saved {uv} Base URL: {clean}");
                                    }
                                    populate_brain_fields(s);
                                }
                                Err(e) => {
                                    s.brain_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::ResetBaseUrl => {
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            s.settings.base_urls.remove(&uv);
                            populate_brain_fields(s);
                            s.brain_note = format!("Reset {uv} Base URL to default.");
                        }
                        SetHit::ApplyBrainUrl => {
                            let burl = read_edit_string(s.brain_edit);
                            if burl.starts_with("ws://") || burl.starts_with("wss://") {
                                s.settings.brain_url = burl.clone();
                                s.brain_note = format!("Brain URL set to {burl}");
                            } else {
                                s.brain_note = "Brain URL must start with ws:// or wss://".into();
                                notify = false;
                            }
                        }
                        SetHit::SelectVendor(v) => {
                            s.selected_vendor = v;
                            populate_brain_fields(s);
                            resync = true;
                            notify = false;
                        }
                        SetHit::ToggleShowKey => {
                            s.show_key = !s.show_key;
                            let mask = if s.show_key { 0usize } else { 0x25CFusize };
                            unsafe {
                                let _ = SendMessageW(s.key_edit, EM_SETPASSWORDCHAR, Some(WPARAM(mask)), Some(LPARAM(0)));
                                let _ = InvalidateRect(Some(s.key_edit), None, true);
                            }
                            notify = false;
                        }
                        SetHit::SaveKey => {
                            match target_vendor_for_key_ops(s) {
                                Ok(target) => {
                                    let raw = read_edit_string(s.key_edit);
                                    let ks = KeyStore::default_store();
                                    match ks.set(&target, &raw) {
                                        Ok(()) => {
                                            s.key_note = format!("Saved {target} key (DPAPI encrypted; restarting brain).");
                                            // One key of any vendor is enough to start: an
                                            // untouched default model follows the key.
                                            s.settings.pick_first_working(&|vendor| ks.has(vendor));
                                            set_edit_string(s.key_edit, "");
                                        }
                                        Err(e) => {
                                            s.key_note = e;
                                            notify = false;
                                        }
                                    }
                                }
                                Err(e) => {
                                    s.key_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::RemoveKey => {
                            match target_vendor_for_key_ops(s) {
                                Ok(target) => {
                                    let ks = KeyStore::default_store();
                                    let _ = ks.remove(&target);
                                    s.key_note = format!("Removed {target} key from DPAPI vault.");
                                }
                                Err(e) => {
                                    s.key_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::SetCaptureScreen => s.settings.capture_mode = CaptureScopeMode::Screen,
                        SetHit::SetCapturePrivate => s.settings.capture_mode = CaptureScopeMode::App,
                        SetHit::CyclePrivateApp => {
                            let apps = list_shareable_apps();
                            if !apps.is_empty() {
                                let i = apps
                                    .iter()
                                    .position(|a| a.exe_name.eq_ignore_ascii_case(&s.settings.private_app))
                                    .map(|p| (p + 1) % apps.len())
                                    .unwrap_or(0);
                                s.settings.private_app = apps[i].exe_name.clone();
                            }
                        }
                        SetHit::ToggleShowBuddy => s.settings.show_buddy = !s.settings.show_buddy,
                        SetHit::ToggleFollowCursor => s.settings.follow_cursor = !s.settings.follow_cursor,
                        SetHit::ToggleDrawingOn => s.settings.drawing_on = !s.settings.drawing_on,
                        SetHit::ToggleSeeFreefall => s.settings.let_model_see_freefall = !s.settings.let_model_see_freefall,
                        SetHit::SetBuddySpeed(sp) => s.settings.cursor_speed = sp,
                        SetHit::ToggleVoiceOn => s.settings.voice_on = !s.settings.voice_on,
                        SetHit::SelectSttPreset(spec) => {
                            s.settings.stt = spec.clone();
                            populate_voice_fields(s);
                            s.speech_note = format!("STT set to {spec}");
                        }
                        SetHit::ApplySttSpec => {
                            let spec = read_edit_string(s.stt_edit);
                            if spec.is_empty() {
                                s.speech_note = "Enter an STT spec like groq:whisper-large-v3-turbo.".into();
                                notify = false;
                            } else {
                                s.settings.stt = spec.clone();
                                populate_voice_fields(s);
                                s.speech_note = format!("Applied STT: {spec}");
                            }
                        }
                        SetHit::SelectSttLang(lang) => {
                            s.settings.stt_language = lang.clone();
                            s.speech_note = if lang.is_empty() {
                                "STT language: Auto-detect (English & Hindi)".into()
                            } else {
                                format!("STT language pinned to '{lang}'")
                            };
                        }
                        SetHit::OpenSttKey(vendor) => {
                            s.tab = SettingsTab::BrainKeys;
                            s.selected_vendor = vendor.clone();
                            populate_brain_fields(s);
                            s.key_note = format!("Paste your {} API key below and click Save Key.", vendor.to_ascii_uppercase());
                            resync = true;
                            notify = false;
                        }
                        SetHit::SelectTtsEngine(engine) => {
                            s.settings.tts_engine = engine.clone();
                            resync = true;
                            s.speech_note = format!("Spoken reply engine: {engine}");
                        }
                        SetHit::SelectTtsVoice(voice) => {
                            s.settings.tts_voice = voice.clone();
                            populate_voice_fields(s);
                            s.speech_note = format!("Voice selected: {voice}");
                        }
                        SetHit::ApplyVoiceSpec => {
                            let voice = read_edit_string(s.voice_edit);
                            if voice.is_empty() {
                                s.speech_note = "Enter an Edge neural voice name (e.g. hi-IN-MadhurNeural).".into();
                                notify = false;
                            } else {
                                s.settings.tts_voice = voice.clone();
                                populate_voice_fields(s);
                                s.speech_note = format!("Saved voice: {voice}");
                            }
                        }
                        SetHit::SetTtsRate(rate) => {
                            s.settings.tts_rate = rate.clone();
                            s.speech_note = format!("Speech speed: {rate}");
                        }
                        SetHit::ApplyTtsServerUrl => {
                            let url = read_edit_string(s.tts_url_edit);
                            if url.starts_with("http://") || url.starts_with("https://") {
                                s.settings.tts_server_url = url.clone();
                                s.speech_note = format!("Viraj Studio URL: {url}");
                            } else {
                                s.speech_note = "Server URL must start with http:// or https://".into();
                                notify = false;
                            }
                        }
                        SetHit::TestTtsVoice => {
                            let v_input = read_edit_string(s.voice_edit);
                            if !v_input.is_empty() {
                                s.settings.tts_voice = v_input;
                            }
                            let u_input = read_edit_string(s.tts_url_edit);
                            if u_input.starts_with("http://") || u_input.starts_with("https://") {
                                s.settings.tts_server_url = u_input;
                            }
                            let engine = s.settings.tts_engine.clone();
                            let voice = s.settings.tts_voice.clone();
                            let rate = s.settings.tts_rate.clone();
                            let url = s.settings.tts_server_url.clone();
                            let hwnd_raw = s.hwnd.0 as isize;
                            s.speech_note = format!("Speaking sample with {voice}…");
                            let sample = if voice.starts_with("hi-") {
                                "Namaste! Main Freefall hoon, aapki aawaz aur kaam dono ke liye taiyaar."
                            } else {
                                "Hello from Freefall! Whisper transcription and Viraj neural voices are active."
                            };
                            test_speak(sample, &engine, &voice, &rate, &url, move |res| {
                                let msg = match res {
                                    Ok(m) => m,
                                    Err(e) => format!("Voice test failed: {e}"),
                                };
                                post_tts_note(hwnd_raw, msg);
                            });
                        }
                        SetHit::SetupTts => {
                            let hwnd_raw = s.hwnd.0 as isize;
                            s.speech_note = "Installing / verifying Edge-TTS in .venv…".into();
                            std::thread::spawn(move || {
                                let msg = match install_edge_tts() {
                                    Ok(m) => m,
                                    Err(e) => format!("Edge-TTS setup error: {e}"),
                                };
                                post_tts_note(hwnd_raw, msg);
                            });
                            notify = false;
                        }
                        SetHit::RecordOpenHotkey => {
                            s.recorder.recording_open = !s.recorder.recording_open;
                            s.recorder.recording_talk = false;
                            s.recorder.error = None;
                            notify = false;
                        }
                        SetHit::RecordTalkHotkey => {
                            s.recorder.recording_talk = !s.recorder.recording_talk;
                            s.recorder.recording_open = false;
                            s.recorder.error = None;
                            notify = false;
                        }
                        SetHit::ResetHotkeys => {
                            s.settings.open_hotkey = "Ctrl+Shift+Space".into();
                            s.settings.talk_hotkey = "Ctrl+Space".into();
                            s.recorder.recording_open = false;
                            s.recorder.recording_talk = false;
                        }
                        SetHit::InstallSpeechModel => {
                            if let Some(py) = find_python_for_brain() {
                                let st_cur = speech_model_status(Some(&py));
                                let act = if st_cur.installed { "remove" } else { "install" };
                                s.speech_note = match run_speech_model_action(&py, act) {
                                    Ok(m) => m,
                                    Err(e) => e,
                                };
                                s.speech_status = speech_model_status(Some(&py));
                            } else {
                                s.speech_note = "Run `freefall speech-model install` in .venv first.".into();
                            }
                            notify = false;
                        }
                        SetHit::AddAppNote => {
                            let app = read_edit_string(s.note_app_edit);
                            let txt = read_edit_string(s.note_text_edit);
                            match s.notes_store.add_note(&app, &txt) {
                                Ok(()) => {
                                    s.notes_msg = format!("Saved note for {app}.");
                                    set_edit_string(s.note_app_edit, "");
                                    set_edit_string(s.note_text_edit, "");
                                }
                                Err(e) => s.notes_msg = e,
                            }
                            notify = false;
                        }
                        SetHit::RemoveAppNote(app) => {
                            let _ = s.notes_store.remove_app(&app);
                            s.notes_msg = format!("Removed notes for {app}.");
                            notify = false;
                        }
                        SetHit::CheckUpdates => {
                            let py = find_python_for_brain();
                            s.update_status = check_for_updates(py.as_deref());
                            notify = false;
                        }
                        SetHit::OpenReleases => {
                            let _ = std::process::Command::new("explorer.exe")
                                .arg(&s.update_status.release_url)
                                .spawn();
                            notify = false;
                        }
                        SetHit::RefreshClis => {
                            s.cli_summary = probe_agent_clis()
                                .into_iter()
                                .map(|a| format!("{}: {:?}", a.name, a.status))
                                .collect();
                            notify = false;
                        }
                        SetHit::UseChatGptPlan => {
                            // As upstream: `chatgpt:` = the model Codex itself defaults to.
                            s.settings.provider = "chatgpt:".into();
                            populate_brain_fields(s);
                            s.brain_note = "Switched to ChatGPT Plan (uses local Codex CLI).".into();
                        }
                    }
                    let theme_dark = if matches!(h, SetHit::CycleTheme) {
                        Some(resolve_dark(s.settings.theme_mode()))
                    } else {
                        None
                    };
                    let taken_cb = if notify || consent_needed { s.cb.take() } else { None };
                    let snap = if notify { Some(s.settings.clone()) } else { None };
                    (resync, theme_dark, consent_needed, taken_cb, snap)
                });
                if resync {
                    SET.with(|c| {
                        if let Some(ref s) = *c.borrow() {
                            sync_child_controls(s);
                        }
                    });
                }
                if let Some(dark) = theme_dark {
                    style_window_frame(hwnd, dark);
                }
                if let Some(mut cbs) = taken_cb {
                    if consent_needed && WANT_CONFIRM_OFF.with(|w| w.replace(false)) {
                        (cbs.on_request_confirm_off)();
                    } else if consent_needed {
                        (cbs.on_request_drive_consent)();
                    } else if let Some(s) = snap {
                        (cbs.on_changed)(s);
                    }
                    SET.with(|c| {
                        if let Some(ref mut s) = *c.borrow_mut() {
                            s.cb = Some(cbs);
                        }
                    });
                }
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            }
            LRESULT(0)
        }
        WM_LOCAL_MODEL => {
            let msgs = PENDING_LOCAL.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
            let notify = SET.with(|c| {
                let mut b = c.borrow_mut();
                let Some(ref mut s) = *b else {
                    return None;
                };
                let mut changed = false;
                for (text, done) in msgs {
                    s.local_note = text;
                    if let Some(ok) = done {
                        s.local_busy = false;
                        s.local_installed = local_model::installed_tiers();
                        if ok {
                            s.settings.provider = s.local_tier.provider();
                            if !s.settings.decider_manual {
                                s.settings.decider = s.local_tier.decider();
                            }
                            s.selected_vendor = vendor_for_provider(&s.settings.provider);
                            populate_brain_fields(s);
                            changed = true;
                        }
                    }
                }
                if changed {
                    let snap = s.settings.clone();
                    s.cb.take().map(|c| (c, snap))
                } else {
                    None
                }
            });
            if let Some((mut cbs, snap)) = notify {
                (cbs.on_changed)(snap);
                SET.with(|c| {
                    if let Some(ref mut s) = *c.borrow_mut() {
                        s.cb = Some(cbs);
                    }
                });
            }
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            LRESULT(0)
        }
        WM_TTS_ASYNC_DONE => {
            SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut()
                    && let Ok(mut g) = PENDING_TTS_NOTE.lock()
                    && let Some(msg) = g.take()
                {
                    st.speech_note = msg;
                }
            });
            refresh_voice_statuses_async(hwnd);
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            LRESULT(0)
        }
        WM_VOICE_STATUS_DONE => {
            SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut()
                    && let Ok(mut g) = PENDING_VOICE_STATUS.lock()
                    && let Some((ts, ss)) = g.take()
                {
                    st.tts_status = ts;
                    st.speech_status = ss;
                }
            });
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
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
                    surf.paint_to_hdc(hdc, |canvas| paint_settings(canvas, w as f32, h as f32))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            SET.with(|c| {
                if let Some(s) = c.borrow_mut().take() {
                    unsafe {
                        let _ = DeleteObject(s.edit_font.into());
                        let _ = DeleteObject(s.brush_light.into());
                        let _ = DeleteObject(s.brush_dark.into());
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
