# Contributing

Thank you for helping with Typin. You do not have to write code: a clear report of a sentence that comes out wrong is just as useful.

## Reporting problems

[Open an issue](https://github.com/typin-ime/typin/issues/new/choose) in Chinese or English. Leave out private text; replace names and addresses with made-up ones.

- **Wrong characters**: give the sentence, what you got, and the text before it if there was any.
- **Wrong names in an official phrase pack**: report them in [typin-data](https://github.com/typin-ime/typin-data/issues).
- **Security problems**: do not open an issue. See [SECURITY.md](SECURITY.md).

## Before you start

- Comment on the issue you want to work on. For a new feature, open an issue first, so that nobody builds something that cannot be merged.
- Set up your computer with the [development guide](docs/development.md).
- Read the [decision records](docs/adr/) for the area you are changing. If your change goes against one, say so in the issue.

## Rules that are not negotiable

- The input method and the engine never use the network ([ADR 0007](docs/adr/0007-engine-never-touches-network.md)). CI checks the engine's dependencies. Only `ime-updater` connects, only when the user turned it on, and it only downloads.
- A change that affects which characters are chosen comes with `ime-bench` scores from before and after. This covers code, dictionaries and models. A change that lowers the scores is not merged ([ADR 0008](docs/adr/0008-bench-as-quality-gate.md)). The commands are in the [development guide](docs/development.md#評測); if you do not have the reranking model, a maintainer will run that part.
- Data must come from a source that allows redistribution and modification. Do not copy data from other input methods, and record the source and license in the matching `NOTICE.txt`.
- Never commit private text, credentials or personal dictionaries.

## Language

| Where | Language |
|---|---|
| Commits, branches, pull requests, reviews, release notes | English |
| Issues | Chinese or English |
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
