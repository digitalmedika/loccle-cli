# Publishing Loccle CLI

From the root of the repository, run:

```bash
./scripts/publish.sh
```

This publishes a public GitHub Release and marks it as `latest`. To build and package without pushing a tag or writing to GitHub, run `./scripts/publish.sh --build-only`.

## Before you run it

- Use Linux x86_64 with local Podman or Docker, Git, `curl`, `unzip`, `tar`, `sha256sum`, and `readelf` (binutils). The build runs in a Debian 12 Rust container, so the host does not need Rust. The script prefers a working Podman installation and falls back to Docker. Set `CONTAINER_ENGINE=podman` or `CONTAINER_ENGINE=docker` to choose explicitly.
- For publishing, install GitHub CLI (`gh`) and run `gh auth login` with write access to `digitalmedika/loccle-cli`. The repository must remain public for the installer to work without signing in.
- Bump the version in `Cargo.toml` and update `Cargo.lock` to match. Commit your changes and push the current branch to GitHub first. The script derives the tag from the version and refuses to overwrite an existing remote tag or release.
- Check out the tested Loccle SDK commit at `../loccle`. Commit any changes to tracked SDK files before packaging. For public releases, the commit must be available in `digitalmedika/loccle`.

## What the script does

The script builds from Git archives of the CLI and SDK, so local files such as `.env` are not included. It verifies the pinned OpenTUI archive, runs `cargo test --locked`, builds the release binary, and records its glibc requirement. It stages the binary, SHA-256 checksum, version-pinned installer, and OpenTUI/FFmpeg notices and corresponding sources in `target/publish-v*/`. When upgrading OpenTUI, update the source pins and checksums in `scripts/publish.sh`.

For a public release, the script pushes the tag, uploads the assets to a draft, checks their SHA-256 digests against GitHub, publishes the draft, and tests the public installer in a temporary installation directory. If a step fails after the tag is pushed, inspect the tag and any draft before retrying. The script will not overwrite them. If the public installer test fails, the release is already live; check the public download before announcing it.

## Public installation

```bash
curl -fsSL https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.sh | bash
loccle --version
```

The installer checks the binary checksum and installs to `~/.local/bin` by default. If the destination is missing from `PATH`, it prints instructions without editing shell configuration. It does not use `sudo`. Reinstalling replaces the installed binary. The checksum detects corruption, not an attacker who can replace both the binary and its checksum.