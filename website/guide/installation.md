# Installation

## Native bundles

Download the bundle for your platform from
[GitHub Releases](https://github.com/jamesbrink/burnrate/releases/latest):

- **macOS** — `.dmg` (`Burnrate.app`). Release builds are Developer ID-signed.
- **Linux** — standalone native binary (pure-Rust `ksni` tray, no GTK3/WebKitGTK required).

## From crates.io

Pure Rust — zero Node.js or WebView toolchain required:

```sh
cargo install burnrate
```

To omit the GitHub Releases update checker entirely (for package-manager builds or offline preference):

```sh
cargo install burnrate --no-default-features
```

## With Nix

The repository is a flake exposing the package for `x86_64-linux`,
`aarch64-linux`, and `aarch64-darwin`:

```sh
nix run github:jamesbrink/burnrate
```

## Update checker

Burnrate includes a built-in GitHub Releases update checker under **Settings → Updates** (and via the tray's **Check for Updates…** menu item), displaying inline release notes and a direct download link for your platform.

Two channels are available:

- **Stable** — tagged releases.
- **Nightly** — rolling pre-releases built from `main`.

::: tip Keychain and code signatures
On macOS the keychain binds its "Always Allow" grant to the app's code
signature, so a signed install (the released `.dmg`) remembers the grant. An
unsigned local build re-prompts on every launch — see
[Troubleshooting](/guide/troubleshooting#keychain-re-prompts-on-every-launch).
:::
