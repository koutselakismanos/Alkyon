# Contributing to Alkyon

You can help by reproducing an issue, improving the [installation guide](docs/install.md)
or sending a patch. For security concerns, follow [SECURITY.md](SECURITY.md).

## Report a problem

[Search existing issues](https://github.com/koutselakismanos/Alkyon/issues) first.
If you find a match, add any new reproduction steps or affected versions there.
Otherwise [choose a report form](https://github.com/koutselakismanos/Alkyon/issues/new/choose).

Run `alkyon doctor` or choose **Settings → About → Copy diagnostics** to collect
system details locally. Use `alkyon doctor --json` for structured output or
`alkyon --version` for just the version and commit when available.
For a regression, include the last working version if you know it. Check screenshots
and logs for private information before posting.

## Work on a change

For a large feature, open a feature request first so we can discuss the workflow.
For a small fix, feel free to send a pull request directly.

1. Fork the repository and create a branch from `main`.
2. Follow the [build instructions](README.md#building-from-source) for your distribution.
   You can run the checks below without installing Alkyon.
3. Keep each change focused. Follow the surrounding style and avoid unrelated formatting.
4. Add a regression test when fixing a bug. Use temporary XDG directories for tests
   that write settings.

Shared components and compositor integrations live in `crates/kit`. The desktop
lives in `crates/shell`. Companion apps have their own crates. Check both
Hyprland and niri when changing shared behavior, or document any differences.

Read the [security model](docs/security.md) before changing authentication,
privileged operations or file handling. Run Settings as a regular user.

## Verify and submit

```sh
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked
```

For a focused test run, use a package name such as `cargo test -p alkyon-settings`.
Some GTK tests skip without a display. Avoid starting a second shell in a running
Alkyon session.

Use a descriptive title such as `Files: restore focus after renaming a folder`.
Explain the problem, link related issues and say what you tested. Include
screenshots for visible changes and mention any environments you couldn't test.
