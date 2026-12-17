<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/windows-gpu-logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/windows-gpu-logo-light.svg">
    <img src="assets/windows-gpu-logo-dark.svg" alt="Freefall for Windows (GPU edition)" width="520">
  </picture>
</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/client-Rust-b7410e" alt="Client written in Rust">
  <img src="https://img.shields.io/badge/local%20models-Ollama%20on%20your%20GPU-22c7b0" alt="Local models through Ollama on your GPU">
  <img src="https://img.shields.io/badge/status-early%20preview-orange" alt="Status: early preview">
</p>

<p align="center"><b>English</b> · <a href="README.zh-TW.md">繁體中文</a></p>

<p align="center"><b>Say what you want; it works your Windows PC for you — and the model can run on your own GPU.</b></p>

<p align="center">
  <a href="#install-from-source">Install</a> ·
  <a href="#use-it">Use it</a> ·
  <a href="#local-or-cloud-what-to-expect">Local or cloud</a> ·
  <a href="#safety">Safety</a> ·
  <a href="#what-is-tested">What is tested</a> ·
  <a href="#where-this-comes-from">Credits</a>
</p>

A voice and screen computer-use agent for Windows 10/11. Hold a key, say "open Notepad and write a shopping list", and a companion on screen opens the app and types. This is an independent Windows edition of [Freefall](https://github.com/walidboulanouar/freefall), the open-source alternative to OpenAI Skydive; it is not an official Freefall release.

> **Early preview.** Developed and tested on one Windows 11 Arm64 machine. The x64 installer has been installed and started on one native x64 PC; the task tests below were all run on the Arm64 machine. See [What is tested](#what-is-tested) for exactly what has and has not been checked.

<p align="center">
  <img src="assets/windows-companion-states.png" alt="The companion in its seven states: idle, listening, thinking, working, paused, error, done." width="820">
</p>

## What this edition adds

| | |
|---|---|
| **Runs on your GPU, one click** | Settings → Models → **Install** sets up [Ollama](https://ollama.com) if it is missing, downloads open vision models (Qwen3-VL), and switches Freefall to them. Two set-ups: **Fast** (8B) and **Accurate** (32B). Screens then never leave your PC. **Experimental:** these models do not yet finish multi-step tasks reliably, see "Local or cloud" below. |
| **Or any cloud model** | OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek and others. Keys are encrypted on the PC (Windows DPAPI) and handed only to the local brain. |
| **Opens and switches apps natively** | `open "Notepad"` starts an app, switches to it if it is already running, or opens a document by file name. No hunting through the Start menu with screenshots. |
| **Asks only when it matters** | A confirmation appears before sending, deleting, paying, entering a password, or quitting and closing. Ordinary typing and clicking run without interruption. |
| **Hold to talk** | Hold `Ctrl+Space`, speak, release. Chinese and English both work. |
| **English or Traditional Chinese interface** | Settings → General → **Language**: follow Windows, English, or 繁體中文. |
| **Native and small** | The client is Rust with Direct2D: one 2.6 MB program, no browser runtime. |

<p align="center">
  <img src="assets/windows-settings-models.png" alt="Settings, Models page: Run on this PC, Cloud model, API keys." width="620">
</p>

## Install (from source)

You need Windows 10/11, [Python 3.11 or later](https://www.python.org/downloads/windows/), and [Rust](https://rustup.rs/) with the MSVC toolchain.

```powershell
git clone https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-.git freefall-windows-gpu
cd freefall-windows-gpu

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

- **On your GPU:** Settings → Models → **Install Fast (8B)** (6 GB) or **Install Accurate (32B)** (20 GB). Experimental.
- **In the cloud:** Settings → Models → pick a provider, paste its key, **Save key**.

Voice needs a speech-to-text model: Settings → Voice & Shortcuts.

### Building the installer

`clients\windows\packaging\build-installer.ps1` builds an x64 MSI with the app, a signed python.org Python and the brain with its hash-locked dependencies, so the PC it is installed on needs neither Rust nor Python. It needs the .NET SDK (for WiX) and runs on x64 or Arm64. The installer is **not code-signed** (Windows will warn about an unknown publisher) and has been installed and started on one native x64 PC (v0.1.2).

**Download:** the latest installer is on the [Releases page](https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases). In the installed build, typing, cloud models, cloud speech-to-text and the Windows voice work. On-device speech (Parakeet) and the Edge voice cannot be installed from its settings yet (the bundled Python has no package installer); for those, run from source. Local models need Ollama installed separately.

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
| **Fast** | Qwen3-VL 8B | about 7 GB | 6 GB |
| **Accurate** | Qwen3-VL 32B | about 26 GB | 20 GB |

Measured on the development machine (NVIDIA GPU with 64 GB, Windows 11):

| | Fast (8B) | Accurate (32B) | Cloud (Claude Haiku 5.5 + GPT decision model) |
|---|---|---|---|
| Time to the first word of each step | about 1 s | 2.5–6 s | about 1 s |
| "Open Notepad and replace everything with a sentence", really carried out | **did not finish**: repeats its steps until the turn limit | **did not finish**: opens the app again every turn | done in 4–11 s (5 of 5 runs) |
| "Open Calculator and work out A times B", really carried out | reached the answer once, repeating steps on the way | did not finish | done in 2–13 s (3 runs; one of them typed onto a leftover digit and reported a wrong result as done) |

**The local set-ups are experimental.** They install and run entirely on the GPU and cost nothing per task, but in our tests neither model finishes a multi-step task reliably: they repeat steps and do not notice that the task is complete. The cloud set-up is the one to use for real work today. You can switch at any time.

### What the GPU is already good at

Planning a whole task is where the local models fail. Finding things on the screen is where they are strong, and that is the direction this project is taking the GPU: **the cloud model thinks, the GPU sees and hears.**

| Measured on the same machine | Result |
|---|---|
| **Finding a key on screen** (20 Calculator keys, checked against the rectangles Windows reports; `bench/grounding_calculator.py`) | Qwen3-VL 32B: 20 of 20 in the window alone and 20 of 20 in a full 1280x720 screenshot, 0.87 s each. Qwen3-VL 8B: 19 of 20 in the window alone, 13 of 20 in the full screenshot, 0.21 s each. |
| **Speech to text on the PC** (Parakeet v3, a 3.8 s sentence; `bench/local_speech.py`) | 0.1 s once loaded, every word right. Runs on the CPU today: your voice never leaves the PC. |

For comparison, the cloud planner clicking the same Calculator keys from a screenshot finished 1 of 3 tasks; that is why Freefall now tells the model to type instead of clicking small keys. Using the GPU model to place the clicks the cloud model asks for is the next step and is **not built yet**.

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

- Typed and spoken requests in Drive mode with a cloud model: opening apps, switching to a running app, typing one and several lines, simple sums in Calculator. About a dozen runs, in Notepad and Calculator only.
- The one-click local models: download, registration, detection. Real tasks with them did not finish (see above).
- On-screen grounding and local speech, with the scripts in `bench/`.
- The Windows client's unit tests (74 pass).
- The confirmation rules, as 17 automated tests (send, delete, pay, password, quit, close ask; ordinary typing and clicking do not).
- The x64 build compiles and passes its built-in self-test (run under emulation). The v0.1.2 installer was installed and started on one native x64 PC.

Not yet checked:

- Confirmations inside real mail and shopping apps.
- Browsers, File Explorer and longer multi-step tasks, in any systematic way.
- Installing Ollama automatically on a PC that does not have it.
- The task tests above on a native x64 PC (only installing and starting was checked there), upgrading from an older installer, and Live mode.

Known problems:

- A task can be reported as done with a wrong result (seen once: a sum typed onto a digit left in Calculator).
- `pytest` shows 10 failures and 2 collection errors that come from files this repository does not carry (upstream's CI workflows, install script and MSI sources), and `tests/test_server.py::test_stale_replans` can time out when the machine is busy; it passes on its own.

## Where this comes from

- **Freefall**, by `walidboulanouar` and the Freefall contributors — the brain, the protocol, the safety gate, the design, and the macOS app: <https://github.com/walidboulanouar/freefall>
- **The first native Windows client** (Rust, Direct2D), which this edition started from: <https://github.com/virajverse/freefall>

This edition's own work: the one-click local model, native app opening and switching, focus reporting for the safety gate, a screen-capture fix that stopped text being typed twice, hold-to-talk, single-instance start-up, the companion's new look, and the reworked ask window and Models page.

The original README, with the command grammar, the command-line tools and the macOS instructions, is kept at [docs/README-original.md](docs/README-original.md).

## License

MIT, the same as Freefall. See [LICENSE](LICENSE).
