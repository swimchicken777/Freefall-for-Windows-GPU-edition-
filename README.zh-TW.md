<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/windows-gpu-logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/windows-gpu-logo-light.svg">
    <img src="assets/windows-gpu-logo-dark.svg" alt="Freefall for Windows (GPU edition)" width="520">
  </picture>
</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="授權：MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 與 11">
  <img src="https://img.shields.io/badge/client-Rust-b7410e" alt="用戶端以 Rust 撰寫">
  <img src="https://img.shields.io/badge/local%20models-Ollama%20on%20your%20GPU-22c7b0" alt="透過 Ollama 在你的 GPU 上執行本機模型">
  <img src="https://img.shields.io/badge/status-early%20preview-orange" alt="狀態：早期預覽版">
</p>

<p align="center"><a href="README.md">English</a> · <b>繁體中文</b></p>

<p align="center"><b>說出你要做的事，它替你操作 Windows 電腦；模型也可以跑在你自己的 GPU 上。</b></p>

<p align="center">
  <a href="#安裝">安裝</a> ·
  <a href="#使用方式">使用方式</a> ·
  <a href="#本機或雲端">本機或雲端</a> ·
  <a href="#安全">安全</a> ·
  <a href="#測試範圍">測試範圍</a> ·
  <a href="#來源與致謝">致謝</a>
</p>

