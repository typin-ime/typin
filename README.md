<p align="center"><img src="settings/web/logo.svg" width="96" alt=""></p>
<h1 align="center">Typin 注音</h1>
<p align="center">打字，不該這麼累。</p>
<p align="center">English · <a href="README.zh-TW.md">繁體中文</a></p>

Typin is a free, open-source Zhuyin (Bopomofo) input method for Windows, made for Traditional Chinese as written in Taiwan. You type whole sentences, and it picks the characters by looking at the sentence and at the text before it. Everything runs on your computer: the input method never connects to the internet.

> [!NOTE]
> The first Beta is not out yet. For now, Typin has to be [built from source](docs/development.md).

![Typing 寄到地址 in Typin. The second candidate is the full address saved as a quick phrase](docs/images/quick-phrase.webp)

## Features

- **Phrase packs**: names from anime, games and other topics, one pack each. Turn off the ones you do not need, or import your own word list.
- **Emoji and kaomoji**: type 笑, press `` ` ``, and pick 😂 or (≧▽≦).
- **Quick phrases**: type a short word to insert a long text, such as your address.
- **Numbers and dates**: select 1234 and turn it into 壹仟貳佰參拾肆, type 今天 to get the date, and convert between Western and Minguo years.
- **Learning you can inspect**: Typin remembers the characters you choose. You can see everything it learned, and delete any of it.
- **Preferred character forms**: choose 臺 or 台 once, and Typin writes it that way every time.
- **Neighbouring keys**: a slip onto the key next door is corrected when the sentence makes no sense otherwise.
- **Reconversion**: select text you already sent, press <kbd>Win</kbd>+<kbd>/</kbd>, and choose again.
- **Optional extras**, off by default: English without switching modes, tone marks you left out, similar sounds such as ㄣ and ㄥ, and a list of a character's readings.

![Emoji and kaomoji for 笑](docs/images/emoji.webp)

![Typin settings](docs/images/settings.webp)

## Install

**Requirements:** Windows 11, 64-bit. Only the Daqian (大千) keyboard layout is supported, and 32-bit programs are not supported yet.

When the Beta is released, the installer will be on the [Releases](https://github.com/typin-ime/typin/releases) page. Until then, follow the [development guide](docs/development.md) to build and install it.

The Beta will not have a code signature, so Windows will warn you when you open the installer, and Smart App Control will block it. The [installation guide](docs/install.md) explains each warning. Download the installer only from the Releases page.

After installing, press <kbd>Win</kbd>+<kbd>Space</kbd> until 「Typin 注音」 is selected.

| Key | What it does |
|---|---|
| <kbd>Enter</kbd> | Send the sentence |
| <kbd>←</kbd> <kbd>→</kbd> | Move to the word you want to change |
| <kbd>↓</kbd> | Open the candidates; <kbd>1</kbd>–<kbd>0</kbd> choose one |
| <kbd>Tab</kbd> | Try another choice of characters for the whole sentence |
| <kbd>Shift</kbd> | Switch between Chinese and English |
| <kbd>`</kbd> | Symbols, or emoji while the candidates are open |
| <kbd>Win</kbd>+<kbd>/</kbd> | Choose again for text you already sent |
| <kbd>Ctrl</kbd>+<kbd>2</kbd>–<kbd>9</kbd> | Save the last 2–9 characters as a word |
| <kbd>Shift</kbd>+<kbd>Delete</kbd> | Stop preferring the selected candidate |

Options are in 「Typin 設定」 in the Start menu.

## Privacy

No account, no telemetry, no network access in the input method. What Typin remembers is kept in text files that you can read, edit and delete. [PRIVACY.md](PRIVACY.md) lists every file.

## Help and contributing

- Wrong characters, crashes and ideas: [open an issue](https://github.com/typin-ime/typin/issues/new/choose), in Chinese or English.
- Security problems: see [SECURITY.md](SECURITY.md).
- Code, data and documentation: see [CONTRIBUTING.md](CONTRIBUTING.md) and the [documentation index](docs/README.md).

## License

The program is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The data files have their own licenses:

| Data | License |
|---|---|
| Base dictionary, derived from [libchewing](https://codeberg.org/chewing/libchewing-data) | LGPL-2.1 |
| Word-pair frequencies, derived from libchewing | CC BY 4.0 |
| Reranking model | [Apache-2.0](data/reranker.bin.NOTICE.txt) |
| Emoji names and keywords, derived from Unicode CLDR | [Unicode-3.0](data/emoji.NOTICE.txt) |
| Official phrase packs, in [typin-data](https://github.com/typin-ime/typin-data) | CC BY-SA 4.0 |
