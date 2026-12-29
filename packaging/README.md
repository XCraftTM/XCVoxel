# Packages and releases

| File | System | Updates itself |
| :--- | :--- | :--- |
| `xcvoxel_<version>_x64-setup.exe`, `_arm64-setup.exe` | Windows, installed for one user account | yes |
| `xcvoxel_<version>_x64_portable.zip`, `_arm64_portable.zip` | Windows, keeps its data next to the program | yes |
| `xcvoxel_<version>_x86_64.AppImage`, `_aarch64.AppImage` | Linux | yes |
| `xcvoxel_<version>_amd64.deb`, `xcvoxel-<version>-1.x86_64.rpm` | Debian, Ubuntu, Fedora, openSUSE, also for ARM | no, shows a hint |
| `xcvoxel_<version>_x86_64.flatpak`, `_aarch64.flatpak` | Every Linux with Flatpak | no, shows a hint |
| `XCVoxel_<version>_universal.dmg` | macOS 12 and later, Apple and Intel processors | yes |

Every package contains the launcher (`xcvoxel`) and the command line (`xcvoxel-cli`).

## Build a package yourself

```bash
cargo install cargo-packager --version 0.11.8 --locked
mkdir -p dist
cargo xtask licenses dist/LICENSES.txt
cargo build --release -p xcvoxel-ui -p xcvoxel-cli
cargo packager --release --formats nsis --packages xcvoxel-ui     # or deb, appimage, dmg
cargo xtask portable --programs target/release --with LICENSE dist/portable.zip
```

A Flatpak is made from the same programs, see [`linux/dev.xcrafttm.xcvoxel.yml`](linux/dev.xcrafttm.xcvoxel.yml).

The settings are in `crates/xcvoxel-ui/Cargo.toml` under `package.metadata.packager`. Packages you
build yourself do not look for updates, because they do not know a key (see below).

## Set up updates once

Each release has a file `update.json` that names the channel (`stable` or `nightly`), version,
commit ID, timestamp, packages and their checksums. It is signed with Ed25519 (`update.json.sig`),
and the launcher only accepts releases with the right signature. By default, official builds check
on startup and every 6 hours, download updates automatically in the background, and show a
**Restart to update** button once verified.

1. Create the key pair: `cargo xtask keygen update.key`
2. In the settings of the repository on GitHub, open *Secrets and variables → Actions* and add
   - the variable `XCVOXEL_UPDATE_KEY` with the public key that the command printed,
   - the secret `XCVOXEL_UPDATE_PRIVATE_KEY` with the content of `update.key`.
3. Store `update.key` in a safe place outside of the repository, for example in a password manager.
   Without it, launchers that are already installed cannot get another update.

## Release channels (Stable & Nightly)

- **Stable:** Tagged releases (`v*`) built by [`release.yml`](../.github/workflows/release.yml) and
  served from `/releases/latest/download/update.json`.
- **Nightly:** Builds of `main` created by [`nightly.yml`](../.github/workflows/nightly.yml) and
  published to the rolling `nightly` pre-release at `/releases/download/nightly/update.json`.
  Nightly versions use SemVer with UTC date and short commit ID:
  `<base>-nightly.<YYYYMMDD>+<short-sha>` (generated via `cargo xtask nightly-version --commit <sha>`).
  Scheduled nightly runs stay skipped automatically until `XCVOXEL_UPDATE_KEY` is configured and
  `main` has commits newer than the current `nightly` tag.

Users can switch between **Stable** and **Nightly** at any time under *Settings → About*.

## Try it on other systems

Three workflows can be started by hand under *Actions*, for all systems or a list of them:

- **Try** builds the launcher on macOS, Linux and Windows on ARM, uses it, runs all tests and starts
  games. The pictures are kept with the run.
- **Release** only builds the packages if it was not started by a tag.
- **Nightly** builds and (when `XCVOXEL_UPDATE_KEY` is configured) updates the rolling `nightly`
  pre-release.

## Publish a version

1. Raise `version` in `Cargo.toml`, run `cargo check`, update the quick-download links in
   `README.md`, and give the notes under `Unreleased` in `CHANGELOG.md` a heading like
   `## [1.2.0] - 2027-01-31`.
2. Commit, then tag and push: `git tag v1.2.0 && git push origin main v1.2.0`
3. The workflow [`release.yml`](../.github/workflows/release.yml) builds the packages and creates a
   draft release. Look through it and publish it. From then on, launchers offer the update.

## Signatures of Windows and macOS

The packages carry no paid certificate. Windows SmartScreen shows a warning for new versions, and
macOS wants the first start confirmed under *System Settings → Privacy & Security*.

## Icons

`packaging/icons` is made from `assets/brand/logo.svg` and `app-icon-macos.svg` in the same folder
with [`resvg`](https://github.com/linebender/resvg), for example
`resvg -w 256 -h 256 logo.svg 256x256.png`.
