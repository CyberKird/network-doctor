# Contributing

Bug reports, translations and code are all welcome. For anything bigger than a fix, open an issue
first, so that you do not work on something that will not fit.

## Setup

Windows 10 or 11, [Rust](https://rustup.rs), and the Visual Studio Build Tools with *Desktop
development with C++*. `rust-toolchain.toml` picks the Rust version.

```powershell
cargo run -- --demo        # made-up data, touches nothing
cargo test --workspace     # needs no network
cargo clippy --workspace --all-targets
```

The first build takes a while, because GPUI is compiled too.

Useful while working on a screen:

| Option | Effect |
|---|---|
| `--demo` | Believable data, no network, no disk |
| `--fake offline`, `--fake dns`, `--fake router`, `--fake cable`, `--fake speed=0.05` | Trouble on demand, together with `--demo` |
| `--screen speed` | Opens on a screen: `home`, `repair`, `diagnostics`, `speed`, `wifi`, `history`, `tools`, `adapters`, `settings` |
| `--language ro`, `--theme light`, `--motion off`, `--graphics flat` | Overrides a setting |
| `--data-dir C:\Temp\nd` | Its own settings, next to an installed copy |

## Layout

| Folder | What is in it |
|---|---|
| `crates/nd-core` | The engine: probes, repairs, monitor, history, updates. Returns numbers and enums, never text. [API.md](crates/nd-core/API.md) is the overview. |
| `crates/nd-app` | The window, the 3D scene, the tray, and every word in both languages (`src/text.rs`) |
| `packaging` | The Windows installer |
| `scripts` | Icon, packaging, installer tests |
| `vendor/gpui` | The interface library, with our changes |

## What to keep in mind

- **Nothing changes the system without a click.** What interrupts the connection asks first and says
  so.
- **Say what is known.** A router that ignores ping is not broken. If something cannot be measured,
  the app says that instead of guessing.
- **Every text exists in English and Romanian.** Short, plain, no jargon where a normal word works.
- **It must run well on an old laptop.** No polling where Windows can notify, no work while nobody is
  looking.
- Tests that need a real network or change something are marked `#[ignore]`.

By sending a change you agree that it is published under GPL-3.0-or-later.
