# OpenTaiko-Hub
Launcher, updater and asset manager for OpenTaiko.

## Credits
### Contributor credits
> * [BeaniCraft/The 0.1.6 and 0.1.7 updates](https://github.com/BeaniCraft)
> * [IID/Revisions for Chinese (Traditional)](https://github.com/IepIweidieng)
> * [Taichenko/Revisions for Chinese (Simplified)](https://github.com/Taichenko)

---

### Theme credits
#### OpenTaiko Hub themes
> * [BeaniCraft/"Gleaming Sky", "888", "Deceiver", "Onyx", "Pearl", and "OpenTaiko-Kun".](https://github.com/BeaniCraft)

#### Skeleton preset themes
The Skeleton preset themes are themes provided by [Skeleton UI.](https://www.skeleton.dev/ ) (Specifically Skeleton v2.)
<br>You can find info about the provided Skeleton themes [here.](https://www.skeleton.dev/docs/design/themes)

#### Fonts and icons
> * [Quicksand, Space Grotesk, Abril Fatface and Playfair Display](https://github.com/google/fonts) (SIL Open Font License 1.1)
> * [Lucide](https://lucide.dev/) icons (ISC License)

## How to Test Locally

The Hub is a Rust workspace: a native app built on [GPUI](https://www.gpui.rs/) and [GPUI Component](https://github.com/longbridge/gpui-component).

| Crate | Contents |
| --- | --- |
| `crates/hub-app` | The window, pages and components |
| `crates/hub-core` | Downloads, installs, the song library, saves and game launching |
| `crates/hub-model` | Logic with no file or network access (versions, catalogs, themes) |
| `crates/hub-i18n` | Translations, read from `locales/` |

### First Time: Environment Set up

Install Rust with [rustup](https://rustup.rs/). The version in `rust-toolchain.toml` is installed on the first build.

- Windows: the Visual Studio C++ build tools.
- Linux (Debian/Ubuntu): `sudo apt install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libxcb1-dev libfontconfig1-dev libfreetype6-dev libasound2-dev`.

Warning: Using WSL (Windows Subsystem for Linux) to test the project will not work because the path for Windows version of OpenTaiko is different. Installing natively on the Windows side is necessary.

### Build and Launch

Run `cargo run` at the root of the repository. `cargo test --workspace` runs the tests, `cargo clippy --workspace --all-targets` and `cargo fmt --all` check and format the code.

A dev build keeps its instances, songs and logs in `dev-hub/` at the root of the repository (ignored by git), so `cargo clean` never deletes them. Set `OTK_HUB_ROOT` to use another folder.

## How to Build Locally

Use the release build from GitHub action is usually enough. To build the installers yourself, install [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) (`cargo install cargo-packager --locked`), then run `cargo packager -c packaging/Packager.toml --formats nsis` on Windows, or `--formats deb,appimage` on Linux.
