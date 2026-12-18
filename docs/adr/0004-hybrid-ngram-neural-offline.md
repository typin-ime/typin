# n-gram 產生候選、小型神經模型重排，完全離線

選字以 n-gram 詞網格產生 k-best 路徑，再由 10–30M 參數、INT8、mmap 載入的因果 transformer 重新打分，左文 KV cache 跨按鍵保留；模型同時讀取游標前的周邊文字作為上下文。全部在本機執行，預算為每鍵 p99 < 3 ms、模型 ≤ 30 MB。

## Considered Options

- **純 n-gram**：天花板已接近，無法利用周邊文字。
- **純神經解碼**（模型直接在注音序列上 beam search）：潛力更高但延遲與風險難控；待評測基準證明值得後再實驗。
- **雲端 LLM**：準度高，但延遲與隱私代價違反 [0007](0007-engine-never-touches-network.md)。
