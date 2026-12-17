# Details: measurements, privacy, safety, what is tested

[Back to the README](../README.md) · [繁體中文](details.zh-TW.md)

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
| **Finding a key on screen** (20 Calculator keys, checked against the rectangles Windows reports; `../bench/grounding_calculator.py`) | Qwen3-VL 32B: 20 of 20 in the window alone and 20 of 20 in a full 1280x720 screenshot, 0.87 s each. Qwen3-VL 8B: 19 of 20 in the window alone, 13 of 20 in the full screenshot, 0.21 s each. |
| **Speech to text on the PC** (Parakeet v3, a 3.8 s sentence; `../bench/local_speech.py`) | 0.1 s once loaded, every word right. Runs on the CPU today: your voice never leaves the PC. |

For comparison, the cloud planner clicking the same Calculator keys from a screenshot finished 1 of 3 tasks; that is why Freefall now tells the model to type instead of clicking small keys. Using the GPU model to place the clicks the cloud model asks for is the next step and is **not built yet**.

## What leaves your computer

- **Local model:** nothing. Screenshots, the element list and your request stay on the PC.
- **Cloud model:** screenshots of the screen (or of one app, in Private mode) and your request go to the provider you picked. Password fields are never read.
- **Voice:** with a cloud speech-to-text model, the recording of your request goes to that provider.
- The ask window and the companion are hidden from screenshots by default, so the model does not see or click them.

## Safety

- Confirmations before send, delete, pay, password entry, quit and close cannot be turned off by a model's answer; the rules run in the brain, in order, on every command. You can turn them off yourself in Settings → Safety (a warning asks first; quit and close still ask).
- Drive mode is off until you allow it in Settings → Safety.
- `Esc` twice always stops the task.

This is software that operates a computer on its own. Watch it while it works, and do not point it at anything you could not afford to have clicked.

## What is tested

Checked on the development machine (Windows 11 on Arm64, NVIDIA GPU):

- Typed and spoken requests in Drive mode with a cloud model: opening apps, switching to a running app, typing one and several lines, simple sums in Calculator. About a dozen runs, in Notepad and Calculator only.
- The one-click local models: download, registration, detection. Real tasks with them did not finish (see above).
- On-screen grounding and local speech, with the scripts in `../bench/`.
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

## Building the installer

`clients\windows\packaging\build-installer.ps1` builds an x64 MSI with the app, a signed python.org Python and the brain with its hash-locked dependencies, so the PC it is installed on needs neither Rust nor Python. It needs the .NET SDK (for WiX) and runs on x64 or Arm64. The installer is **not code-signed** (Windows will warn about an unknown publisher) and has been installed and started on one native x64 PC (v0.1.2).

**Download:** the latest installer is on the [Releases page](https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases). In the installed build, typing, cloud models, cloud speech-to-text and the Windows voice work. On-device speech (Parakeet) and the Edge voice cannot be installed from its settings yet (the bundled Python has no package installer); for those, run from source. Local models need Ollama installed separately.
