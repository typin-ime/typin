# Changelog

Changes that users will notice. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- A 「自訂」 page in the settings for the look of the candidate window, with a live preview. Start from a ready-made style, or choose the background (a color, a pattern or your own picture), one of four borders, the font, the text size, the spacing and how the selection is marked. Colors adjust themselves so the text stays readable, and changes apply at once and can be undone. Nothing changes unless you choose something, and high contrast themes keep the colors of Windows.
- Taskbar icons of your choice: choose the zhuyin symbol or the tone face for the input method, and use your own picture for it, for 中 or for 英. Chinese and English always use different icons, and password fields keep showing 英 with a lock.

### Changed

- The direction of the candidate window and the taskbar icon moved from 「輸入」 to the 「自訂」 page. An icon you already chose stays.

### Fixed

- Ctrl+2 to Ctrl+9 no longer reach the program you type in when the last letters turn out to be English.

## [0.1.1] - 2026-12-29

### Fixed

- Automatic updates no longer download the same small files again and report an update at every check.
- Ctrl+A while composing now also selects everything in the Start menu, Windows Settings and classic text fields.
- Win+/ right after sending a sentence can change it again in classic text fields.
- The ㄅ icon on the taskbar has thinner strokes, close to those of the 中 beside it.

## [0.1.0] - 2026-12-28

The first public release, a Beta.

### Added

- An installer in which you choose the features and phrase packs. It needs no network connection, puts everything back if it is stopped, and keeps your words and options when you update.
- A window for removing Typin that asks whether to keep or delete your words and settings. It keeps them unless you choose otherwise.
- Whole-sentence Zhuyin input with the Daqian layout. A small model on your computer chooses the characters, using the sentence and the text before it.
- Phrase packs that can be turned on and off, and import of your own word lists (text or CSV), which can be split into small packs. The anime and games pack comes in 36 parts, one per series, that can be switched together or one by one. A pack of Taiwanese places and roads covers towns, villages and road names.
- Import of your user dictionary from Chewing (新酷音), McBopomofo (小麥注音), vChewing (威注音) and Microsoft Bopomofo.
- Emoji and kaomoji from a Chinese word, and a symbol table.
- Quick phrases that insert a long text.
- Numbers in Chinese numerals, such as 壹仟貳佰參拾肆, from a selected number.
- Dates for 今天, 明天 and 昨天, and conversion between Western and Minguo years.
- Preferred character forms, such as 臺 or 台, used everywhere you type.
- Learning from the characters you choose, with a page that shows and deletes what was learned.
- Correction of slips onto a neighbouring key.
- Choosing again for text that was already sent.
- Your own words, added while typing or in the settings.
- Optional: English typed without switching modes, missing tone marks, similar sounds, half-width punctuation, punctuation with <kbd>Ctrl</kbd>, and a list of a character's readings.
- Horizontal and vertical candidate windows that follow the light, dark and high contrast themes of Windows.
- Automatic updates of dictionaries, phrase packs and the model. They are off until you turn them on, only download, and use only files signed by this project.
- A choice of keys for each shortcut, and a choice of taskbar icons.

[Unreleased]: https://github.com/typin-ime/typin/compare/v0.1.1...main
[0.1.1]: https://github.com/typin-ime/typin/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/typin-ime/typin/releases/tag/v0.1.0
