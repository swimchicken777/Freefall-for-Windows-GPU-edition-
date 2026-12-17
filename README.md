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

<p align="center"><b>Say what you want; it works your Windows PC for you.</b></p>

A voice and screen computer-use agent for Windows 10/11: press a key, type or say "open Notepad and write a shopping list", and it opens the app and types. An independent Windows edition of [Freefall](https://github.com/walidboulanouar/freefall) (the open-source alternative to OpenAI Skydive); not an official Freefall release.

> **Early preview.** Works for short tasks in ordinary apps with a cloud model. Local GPU models are experimental. [What is and is not tested](docs/details.md#what-is-tested).

<p align="center">
  <img src="assets/windows-companion-states.png" alt="The companion in its seven states." width="820">
</p>

## Get started

1. **Download** the installer (x64) from [Releases](https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases) and run it. It is not code-signed, so Windows warns about an unknown publisher.
2. Open **Freefall for Windows (GPU)** from the Start menu. It lives in the system tray.
3. **Add an API key**: Settings → Models → paste the key → **Save key**.
4. Press `Ctrl+Shift+Space`, type a request, press Enter. Hold `Ctrl+Space` to speak. `Esc` twice stops everything.

### Which key you need

**The defaults need an OpenAI API key.** As in Freefall, the model that checks each step and decides when a task is done is OpenAI's `gpt-6-luna`, and so is the default speech-to-text.

| You have | What you get |
|---|---|
| **An OpenAI key** | Everything: planning, checking, voice. One key is enough. |
| An OpenRouter, Anthropic, Gemini or DeepSeek key **and** an OpenAI key | That vendor's model plans; OpenAI checks and listens. (The default: Claude Haiku 5.5 through OpenRouter.) |
| Only a non-OpenAI key | It plans and acts, but checking falls back to offline rules that cannot confirm a task is done, and voice needs another speech-to-text service. You can name another checking model in Settings → Models → **Checked by**. |

## What this edition adds

- **Native Windows client** in Rust and Direct2D: one small program, no browser runtime.
- **Opens and switches apps by name**, instead of hunting through the Start menu with screenshots.
- **Asks before it sends, deletes, pays, enters a password, quits or closes**; ordinary typing and clicking are not interrupted.
- **Four modes**: Dry-run (plans only), Background (one app, your pointer stays put), Drive (your real mouse and keyboard), Guide (shows you where to click).
- **English or Traditional Chinese** interface.
- **Local models on your GPU, one click** (Qwen3-VL through Ollama). **Experimental:** in our tests they do not finish multi-step tasks; use a cloud model for real work. The GPU is already good at finding things on screen (20 of 20 keys, 0.87 s each), which is where this project is taking it. [Numbers](docs/details.md).

## Good to know

- With a cloud model, screenshots and your request go to the provider you picked. Password fields are never read.
- It operates a computer on its own: watch it while it works.
- Not in the installed build yet: on-device speech and the Edge voice (run from source for those); local models need Ollama installed separately.
- [Measurements, privacy, safety, test coverage and building the installer](docs/details.md).

## Build from source

Needs [Python 3.11+](https://www.python.org/downloads/windows/) and [Rust](https://rustup.rs/) (MSVC).

```powershell
git clone https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-.git freefall-windows-gpu
cd freefall-windows-gpu
python -m venv .venv
.\.venv\Scripts\pip install -e .
cd clients; cargo build --release --locked -p freefall-windows; cd ..
.\clients\target\release\freefall-ui.exe
```

## Credits and license

- **Freefall** by `walidboulanouar` and contributors: the brain, protocol, safety gate and design. <https://github.com/walidboulanouar/freefall>
- **The first native Windows client**, which this edition started from: <https://github.com/virajverse/freefall>
- The original README is kept at [docs/README-original.md](docs/README-original.md).

MIT, the same as Freefall. See [LICENSE](LICENSE).
