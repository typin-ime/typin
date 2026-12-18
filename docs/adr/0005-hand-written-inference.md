# 手寫推論 runtime，不用 onnxruntime 或 llama.cpp

模型只有一種固定的小型 transformer，而延遲、記憶體、mmap 與跨按鍵 KV cache 是體驗的核心，因此以純 Rust 手寫 INT8 matmul 與 SIMD kernel（預估一兩千行），並以 candle 作為驗證數值正確性的參考實作。onnxruntime 需多帶約 10 MB DLL 且難以控制 KV cache；candle/burn 依賴多、延遲不保證。
