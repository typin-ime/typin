# Domain docs

This is a single-context repo: one glossary and one set of decision records.

## Before exploring, read these

- **`GLOSSARY.md`** at the repo root.
- **`docs/adr/`**: the ADRs that touch the area you are about to work in.

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `GLOSSARY.md`. Do not drift to synonyms the glossary avoids.

If the concept is not in the glossary yet, either the project does not use that word (reconsider) or there is a real gap (say so).

## Flag ADR conflicts

If your output contradicts an existing ADR, say so explicitly rather than silently overriding it:

> _Contradicts ADR 0007 (the engine never touches the network), but worth reopening because…_