這是給 Windows 10/11 用的語音加螢幕電腦操作代理。按住快捷鍵，說「打開記事本，寫一份購物清單」，畫面上的夥伴就會打開程式並輸入文字。本專案是 [Freefall](https://github.com/walidboulanouar/freefall)（OpenAI Skydive 的開源替代方案）的獨立 Windows 版本，不是 Freefall 官方發布的版本。

> **早期預覽版。** 在一台 Windows 11 Arm64 電腦上開發和測試。x64 安裝檔已在一台原生 x64 電腦上安裝並啟動；下面的任務測試都是在 Arm64 那台跑的。確切測過和沒測過的項目見[測試範圍](#測試範圍)。

<p align="center">
  <img src="assets/windows-companion-states.png" alt="夥伴的七種狀態：待命、聆聽、思考、執行、暫停、錯誤、完成。" width="820">
</p>

## 這個版本新增了什麼

| | |
|---|---|
| **一鍵在你的 GPU 上執行** | 設定 → Models → **Install** 會在沒有 [Ollama](https://ollama.com) 時自動安裝，下載開源視覺模型（Qwen3-VL），並把 Freefall 切換過去。兩種配置：**Fast**（8B）和 **Accurate**（32B）。螢幕畫面不會離開你的電腦。**實驗性功能：** 這些模型目前還無法穩定完成多步驟任務，見下方「本機或雲端」。 |
| **也可以用任何雲端模型** | OpenRouter、OpenAI、Anthropic、Gemini、DeepSeek 等。金鑰在本機加密保存（Windows DPAPI），只交給本機的大腦程式。 |
| **原生開啟與切換程式** | `open "Notepad"` 會啟動程式；如果已經在執行就切換過去；也能依檔名開啟文件。不需要靠截圖在開始功能表裡找。 |
| **只在重要時才詢問** | 送出、刪除、付款、輸入密碼、結束與關閉之前會跳出確認。一般的打字和點擊不會被打斷。 |
| **按住說話** | 按住 `Ctrl+Space`，說話，放開。中文和英文都可以。 |
| **介面支援英文與繁體中文** | 設定 → 一般 → **語言**：跟隨 Windows、English 或繁體中文。 |
| **原生、輕量** | 用戶端以 Rust 和 Direct2D 撰寫：單一 2.6 MB 的程式，不含瀏覽器執行環境。 |

<p align="center">
  <img src="assets/windows-settings-models.png" alt="設定的 Models 頁：在這台電腦上執行、雲端模型、API 金鑰。" width="620">
</p>

## 安裝

目前只能從原始碼安裝。需要 Windows 10/11、[Python 3.11 以上](https://www.python.org/downloads/windows/)，以及含 MSVC 工具鏈的 [Rust](https://rustup.rs/)。

```powershell
git clone https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-.git freefall-windows-gpu
cd freefall-windows-gpu

# 1. 大腦（Python）
python -m venv .venv
.\.venv\Scripts\pip install -e .

# 2. Windows 用戶端（Rust）
cd clients
cargo build --release --locked -p freefall-windows
cd ..

# 3. 啟動
.\clients\target\release\freefall-ui.exe
```

Freefall 會出現在系統匣。接著選擇模型在哪裡執行：

- **在你的 GPU 上：** 設定 → Models → **Install Fast (8B)**（6 GB）或 **Install Accurate (32B)**（20 GB）。實驗性功能。
- **在雲端：** 設定 → Models → 選一個供應商，貼上金鑰，按 **Save key**。

語音需要一個語音轉文字模型：設定 → Voice & Shortcuts。

### 建置安裝檔

`clients\windows\packaging\build-installer.ps1` 會建出 x64 的 MSI 安裝檔，內含程式、python.org 官方簽章的 Python，以及大腦程式和經雜湊鎖定的相依套件，所以安裝的電腦不需要 Rust 或 Python。建置時需要 .NET SDK（WiX 使用），可在 x64 或 Arm64 上執行。安裝檔**沒有程式碼簽章**（Windows 會警告發行者不明），已在一台原生 x64 電腦上安裝並啟動（v0.1.2）。

**下載：**最新的安裝檔在 [Releases 頁面](https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases)。安裝版可以使用打字、雲端模型、雲端語音辨識和 Windows 內建語音。本機語音辨識（Parakeet）和 Edge 語音目前無法從安裝版的設定頁安裝（內附的 Python 沒有套件安裝工具），需要這兩項請從原始碼執行。本機模型需要另外安裝 Ollama。

## 使用方式

- `Ctrl+Shift+Space` 開啟詢問視窗；輸入要求後按 Enter。
- 也可以按住 `Ctrl+Space` 用說的。
- 任何時候按兩次 `Esc` 會停止所有動作。

詢問視窗裡的模式：

| 模式 | 作用 |
|---|---|
| Dry-run | 只規劃並顯示步驟，不會動任何東西。 |
| Background | 在單一程式內作業；你的滑鼠游標不會被移動。 |
| Drive | 使用你真正的滑鼠和鍵盤。 |
| Guide | 告訴你該點哪裡，由你自己操作。 |

## 本機或雲端

兩種本機配置，都是在你的 GPU 上執行的開源模型：

| 配置 | 模型 | GPU 記憶體 | 下載大小 |
|---|---|---|---|
| **Fast** | Qwen3-VL 8B | 約 7 GB | 6 GB |
| **Accurate** | Qwen3-VL 32B | 約 26 GB | 20 GB |

在開發機上實測（NVIDIA GPU，64 GB，Windows 11）：

| | Fast（8B） | Accurate（32B） | 雲端（Claude Haiku 5.5 + GPT 判斷模型） |
|---|---|---|---|
| 每一步開始回應的時間 | 約 1 秒 | 2.5–6 秒 | 約 1 秒 |
| 「打開記事本，把內容全部換成一句話」，實際執行 | **未完成**：重複同樣的步驟直到回合上限 | **未完成**：每一回合都重新開啟程式 | 4–11 秒完成（5 次中 5 次） |
| 「打開計算機，算出 A 乘 B」，實際執行 | 算出過一次答案，但途中重複了步驟 | 未完成 | 2–13 秒完成（3 次；其中一次打在殘留的數字上，把錯的結果回報為完成） |

**本機配置是實驗性的。** 它們完全在 GPU 上安裝與執行，每次任務不花錢，但在我們的測試中，兩個模型都無法穩定完成多步驟任務：會重複步驟，也不會察覺任務已經完成。目前要實際做事請用雲端配置。兩者可以隨時切換。

### GPU 目前已經做得好的事

本機模型的弱點是規劃整個任務；強項是在畫面上找到東西。這也是本專案運用 GPU 的方向：**雲端模型負責思考，GPU 負責看和聽。**

| 在同一台機器上實測 | 結果 |
|---|---|
| **在畫面上找按鍵**（計算機的 20 個按鍵，以 Windows 回報的矩形位置為標準；`bench/grounding_calculator.py`） | Qwen3-VL 32B：只給視窗時 20 個全中，給完整 1280x720 截圖時也是 20 個全中，每題 0.87 秒。Qwen3-VL 8B：只給視窗時 20 中 19，給完整截圖時 20 中 13，每題 0.21 秒。 |
| **在本機做語音轉文字**（Parakeet v3，一句 3.8 秒的話；`bench/local_speech.py`） | 載入後 0.1 秒，每個字都對。目前跑在 CPU 上：你的聲音不會離開電腦。 |

作為對照：雲端規劃模型憑截圖去點同樣的計算機按鍵，3 個任務只完成 1 個；所以 Freefall 現在會要求模型用鍵盤輸入，而不是點擊小按鍵。讓 GPU 模型替雲端模型定位點擊位置是下一步，**目前尚未實作**。

## 哪些資料會離開你的電腦

- **本機模型：** 沒有。截圖、元素清單和你的要求都留在電腦上。
- **雲端模型：** 螢幕截圖（Private 模式下只有單一程式）和你的要求會送到你選的供應商。密碼欄位永遠不會被讀取。
- **語音：** 使用雲端語音轉文字模型時，你的錄音會送到該供應商。
- 詢問視窗和夥伴預設不會出現在截圖裡，所以模型看不到也不會去點它們。

## 安全

- 送出、刪除、付款、輸入密碼、結束與關閉之前的確認，無法被模型的回答關掉；這些規則在大腦程式中依序對每一道指令執行。
- Drive 模式預設關閉，要到 設定 → Safety 允許後才能使用。
- 按兩次 `Esc` 一定會停止任務。

這是會自行操作電腦的軟體。它執行時請在旁邊看著，也不要讓它面對任何你承擔不起被誤點的東西。

## 測試範圍

已在開發機（Windows 11 Arm64，NVIDIA GPU）上檢查：

- 用雲端模型在 Drive 模式下處理打字與語音的要求：開啟程式、切換到執行中的程式、輸入單行與多行文字、在計算機做簡單運算。大約十幾次，只測了記事本和計算機。
- 一鍵本機模型：下載、註冊、偵測。用它們執行真實任務則未能完成（見上方）。
- 畫面定位與本機語音，使用 `bench/` 裡的腳本。
- Windows 用戶端的單元測試（74 項通過）。
- 確認規則，共 17 項自動測試（送出、刪除、付款、密碼、結束、關閉會詢問；一般打字和點擊不會）。
- x64 版本可以編譯，並通過內建的自我檢查（在模擬環境下執行）。v0.1.2 安裝檔已在一台原生 x64 電腦上安裝並啟動。

尚未檢查：

- 在真實的郵件和購物程式中的確認行為。
- 瀏覽器、檔案總管，以及較長的多步驟任務，都還沒有系統性地測過。
- 在沒有 Ollama 的電腦上自動安裝 Ollama。
- 上述任務測試在原生 x64 電腦上的結果（那台只確認了安裝和啟動）、從舊版安裝檔升級，以及 Live 模式。

已知問題：

- 任務可能在結果錯誤時被回報為完成（出現過一次：運算式打在計算機殘留的數字上）。
- `pytest` 會顯示 10 項失敗和 2 個載入錯誤，原因是本儲存庫沒有帶上某些檔案（上游的 CI 流程、安裝腳本和 MSI 原始檔）；另外 `tests/test_server.py::test_stale_replans` 在機器忙碌時可能逾時，單獨執行會通過。

## 來源與致謝

- **Freefall**，作者 `walidboulanouar` 與 Freefall 貢獻者：大腦、通訊協定、安全閘門、設計，以及 macOS 應用程式：<https://github.com/walidboulanouar/freefall>
- **第一個原生 Windows 用戶端**（Rust、Direct2D），本版本由此出發：<https://github.com/virajverse/freefall>

本版本自己的工作：一鍵本機模型、原生開啟與切換程式、提供給安全閘門的焦點回報、修正造成文字被重複輸入的截圖問題、按住說話、單一執行個體啟動、夥伴的新外觀，以及重做的詢問視窗和 Models 頁。

原始的 README（含指令語法、命令列工具與 macOS 說明）保留在 [docs/README-original.md](docs/README-original.md)。

## 授權

MIT，與 Freefall 相同。見 [LICENSE](LICENSE)。
