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
use super::chatgpt_plan::{self, CodexSignIn};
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
    ToggleVoiceMenu(VoiceMenu),
    ToggleVoiceAdvanced,
    ToggleProviderMenu,
    TogglePlanModelMenu,
    SelectPlanModel(String),
    DeciderType,
}

/// The two choosers on the Voice page; one is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoiceMenu {
    Stt,
    Voice,
}

const STT_PRESETS: [(&str, &str); 6] = [
    ("openai:gpt-4o-mini-transcribe", "OpenAI Transcribe"),
    ("groq:whisper-large-v3-turbo", "Groq Whisper Turbo"),
    ("groq:whisper-large-v3", "Groq Whisper v3"),
    ("parakeet:v3", "On-device Parakeet"),
    ("whisper-local:whisper-1", "Local Whisper (:8178)"),
    ("google-free", "Free Google STT"),
];
const VOICE_ZH: &str = "zh-TW-HsiaoChenNeural";
const VOICE_OPTION_H: f32 = 26.0;

/// The voices offered, the interface's language first.
fn tts_voices() -> [(&'static str, &'static str); 6] {
    let zh = [
        (VOICE_ZH, "中文 曉臻 (台灣)"),
        ("zh-TW-YunJheNeural", "中文 雲哲 (台灣)"),
        ("zh-CN-XiaoxiaoNeural", "中文 曉曉"),
    ];
    let en = [
        ("en-US-ChristopherNeural", "EN Christopher (US)"),
        ("en-US-AriaNeural", "EN Aria (US)"),
        ("en-GB-SoniaNeural", "EN Sonia (UK)"),
    ];
    let (a, b) = if super::i18n::is_chinese() { (zh, en) } else { (en, zh) };
    [a[0], a[1], a[2], b[0], b[1], b[2]]
}

/// Where the parts of the Voice page sit. Shared by painting and by the
/// edit boxes, which only show under Advanced.
struct VoiceLayout {
    keys_y: f32,
    reset_y: f32,
    stt_y: f32,
    stt_h: f32,
    stt_pick_y: f32,
    stt_lang_y: f32,
    tts_y: f32,
    tts_h: f32,
    voice_pick_y: f32,
    rate_y: f32,
    note_y: f32,
    adv_y: f32,
    adv_stt_y: f32,
    adv_engine_y: f32,
    adv_voice_y: f32,
    adv_url_y: Option<f32>,
}

fn voice_layout(menu: Option<VoiceMenu>, _advanced: bool, server_engine: bool) -> VoiceLayout {
    let list = |open: bool, n: usize| if open { 4.0 + n as f32 * VOICE_OPTION_H } else { 0.0 };
    let keys_y = 46.0;
    let reset_y = keys_y + 84.0;
    let stt_y = reset_y + 36.0;
    let stt_pick_y = stt_y + 34.0;
    let stt_lang_y = stt_pick_y + 36.0 + list(menu == Some(VoiceMenu::Stt), STT_PRESETS.len());
    let stt_h = stt_lang_y + 34.0 - stt_y;
    let tts_y = stt_y + stt_h + 8.0;
    let voice_pick_y = tts_y + 44.0;
    let rate_y = voice_pick_y + 36.0 + list(menu == Some(VoiceMenu::Voice), 6);
    let note_y = rate_y + 28.0;
    let tts_h = note_y + 30.0 - tts_y;
    let adv_y = tts_y + tts_h + 8.0;
    let adv_stt_y = adv_y + 28.0;
    let adv_engine_y = adv_stt_y + 34.0;
    let adv_voice_y = adv_engine_y + 32.0;
    VoiceLayout {
        keys_y,
        reset_y,
        stt_y,
        stt_h,
        stt_pick_y,
        stt_lang_y,
        tts_y,
        tts_h,
        voice_pick_y,
        rate_y,
        note_y,
        adv_y,
        adv_stt_y,
        adv_engine_y,
        adv_voice_y,
        adv_url_y: server_engine.then_some(adv_voice_y + 34.0),
    }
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

/// Drive was allowed in the consent window: show the switch (and the mode
/// that came with it) as the app now has them. Without this the open
/// Settings window kept its old copy and wrote it back on the next change.
pub fn set_drive_allowed(mode: freefall_protocol::Mode) {
    SET.with(|c| {
        if let Some(ref mut s) = *c.borrow_mut() {
            s.settings.drive_consent = true;
            s.settings.mode = mode;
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
    /// Models page: the provider chooser is open.
    provider_menu: bool,
    /// Models page, ChatGPT plan: the model chooser is open.
    plan_model_menu: bool,
    /// Models page: the decision model's field is showing ("Type one").
    decider_typing: bool,
    voice_menu: Option<VoiceMenu>,
    voice_adv: bool,
    recorder: ShortcutRecorder,
    tts_status: TtsStatus,
    speech_status: SpeechModelStatus,
    update_status: UpdateStatus,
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
                w!("Freefall for Windows (GPU edition) — Settings"),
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
                    provider_menu: false,
                    plan_model_menu: false,
                    decider_typing: false,
                    voice_menu: None,
                    voice_adv: false,
                    recorder: ShortcutRecorder::default(),
                    tts_status: TtsStatus::default(),
                    speech_status: SpeechModelStatus::default(),
                    update_status: UpdateStatus::default(),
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
                refresh_codex_async(hwnd);
            }
        }
    });
}

