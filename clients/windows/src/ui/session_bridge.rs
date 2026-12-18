//! Background session worker bridging the Windows GUI (`PostMessageW`) to
//! `freefall serve` over WebSocket using real `win::backends` (`WinCapture`,
//! `WinAx`, `WinInput`, `WinProbe`), `win::monitor`, and `draw` capabilities.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::backend::Backends;
use freefall_client_core::draw::parse_draw_line;
use freefall_client_core::lines::{self, Line};
use freefall_client_core::media::{self, MediaKind};
use freefall_client_core::plan::{self, Mapping};
use freefall_client_core::privacy::{self, AxNode, CaptureScope, FrameGuard, TargetBinding};
use freefall_client_core::protocol::brain::{
    ClockReport, DrawEvent, InputTextAppend, LiveActivity, LiveStart, LiveState, LiveTranscript,
    SafetyEvent,
};
use freefall_client_core::protocol::draw::{UI_CAPABILITIES, UiBrainEvent};
use freefall_client_core::protocol::{
    AxElements, AxResult, BrainEvent, ClientState, CommandResult, CommandResults, ConfirmReply,
    FrameMeta, InputNack, Mode, NackScope, Point, SessionCreate, TaskUpdated, WireCommand, encode,
    ev,
};
use freefall_client_core::safety::{self, Decision, InputArbiter};
use freefall_client_core::transport::{Incoming, Transport, WsTransport, loopback_addr};
use serde_json::json;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::dpapi_keys::{KeyStore, base_url_env_name, validate_base_url};
use super::state::CaptureScopeMode;

pub const WM_BRIDGE_EVENT: u32 = WM_APP + 202;

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub brain_url: String,
    pub mode: Mode,
    pub scope_mode: CaptureScopeMode,
    pub private_app: String,
    pub drive_consent: bool,
    pub confirm_risky: bool,
    pub drawing_on: bool,
    pub draw_visible: bool,
    pub auto_start_brain: bool,
    pub provider: String,
    /// The decision model (`--decider`); empty leaves the brain's own choice.
    pub decider: String,
    pub stt: String,
    pub stt_language: String,
    pub base_urls: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub enum UiToBridge {
    Connect(BridgeConfig),
    Disconnect,
    Ask { text: String, replay: bool },
    AudioPcm(Vec<u8>),
    /// `always`: with `approved`, stop asking from now on.
    ConfirmReply { confirm_id: String, approved: bool, always: bool },
    Stop { scope: NackScope },
    SetLive { on: bool, provider: String, speak: bool },
    DrawFeedback(DrawEvent),
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum BridgeToUi {
    Status { status: String, detail: String },
    SessionCreated { session: String, provider: String },
    Label { label: String, detail: Option<String> },
    Say(String),
    TaskUpdated(TaskUpdated),
    CommandDone { cmd_id: String, line: String, ok: bool, via: String },
    ClockReport(ClockReport),
    ConfirmRequest { confirm_id: String, cmd_id: Option<String>, summary: String, countdown_s: f64 },
    SafetyStarted(SafetyEvent),
    SafetyFinished(SafetyEvent),
    DrawLine { line: String, mapping: Option<Mapping>, element_rect: Option<[f64; 4]> },
    PointAt { x: f64, y: f64, label: String, mapping: Option<Mapping> },
    LiveState(LiveState),
    LiveTranscript(LiveTranscript),
    LiveActivity(LiveActivity),
    VoiceAudio(Vec<u8>),
    UserEscapeOnce,
    UserEscapeTwice,
    BrainNote(String),
    Error(String),
}

pub struct BridgeHandle {
    tx: Sender<UiToBridge>,
    inbox: Arc<Mutex<VecDeque<BridgeToUi>>>,
    _thread: std::thread::JoinHandle<()>,
}

impl BridgeHandle {
    pub fn spawn(notify_hwnd: HWND) -> Self {
        let (tx, rx) = channel();
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let inbox2 = inbox.clone();
        let hwnd_raw = notify_hwnd.0 as isize;
        let thread = std::thread::Builder::new()
            .name("freefall-bridge".into())
            .spawn(move || {
                worker_loop(rx, inbox2, hwnd_raw);
            })
            .expect("spawn bridge thread");
        Self {
            tx,
            inbox,
            _thread: thread,
        }
    }

    pub fn send(&self, msg: UiToBridge) {
        let _ = self.tx.send(msg);
    }

    pub fn drain(&self) -> Vec<BridgeToUi> {
        let mut guard = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }
}

fn push_ui(inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize, ev: BridgeToUi) {
    if let Ok(mut guard) = inbox.lock() {
        guard.push_back(ev);
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_BRIDGE_EVENT, WPARAM(0), LPARAM(0));
    }
}

struct ManagedBrain {
    child: Child,
}

