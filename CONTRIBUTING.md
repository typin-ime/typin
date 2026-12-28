# Contributing

Thank you for helping with Typin. You do not have to write code: a clear report of a sentence that comes out wrong is just as useful.

## Reporting problems

[Open an issue](https://github.com/typin-ime/typin/issues/new/choose) in Chinese or English. Leave out private text; replace names and addresses with made-up ones.

- **Wrong characters**: give the sentence, what you got, and the text before it if there was any.
- **Wrong names in an official phrase pack**: report them in [typin-data](https://github.com/typin-ime/typin-data/issues).
- **Security problems**: do not open an issue. See [SECURITY.md](SECURITY.md).

## Before you start

- Pick an issue labelled [`ready`](https://github.com/typin-ime/typin/issues?q=is%3Aopen+label%3Aready) and comment that you are working on it. For a new feature, open an issue first, so that nobody builds something that cannot be merged.
- [Typin 0.1.0 Beta 進度](https://github.com/typin-ime/typin/issues/1) lists what is left before the first release.
- Set up your computer with the [development guide](docs/development.md).
- Read the [decision records](docs/adr/) for the area you are changing. If your change goes against one, say so in the issue.

## Writing issues

The [forms](https://github.com/typin-ime/typin/issues/new/choose) ask for the first sections; leave out what you do not know. A maintainer adds the rest before the issue is labelled `ready`. The sections always come in this order:

| Feature or task | Bug |
|---|---|
| 為什麼 (why): who runs into what today | 發生什麼事 (what happened), and what you expected |
| 內容 (what): what it will be like for users | 怎麼重現 (steps to reproduce) |
| 完成條件 (done when): a checklist | 在哪個程式裡 (program) |
| 備註 (notes): limits and related issues, if any | 目前知道的 (known so far): causes, marked as confirmed or not |
| 完成於 (done in): the pull request, once closed | 完成條件 (done when): a checklist |

- **Title**: say what users get or what goes wrong, such as 「匯入其他輸入法的詞庫」 or 「舊式輸入欄重新轉換整句後，無法選字」. No prefix such as `[Bug]`.
- **Words**: write so that somebody who has never seen the code understands why it matters. Explain or leave out internal names. File and function names belong in 內容, 目前知道的 or 備註.
- **Checklist**: each item can be checked by somebody else. Tick it only after checking; if something was left out, say so and link the issue that covers it.
- **Claims**: give the numbers and how they were measured, or leave the claim out.
- **Size**: one problem or one feature per issue. Link related issues by number; GitHub shows their titles.
- **Privacy**: the edit history of an issue is public too. Editing does not remove private text from it.

Example:

```markdown
## 為什麼

換輸入法時，不該丟掉累積多年的詞。

## 內容

- 設定裡列出這台電腦上找到的詞庫，按一下就匯入。
- 匯入後可以隨時關掉。原本的檔案不會更動。

## 完成條件

- [ ] 找不到檔案或格式錯誤時，有清楚的訊息
- [ ] 每種格式都有自動測試
```

Every issue has one label for its type: `bug`, `enhancement` or `documentation`. Open issues also have one that says what happens next:

| Label | Meaning |
|---|---|
| `needs-triage` | New; a maintainer has not looked at it yet |
| `needs-info` | Waiting for an answer from the reporter |
| `ready` | The scope is clear and anybody can start |
| `maintainer` | Needs a decision, an account or a computer that only a maintainer has |

`good first issue` marks `ready` issues that need little knowledge of the code. An issue that will not be done is closed with `wontfix` and the reason. Issues that only track others, such as #1, need no such label.

## Rules that are not negotiable

- The input method and the engine never use the network ([ADR 0007](docs/adr/0007-engine-never-touches-network.md)). CI checks the engine's dependencies. Only `ime-updater` connects, only when the user turned it on, and it only downloads.
- A change that affects which characters are chosen comes with `ime-bench` scores from before and after. This covers code, dictionaries and models. A change that lowers the scores is not merged ([ADR 0008](docs/adr/0008-bench-as-quality-gate.md)). The commands are in the [development guide](docs/development.md#評測); if you do not have the reranking model, a maintainer will run that part.
- Data must come from a source that allows redistribution and modification. Do not copy data from other input methods, and record the source and license in the matching `NOTICE.txt`.
- Never commit private text, credentials or personal dictionaries.

## Language

| Where | Language |
|---|---|
| Commits, branches, pull requests, reviews | English |
| Issues | Chinese or English |
| Release titles and notes | Traditional Chinese, as used in Taiwan |
| `docs/`, `GLOSSARY.md`, code comments | Traditional Chinese, as used in Taiwan |
| Text shown in the program | Traditional Chinese, as used in Taiwan |

Quote Chinese text wherever it is the subject of the change. If you cannot write Chinese comments, write them in English and say so in the pull request.

## Commits

Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```text
<type>(<scope>): <subject>

<body>
```

| Type | Use for |
|---|---|
| `feat` | Something new for users |
| `fix` | A bug |
| `perf` | Faster or smaller, with the same behaviour |
| `refactor` | Restructuring with the same behaviour |
| `test` | Tests, evaluation sentences |
| `docs` | Documentation and mockups |
| `build`, `ci`, `chore` | Build scripts, automation and maintenance |
| `revert` | Undoing an earlier commit |

- The scope is the crate without `ime-`, or the area: `core`, `tsf`, `engine`, `settings`, `design`. Leave it out for repository-wide changes.
- The subject is imperative, starts in lower case and has no trailing period. The whole header is at most 72 characters.
- The body says what changed and why, wrapped at 72 characters.
- Breaking changes add `!` after the type or scope and a `BREAKING CHANGE:` footer.
- Keep one logical change per commit.

Example:

```text
fix(tsf): close the candidate window when the host loses focus

Some hosts never report the focus change, which left the window on
top of other programs.
```

## Pull requests

1. Branch from `main` as `<type>/<short-kebab-description>`, such as `fix/candidate-focus`.
2. Run the checks listed in the [development guide](docs/development.md#測試).
3. Give the pull request a title in the commit format. It becomes the commit message, because pull requests are squash-merged.
4. Fill in the template. Add before and after screenshots for changes to the interface.
5. Add a line to [CHANGELOG.md](CHANGELOG.md) if users will notice the change.

All CI checks must pass. Nobody pushes to `main` directly.

## License

By contributing, you agree that your contribution is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at the user's option, without any additional terms. Data files keep the license stated in their `NOTICE.txt`.
