# 文件目錄

這裡的文件以繁體中文撰寫。An English introduction is in [README.en.md](../README.en.md), and the rules for contributing are in [CONTRIBUTING.md](../CONTRIBUTING.md).

## 從這裡開始

- [開發說明](development.md)：建置、試打、測試、改畫面
- [願景與方向](vision.md)：想做到什麼、怎麼取捨、不做什麼
- [GLOSSARY](../GLOSSARY.md)：專案用語
- [關鍵決策（ADR）](adr/)：為什麼這樣做。推翻決定時補充在原本那一則，不刪掉舊內容

## 使用與資料格式

- [安裝說明](install.zh-TW.md)
- [自訂詞、學習紀錄與快速片語](user-dict.md)
- [主題詞庫格式與操作](phrase-packs.md)
- [官方主題詞庫的產生方式](official-packs.md)
- [發布程式的新版本](releasing.md)
- [發布資料更新](releasing-data.md)
- [隱私說明](../PRIVACY.zh-TW.md)

## 品質

- [評測句與指標](../gold/README.md)
- [宿主冒煙測試](smoke-tests.md)
- [Fuzzing](fuzzing.md)
- [資源閘門](resource-gates.md)

## 設計

- [設計背景](design/context.md)：給誰用、平台限制、顏色與字級
- [決定與理由](design/decisions.md)
- [品牌規範](design/brand.md)
- [Mockup](design/mockups/README.md)

## 歷史紀錄

這些文件記錄當時的規劃與量測，不會跟著程式更新。現在的工作在 [GitHub Issues](https://github.com/typin-ime/typin/issues)。

- [基本輸入的規格](specs/m1.md)（2026-12-20 完成）
- [選字更準與公開發布的規格](specs/m2-m3.md)（選字的部分於 2026-12-24 完成）
- [實驗紀錄](experiments/)：量測方法、結果與結論，檔名開頭是日期

舊文件裡的代號：M1 是基本輸入，M2 是選字更準，M3 是公開發布 Beta，M4 是 Beta 之後。