/// Ask the Codex CLI whether it is signed in (off this thread), then repaint:
/// the Models page offers the ChatGPT plan only when Codex is there.
fn refresh_codex_async(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    chatgpt_plan::refresh(move || {
        unsafe {
            let _ = InvalidateRect(Some(HWND(raw as *mut _)), None, false);
        }
        // Signed in: ask Codex which models the plan offers, for the chooser.
        if chatgpt_plan::state() == CodexSignIn::SignedIn
            && let Some(py) = find_python_for_brain()
        {
            chatgpt_plan::refresh_models(py, move || unsafe {
                let _ = InvalidateRect(Some(HWND(raw as *mut _)), None, false);
            });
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
    let show_custom_env = is_brain && st.selected_vendor == CUSTOM_VENDOR_ID;
    let show_tts_url = is_voice && st.settings.tts_engine == "viraj-server";

    unsafe {
        let move_edit = |eh: HWND, ex: i32, ey: i32, ew: i32, eh_px: i32, vis: bool| {
            let _ = SetWindowPos(eh, None, ex, ey, ew.max(40), eh_px, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = ShowWindow(eh, if vis { SW_SHOW } else { SW_HIDE });
        };
        // Card 1 in BrainKeys starts at y=44
        let ml = models_layout_now(st);
        // The ChatGPT plan picks its model from a list: no field to type in.
        let plan_on = split_provider_spec(&st.settings.provider).0 == "chatgpt";
        let (model_y, keys_y, adv_y) = (ml.model_y as i32, ml.keys_y as i32, ml.adv_y as i32);
        let adv = is_brain && st.advanced;
        // The decision model's field shows only while one is typed in.
        let typing = is_brain && (st.decider_typing || st.settings.decider_manual);
        let dec_y = (ml.keys_y - 42.0) as i32;
        move_edit(st.model_edit, x + 98, model_y + 3, rw - 194, 22, is_brain && !plan_on);
        move_edit(st.decider_edit, x + 282, dec_y + 1, rw - 282 - 94, 22, typing);
        move_edit(st.url_edit, x + 98, adv_y + 39, rw - 258, 22, adv);
        move_edit(st.brain_edit, x + 98, adv_y + 71, rw - 194, 22, adv);

        // Card 2 in BrainKeys starts at y=230
        move_edit(st.custom_env_edit, x + 132, keys_y + 59, 200, 20, show_custom_env);
        move_edit(st.key_edit, x + 16, keys_y + 91, rw - 254, 24, is_brain);

        // VoiceShortcuts edits: all three sit under Advanced.
        let vl = voice_layout(st.voice_menu, st.voice_adv, show_tts_url);
        let vadv = is_voice && st.voice_adv;
        move_edit(st.stt_edit, x + 80, vl.adv_stt_y as i32 + 3, rw - 174, 20, vadv);
        move_edit(st.voice_edit, x + 80, vl.adv_voice_y as i32 + 3, rw - 174, 20, vadv);
        move_edit(st.tts_url_edit, x + 80, vl.adv_url_y.unwrap_or(0.0) as i32 + 3, rw - 174, 20, vadv && show_tts_url);

        // The per-app notes editor is no longer on this page: its fields stay hidden.
        move_edit(st.note_app_edit, x + 16, 102, 146, 22, false);
        move_edit(st.note_text_edit, x + 174, 102, rw - 280, 22, false);
    }
}

/// The cloud providers of the Models page's chooser: (spec picked, name shown).
const MODEL_PRESETS: &[(&str, &str)] = &[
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

/// Where the moving parts of the Models page sit. Shared by painting and by
/// the edit boxes. The open provider chooser pushes everything under it down.
struct ModelsLayout {
    pick_y: f32,
    model_y: f32,
    keys_y: f32,
    local_y: f32,
    adv_y: f32,
}

/// `provider_rows`, `model_rows`: the lines of an open chooser, 0 when closed.
fn models_layout(provider_rows: usize, model_rows: usize) -> ModelsLayout {
    let list = |n: usize| if n > 0 { 4.0 + n as f32 * VOICE_OPTION_H } else { 0.0 };
    let pick_y = 78.0;
    let model_y = pick_y + 36.0 + list(provider_rows);
    let keys_y = model_y + 78.0 + list(model_rows); // the model line, then the "Checked by" line
    let local_y = keys_y + 154.0;
    ModelsLayout { pick_y, model_y, keys_y, local_y, adv_y: local_y + 90.0 }
}

/// The layout for the page as it is now.
fn models_layout_now(st: &SettingsUi) -> ModelsLayout {
    let plan = chatgpt_plan::state() == CodexSignIn::SignedIn;
    let plan_on = split_provider_spec(&st.settings.provider).0 == "chatgpt";
    let provider_rows = if st.provider_menu { MODEL_PRESETS.len() + plan as usize } else { 0 };
    let model_rows = if st.plan_model_menu && plan_on { 1 + chatgpt_plan::models().len() } else { 0 };
    models_layout(provider_rows, model_rows)
}

/// A key vendor's name as the Models page shows it.
fn vendor_name(vendor: &str) -> &str {
    match vendor {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "gemini" => "Gemini",
        "openrouter" => "OpenRouter",
        "groq" => "Groq",
        "deepseek" => "DeepSeek",
        "vercel" => "Vercel AI",
        "openai-compatible" => "Custom URL",
        "deepgram" => "Deepgram",
        other => other,
    }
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
            (SettingsTab::NotesUpdates, "Updates"),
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

                let ink = palette::INK.resolve(dark);
                let ink2 = palette::INK2.resolve(dark);
                let l = models_layout_now(st);
                let (cur_v, _) = split_provider_spec(&st.settings.provider);
                let local_on = local_model::Tier::ALL.iter().any(|t| st.settings.provider == t.provider());
                let plan_on = cur_v == "chatgpt";

                // Card 1: the model. One chooser for the provider, the model's
                // name, and what checks it.
                card(46.0, l.keys_y - 8.0 - 46.0, false);
                canvas.draw_text("Cloud model", x + 12.0, 52.0, 150.0, 20.0, TypeStyle::Headline, ink, AlignH::Left, AlignV::Center, false);
                // The ChatGPT plan (no API key), as upstream: offered only when
                // the Codex CLI is installed, and says so when it is not signed in.
                match chatgpt_plan::state() {
                    CodexSignIn::SignedIn => {
                        let lbl = if plan_on { "✓ In use: ChatGPT plan" } else { "Use my ChatGPT plan" };
                        paint_secondary_button(canvas, x + rw - 212.0, 50.0, 200.0, 24.0, lbl, st.hovered == Some(SetHit::UseChatGptPlan), dark);
                        st.hits.push(x + rw - 212.0, 50.0, 200.0, 24.0, SetHit::UseChatGptPlan);
                    }
                    state @ (CodexSignIn::NotSignedIn | CodexSignIn::ApiKey) => {
                        let why = if state == CodexSignIn::ApiKey {
                            "ChatGPT plan: Codex is signed in with an API key"
                        } else {
                            "ChatGPT plan: run codex login first"
                        };
                        canvas.draw_text(why, x + 150.0, 50.0, rw - 150.0 - 118.0, 24.0, TypeStyle::Caption, ink2, AlignH::Right, AlignV::Center, false);
                        paint_secondary_button(canvas, x + rw - 112.0, 50.0, 100.0, 24.0, "Check again", st.hovered == Some(SetHit::RefreshClis), dark);
                        st.hits.push(x + rw - 112.0, 50.0, 100.0, 24.0, SetHit::RefreshClis);
                    }
                    CodexSignIn::NotInstalled | CodexSignIn::Unknown => {}
                }
                canvas.draw_text("Provider", x + 12.0, l.pick_y, 82.0, 28.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                let now = if plan_on {
                    "ChatGPT plan"
                } else if local_on {
                    "On this PC"
                } else {
                    MODEL_PRESETS.iter().find(|(spec, _)| split_provider_spec(spec).0 == cur_v).map(|(_, n)| *n).unwrap_or(cur_v)
                };
                let (px, pw) = (x + 94.0, rw - 106.0);
                let open = st.provider_menu;
                let hov = st.hovered == Some(SetHit::ToggleProviderMenu);
                canvas.fill_round_rect(px, l.pick_y, pw, 28.0, 6.0, palette::SURFACE.resolve(dark).with_alpha(if hov || open { 1.0 } else { 0.75 }));
                canvas.stroke_round_rect(px, l.pick_y, pw, 28.0, 6.0, if open { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if open { 1.25 } else { 0.75 });
                canvas.draw_text(now, px + 10.0, l.pick_y, pw - 40.0, 28.0, TypeStyle::Body, ink, AlignH::Left, AlignV::Center, false);
                canvas.draw_text(if open { "▴" } else { "▾" }, px + pw - 28.0, l.pick_y, 20.0, 28.0, TypeStyle::Body, ink2, AlignH::Center, AlignV::Center, false);
                st.hits.push(px, l.pick_y, pw, 28.0, SetHit::ToggleProviderMenu);
                if open {
                    // The ChatGPT plan first, when Codex is signed in; then the API providers.
                    let mut rows: Vec<(SetHit, &str, bool)> = Vec::new();
                    if chatgpt_plan::state() == CodexSignIn::SignedIn {
                        rows.push((SetHit::UseChatGptPlan, "ChatGPT plan (no API key)", plan_on));
                    }
                    for (spec, name) in MODEL_PRESETS {
                        rows.push((SetHit::SelectPreset((*spec).into()), name, split_provider_spec(spec).0 == cur_v));
                    }
                    for (i, (hit, name, active)) in rows.into_iter().enumerate() {
                        let oy = l.pick_y + 32.0 + i as f32 * VOICE_OPTION_H;
                        let hov = st.hovered == Some(hit.clone());
                        if active || hov {
                            let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark) };
                            canvas.fill_round_rect(px, oy, pw, VOICE_OPTION_H - 2.0, 6.0, fill);
                        }
                        canvas.draw_text(name, px + 10.0, oy, pw - 20.0, VOICE_OPTION_H - 2.0, TypeStyle::Callout, ink, AlignH::Left, AlignV::Center, false);
                        st.hits.push(px, oy, pw, VOICE_OPTION_H - 2.0, hit);
                    }
                }
                let model_y = l.model_y;
                canvas.draw_text("Model", x + 12.0, model_y - 1.0, 82.0, 30.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                if plan_on {
                    // The plan's models as Codex lists them: picked, never typed.
                    // "Default" is `chatgpt:`, the model Codex itself would use.
                    let plan_models = chatgpt_plan::models();
                    let (_, cur_m) = split_provider_spec(&st.settings.provider);
                    let default_lbl = match plan_models.iter().find(|m| m.default) {
                        Some(m) => format!("{} ({})", super::i18n::tr("Default"), m.name),
                        None => super::i18n::tr("Default").to_string(),
                    };
                    let now = if cur_m.is_empty() || cur_m == "default" {
                        default_lbl.clone()
                    } else {
                        plan_models.iter().find(|m| m.id == cur_m).map(|m| m.name.clone()).unwrap_or_else(|| cur_m.to_string())
                    };
                    let mopen = st.plan_model_menu;
                    let mhov = st.hovered == Some(SetHit::TogglePlanModelMenu);
                    canvas.fill_round_rect(px, model_y, pw, 28.0, 6.0, palette::SURFACE.resolve(dark).with_alpha(if mhov || mopen { 1.0 } else { 0.75 }));
                    canvas.stroke_round_rect(px, model_y, pw, 28.0, 6.0, if mopen { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if mopen { 1.25 } else { 0.75 });
                    canvas.draw_text(&now, px + 10.0, model_y, pw - 40.0, 28.0, TypeStyle::Body, ink, AlignH::Left, AlignV::Center, false);
                    canvas.draw_text(if mopen { "▴" } else { "▾" }, px + pw - 28.0, model_y, 20.0, 28.0, TypeStyle::Body, ink2, AlignH::Center, AlignV::Center, false);
                    st.hits.push(px, model_y, pw, 28.0, SetHit::TogglePlanModelMenu);
                    if mopen {
                        let mut rows: Vec<(String, String, bool)> = vec![(String::new(), default_lbl, cur_m.is_empty() || cur_m == "default")];
                        for m in &plan_models {
                            rows.push((m.id.clone(), m.name.clone(), m.id == cur_m));
                        }
                        for (i, (id, name, active)) in rows.into_iter().enumerate() {
                            let oy = model_y + 32.0 + i as f32 * VOICE_OPTION_H;
                            let hit = SetHit::SelectPlanModel(id);
                            let hov = st.hovered == Some(hit.clone());
                            if active || hov {
                                let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark) };
                                canvas.fill_round_rect(px, oy, pw, VOICE_OPTION_H - 2.0, 6.0, fill);
                            }
                            canvas.draw_text(&name, px + 10.0, oy, pw - 20.0, VOICE_OPTION_H - 2.0, TypeStyle::Callout, ink, AlignH::Left, AlignV::Center, false);
                            st.hits.push(px, oy, pw, VOICE_OPTION_H - 2.0, hit);
                        }
                    }
                } else {
                    paint_edit_frame(canvas, x + 94.0, model_y, rw - 186.0, 28.0, dark);
                    // The page's one main action.
                    paint_primary_button(canvas, x + rw - 84.0, model_y + 1.0, 72.0, 26.0, "Apply", st.hovered == Some(SetHit::ApplyModelSpec), dark);
                    st.hits.push(x + rw - 84.0, model_y + 1.0, 72.0, 26.0, SetHit::ApplyModelSpec);
                }
                // The decision model: checks each risky step and whether the task
                // is done. Automatic says which one it is; "Type one" shows a field.
                let dy = l.keys_y - 42.0;
                let typing = st.decider_typing || st.settings.decider_manual;
                canvas.draw_text("Checked by", x + 12.0, dy, 82.0, 24.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                chip(x + 94.0, dy, 76.0, "Auto", !typing, st.hovered == Some(SetHit::SetDecider(0)));
                st.hits.push(x + 94.0, dy, 76.0, 24.0, SetHit::SetDecider(0));
                chip(x + 176.0, dy, 96.0, "Type one", typing, st.hovered == Some(SetHit::DeciderType));
                st.hits.push(x + 176.0, dy, 96.0, 24.0, SetHit::DeciderType);
                if typing {
                    paint_edit_frame(canvas, x + 278.0, dy - 2.0, rw - 278.0 - 90.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 84.0, dy - 1.0, 72.0, 26.0, "Apply", st.hovered == Some(SetHit::SetDecider(1)), dark);
                    st.hits.push(x + rw - 84.0, dy - 1.0, 72.0, 26.0, SetHit::SetDecider(1));
                } else {
                    // What Auto is right now: it follows the model and whether an
                    // OpenAI key is saved. Plain ink: it is in use, not switched off.
                    let auto = local_model::decider_for(&st.settings.provider, KeyStore::default_store().has("openai"));
                    let d = auto.strip_prefix("structured:").unwrap_or(&auto);
                    let shown = if d == "local" { "local rules (no OpenAI key)" } else { d };
                    canvas.draw_text(shown, x + 284.0, dy, rw - 296.0, 24.0, TypeStyle::Callout, ink, AlignH::Left, AlignV::Center, false);
                }

                // Card 2: API keys. The chosen provider's key first, then the
                // keys speech and Live use; one field for whichever is picked.
                let k = l.keys_y;
                card(k, 146.0, false);
                let ks = KeyStore::default_store();
                canvas.draw_text("API keys", x + 12.0, k + 6.0, 120.0, 20.0, TypeStyle::Headline, ink, AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Encrypted on this PC", x + rw - 212.0, k + 6.0, 200.0, 20.0, TypeStyle::Caption, palette::INK3.resolve(dark), AlignH::Right, AlignV::Center, false);
                let mut vendors: Vec<&str> = Vec::new();
                let own = vendor_for_provider(&st.settings.provider);
                if KEY_ENVS.iter().any(|(v, _, _)| *v == own) {
                    vendors.push(KEY_ENVS.iter().find(|(v, _, _)| *v == own).map(|(v, _, _)| *v).unwrap_or("openai"));
                }
                for v in ["openai", "gemini", "groq", "deepgram"] {
                    if !vendors.contains(&v) {
                        vendors.push(v);
                    }
                }
                // A key picked some other way (the speech page's key button) shows too.
                if let Some((v, _, _)) = KEY_ENVS.iter().find(|(v, _, _)| *v == st.selected_vendor) {
                    if !vendors.contains(v) {
                        vendors.push(v);
                    }
                }
                vendors.push(CUSTOM_VENDOR_ID);
                let n = vendors.len() as f32;
                let kw = ((rw - 24.0 - (n - 1.0) * 6.0) / n).min(110.0);
                for (i, vid) in vendors.iter().enumerate() {
                    let kx = x + 12.0 + i as f32 * (kw + 6.0);
                    let label = if *vid == CUSTOM_VENDOR_ID {
                        super::i18n::tr("+ other").to_string()
                    } else {
                        let tag = match ks.source(vid) {
                            Some("app") => " ✓",
                            Some("env") => " •",
                            _ => "",
                        };
                        format!("{}{tag}", vendor_name(vid))
                    };
                    chip(kx, k + 32.0, kw, &label, st.selected_vendor == *vid, st.hovered == Some(SetHit::SelectVendor((*vid).into())));
                    st.hits.push(kx, k + 32.0, kw, 24.0, SetHit::SelectVendor((*vid).into()));
                }

                // One line under the chips: the custom name, a message, or the key's state.
                if st.selected_vendor == CUSTOM_VENDOR_ID {
                    canvas.draw_text("Variable name:", x + 12.0, k + 56.0, 114.0, 26.0, TypeStyle::Caption, ink, AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 128.0, k + 56.0, 208.0, 26.0, dark);
                } else {
                    let (line, col) = if !st.key_note.is_empty() {
                        (st.key_note.clone(), ink2)
                    } else if !st.brain_note.is_empty() {
                        (st.brain_note.clone(), ink2)
                    } else {
                        match ks.source(&st.selected_vendor) {
                            Some("app") => (format!("{}: key saved", st.selected_vendor), palette::LANDED.resolve(dark)),
                            Some("env") => (format!("{}: key taken from the Windows environment", st.selected_vendor), palette::LANDED.resolve(dark)),
                            _ => (format!("{}: no key yet. Paste it below and press Save key.", st.selected_vendor), ink2),
                        }
                    };
                    canvas.draw_text(&line, x + 12.0, k + 58.0, rw - 24.0, 24.0, TypeStyle::Caption, col, AlignH::Left, AlignV::Center, false);
                }

                paint_edit_frame(canvas, x + 12.0, k + 88.0, rw - 246.0, 30.0, dark);
                let eye_lbl = if st.show_key { "Hide" } else { "Show" };
                paint_secondary_button(canvas, x + rw - 226.0, k + 89.0, 56.0, 28.0, eye_lbl, st.hovered == Some(SetHit::ToggleShowKey), dark);
                st.hits.push(x + rw - 226.0, k + 89.0, 56.0, 28.0, SetHit::ToggleShowKey);
                paint_secondary_button(canvas, x + rw - 164.0, k + 89.0, 74.0, 28.0, "Save key", st.hovered == Some(SetHit::SaveKey), dark);
                st.hits.push(x + rw - 164.0, k + 89.0, 74.0, 28.0, SetHit::SaveKey);
                paint_secondary_button(canvas, x + rw - 84.0, k + 89.0, 72.0, 28.0, "Remove", st.hovered == Some(SetHit::RemoveKey), dark);
                st.hits.push(x + rw - 84.0, k + 89.0, 72.0, 28.0, SetHit::RemoveKey);
                canvas.draw_text("OpenAI: decisions and speech. Gemini: Live mode.", x + 12.0, k + 122.0, rw - 24.0, 18.0, TypeStyle::Caption, palette::INK3.resolve(dark), AlignH::Left, AlignV::Center, false);

                // Card 3: open models on this PC. Experimental, so last and quiet.
                let c = l.local_y;
                card(c, 82.0, local_on);
                canvas.draw_text("Run on this PC", x + 12.0, c + 6.0, 300.0, 20.0, TypeStyle::Headline, ink, AlignH::Left, AlignV::Center, false);
                let (local_sub, local_col) = if st.local_note.is_empty() {
                    (local_model::BLURB, ink2)
                } else {
                    (st.local_note.as_str(), palette::LANDED.resolve(dark))
                };
                canvas.draw_text(local_sub, x + 12.0, c + 26.0, rw - 24.0, 18.0, TypeStyle::Caption, local_col, AlignH::Left, AlignV::Center, false);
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
                    paint_secondary_button(canvas, bx, c + 49.0, bw, 26.0, &label, st.hovered == Some(SetHit::UseLocalModel(*tier)), dark);
                    st.hits.push(bx, c + 49.0, bw, 26.0, SetHit::UseLocalModel(*tier));
                }

                // Advanced: closed until asked for.
                let a = l.adv_y;
                let adv_lbl = if st.advanced { "Advanced  ▾" } else { "Advanced  ▸" };
                let adv_col = if st.hovered == Some(SetHit::ToggleAdvanced) { ink } else { ink2 };
                canvas.draw_text(adv_lbl, x, a, 120.0, 22.0, TypeStyle::Label, adv_col, AlignH::Left, AlignV::Center, false);
                st.hits.push(x, a, 120.0, 22.0, SetHit::ToggleAdvanced);
                if st.advanced {
                    card(a + 28.0, 72.0, false);
                    canvas.draw_text("Base URL", x + 12.0, a + 35.0, 82.0, 30.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 94.0, a + 36.0, rw - 250.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 148.0, a + 37.0, 72.0, 26.0, "Save URL", st.hovered == Some(SetHit::SaveBaseUrl), dark);
                    st.hits.push(x + rw - 148.0, a + 37.0, 72.0, 26.0, SetHit::SaveBaseUrl);
                    paint_secondary_button(canvas, x + rw - 70.0, a + 37.0, 58.0, 26.0, "Reset", st.hovered == Some(SetHit::ResetBaseUrl), dark);
                    st.hits.push(x + rw - 70.0, a + 37.0, 58.0, 26.0, SetHit::ResetBaseUrl);
                    canvas.draw_text("Brain URL", x + 12.0, a + 67.0, 82.0, 30.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 94.0, a + 68.0, rw - 186.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 84.0, a + 69.0, 72.0, 26.0, "Connect", st.hovered == Some(SetHit::ApplyBrainUrl), dark);
                    st.hits.push(x + rw - 84.0, a + 69.0, 72.0, 26.0, SetHit::ApplyBrainUrl);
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
                let l = voice_layout(st.voice_menu, st.voice_adv, st.settings.tts_engine == "viraj-server");
                let ink = palette::INK.resolve(dark);
                let ink2 = palette::INK2.resolve(dark);
                let chip = |canvas: &Canvas, cx: f32, cy: f32, cw: f32, ch: f32, label: &str, active: bool| {
                    let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark).with_alpha(0.75) };
                    canvas.fill_round_rect(cx, cy, cw, ch, 6.0, fill);
                    canvas.stroke_round_rect(cx, cy, cw, ch, 6.0, if active { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if active { 1.25 } else { 0.75 });
                    canvas.draw_text(label, cx + 4.0, cy, cw - 8.0, ch, TypeStyle::Caption, ink, AlignH::Center, AlignV::Center, false);
                };
                // A closed chooser: what is picked now, and an arrow.
                let pick = |canvas: &Canvas, px: f32, py: f32, pw: f32, label: &str, open: bool, hov: bool| {
                    canvas.fill_round_rect(px, py, pw, 28.0, 6.0, palette::SURFACE.resolve(dark).with_alpha(if hov || open { 1.0 } else { 0.75 }));
                    canvas.stroke_round_rect(px, py, pw, 28.0, 6.0, if open { palette::CANOPY.resolve(dark) } else { palette::HAIRLINE.resolve(dark) }, if open { 1.25 } else { 0.75 });
                    canvas.draw_text(label, px + 10.0, py, pw - 40.0, 28.0, TypeStyle::Body, ink, AlignH::Left, AlignV::Center, false);
                    canvas.draw_text(if open { "▴" } else { "▾" }, px + pw - 28.0, py, 20.0, 28.0, TypeStyle::Body, ink2, AlignH::Center, AlignV::Center, false);
                };
                // One line of an open chooser.
                let option = |canvas: &Canvas, ox: f32, oy: f32, ow: f32, label: &str, active: bool, hov: bool| {
                    if active || hov {
                        let fill = if active { palette::CANOPY_SOFT.resolve(dark) } else { palette::SURFACE.resolve(dark) };
                        canvas.fill_round_rect(ox, oy, ow, VOICE_OPTION_H - 2.0, 6.0, fill);
                    }
                    canvas.draw_text(label, ox + 10.0, oy, ow - 20.0, VOICE_OPTION_H - 2.0, TypeStyle::Callout, ink, AlignH::Left, AlignV::Center, false);
                };

                // Shortcuts first: what people change most.
                let r1 = ShortcutRecorder::paint_row(canvas, x, l.keys_y, rw, "Open Freefall", &st.settings.open_hotkey, st.recorder.recording_open, dark);
                st.hits.push(r1[0], r1[1], r1[2], r1[3], SetHit::RecordOpenHotkey);
                let r2 = ShortcutRecorder::paint_row(canvas, x, l.keys_y + 42.0, rw, "Hold to talk", &st.settings.talk_hotkey, st.recorder.recording_talk, dark);
                st.hits.push(r2[0], r2[1], r2[2], r2[3], SetHit::RecordTalkHotkey);
                paint_secondary_button(canvas, x, l.reset_y, 130.0, 26.0, "Restore Defaults", st.hovered == Some(SetHit::ResetHotkeys), dark);
                st.hits.push(x, l.reset_y, 130.0, 26.0, SetHit::ResetHotkeys);
                if st.recorder.recording_open || st.recorder.recording_talk {
                    let hint = st.recorder.error.as_deref().unwrap_or("Press new shortcut now, or Esc to cancel.");
                    canvas.draw_text(hint, x + 142.0, l.reset_y, rw - 142.0, 26.0, TypeStyle::Caption, palette::CANOPY.resolve(dark), AlignH::Left, AlignV::Center, false);
                }

                // Speech to text: one chooser and the language.
                canvas.fill_round_rect(x, l.stt_y, rw, l.stt_h, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, l.stt_y, rw, l.stt_h, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Speech to text", x + 12.0, l.stt_y + 6.0, 290.0, 22.0, TypeStyle::Headline, ink, AlignH::Left, AlignV::Center, false);
                // Only a service that needs a key says whether it has one.
                let key_vendor = match split_provider_spec(&st.settings.stt).0 {
                    v @ ("openai" | "groq" | "deepgram") => Some(v),
                    _ => None,
                };
                if let Some(v) = key_vendor {
                    let key_btn = match (v, ks.has(v)) {
                        ("groq", true) => "Groq Key Ready ✓",
                        ("groq", false) => "Add Groq Key…",
                        ("openai", true) => "OpenAI Key Ready ✓",
                        ("openai", false) => "Add OpenAI Key…",
                        ("deepgram", true) => "Deepgram Key ✓",
                        _ => "Add STT Key…",
                    };
                    paint_secondary_button(canvas, x + rw - 178.0, l.stt_y + 6.0, 166.0, 22.0, key_btn, st.hovered == Some(SetHit::OpenSttKey(v.into())), dark);
                    st.hits.push(x + rw - 178.0, l.stt_y + 6.0, 166.0, 22.0, SetHit::OpenSttKey(v.into()));
                }
                let stt_now = STT_PRESETS.iter().find(|(spec, _)| *spec == st.settings.stt).map(|(_, label)| *label).unwrap_or(st.settings.stt.as_str());
                let stt_open = st.voice_menu == Some(VoiceMenu::Stt);
                pick(canvas, x + 12.0, l.stt_pick_y, rw - 24.0, stt_now, stt_open, st.hovered == Some(SetHit::ToggleVoiceMenu(VoiceMenu::Stt)));
                st.hits.push(x + 12.0, l.stt_pick_y, rw - 24.0, 28.0, SetHit::ToggleVoiceMenu(VoiceMenu::Stt));
                if stt_open {
                    for (i, (spec, label)) in STT_PRESETS.iter().enumerate() {
                        let oy = l.stt_pick_y + 32.0 + i as f32 * VOICE_OPTION_H;
                        let hit = SetHit::SelectSttPreset((*spec).into());
                        option(canvas, x + 12.0, oy, rw - 24.0, label, st.settings.stt == *spec, st.hovered == Some(hit.clone()));
                        st.hits.push(x + 12.0, oy, rw - 24.0, VOICE_OPTION_H - 2.0, hit);
                    }
                }
                canvas.draw_text("Lang:", x + 12.0, l.stt_lang_y, 40.0, 24.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                let mut lx = x + 54.0;
                for (code, lbl, lw) in [("", "Auto", 52.0_f32), ("en", "English", 62.0_f32), ("zh", "中文", 62.0_f32)] {
                    chip(canvas, lx, l.stt_lang_y, lw, 24.0, lbl, st.settings.stt_language == code);
                    st.hits.push(lx, l.stt_lang_y, lw, 24.0, SetHit::SelectSttLang(code.into()));
                    lx += lw + 6.0;
                }
                if st.settings.stt == "parakeet:v3" {
                    let act_lbl = if st.speech_status.installed { "Remove ONNX" } else { "Install ONNX" };
                    paint_secondary_button(canvas, x + rw - 130.0, l.stt_lang_y, 118.0, 24.0, act_lbl, st.hovered == Some(SetHit::InstallSpeechModel), dark);
                    st.hits.push(x + rw - 130.0, l.stt_lang_y, 118.0, 24.0, SetHit::InstallSpeechModel);
                }

                // Spoken replies: the switch, the voice, a test, the speed.
                canvas.fill_round_rect(x, l.tts_y, rw, l.tts_h, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, l.tts_y, rw, l.tts_h, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Spoken replies", x + 12.0, l.tts_y + 5.0, 260.0, 18.0, TypeStyle::Headline, ink, AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Off by default. Answers are always written on screen too.", x + 12.0, l.tts_y + 22.0, rw - 80.0, 15.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                let sw = paint_canopy_switch(canvas, x + rw - 44.0, l.tts_y + 10.0, st.settings.voice_on, dark);
                st.hits.push(sw[0], sw[1], sw[2], sw[3], SetHit::ToggleVoiceOn);

                let voices = tts_voices();
                let voice_now = voices.iter().find(|(id, _)| *id == st.settings.tts_voice).map(|(_, label)| *label).unwrap_or(st.settings.tts_voice.as_str());
                let voice_open = st.voice_menu == Some(VoiceMenu::Voice);
                let vw = rw - 24.0 - 78.0;
                pick(canvas, x + 12.0, l.voice_pick_y, vw, voice_now, voice_open, st.hovered == Some(SetHit::ToggleVoiceMenu(VoiceMenu::Voice)));
                st.hits.push(x + 12.0, l.voice_pick_y, vw, 28.0, SetHit::ToggleVoiceMenu(VoiceMenu::Voice));
                paint_primary_button(canvas, x + rw - 82.0, l.voice_pick_y + 1.0, 70.0, 26.0, "▶ Test", st.hovered == Some(SetHit::TestTtsVoice), dark);
                st.hits.push(x + rw - 82.0, l.voice_pick_y + 1.0, 70.0, 26.0, SetHit::TestTtsVoice);
                if voice_open {
                    for (i, (id, label)) in voices.iter().enumerate() {
                        let oy = l.voice_pick_y + 32.0 + i as f32 * VOICE_OPTION_H;
                        let hit = SetHit::SelectTtsVoice((*id).into());
                        option(canvas, x + 12.0, oy, vw, label, st.settings.tts_voice == *id, st.hovered == Some(hit.clone()));
                        st.hits.push(x + 12.0, oy, vw, VOICE_OPTION_H - 2.0, hit);
                    }
                }
                canvas.draw_text("Speed:", x + 12.0, l.rate_y, 44.0, 22.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                for (i, (rval, lbl)) in [("-20%", "Slow"), ("+0%", "Normal"), ("+20%", "Fast"), ("+35%", "Rapid")].iter().enumerate() {
                    let rx = x + 58.0 + i as f32 * 64.0;
                    chip(canvas, rx, l.rate_y, 58.0, 22.0, lbl, st.settings.tts_rate == *rval);
                    st.hits.push(rx, l.rate_y, 58.0, 22.0, SetHit::SetTtsRate((*rval).into()));
                }
                // One line under it: what just happened, or the one thing still
                // missing (the Edge voices are picked and are not installed).
                let need_edge = st.settings.voice_on && st.settings.tts_engine == "edge" && !st.tts_status.edge_tts;
                let note_w = if need_edge { rw - 24.0 - 96.0 } else { rw - 24.0 };
                if !st.speech_note.is_empty() {
                    canvas.draw_text(&st.speech_note, x + 12.0, l.note_y, note_w, 22.0, TypeStyle::Caption, palette::LANDED.resolve(dark), AlignH::Left, AlignV::Center, false);
                } else if need_edge {
                    canvas.draw_text("The Edge voices are not installed yet.", x + 12.0, l.note_y, note_w, 22.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                }
                if need_edge {
                    paint_secondary_button(canvas, x + rw - 100.0, l.note_y, 88.0, 22.0, "Install", st.hovered == Some(SetHit::SetupTts), dark);
                    st.hits.push(x + rw - 100.0, l.note_y, 88.0, 22.0, SetHit::SetupTts);
                }

                // Advanced: a model or voice typed by name, and the other engines.
                let adv_lbl = if st.voice_adv { "Advanced  ▾" } else { "Advanced  ▸" };
                let adv_col = if st.hovered == Some(SetHit::ToggleVoiceAdvanced) { ink } else { ink2 };
                canvas.draw_text(adv_lbl, x, l.adv_y, 120.0, 22.0, TypeStyle::Label, adv_col, AlignH::Left, AlignV::Center, false);
                st.hits.push(x, l.adv_y, 120.0, 22.0, SetHit::ToggleVoiceAdvanced);
                if st.voice_adv {
                    canvas.draw_text("Model", x + 12.0, l.adv_stt_y, 62.0, 26.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 76.0, l.adv_stt_y, rw - 166.0, 26.0, dark);
                    paint_secondary_button(canvas, x + rw - 82.0, l.adv_stt_y, 70.0, 26.0, "Apply", st.hovered == Some(SetHit::ApplySttSpec), dark);
                    st.hits.push(x + rw - 82.0, l.adv_stt_y, 70.0, 26.0, SetHit::ApplySttSpec);

                    let pw = (rw - 24.0 - 12.0) / 3.0;
                    for (i, (eid, lbl)) in [("edge", "Edge neural voices"), ("viraj-server", "Local TTS server"), ("system", "Windows built-in")].iter().enumerate() {
                        let ex = x + 12.0 + i as f32 * (pw + 6.0);
                        chip(canvas, ex, l.adv_engine_y, pw, 24.0, lbl, st.settings.tts_engine == *eid);
                        st.hits.push(ex, l.adv_engine_y, pw, 24.0, SetHit::SelectTtsEngine((*eid).into()));
                    }

                    canvas.draw_text("Voice", x + 12.0, l.adv_voice_y, 62.0, 26.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 76.0, l.adv_voice_y, rw - 166.0, 26.0, dark);
                    paint_secondary_button(canvas, x + rw - 82.0, l.adv_voice_y, 70.0, 26.0, "Save", st.hovered == Some(SetHit::ApplyVoiceSpec), dark);
                    st.hits.push(x + rw - 82.0, l.adv_voice_y, 70.0, 26.0, SetHit::ApplyVoiceSpec);

                    if let Some(uy) = l.adv_url_y {
                        canvas.draw_text("Server", x + 12.0, uy, 62.0, 26.0, TypeStyle::Caption, ink2, AlignH::Left, AlignV::Center, false);
                        paint_edit_frame(canvas, x + 76.0, uy, rw - 166.0, 26.0, dark);
                        paint_secondary_button(canvas, x + rw - 82.0, uy, 70.0, 26.0, "Apply", st.hovered == Some(SetHit::ApplyTtsServerUrl), dark);
                        st.hits.push(x + rw - 82.0, uy, 70.0, 26.0, SetHit::ApplyTtsServerUrl);
                    }
                }
            }
            SettingsTab::NotesUpdates => {
                header(canvas, x, &mut y, "Updates", dark);

                // One card: this version, and the page where new builds are listed.
                canvas.fill_round_rect(x, y, rw, 50.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text(&format!("Freefall for Windows v{}", st.update_status.current), x + 12.0, y + 12.0, rw - 140.0, 26.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_secondary_button(canvas, x + rw - 122.0, y + 12.0, 110.0, 26.0, "Releases…", st.hovered == Some(SetHit::OpenReleases), dark);
                st.hits.push(x + rw - 122.0, y + 12.0, 110.0, 26.0, SetHit::OpenReleases);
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
                        SetHit::ToggleProviderMenu => {
                            s.provider_menu = !s.provider_menu;
                            s.plan_model_menu = false;
                            resync = true;
                            notify = false;
                        }
                        SetHit::TogglePlanModelMenu => {
                            s.plan_model_menu = !s.plan_model_menu;
                            s.provider_menu = false;
                            resync = true;
                            notify = false;
                        }
                        SetHit::SelectPlanModel(id) => {
                            // An id Codex listed, or empty for Codex's own default.
                            let spec = format!("{}{id}", chatgpt_plan::SPEC);
                            s.settings.provider = spec.clone();
                            s.plan_model_menu = false;
                            populate_brain_fields(s);
                            resync = true;
                            s.key_note.clear();
                            s.brain_note = format!("Selected {spec}");
                        }
                        SetHit::DeciderType => {
                            // Shows the field; nothing changes until Apply.
                            s.decider_typing = true;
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
                                    s.decider_typing = which != 0;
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
                            s.provider_menu = false;
                            s.plan_model_menu = false;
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
                        SetHit::ToggleVoiceOn => {
                            s.settings.voice_on = !s.settings.voice_on;
                            // A Chinese interface that still has the first
                            // English voice: replies are Chinese, so speak them
                            // with a voice that can.
                            if s.settings.voice_on && super::i18n::is_chinese() && s.settings.tts_voice == DEFAULT_TTS_VOICE {
                                s.settings.tts_voice = VOICE_ZH.into();
                                populate_voice_fields(s);
                            }
                            s.speech_note.clear();
                        }
                        SetHit::ToggleVoiceMenu(menu) => {
                            s.voice_menu = if s.voice_menu == Some(menu) { None } else { Some(menu) };
                            resync = true;
                            notify = false;
                        }
                        SetHit::ToggleVoiceAdvanced => {
                            s.voice_adv = !s.voice_adv;
                            resync = true;
                            notify = false;
                        }
                        SetHit::SelectSttPreset(spec) => {
                            s.settings.stt = spec.clone();
                            populate_voice_fields(s);
                            s.voice_menu = None;
                            resync = true;
                            s.speech_note.clear();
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
                            s.speech_note.clear();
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
                            s.speech_note.clear();
                        }
                        SetHit::SelectTtsVoice(voice) => {
                            s.settings.tts_voice = voice.clone();
                            populate_voice_fields(s);
                            s.voice_menu = None;
                            resync = true;
                            s.speech_note.clear();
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
                            s.speech_note.clear();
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
                            // The typed fields count only while Advanced shows them.
                            if s.voice_adv {
                                let v_input = read_edit_string(s.voice_edit);
                                if !v_input.is_empty() {
                                    s.settings.tts_voice = v_input;
                                }
                                let u_input = read_edit_string(s.tts_url_edit);
                                if u_input.starts_with("http://") || u_input.starts_with("https://") {
                                    s.settings.tts_server_url = u_input;
                                }
                            }
                            let engine = s.settings.tts_engine.clone();
                            let voice = s.settings.tts_voice.clone();
                            let rate = s.settings.tts_rate.clone();
                            let url = s.settings.tts_server_url.clone();
                            let hwnd_raw = s.hwnd.0 as isize;
                            s.speech_note = format!("Speaking sample with {voice}…");
                            let sample = if voice.starts_with("zh-") {
                                "你好，我是 Freefall。之後的回覆會用這個聲音唸給你聽。"
                            } else {
                                "Hello, this is Freefall. Replies will be read to you in this voice."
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
                            refresh_codex_async(s.hwnd);
                            notify = false;
                        }
                        SetHit::UseChatGptPlan => {
                            // As upstream: `chatgpt:` = the model Codex itself defaults to.
                            s.settings.provider = chatgpt_plan::SPEC.into();
                            if !s.settings.decider_manual {
                                s.settings.decider = local_model::decider_for(chatgpt_plan::SPEC, KeyStore::default_store().has("openai"));
                            }
                            s.provider_menu = false;
                            populate_brain_fields(s);
                            resync = true;
                            s.key_note.clear();
                            s.brain_note = "Planning with your ChatGPT plan, through the Codex CLI. No API key needed.".into();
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
