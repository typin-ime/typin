# Privacy

[繁體中文](PRIVACY.zh-TW.md)

What you type stays on your computer. Typin has no accounts, no telemetry and no advertising, and we receive nothing from you.

## What it reads

| What | Why | Kept? |
|---|---|---|
| The keys you press while Typin is on | To compose the sentence | In memory, until sent or cleared |
| Up to 128 characters before the cursor | To choose characters that fit | In memory only |
| Text you select or have just sent, and the text around it | To choose again, with <kbd>Win</kbd>+<kbd>/</kbd> | In memory only |

In password fields Typin does not read the text around the cursor, and it types letters and numbers only. Some programs turn the input method off there themselves.

Characters are chosen by a separate program on the same computer, `ime-engine.exe`. It refuses connections from other computers.

The settings window checks whether other Zhuyin input methods have a user dictionary on this computer. It reads one only when you choose to import it, never changes it, and saves the imported words as a phrase pack.

## What it saves

These are text files in `%APPDATA%\Typin`. You can open, edit, back up and delete them.

| File | What is in it |
|---|---|
| `user_dict.txt` | Words you added, and words you hid |
| `user_dict.learned.txt` | What Typin learned from the characters you chose: the word, its reading, the word before it, how often, and the date |
| `quick_phrases.txt` | Your quick phrases |
| `glyphs.txt` | The character forms you prefer, such as 臺 or 台 |
| `packs\` | Phrase packs, including lists you imported. A pack you remove is kept until you next open the settings, so that you can undo it |
| `pictures\` | The pictures you chose as the background of the candidate window or as taskbar icons: smaller copies, without the names of the original files or details such as where they were taken. A picture you remove is kept until you next open the settings, so that you can undo it |
| `*.corrupt.*` | A copy of a file that could not be read |
| `taskbar.ico`, `taskbar-light.ico`, `taskbar-dark.ico` | The taskbar icon you chose for the input method, and its versions for light and dark taskbars |

Each learned record holds a word and the one before it, not whole sentences. Records are written only around characters you chose by hand. If you moved these files with the `UserFolder` option, the first four are in that folder.

If you turn on automatic updates, downloaded dictionaries and models, and the time and result of the last check, are in `%LOCALAPPDATA%\Typin\updates`.

Your options are in the registry, under `HKEY_CURRENT_USER\Software\Typin`.

The settings window is displayed by Microsoft Edge WebView2, a part of Windows. It keeps its own working files in `%LOCALAPPDATA%\io.github.typin-ime.settings`.

None of these files are encrypted. Programs that run under your Windows account can read them.

## When it connects to the internet

**The input method and the engine: never.** They contain no networking code, and every change to the engine is checked for it automatically.

**The settings window:** Typin's own code does not connect either. Two things can:

- WebView2 is made by Microsoft and updates its own components while the settings window is open. That window shows your words, but its page is not allowed to make network requests. Microsoft describes it in its [privacy statement](https://privacy.microsoft.com/privacystatement).
- 「原始碼」, 「回報問題」 and 「前往下載」 open GitHub in your browser when you click them.

**The windows for installing and removing:** every file is inside the installer, so nothing is downloaded. They are also displayed by WebView2, as described for the settings window.

**Automatic updates:** off until you turn them on in 「Typin」 › 「更新」. While they are off, nothing connects and nothing waits in the background.

When they are on, a separate program, `ime-updater.exe`, checks once a day and when you click 「檢查」. It downloads dictionaries, phrase packs and the model from our releases on GitHub. It only asks for files by name: it sends no words, no settings, no version and no identifier. As with any download, GitHub sees your IP address, which is covered by the [GitHub privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement). Files are used only if their signature is ours.

## How to delete it

- **Learned records**: 「Typin」 › 「學習紀錄」, one at a time or all at once.
- **Your words and phrase packs**: 「Typin」 › 「詞庫」.
- **Everything**: remove Typin in "Installed apps" of Windows and choose 「刪除我的詞和設定」 (delete my words and settings). This deletes the files and the registry key above, and they cannot be recovered. In a folder chosen with `UserFolder`, only the files of Typin are deleted. If you choose to keep them, only the downloaded data and the working files of the settings window are deleted, so that you can install Typin again without losing your words. Only your Windows account is affected.

## When you report a problem

Issues on GitHub are public. Do not attach the files above, and replace private text with something made up.

If a program crashes, Windows itself may send a crash report to Microsoft, depending on your Windows settings.
