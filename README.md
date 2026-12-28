# gitctl

A command-line tool for working across many Git repositories as if they were
one.

> gitctl is in development and has no release yet.

```console
$ gitctl sync
platform/api-gateway   switched     switched from feature-x (3 unpushed) to main, fast-forwarded 12 commits
platform/billing       updated      fast-forwarded main 4 commits, stayed on feature-y (local edits)
platform/web           up-to-date
3 repos: 1 switched, 1 updated, 1 up-to-date
```

## Features

- **Sync** fetches every repository below a folder and updates its default
  branch, switching clean repositories back to it. A repository where that
  could lose work is skipped, with the reason. See the
  [sync guide](docs/src/sync.md).

## Installation

gitctl has no release yet. To build it from source, you need a Rust toolchain
and Git:

```console
$ cargo install --path crates/gitctl
```

To set up shell completion and read the manual pages, see
[Shell completion and manual pages](docs/src/shell.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Behavior is specified in
[`specs/`](specs/) before it is built.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
