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

<p align="center"><b>說出你要做的事，它替你操作 Windows 電腦。</b></p>

給 Windows 10/11 用的語音加螢幕電腦操作代理：按快捷鍵，打字或說「打開記事本，寫一份購物清單」，它就會打開程式並輸入。本專案是 [Freefall](https://github.com/walidboulanouar/freefall)（OpenAI Skydive 的開源替代方案）的獨立 Windows 版本，不是 Freefall 官方發布的版本。

> **早期預覽版。** 搭配雲端模型，可以完成一般程式裡的短任務。本機 GPU 模型屬於實驗性質。[測過和沒測過的項目](docs/details.zh-TW.md#測試範圍)。

<p align="center">
  <img src="assets/windows-companion-states.png" alt="夥伴的七種狀態。" width="820">
</p>

## 開始使用

1. 到 [Releases](https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-/releases) **下載**安裝檔（x64）並執行。安裝檔沒有程式碼簽章，Windows 會警告發行者不明。
2. 從開始功能表開啟 **Freefall for Windows (GPU)**，它會常駐在系統匣。
3. **加入 API 金鑰**：設定 → 模型 → 貼上金鑰 → **儲存金鑰**。
4. 按 `Ctrl+Shift+Space`，輸入要求後按 Enter。按住 `Ctrl+Space` 可以用說的。連按兩次 `Esc` 會全部停止。

### 需要哪一把金鑰

**預設設定需要 OpenAI 的 API 金鑰。** 和 Freefall 一樣，負責檢查每一步、判斷任務是否完成的模型是 OpenAI 的 `gpt-6-luna`，預設的語音辨識也是 OpenAI。

| 你有的金鑰 | 可以用到的功能 |
|---|---|
| **OpenAI 金鑰** | 全部：規劃、檢查、語音。一把就夠。 |
| OpenRouter、Anthropic、Gemini 或 DeepSeek 金鑰，**加上** OpenAI 金鑰 | 由該廠商的模型規劃，OpenAI 負責檢查和聽寫。（預設組合：經 OpenRouter 使用 Claude Haiku 5.5。） |
| 只有非 OpenAI 的金鑰 | 可以規劃和操作，但檢查會退回離線規則，無法確認任務是否完成；語音也需要另外的語音辨識服務。可以在 設定 → 模型 → **決策模型** 指定其他模型來檢查。 |

## 這個版本新增了什麼

- **原生 Windows 用戶端**，以 Rust 和 Direct2D 撰寫：單一小程式，不含瀏覽器執行環境。
- **依名稱開啟和切換程式**，不需要靠截圖在開始功能表裡找。
- **送出、刪除、付款、輸入密碼、結束或關閉之前會先問**；一般的打字和點擊不會被打斷。
- **四種模式**：試跑（只規劃）、背景（只操作一個程式，不動你的游標）、操控（使用真正的滑鼠鍵盤）、引導（指出該按哪裡）。
- **英文或繁體中文**介面。
- **一鍵在你的 GPU 上跑本機模型**（經 Ollama 使用 Qwen3-VL）。**實驗性質：**在我們的測試中，本機模型無法完成多步驟任務，實際工作請用雲端模型。GPU 目前擅長的是在畫面上找東西（20 個按鍵全對，每個 0.87 秒），這也是本專案運用 GPU 的方向。[實測數據](docs/details.zh-TW.md)。

## 使用前須知

- 使用雲端模型時，螢幕截圖和你的要求會送到你選的服務商。密碼欄位不會被讀取。
- 這是會自行操作電腦的軟體，執行時請在旁邊看著。
- 安裝版目前還沒有：本機語音辨識和 Edge 語音（需要請從原始碼執行）；本機模型需要另外安裝 Ollama。
- [實測數據、隱私、安全、測試範圍與建置安裝檔](docs/details.zh-TW.md)。

## 從原始碼建置

需要 [Python 3.11 以上](https://www.python.org/downloads/windows/)和 [Rust](https://rustup.rs/)（MSVC）。

```powershell
git clone https://github.com/swimchicken777/Freefall-for-Windows-GPU-edition-.git freefall-windows-gpu
cd freefall-windows-gpu
python -m venv .venv
.\.venv\Scripts\pip install -e .
cd clients; cargo build --release --locked -p freefall-windows; cd ..
.\clients\target\release\freefall-ui.exe
```

## 致謝與授權

- **Freefall**，作者 `walidboulanouar` 與貢獻者：大腦程式、通訊協定、安全閘門與設計。<https://github.com/walidboulanouar/freefall>
- **第一個原生 Windows 用戶端**，本版本由此出發：<https://github.com/virajverse/freefall>
- 原版 README 保留在 [docs/README-original.md](docs/README-original.md)。

MIT 授權，與 Freefall 相同。見 [LICENSE](LICENSE)。
