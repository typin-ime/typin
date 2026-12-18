# 引擎跑在獨立程序，TSF DLL 只當薄殼

TSF 的 DLL 會被載入到每一個能打字的程式裡。若引擎內嵌其中，引擎當掉會拖垮 Word、Chrome 等宿主，且數十 MB 的模型會在每個程序各載一份。因此 TSF DLL 只負責轉送按鍵與顯示，常駐的引擎程序透過共享記憶體或 named pipe 回應（往返預算 < 0.1 ms），模型只載一次，引擎當掉可自動重啟而宿主不受影響。

## Consequences

- 需要處理引擎程序的啟動、重連與權限邊界（系統管理員權限程式、AppContainer/UWP）。
- 需維護一份宿主相容性測試矩陣：Office、Chrome、VS Code、Windows Terminal、UWP、系統管理員程式、遊戲、密碼欄位。
