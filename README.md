# Freefall for Windows · GPU edition

**Say what you want; it works your Windows PC for you — and the model can run on your own GPU.**

A voice and screen computer-use agent for Windows 10/11. Hold a key, say "open Notepad and write a shopping list", and a companion on screen opens the app and types. This is a Windows edition of [Freefall](https://github.com/walidboulanouar/freefall), the open-source alternative to OpenAI Skydive.

> **Early preview.** It works on the machine it was built on; see [What is tested](#what-is-tested) for exactly what has and has not been checked.

<p align="center">
  <img src="assets/windows-companion-states.png" alt="The companion in its seven states: idle, listening, thinking, working, paused, error, done." width="820">
</p>

## What this edition adds

| | |
|---|---|
| **Runs on your GPU, one click** | Settings → Models → **Install** sets up [Ollama](https://ollama.com) if it is missing, downloads open vision models (Qwen3-VL), and switches Freefall to them. Two set-ups: **Fast** (8B) and **Accurate** (a 32B planner with the 8B model deciding, both on the GPU at once). Screens then never leave your PC. |
| **Or any cloud model** | OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek and others. Keys are encrypted on the PC (Windows DPAPI) and handed only to the local brain. |
| **Opens and switches apps natively** | `open "Notepad"` starts an app, switches to it if it is already running, or opens a document by file name. No hunting through the Start menu with screenshots. |
| **Asks only when it matters** | A confirmation appears before sending, deleting, paying, entering a password, or quitting and closing. Ordinary typing and clicking run without interruption. |
| **Hold to talk** | Hold `Ctrl+Space`, speak, release. Chinese and English both work. |
| **Native and small** | The client is Rust with Direct2D: one 2.6 MB program, no browser runtime. |

<p align="center">
  <img src="assets/windows-settings-models.png" alt="Settings, Models page: Run on this PC, Cloud model, API keys." width="620">
</p>

## Install (from source)

You need Windows 10/11, [Python 3.11 or later](https://www.python.org/downloads/windows/), and [Rust](https://rustup.rs/) with the MSVC toolchain.

```powershell
git clone <this repository's URL> freefall-windows
cd freefall-windows

# 1. The brain (Python)
python -m venv .venv
.\.venv\Scripts\pip install -e .

# 2. The Windows client (Rust)
cd clients
cargo build --release --locked -p freefall-windows
cd ..

# 3. Start it
.\clients\target\release\freefall-ui.exe
```

Freefall appears in the system tray. Then choose where the model runs:

- **On your GPU:** Settings → Models → **Install Fast (8B)** (6 GB) or **Install Accurate (32B)** (26 GB).
- **In the cloud:** Settings → Models → pick a provider, paste its key, **Save key**.

Voice needs a speech-to-text model: Settings → Voice & Shortcuts.

## Use it

- `Ctrl+Shift+Space` opens the ask window; type a request and press Enter.
- Hold `Ctrl+Space` to speak a request instead.
- Press `Esc` twice to stop everything, at any time.

Modes, in the ask window:

| Mode | What it does |
|---|---|
| Dry-run | Plans and shows the steps; touches nothing. |
| Background | Works inside one app; your pointer stays put. |
| Drive | Uses your real mouse and keyboard. |
| Guide | Shows you where to click; you do it. |

## Local or cloud: what to expect

Two local set-ups, both open models on your GPU:

| Set-up | Models | GPU memory | Download |
|---|---|---|---|
| **Fast** | Qwen3-VL 8B plans and decides | about 7 GB | 6 GB |
| **Accurate** | Qwen3-VL 32B plans, the 8B model decides, both loaded at once | about 33 GB | 26 GB |

Measured on the development machine (NVIDIA GPU with 64 GB, Windows 11):

| | Fast (8B) | Accurate (32B + 8B) | Cloud (Claude Haiku 5.5 + GPT decision model) |
|---|---|---|---|
| One screenshot question, model already loaded | about 1 s, 54 tokens/s | about 3 s, 14 tokens/s | — |
| "Open Calculator", from request to done (planning only) | 2.4 s | 2.4 s | about 6 s |
| "Open Notepad and replace everything with a sentence", really carried out | not yet re-measured | not yet measured | 5–8 s |

A local model answers a simple request faster than the cloud, costs nothing per task, and keeps every screenshot on the PC. The cloud model is the one that has been run end to end on multi-step tasks so far. You can switch at any time.
## What leaves your computer

- **Local model:** nothing. Screenshots, the element list and your request stay on the PC.
- **Cloud model:** screenshots of the screen (or of one app, in Private mode) and your request go to the provider you picked. Password fields are never read.
- **Voice:** with a cloud speech-to-text model, the recording of your request goes to that provider.
- The ask window and the companion are hidden from screenshots by default, so the model does not see or click them.

## Safety

- Confirmations before send, delete, pay, password entry, quit and close cannot be turned off by a model's answer; the rules run in the brain, in order, on every command.
- Drive mode is off until you allow it in Settings → Safety.
- `Esc` twice always stops the task.

This is software that operates a computer on its own. Watch it while it works, and do not point it at anything you could not afford to have clicked.

## What is tested

Checked on the development machine (Windows 11 on Arm64, NVIDIA GPU):

- Typed and spoken requests in Drive mode with a cloud model: opening apps, switching to a running app, typing one and several lines.
- The one-click local models: download, registration, detection, and a planning-only request on both set-ups.
- The confirmation rules, as 17 automated tests (send, delete, pay, password, quit, close ask; ordinary typing and clicking do not).
- The x64 build compiles and passes its built-in self-test (run under emulation).

Not yet checked:

- Confirmations inside real mail and shopping apps.
- A multi-step task carried out for real with a local model.
- Installing Ollama automatically on a PC that does not have it.
- A native x64 PC, the MSI installer, and Live mode.

## Where this comes from

- **Freefall**, by `walidboulanouar` and the Freefall contributors — the brain, the protocol, the safety gate, the design, and the macOS app: <https://github.com/walidboulanouar/freefall>
- **The first native Windows client** (Rust, Direct2D), which this edition started from: <https://github.com/virajverse/freefall>

This edition's own work: the one-click local model, native app opening and switching, focus reporting for the safety gate, a screen-capture fix that stopped text being typed twice, hold-to-talk, single-instance start-up, the companion's new look, and the reworked ask window and Models page.

The original README, with the command grammar, the command-line tools and the macOS instructions, is kept at [docs/README-original.md](docs/README-original.md).

## License

MIT, the same as Freefall. See [LICENSE](LICENSE).