impl Drop for ManagedBrain {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn find_python_for_brain() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = crate::brain::bundled_python(&exe) {
            return Some(p);
        }
        // Repo dev build: walk up looking for .venv\Scripts\python.exe or freefall\.venv\Scripts\python.exe
        let mut dir = exe.parent().map(PathBuf::from);
        while let Some(d) = dir {
            for candidate in [
                d.join(".venv").join("Scripts").join("python.exe"),
                d.join("freefall").join(".venv").join("Scripts").join("python.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            dir = d.parent().map(PathBuf::from);
        }
    }
    if let Ok(venv) = std::env::var("VIRTUAL_ENV") {
        let p = PathBuf::from(venv).join("Scripts").join("python.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir = Some(cwd);
        while let Some(d) = dir {
            for candidate in [
                d.join(".venv").join("Scripts").join("python.exe"),
                d.join("freefall").join(".venv").join("Scripts").join("python.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            dir = d.parent().map(PathBuf::from);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = Command::new("where.exe")
            .arg("python.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let p = PathBuf::from(line.trim());
                if p.is_file()
                    && !line.contains("WindowsApps")
                    && Command::new(&p)
                        .args(["-B", "-c", "import freefall"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output()
                        .is_ok_and(|r| r.status.success())
                {
                    return Some(p);
                }
            }
        }
    }
    None
}

type BrainFingerprint = (String, String, String, String, String, BTreeMap<String, String>, bool, u64);

fn brain_fingerprint(cfg: &BridgeConfig, ks: &KeyStore) -> BrainFingerprint {
    (
        cfg.brain_url.clone(),
        cfg.provider.clone(),
        cfg.decider.clone(),
        cfg.stt.clone(),
        cfg.stt_language.clone(),
        cfg.base_urls.clone(),
        cfg.auto_start_brain,
        ks.raw_bytes_hash(),
    )
}

fn ensure_brain_running(cfg: &BridgeConfig, inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) -> Result<Option<ManagedBrain>, String> {
    let addr: SocketAddr = loopback_addr(&cfg.brain_url)?;
    if crate::brain::listening(addr) {
        return Ok(None);
    }
    if !cfg.auto_start_brain {
        return Err(format!("No brain listening at {}", cfg.brain_url));
    }
    let Some(python) = find_python_for_brain() else {
        return Err("Cannot find bundled or .venv Python to start `freefall serve`.".into());
    };
    let mut cmd = Command::new(&python);
    cmd.args(["-I", "-B", "-m", "freefall.cli", "serve", "--host"])
        .arg(addr.ip().to_string())
        .arg("--port")
        .arg(addr.port().to_string())
        .env("FREEFALL_EXIT_WITH_APP", "1")
        .env_remove(super::owner::OWNER_TOKEN_ENV)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // FREEFALL_BRAIN_LOG=<file>: keep what the brain prints (its turns and
    // the safety gate's reasons) for diagnosis. Off unless set.
    if let Some(path) = std::env::var_os("FREEFALL_BRAIN_LOG")
        && let Ok(file) = std::fs::File::create(&path)
        && let Ok(copy) = file.try_clone()
    {
        cmd.stdout(Stdio::from(file)).stderr(Stdio::from(copy));
    }
    if !cfg.provider.is_empty() {
        cmd.arg("--provider").arg(&cfg.provider);
    }
    if !cfg.decider.is_empty() {
        cmd.arg("--decider").arg(&cfg.decider);
    }
    if !cfg.stt.is_empty() {
        cmd.arg("--stt").arg(&cfg.stt);
    }
    if !cfg.stt_language.is_empty() {
        cmd.arg("--stt-language").arg(&cfg.stt_language);
    }
    if cfg.stt.starts_with("groq:") && !cfg.base_urls.contains_key("groq") {
        cmd.env("FREEFALL_GROQ_BASE_URL", "https://api.groq.com/openai/v1");
    }
    for (vendor, raw_url) in &cfg.base_urls {
        let clean = validate_base_url(raw_url)?;
        if !clean.is_empty() {
            cmd.env(base_url_env_name(vendor), clean);
        }
    }
    // A fresh token per app run: only this app can then turn Drive on.
    if let Some(token) = super::owner::token() {
        cmd.env(super::owner::OWNER_TOKEN_ENV, token);
    }
    let injected = KeyStore::default_store().env_vars();
    let app_key_names: Vec<String> = injected.iter().map(|(k, _)| k.clone()).collect();
    if !app_key_names.is_empty() {
        cmd.env("FREEFALL_APP_KEYS", app_key_names.join(","));
    }
    for (k, v) in injected {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot start brain: {e}"))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("brain exited early ({st})"));
        }
        if crate::brain::listening(addr) {
            push_ui(inbox, hwnd_raw, BridgeToUi::BrainNote("Started local brain.".into()));
            return Ok(Some(ManagedBrain { child }));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let _ = child.kill();
    Err("brain did not listen within 20 s".into())
}

struct ActiveSession {
    ws: WsTransport,
    backends: Backends,
    monitor: Option<crate::win::monitor::Monitor>,
    scope: CaptureScope,
    cfg: BridgeConfig,
    guard: FrameGuard,
    arbiter: InputArbiter,
    /// Until then the user's own mouse and keys are not a takeover: a
    /// confirmation is on screen (the agent is waiting, not acting) or was
    /// just answered. See `poll_monitor`.
    confirm_grace_until: Option<Instant>,
    session_id: Option<String>,
    seq: u32,
    ids: u64,
    started: Instant,
    frames: VecDeque<(u32, Mapping)>,
    tables: VecDeque<(String, Vec<freefall_protocol::AxElement>)>,
    last_table: Option<(Vec<freefall_protocol::AxElement>, [u32; 2])>,
    table_serial: u32,
    stopped: bool,
    busy: bool,
    /// The last command this client ran: a focus report names it, so the
    /// brain can tell a report read before a focus-moving line from one after.
    last_cmd: Option<String>,
    live_on: bool,
    /// Live mode's open microphone: its sound goes to the live model as it is
    /// recorded, as the Mac app does (`sendAudio`, no `input.audio.end`).
    /// Without it Live saw the screen and never heard the user.
    live_mic: Option<super::audio_win::MicRecorder>,
    live_mic_failed: bool,
    last_capture: Instant,
    last_state: Instant,
}

impl ActiveSession {
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn send_json(&mut self, kind: &str, data: &impl serde::Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session_id.as_deref(), self.now(), self.ids, data);
        self.ws.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.scope.binding()
    }

    fn connect(cfg: BridgeConfig) -> Result<Self, String> {
        crate::win::init()?;
        let target = if cfg.scope_mode == CaptureScopeMode::App && !cfg.private_app.is_empty() {
            Some(crate::win::find_target(&cfg.private_app)?)
        } else {
            None
        };
        let scope = match target {
            Some(binding) => {
                let d = super::app_picker::list_displays().into_iter().next().map(|d| d.id).unwrap_or(1);
                CaptureScope::Private {
                    name: cfg.private_app.clone(),
                    binding,
                    display: d,
                }
            }
            None => CaptureScope::FullScreen { display: 1 },
        };
        // Where a (re)connect spends its time, with FREEFALL_UI_DEBUG set.
        let t0 = Instant::now();
        let backends = crate::win::backends(target, cfg.mode == Mode::Background)?;
        let t_backends = t0.elapsed();
        let monitor = crate::win::monitor::Monitor::start().ok();
        let t_monitor = t0.elapsed();
        let ws = WsTransport::connect(&cfg.brain_url, Duration::from_secs(5))?;
        if std::env::var_os("FREEFALL_UI_DEBUG").is_some() {
            eprintln!("connect timing: backends {:?}, input monitor {:?}, websocket {:?}", t_backends, t_monitor - t_backends, t0.elapsed() - t_monitor);
        }
        let guard = FrameGuard::new(&scope);

        let mut s = Self {
            ws,
            backends,
            monitor,
            scope,
            cfg,
            guard,
            arbiter: InputArbiter::new(),
            confirm_grace_until: None,
            session_id: None,
            seq: 0,
            ids: 0,
            started: Instant::now(),
            frames: VecDeque::new(),
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            stopped: false,
            busy: false,
            last_cmd: None,
            live_on: false,
            live_mic: None,
            live_mic_failed: false,
            last_capture: Instant::now() - Duration::from_secs(5),
            last_state: Instant::now() - Duration::from_secs(5),
        };
        s.send_create()?;
        Ok(s)
    }

    fn send_create(&mut self) -> Result<(), String> {
        let mut modes = vec![Mode::DryRun, Mode::Guide];
        if self.cfg.drive_consent {
            modes.push(Mode::Drive);
        }
        if self.binding().is_some() {
            modes.push(Mode::Background);
        }
        let target_app = match &self.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut caps: Vec<String> = UI_CAPABILITIES.iter().map(|s| s.to_string()).collect();
        if target_app.is_none() {
            caps.retain(|c| c != "ax.elements");
        }
        // This client runs `open "Name"` itself (win::launch).
        caps.push("open".to_string());
        if !self.cfg.drawing_on {
            caps.retain(|c| c != "draw" && c != "draw.visible");
        } else if !self.cfg.draw_visible {
            caps.retain(|c| c != "draw.visible");
        }
        let displays = self.backends.capture.displays();
        let create = SessionCreate {
            client: crate::CLIENT_NAME.to_string(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.backends.input.name().into()
            },
            target_app,
            capabilities: caps,
            drive_consent: Some(self.cfg.drive_consent),
            platform: Some("windows".into()),
        };
        // Prove this is the app that started the brain: without it the brain
        // refuses Drive for every client (and closed the session when the
        // saved mode was Drive).
        let mut create = serde_json::to_value(&create).map_err(|e| e.to_string())?;
        // The Safety switch "Ask before sending, deleting, paying or
        // passwords". The brain lets only the app that started it (the owner
        // proof below) turn the asking off; quit and close shortcuts still
        // ask and deny rules still apply (safety/gate.py).
        if let Some(obj) = create.as_object_mut() {
            obj.insert("confirmations".into(), json!(self.cfg.confirm_risky));
        }
        if let (Some((nonce, proof)), Some(obj)) = (super::owner::proof(), create.as_object_mut()) {
            obj.insert("owner_nonce".into(), json!(nonce));
            obj.insert("owner_proof".into(), json!(proof));
        }
        self.send_json(ev::SESSION_CREATE, &create)
    }

    fn capture_once(&mut self) -> Result<(), String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(());
        }
        self.backends.capture.refresh();
        let display = self.scope.display();
        let Some(bounds) = self.backends.capture.display_bounds(display) else {
            return Ok(());
        };
        let windows = self.backends.capture.windows();
        let Ok(plan) = privacy::plan_capture(&self.scope, bounds, &windows) else {
            return Ok(());
        };
        let captured = self.now();
        let Ok(frame) = self.backends.capture.grab(display, &plan) else {
            return Ok(());
        };
        if !self.guard.allow(frame.owner, self.backends.probe.as_ref()) {
            return Ok(());
        }
        self.seq += 1;
        let seq = self.seq;
        let size = [frame.width, frame.height];
        self.ws.send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send_json(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > 96 {
            self.frames.pop_front();
        }
        if let Some(target) = self.binding()
            && let Ok(tree) = self.backends.ax.tree(target, plan.region, size)
        {
            let (elements, truncated) = privacy::element_table(&tree, target, size);
            self.table_serial += 1;
            let table = format!("t{}", self.table_serial);
            self.tables.push_back((table.clone(), elements.clone()));
            while self.tables.len() > 96 {
                self.tables.pop_front();
            }
            self.last_table = Some((elements.clone(), size));
            let _ = self.send_json(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: Some(elements),
                    truncated: truncated.then_some(true),
                    unchanged: None,
                },
            );
        }
        Ok(())
    }

    fn send_client_state(&mut self) {
        let ptr = super::overlay::current_pointer();
        let held = self.backends.input.held();
        let front = match &self.scope {
            CaptureScope::Private { name, binding, .. } => {
                let windows = self.backends.capture.windows();
                let top = windows.first().map(|w| w.owner.pid);
                (top == Some(binding.pid)).then_some(name.clone())
            }
            CaptureScope::FullScreen { .. } => None,
        };
        // What Space or Return would press, and what typed text goes into:
        // the element with keyboard focus (its role and name, never its
        // value). Without this report the safety gate cannot tell a document
        // from a Send button, so it asked before every Return and before any
        // typed text with a space in it. The command id is read first: a
        // report read before a later focus-moving line is stale.
        let after_cmd = self.last_cmd.clone();
        let only_pid = match &self.scope {
            CaptureScope::Private { binding, .. } => Some(binding.pid),
            CaptureScope::FullScreen { .. } => None,
        };
        let focus = crate::win::ax::focused(only_pid);
        if std::env::var_os("FREEFALL_UI_DEBUG").is_some() {
            // The role only: a title is app text and stays out of logs.
            eprintln!("focus report: {:?} after {:?}", focus.as_ref().map(|f| f.0.as_str()), after_cmd);
        }
        // The program the keys go to, as `win.<program name>` (win.notepad):
        // the gate lets a plain Return run in a document of a known editor.
        let program = focus.as_ref().and_then(|f| crate::win::probe::image_path(f.2)).map(|p| {
            let file = p.rsplit(['\\', '/']).next().unwrap_or(&p).to_lowercase();
            format!("win.{}", file.strip_suffix(".exe").unwrap_or(&file))
        });
        // In whole-screen scope, name the app in front by its program (never
        // by its window title, which is the app's own text): "notepad",
        // "calculatorapp". A model that is told what is in front does not open
        // the same app again on every turn.
        let front = front.or_else(|| {
            program.as_ref().map(|p| p.trim_start_matches("win.").to_string()).filter(|p| !p.is_empty())
        });
        let state = ClientState {
            held,
            frontmost_app: front,
            pointer: Point { x: ptr[0], y: ptr[1] },
            drive_consent: Some(self.cfg.drive_consent),
        };
        let Ok(mut state) = serde_json::to_value(&state) else {
            return;
        };
        if let (Some((role, title, _)), Some(obj)) = (focus, state.as_object_mut()) {
            if let Some(program) = program {
                obj.insert("frontmost_bundle".into(), json!(program));
            }
            let mut f = json!({ "role": role, "title": title });
            if let Some(id) = after_cmd {
                f["after_cmd"] = json!(id);
            }
            obj.insert("ax_focus".into(), f);
        }
        let _ = self.send_json(ev::CLIENT_STATE, &state);
    }

    fn poll_monitor(&mut self, inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) {
        let Some(ref mut mon) = self.monitor else {
            return;
        };
        for ev in mon.drain() {
            if let freefall_client_core::safety::UserEventKind::KeyDown { escape: true } = ev.kind
                && ev.tag != freefall_client_core::safety::EVENT_TAG
            {
                push_ui(inbox, hwnd_raw, BridgeToUi::UserEscapeOnce);
            }
            // Takeover (the user's own input cancels the task) is for Drive
            // mode only, where the agent is using the real mouse and
            // keyboard. In the other modes the user keeps working: here any
            // key or pointer event during a task used to cancel it, including
            // letting go of the Enter key that submitted it. Esc twice still
            // stops in every mode.
            // Not while a confirmation is asked or was just answered: the
            // agent is waiting for the user there, and moving the pointer to
            // press Allow cancelled the very task being allowed. Esc twice
            // (below) still stops everything.
            let confirming = self.confirm_grace_until.is_some_and(|t| Instant::now() < t);
            let takeover = self.busy && self.cfg.mode == Mode::Drive && !confirming;
            match self.arbiter.observe(ev, takeover) {
                Decision::Ignore => {}
                Decision::Interrupt => {
                    let released = self.backends.input.let_go().unwrap_or_default();
                    let _ = self.send_json(
                        ev::INPUT_NACK,
                        &InputNack {
                            scope: NackScope::UserInput,
                            cmd_ids: Vec::new(),
                            released,
                        },
                    );
                }
                Decision::KillAll => {
                    self.stopped = true;
                    let released = self.backends.input.let_go().unwrap_or_default();
                    let _ = self.send_json(
                        ev::INPUT_NACK,
                        &InputNack {
                            scope: NackScope::Escape,
                            cmd_ids: Vec::new(),
                            released,
                        },
                    );
                    push_ui(inbox, hwnd_raw, BridgeToUi::UserEscapeTwice);
                }
            }
        }
    }

    /// Same rules as `Session::run_element` in the client core: the element
    /// is re-read and must be unchanged, a disabled one is refused, and
    /// Background mode never takes the foreground.
    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<serde_json::Value, String> {
        use freefall_client_core::backend::AxAction;
        let target = self.binding().ok_or("no_target_app")?;
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => return Err("bad_command: not an element line".into()),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table).ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(n)).cloned().ok_or("stale_target")?;
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree = self.backends.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &freefall_protocol::AxElement| {
            e.role == el.role
                && (e.title.as_ref(), e.label.as_ref(), e.placeholder.as_ref(), e.id.as_ref())
                    == (el.title.as_ref(), el.label.as_ref(), el.placeholder.as_ref(), el.id.as_ref())
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        let current = now.into_iter().find(same).ok_or("stale_target")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => return Err("bad_command: not an element line".into()),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let via = self.backends.ax.act(target, &current, &action)?;
        Ok(json!({ "via": via, "element": read_back }))
    }

    fn run_command(&mut self, c: &WireCommand, inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) -> CommandResult {
        let at = self.now();
        // 1. Check draw commands first
        if let Ok(Some(dc)) = parse_draw_line(&c.line) {
            if !self.cfg.drawing_on {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some("draw_paused".into()),
                    observed: None,
                };
            }
            let seq = c.frame_seq.or(c.seq);
            let mapping = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m));
            let element_rect = c.element.as_ref().and_then(|er| {
                self.tables
                    .iter()
                    .find(|(t, _)| *t == er.table)
                    .and_then(|(_, els)| els.iter().find(|e| e.n == Some(er.n)))
                    .map(|el| {
                        if let Some(m) = mapping {
                            let p0 = m.to_global(el.x, el.y).unwrap_or((el.x as f64, el.y as f64));
                            let sx = m.region[2] / m.frame[0].max(1) as f64;
                            let sy = m.region[3] / m.frame[1].max(1) as f64;
                            [p0.0, p0.1, el.w as f64 * sx, el.h as f64 * sy]
                        } else {
                            [el.x as f64, el.y as f64, el.w as f64, el.h as f64]
                        }
                    })
            });
            let _ = dc;
            push_ui(
                inbox,
                hwnd_raw,
                BridgeToUi::DrawLine {
                    line: c.line.clone(),
                    mapping,
                    element_rect,
                },
            );
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "overlay" })),
            };
        }

        // 2. Normal computer-use command
        if self.stopped {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some("stopped by the user".into()),
                observed: None,
            };
        }
        let line = match lines::parse(&c.line) {
            Ok(l) => l,
            Err(e) => {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(format!("bad_command: {e}")),
                    observed: None,
                };
            }
        };
        if let Line::NoInput { ref verb } = line {
            if verb == "point" {
                let seq = c.frame_seq.or(c.seq);
                let mapping = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m));
                if let Some((px, py)) = parse_point_coords(&c.line) {
                    push_ui(
                        inbox,
                        hwnd_raw,
                        BridgeToUi::PointAt {
                            x: px,
                            y: py,
                            label: String::new(),
                            mapping,
                        },
                    );
                }
            }
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "noop" })),
            };
        }
        if let Line::Wait { ms } = line {
            std::thread::sleep(Duration::from_millis(ms.min(10_000)));
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at: self.now(),
                error: None,
                observed: Some(json!({ "via": "noop" })),
            };
        }

        let target = self.binding();
        if let Err(e) = safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some()) {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(e),
                observed: None,
            };
        }

        // `open "Name"`: this client starts the app itself, as the Mac app
        // does. A session sharing one app opens only that app.
        if let Line::Open { target: ref what } = line {
            let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
            let outcome = if let CaptureScope::Private { name, .. } = &self.scope
                && app(what) != app(name)
            {
                Err("off_target_app".to_string())
            } else if self.cfg.mode == Mode::DryRun {
                Ok(json!({ "via": "dry-run", "planned": ["open"] }))
            } else {
                crate::win::launch::open(what)
            };
            let at = self.now();
            return match outcome {
                Ok(observed) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: true,
                    at,
                    error: None,
                    observed: Some(observed),
                },
                Err(error) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(error),
                    observed: None,
                },
            };
        }

        // Element lines (`press #2`, `type #1 "text"`, `focus #1`) act on the
        // accessibility element, not on coordinates. This bridge used to send
        // them to the coordinate planner, which posted nothing useful and
        // still answered "ok": the task looked done and nothing had happened.
        if line.is_element() {
            let outcome = self.run_element(c, &line);
            if let Err(ref e) = outcome {
                eprintln!("element command refused: {} -> {e}", c.line);
            }
            let at = self.now();
            return match outcome {
                Ok(observed) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: true,
                    at,
                    error: None,
                    observed: Some(observed),
                },
                Err(error) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(error),
                    observed: None,
                },
            };
        }

        if self.cfg.mode == Mode::DryRun {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "dry-run" })),
            };
        }

        let seq = c.frame_seq.or(c.seq);
        let Some(mapping) = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m)) else {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some("no_frame_mapping".into()),
                observed: None,
            };
        };
        let events = match plan::plan(&line, &mapping) {
            Ok(ev) => ev,
            Err(e) => {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(e),
                    observed: None,
                };
            }
        };
        let posted = self.backends.input.post(&events, self.cfg.mode, target);
        if posted.is_ok() {
            // Posted keys are still in the system's queue: the app shows them a
            // moment later. Report the line as done only once they have
            // landed, or the next screenshot shows half the text and the model
            // types it again.
            let ms = (120 + 6 * events.len() as u64).min(700);
            std::thread::sleep(Duration::from_millis(ms));
        }
        match posted {
            Ok(via) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at: self.now(),
                error: None,
                observed: Some(json!({ "via": via })),
            },
            Err(e) => {
                let _ = self.backends.input.let_go();
                CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at: self.now(),
                    error: Some(e),
                    observed: None,
                }
            }
        }
    }
}

