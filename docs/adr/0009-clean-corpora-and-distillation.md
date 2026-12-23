# 只用授權乾淨的語料，並從開源大模型蒸餾

模型要能合法散佈，因此訓練語料只用開放授權來源（維基百科、CC-100、政府開放資料、開放授權新聞與字幕等），不用 PTT、Dcard 等授權不明的爬取內容；口語不足由使用者本機的學習補上。為讓小模型勝過 bigram，以授權寬鬆（Apache-2.0 等級）的開源 LLM 為老師，在我們的語料上產生軟標籤做蒸餾；老師須先評估繁體中文與台灣用語能力，避免學到「質量」「視頻」這類用語。

## 2026-12-23 補充：老師選定 Breeze-7B-Base-v1_0

老師用 MediaTek-Research/Breeze-7B-Base-v1_0（Apache-2.0，底模 Mistral-7B-v0.1 同為 Apache-2.0）。老師只從 Mistral、Gemma、Llama 系列，以及台灣團隊用它們微調的模型裡選。評選方法與數據見[實驗文件](../experiments/2026-12-23-teacher-selection.md)。
