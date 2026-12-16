<p align="center"><img src="assets/logo/unlace-logo-394b820735.png" alt="Unlace: line art of a black-and-white sneaker coming unlaced" width="520"></p>

<h1 align="center">Unlace</h1>

<p align="center">An agent-first decompiler written in Rust.</p>

<p align="center">
  <a href="https://github.com/coleleavitt/unlace/actions/workflows/tests.yml"><img src="https://github.com/coleleavitt/unlace/actions/workflows/tests.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="https://codspeed.io/coleleavitt/unlace"><img src="https://img.shields.io/endpoint?url=https://codspeed.io/badge.json" alt="CodSpeed"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" alt="License: Apache-2.0"></a>
</p>

Unlace exposes the decisions inside the decompiler as named options that an agent (or a person)
can flip per run, lists them with `unlace catalog`, and speaks `--json`, so an LLM can drive it
end to end. Its engine comes from Kuna, a Rust port of
[Ghidra](https://github.com/NationalSecurityAgency/ghidra)'s decompiler; Unlace adds Apple
platform support and fixes found by comparing its output against IDA 9.5. The formats it reads,
the architectures it is checked on, its output languages, its front ends and what is still
experimental are listed in [docs/status.md](docs/status.md).

| Measured locally, 2026-11-22 | Unlace | IDA 9.5 |
|---|---|---|
| [DecBench](https://decbench.com) O2-noinline, functions with GED 0 | 36.8% | 36.6% |
| DecBench O2-noinline, mean GED (lower is better) | 11.08 | 11.61 |
| Type match, perfect functions on a gcc corpus | 16.9% | 12.2% |

## Install

There are no binary releases yet. With a Rust toolchain:

```bash
git clone https://github.com/coleleavitt/unlace && cd unlace
cargo build --release -p unlace-cli -p unlace-slacomp   # the CLI and the SLEIGH compiler
# No spec build step: each language's .sla is compiled from specs/ on first use and cached.
export PATH="$PWD/target/release:$PATH"
```

## Usage

```bash
unlace decompile ./a.out main                          # one function by name
unlace decompile ./stripped.bin 0x401040 --addr        # or by address
unlace project analyze ./a.out                         # every function, stored in ./a.out.unlace
unlace project export ./a.out.unlace --c              # ...and printed back out as C
unlace decompile ./a.out main --option compareform canonical   # flip a decision
unlace catalog                                         # every option and what it fixes
unlace install-skill                                   # teach Claude Code, Codex or OpenCode to use it
```

Unlace can also replace Ghidra's own decompiler, in the GUI or headless; see the
[Ghidra extension README](integrations/ghidra/UnlaceDecompiler/README.md). The full CLI reference is
[docs/cli.md](docs/cli.md); to call the decompiler from Rust, see [docs/api.md](docs/api.md).

## History

Unlace began on 2026-04-29 as a from-scratch decompiler with its own IR, structuring, 40+
lifters, debugger and emulator; that code is archived on the `master` branch (tag
`unlace-v1-final`). On 2026-11-22 Unlace moved onto Cole's Kuna fork, which carried the Apple
work ported from it.
[docs/architecture/decompiler-ir-landscape.md](docs/architecture/decompiler-ir-landscape.md)
compares the two designs.

## Contributing

[docs/dev-setup.md](docs/dev-setup.md) has the build recipe, the local gates and the git hooks;
[CLAUDE.md](CLAUDE.md) has the rules agents follow in this repo. Before a commit:
`cargo fmt --all --check`, `cargo test -p unlace-harness --test parity` (the datatest and stage
corpora against their baselines) and `python3 tools/check_spec.py`.

## License

Apache-2.0; see [LICENSE](LICENSE) and [NOTICE](NOTICE). Unlace builds on Kuna by Zion Basque
and contributors, whose work is sponsored by the
[Air Force Research Lab](https://www.afrl.af.mil/), [Metalware](https://www.metalware.com/) and
the Department of Defense, and on Ghidra by the NSA.