fn parse_point_coords(line: &str) -> Option<(f64, f64)> {
    let mut parts = line.split_whitespace();
    let _verb = parts.next()?;
    let x: f64 = parts.next()?.trim_end_matches(',').parse().ok()?;
    let y: f64 = parts.next()?.trim_end_matches(',').parse().ok()?;
    Some((x, y))
}

fn worker_loop(rx: Receiver<UiToBridge>, inbox: Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) {
    let mut managed_brain: Option<ManagedBrain> = None;
    let mut last_brain_fp: Option<BrainFingerprint> = None;
    let mut active: Option<ActiveSession> = None;

    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                UiToBridge::Shutdown => return,
                UiToBridge::Disconnect => {
                    active = None;
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "off".into(), detail: String::new() });
                }
                UiToBridge::Connect(cfg) => {
                    let t_connect = Instant::now();
                    active = None;
                    let t_dropped = t_connect.elapsed();
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "connecting".into(), detail: String::new() });
                    let fp = brain_fingerprint(&cfg, &KeyStore::default_store());
                    if let Some(ref mut mb) = managed_brain {
                        let exited = mb.child.try_wait().ok().flatten().is_some();
                        if exited || last_brain_fp.as_ref() != Some(&fp) {
                            managed_brain = None;
                            std::thread::sleep(Duration::from_millis(180));
                        }
                    }
                    if managed_brain.is_none() {
                        match ensure_brain_running(&cfg, &inbox, hwnd_raw) {
                            Ok(mb) => {
                                managed_brain = mb;
                                last_brain_fp = Some(fp);
                            }
                            Err(e) => {
                                last_brain_fp = None;
                                push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "unreachable".into(), detail: e.clone() });
                                push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                                continue;
                            }
                        }
                    }
                    let t_brain = t_connect.elapsed();
                    let connected = ActiveSession::connect(cfg);
                    if std::env::var_os("FREEFALL_UI_DEBUG").is_some() {
                        eprintln!("reconnect timing: old session closed {:?}, brain ready {:?}, total {:?}", t_dropped, t_brain - t_dropped, t_connect.elapsed());
                    }
                    match connected {
                        Ok(s) => active = Some(s),
                        Err(e) => {
                            push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "unreachable".into(), detail: e.clone() });
                            push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                        }
                    }
                }
                UiToBridge::Ask { text, replay } => {
                    if let Some(ref mut s) = active {
                        s.stopped = false;
                        let _ = s.capture_once();
                        let _ = s.send_json(
                            ev::INPUT_TEXT_APPEND,
                            &InputTextAppend {
                                text,
                                replay: replay.then_some(true),
                                routine_only: None,
                            },
                        );
                    } else {
                        push_ui(&inbox, hwnd_raw, BridgeToUi::Error("Not connected to brain.".into()));
                    }
                }
                UiToBridge::AudioPcm(pcm) => {
                    if let Some(ref mut s) = active {
                        let _ = s.capture_once();
                        s.seq += 1;
                        let seq = s.seq;
                        let _ = s.ws.send_binary(media::encode(MediaKind::AudioIn, s.now(), seq, &pcm));
                        let _ = s.send_json(ev::INPUT_AUDIO_END, &json!({}));
                    }
                }
                UiToBridge::ConfirmReply { confirm_id, approved, always } => {
                    if let Some(ref mut s) = active {
                        // Answered: a moment more, for the pointer leaving the
                        // button and the click being let go.
                        s.confirm_grace_until = Some(Instant::now() + Duration::from_millis(1500));
                        if approved && always {
                            // The brain stops asking now; the next session.create says the same.
                            s.cfg.confirm_risky = false;
                            let _ = s.send_json(ev::CONFIRM_REPLY, &json!({"confirm_id": confirm_id, "approved": true, "always": true}));
                        } else {
                            let _ = s.send_json(ev::CONFIRM_REPLY, &ConfirmReply { confirm_id, approved });
                        }
                    }
                }
                UiToBridge::Stop { scope } => {
                    if let Some(ref mut s) = active {
                        s.stopped = true;
                        let released = s.backends.input.let_go().unwrap_or_default();
                        let _ = s.send_json(
                            ev::INPUT_NACK,
                            &InputNack {
                                scope,
                                cmd_ids: Vec::new(),
                                released,
                            },
                        );
                    }
                }
                UiToBridge::SetLive { on, provider, speak } => {
                    if let Some(ref mut s) = active {
                        s.live_on = on;
                        if on {
                            // A stop (Esc, or the user taking the mouse back) leaves the
                            // session stopped: no screen is captured and commands are
                            // refused until the next request. A typed or spoken request
                            // cleared that; switching Live on did not, so Live started
                            // again saw the screen as it was at the stop and could not act.
                            s.stopped = false;
                            let _ = s.capture_once();
                            let _ = s.send_json(
                                ev::LIVE_START,
                                &LiveStart {
                                    provider: (!provider.is_empty()).then_some(provider),
                                    speak: Some(speak),
                                },
                            );
                        } else {
                            let _ = s.send_json(ev::LIVE_STOP, &json!({}));
                        }
                    }
                }
                UiToBridge::DrawFeedback(ev_draw) => {
                    if let Some(ref mut s) = active {
                        let _ = s.send_json(ev::DRAW_EVENT, &ev_draw);
                    }
                }
            }
        }

        if let Some(ref mut s) = active {
            s.poll_monitor(&inbox, hwnd_raw);
            if s.live_on {
                if s.live_mic.is_none() && !s.live_mic_failed {
                    match super::audio_win::MicRecorder::start() {
                        Ok(m) => s.live_mic = Some(m),
                        Err(e) => {
                            s.live_mic_failed = true; // said once, not every pass
                            push_ui(&inbox, hwnd_raw, BridgeToUi::Error(format!("Live cannot hear you: {e}")));
                        }
                    }
                }
                // 100 ms pieces of PCM16 at 24 kHz, whole samples only.
                let pcm = s.live_mic.as_ref().and_then(|m| {
                    let mut buf = m.samples.lock().unwrap_or_else(|e| e.into_inner());
                    (buf.len() >= 4800).then(|| {
                        let even = buf.len() & !1;
                        buf.drain(..even).collect::<Vec<u8>>()
                    })
                });
                if let Some(pcm) = pcm {
                    s.seq += 1;
                    let seq = s.seq;
                    let _ = s.ws.send_binary(media::encode(MediaKind::AudioIn, s.now(), seq, &pcm));
                }
            } else {
                s.live_mic_failed = false;
                if let Some(m) = s.live_mic.take() {
                    let _ = m.stop();
                }
            }
            if s.last_state.elapsed() >= Duration::from_millis(500) {
                s.last_state = Instant::now();
                s.send_client_state();
            }
            let cap_interval = if s.busy || s.live_on {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(2)
            };
            if s.last_capture.elapsed() >= cap_interval {
                s.last_capture = Instant::now();
                let _ = s.capture_once();
            }

            match s.ws.recv(Duration::from_millis(25)) {
                Ok(None) => {}
                Ok(Some(Incoming::Closed)) => {
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "off".into(), detail: "Brain closed session".into() });
                    active = None;
                }
                Ok(Some(Incoming::Binary(bytes))) => {
                    if let Ok((kind, _, _, payload)) = media::decode(&bytes)
                        && kind == MediaKind::VoiceOut
                    {
                        push_ui(&inbox, hwnd_raw, BridgeToUi::VoiceAudio(payload.to_vec()));
                    }
                }
                Ok(Some(Incoming::Text(text))) => {
                    if let Ok(Some(ui_ev)) = UiBrainEvent::parse(&text) {
                        match ui_ev {
                            UiBrainEvent::SafetyStarted(ev) => push_ui(&inbox, hwnd_raw, BridgeToUi::SafetyStarted(ev)),
                            UiBrainEvent::SafetyFinished(ev) => push_ui(&inbox, hwnd_raw, BridgeToUi::SafetyFinished(ev)),
                            UiBrainEvent::ClockReport(cr) => push_ui(&inbox, hwnd_raw, BridgeToUi::ClockReport(cr)),
                            UiBrainEvent::LiveState(ls) => {
                                s.live_on = ls.on;
                                push_ui(&inbox, hwnd_raw, BridgeToUi::LiveState(ls));
                            }
                            UiBrainEvent::LiveTranscript(lt) => push_ui(&inbox, hwnd_raw, BridgeToUi::LiveTranscript(lt)),
                            UiBrainEvent::LiveActivity(la) => push_ui(&inbox, hwnd_raw, BridgeToUi::LiveActivity(la)),
                            UiBrainEvent::InkDraw(_) => {}
                        }
                        continue;
                    }
                    if let Ok(ev) = BrainEvent::parse(&text) {
                        match ev {
                            BrainEvent::SessionCreated(c) => {
                                s.session_id = Some(c.session.clone());
                                let _ = s.capture_once();
                                push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "connected".into(), detail: String::new() });
                                push_ui(&inbox, hwnd_raw, BridgeToUi::SessionCreated {
                                    session: c.session,
                                    provider: c.provider.unwrap_or_default(),
                                });
                            }
                            BrainEvent::Label(l) => {
                                s.busy = matches!(l.label.as_str(), "Working");
                                push_ui(&inbox, hwnd_raw, BridgeToUi::Label { label: l.label, detail: l.detail });
                            }
                            BrainEvent::Say(say) => push_ui(&inbox, hwnd_raw, BridgeToUi::Say(say.text)),
                            BrainEvent::Error(e) => push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e.message)),
                            BrainEvent::TaskUpdated(t) => push_ui(&inbox, hwnd_raw, BridgeToUi::TaskUpdated(t)),
                            BrainEvent::ConfirmRequest(r) => {
                                eprintln!("confirmation asked: {}", r.summary);
                                // For the countdown and a little after, so the rule
                                // comes back by itself when nobody answers.
                                s.confirm_grace_until = Some(Instant::now() + Duration::from_secs_f64(r.countdown_s.clamp(1.0, 600.0) + 2.0));
                                push_ui(&inbox, hwnd_raw, BridgeToUi::ConfirmRequest {
                                    confirm_id: r.confirm_id,
                                    cmd_id: r.cmd_id,
                                    summary: r.summary,
                                    countdown_s: r.countdown_s,
                                });
                            }
                            BrainEvent::AxQuery(q) => {
                                let (elements, frame) = match (s.binding(), s.frames.back().map(|(_, m)| *m)) {
                                    (Some(target), Some(m)) => {
                                        let tree: Vec<AxNode> = s.backends.ax.tree(target, m.region, m.frame).unwrap_or_default();
                                        (privacy::element_table(&tree, target, m.frame).0, Some(m.frame))
                                    }
                                    _ => (Vec::new(), None),
                                };
                                let app = match &s.scope {
                                    CaptureScope::Private { name, .. } => Some(name.clone()),
                                    CaptureScope::FullScreen { .. } => None,
                                };
                                let _ = s.send_json(ev::AX_RESULT, &AxResult { query_id: q.query_id, app, elements, frame });
                            }
                            BrainEvent::Commands(batch) => {
                                let mut results = Vec::with_capacity(batch.cmds.len());
                                for cmd in batch.cmds {
                                    let r = s.run_command(&cmd, &inbox, hwnd_raw);
                                    s.last_cmd = Some(cmd.cmd_id.clone());
                                    let via = r.observed.as_ref().and_then(|o| o["via"].as_str()).unwrap_or("").to_string();
                                    push_ui(&inbox, hwnd_raw, BridgeToUi::CommandDone {
                                        cmd_id: cmd.cmd_id.clone(),
                                        line: cmd.line.clone(),
                                        ok: r.ok,
                                        via,
                                    });
                                    results.push(r);
                                }
                                let _ = s.send_json(ev::COMMAND_RESULTS, &CommandResults { results });
                            }
                            BrainEvent::Other(_) => {}
                        }
                    }
                }
                Err(e) => {
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Status { status: "unreachable".into(), detail: e.clone() });
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                    active = None;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
