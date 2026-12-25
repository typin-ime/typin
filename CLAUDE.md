# 專案說明

- 願景與里程碑：`docs/vision.md`；關鍵決策：`docs/adr/`；用語：`GLOSSARY.md`；規格：`docs/specs/`。
- 影響選字的變更都要附 `ime-bench` 分數（ADR 0008）。
- 建置與測試：`docs/development.md`；commit、PR 與語言規則：`CONTRIBUTING.md`。
- 設計資料在 `docs/design/`。

## Agent skills

### Issue tracker

Issue 與 spec 放在 GitHub Issues（typin-ime/typin），用 `gh` CLI 操作。See `docs/agents/issue-tracker.md`.

### Triage labels

使用預設的五個標籤：`needs-triage`、`needs-info`、`ready-for-agent`、`ready-for-human`、`wontfix`。See `docs/agents/triage-labels.md`.

### Domain docs

single-context：根目錄的 `GLOSSARY.md` 與 `docs/adr/`。See `docs/agents/domain.md`.
