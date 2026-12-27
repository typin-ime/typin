# Install Typin

English · [繁體中文](install.zh-TW.md)

You need 64-bit Windows 11. The installer is only on the [Releases](https://github.com/typin-ime/typin/releases) page. Do not download it from anywhere else.

The Beta has no code signature yet, so Windows does not know who made it and will warn you a few times. This page says what each warning means and what to do.

## Steps

1. Download `TypinSetup-<version>.exe`. If the browser says that the file is not commonly downloaded, choose to keep it.
2. Open it. If you see "Windows protected your PC", select "More info", then "Run anyway". This is SmartScreen. It stops programs it has not seen before; it does not mean that a virus was found.
3. Choose the features and phrase packs you want, then select 「安裝」.
4. When Windows asks whether to allow changes, select "Yes". The publisher is shown as "Unknown". An input method is installed for the whole computer, so this needs administrator permission. On a standard account, ask an administrator to enter their password. Your choices are still saved to your own account.
5. Select 「重新啟動」 to restart the computer. If you choose 「稍後」, programs that were already open may not be able to use Typin until you reopen them.
6. Press <kbd>Win</kbd>+<kbd>Space</kbd> until 「Typin」 is selected, and start typing.

The installer contains every file and does not need a network connection. If Chinese (Taiwan) is not among the languages of Windows, the installer adds it, because Windows lists the input method under that language.

## Check the file first

The notes of each release list the SHA-256 of the installer. Open PowerShell in your download folder and compare:

```powershell
Get-FileHash .\TypinSetup-*.exe
```

## It cannot be installed while Smart App Control is on

Smart App Control blocks programs without a signature. There is no "Run anyway", and [a single program cannot be allowed](https://support.microsoft.com/Windows/Security/Threat-Malware-Protection/smart-app-control-frequently-asked-questions). If it is on, please wait for a signed version. It protects your whole computer, so we do not recommend turning it off for Typin.

To see whether it is on, open Windows Security › App & browser control › Smart App Control.

## Update

Download the new installer and run it again. Your words, learned records, options and phrase packs are kept. Select 「重新啟動」 on the last page to restart the computer. If you choose 「稍後」, programs that are already open have to be closed and opened again to use the new version. Until then, you may only be able to type English in them.

Dictionaries, phrase packs and the model can update themselves if you turn it on in 「Typin 設定」 › 「更新」. It is off by default.

## Remove

Open Settings › Apps › Installed apps, find 「Typin」 and select "Uninstall". Typin asks whether to keep your words and settings:

- **Keep** (default): install Typin again and carry on.
- **Delete**: your own words, what was learned, quick phrases, preferred characters, phrase packs and options are deleted and cannot be recovered. Only your Windows account is affected. In a folder that you chose yourself, only the files of Typin are deleted.

If you answer "No" when Windows asks for permission, or if the removal fails, nothing is deleted. Program files that are still used by an open program are deleted when the computer restarts.

The [privacy notice](../PRIVACY.md) lists the files and where they are.

## Install with the MSI only

`Typin.msi` has the same content without the pages for choosing features. Features start with their default values and all phrase packs are on; you can change both in 「Typin 設定」. `msiexec /i Typin.msi /qn` shows no window at all, which is useful for many computers. Removing it with `msiexec /x` never asks, and keeps the words and settings of every user.
