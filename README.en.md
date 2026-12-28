<p align="center"><img src="settings/web/logo.svg" width="72" alt=""></p>
<h1 align="center">Typin</h1>
<p align="center">An offline, lightweight Zhuyin (Bopomofo) input method for Windows, written in Rust.</p>
<p align="center"><a href="https://typin-ime.github.io/">Website</a> · <a href="https://typin-ime.github.io/guide/">User guide</a> · <a href="docs/README.md">Documentation</a> · <a href="README.md">繁體中文</a></p>

> [!NOTE]
> Typin is in Beta. Download it from [Releases](https://github.com/typin-ime/typin/releases/latest). It supports 64-bit Windows 11 and the Daqian (大千) keyboard layout, and does not work in 32-bit programs yet. The website and most of the documentation are in Traditional Chinese.

## Performance

| Item | Measured | [Limit](docs/resource-gates.md) |
|---|---|---|
| Latency per key (p99) | 1.85 ms | 3 ms |
| Engine memory | 90 MB | 150 MB |
| Start to first character | 0.08 s | 0.5 s |

## How it works

```mermaid
flowchart TB
  dll["ime_tsf.dll<br/>loaded into every program<br/>keys and candidates"]
  subgraph engine["ime-engine.exe (resident, shared by all programs)"]
    direction LR
    key["Keys<br/>→ syllables"] --> lattice["Word lattice<br/>+ n-gram"] --> best["10 best<br/>sentences"] --> model["Reranker"]
    data[("Base dictionary<br/>Phrase packs<br/>Learned words")] --> lattice
    before["Text before<br/>the cursor"] --> model
  end
  dll <-->|"named pipe"| engine

  classDef box fill:none,stroke:#8b949e
  classDef main fill:#ffc53d,stroke:#ffc53d,color:#1f2328
  class engine,dll,key,lattice,best,data,before box
  class model main
```

1. **Thin shell**: Windows loads `ime_tsf.dll` into each program through TSF. It only handles keys and drawing. The engine is a separate process, so a crash there does not take down the program you are typing in.
2. **Candidate sentences**: the syllables become a word lattice, and unigram and bigram scores give the 10 best sentences.
3. **Reranking**: a small Transformer reads the text before the cursor and those 10 sentences, scores how natural each one is, adds the n-gram score, and picks the highest total. If it needs more than 16 ms, the n-gram result is used.

Design decisions (in Chinese): [why the engine is a separate process](docs/adr/0003-out-of-process-engine.md), [why n-grams plus a small model](docs/adr/0004-hybrid-ngram-neural-offline.md).

## Reranking model

| Item | Details |
|---|---|
| Architecture | Character-level causal Transformer: 5 layers, 256 dimensions, 4 attention heads |
| Size | 5.32 million parameters; a 21 MB file, quantized to int8 when loaded (about 11 MB of weights) |
| Training | Traditional Chinese text from CC-100, then distilled from [Breeze-7B](https://huggingface.co/MediaTek-Research/Breeze-7B-Base-v1_0) |
| Inference | Hand-written in Rust with AVX2 and AVX-VNNI; CPU only, no inference framework |
| Cache | The KV cache for the context and for sentence prefixes is kept between keys, so only new characters are computed |

Inference is in [`crates/neural`](crates/neural) and training in [`scripts/train-reranker`](scripts/train-reranker). The method and results are in the [experiment notes](docs/experiments/2026-12-24-reranker-v1.md).

## Privacy

- **The input method and the engine never connect to the internet.** CI checks their dependencies and fails on any networking crate or Windows networking API.
- **Only `ime-updater` connects.** It is off by default, only downloads dictionaries and models, and verifies an ECDSA P-256 signature and SHA-256 hashes.
- **What Typin learns stays on your computer**, in text files you can open, edit and delete. The text before the cursor is only used in memory and never saved.

[PRIVACY.md](PRIVACY.md) lists every file.

## Build

You need Rust, Visual Studio Build Tools, Node.js and PowerShell 7.

```powershell
git clone https://github.com/typin-ime/typin
cd typin
cargo test --workspace

# Build the base dictionary
./scripts/fetch-libchewing-data.ps1
cargo run --release -p ime-tools -- build-dict --rev 6edeee888a5f555e5f3a8dd68ecfbd299d6b8591

# Try it in the terminal without installing: prints 你好
cargo run --release -p ime-bench -- type "su3cl3"

# Install it on Windows; remove it with tsf-uninstall.ps1
./scripts/tsf-install.ps1
```

The reranking model cannot be downloaded yet. Typin works without it, but then only the n-gram scores choose the characters. See the [development guide](docs/development.md) for details.

## Code layout

| Path | Contents |
|---|---|
| [`crates/core`](crates/core) | Syllables, keyboard, word lattice, decoder; no platform code or I/O |
| [`crates/neural`](crates/neural) | Inference for the reranking model |
| [`crates/learn`](crates/learn) | Learns from the characters the user chooses; its influence is capped and fades over time |
| [`crates/engine`](crates/engine) | The resident engine: loads the dictionaries and the model, answers every key |
| [`crates/tsf`](crates/tsf) | The TSF shell; candidates are drawn with Direct2D and DirectWrite |
| [`crates/updater`](crates/updater) | The updater, the only part that connects to the internet |
| [`crates/bench`](crates/bench) | Conversion benchmarks |
| [`settings`](settings), [`installer`](installer) | Settings and setup windows, built with Tauri 2 |

The full list is in the [development guide](docs/development.md#結構). Phrase packs live in their own repository, [typin-data](https://github.com/typin-ime/typin-data).

## Contributing

- **Wrong characters, crashes and ideas**: [open an issue](https://github.com/typin-ime/typin/issues/new/choose), in Chinese or English.
- **Code**: start with [CONTRIBUTING.md](CONTRIBUTING.md). A change that affects which characters are chosen needs [benchmark scores](docs/development.md#評測), and is not merged if they drop.
- **Words**: open a pull request in [typin-data](https://github.com/typin-ime/typin-data).
- **Security problems**: see [SECURITY.md](SECURITY.md).

## License

The program is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The data and the font have their own licenses:

| Item | License |
|---|---|
| Base dictionary, derived from [libchewing](https://codeberg.org/chewing/libchewing-data) | [LGPL-2.1](crates/tools/lexicon/LGPL-2.1.txt) |
| Word-pair frequencies, derived from libchewing | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| Reranking model | [Apache-2.0](data/reranker.bin.NOTICE.txt) |
| Emoji names and keywords, derived from Unicode CLDR | [Unicode-3.0](data/emoji.NOTICE.txt) |
| Official phrase packs, in [typin-data](https://github.com/typin-ime/typin-data) | Stated at the top of each file |
| Setup window font, Chiron GoRound TC | [OFL-1.1](installer/web/fonts/OFL.txt) |
