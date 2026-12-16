# Publishing Loccle CLI

From the root of the repository, run:

```bash
./scripts/publish.sh
```

This publishes a public GitHub Release for the current host platform (Linux `x86_64` or macOS `arm64`/`x86_64`) and marks it as `latest`.

Useful flags:

- `./scripts/publish.sh --build-only` — build and package into `target/publish-v*/dist/` without pushing a tag or writing to GitHub.
- `./scripts/publish.sh --attach` — attach this platform's assets to an existing GitHub Release for the current version tag (verifies that the remote tag points to `HEAD` and refuses to overwrite existing platform assets).
- `./scripts/publish.sh --target <host|arm64|x86_64|all>` — macOS only; selects the macOS target architecture(s) to build (default: `host`). Use `--target all` to build both `loccle-darwin-arm64` and `loccle-darwin-x86_64` from one Mac.

### Windows (`x86_64`)

Run from PowerShell on Windows x64:

```powershell
.\scripts\publish.ps1 -BuildOnly  # Test, build, and stage assets without writing to GitHub
.\scripts\publish.ps1 -Attach     # Add Windows assets to an existing release for this commit
.\scripts\publish.ps1             # Create a new public release and mark it as latest
```

- Requires PowerShell 5.1+, the Rust `x86_64-pc-windows-msvc` toolchain, Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK, Git, `curl.exe`, and `tar.exe`. Publishing also requires `gh` and the common requirements below.
- Builds from the committed `HEAD` of the CLI and the sibling SDK, even in `-BuildOnly` mode. The build stages `loccle-windows-x86_64.exe`, its SHA-256 checksum, the version-pinned `install.ps1`, and the license notices and corresponding sources under `target/publish-v*/dist/`. OpenTUI is statically linked; no OpenTUI DLL is shipped. When upgrading OpenTUI, update the source pins and checksums in both publish scripts.
- `-Attach` requires the remote tag to point to the same commit and refuses to overwrite existing Windows assets. The script verifies uploaded asset digests and smoke-tests the public installer in a temporary installation directory once the release is live.

## Before you run it

### Linux (`x86_64`)

- Use Linux `x86_64` with local Podman or Docker, Git, `curl`, `unzip`, `tar`, `sha256sum`, and `readelf` (binutils). The build runs in a Debian 12 Rust container, so the host does not need Rust. The script prefers a working Podman installation and falls back to Docker. Set `CONTAINER_ENGINE=podman` or `CONTAINER_ENGINE=docker` to choose explicitly.

### macOS (`arm64` / `x86_64`)

- Use macOS (`arm64` or `x86_64`) with Xcode Command Line Tools (`xcode-select --install`), Rust `1.90+` (`cargo` and `rustc`), Git, `curl`, `unzip`, `tar`, `otool`, `lipo`, `codesign`, and `sha256sum` or `shasum`.
- To cross-compile the other architecture (e.g. `--target x86_64` or `--target all` on Apple Silicon), install the Rust target first:
  ```bash
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  ```
- By default, binaries target `MACOSX_DEPLOYMENT_TARGET=13.0` (matching OpenTUI's native library minimum macOS version) and are ad-hoc code-signed. Set `MACOSX_DEPLOYMENT_TARGET` to override the minimum macOS version, or set `MACOS_CODESIGN_IDENTITY` (for example, a Developer ID Application identity) to sign the release binaries with hardened runtime and timestamp.

### Common requirements

- For publishing, install GitHub CLI (`gh`) and run `gh auth login` with write access to `digitalmedika/loccle-cli`. The repository must remain public for the installer to work without signing in.
- Bump the version in `Cargo.toml` and update `Cargo.lock` to match. Commit your changes and push the current branch to GitHub first. The script derives the tag from the version and refuses to overwrite an existing remote tag or release unless `--attach` is explicitly passed for a second platform.
- Check out the tested Loccle SDK commit at `../loccle`. Commit any changes to tracked SDK files before packaging. For public releases, the commit must be available in `digitalmedika/loccle`.

## Multi-platform release workflow

To ship Linux, macOS, and Windows binaries under the same tag `vX.Y.Z`:

1. On the first machine (for example, Linux `x86_64`), check out the release commit and run:
   ```bash
   ./scripts/publish.sh
   ```
2. On the second machine (for example, macOS), check out the exact same commit and attach the macOS assets to that release:
   ```bash
   ./scripts/publish.sh --attach --target all
   ```

3. On Windows, check out the same release commit and SDK commit, then run:
   ```powershell
   .\scripts\publish.ps1 -Attach
   ```

The order is interchangeable. If Windows publishes first, the first Linux or macOS `--attach` also adds `install.sh` to the release.

## What the Linux/macOS script does

The script builds from Git archives of the CLI and SDK, so local files such as `.env` are not included. It verifies the pinned OpenTUI archive(s), runs `cargo test --locked`, builds the release binary, and verifies its runtime requirements (`glibc` via `readelf` and `ldd` on Linux; architecture via `lipo`, minimum macOS version and system-only dynamic libraries via `otool`, and signature via `codesign` on macOS). It stages the binary, SHA-256 checksum, version-pinned installer, and OpenTUI/FFmpeg notices and corresponding sources in `target/publish-v*/`. When upgrading OpenTUI, update the source pins and checksums in `scripts/publish.sh`.

For a new public release, the script pushes the tag, uploads the assets to a draft, checks their SHA-256 digests against GitHub, publishes the draft, and tests the public installer in a temporary installation directory. With `--attach`, it verifies the existing remote tag matches `HEAD`, confirms none of the new platform assets already exist on the release, uploads and verifies their SHA-256 digests, appends platform metadata to the release notes, and tests the public installer when the host architecture is included. If a step fails after the tag is pushed, inspect the tag and any draft before retrying. The script will not overwrite them. If the public installer test fails, the release is already live; check the public download before announcing it.

## Public installation

```bash
curl -fsSL https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.sh | bash
loccle --version
```

The installer supports Linux `x86_64`, macOS `arm64` (Apple Silicon), and macOS `x86_64` (Intel). It verifies the binary SHA-256 checksum (`sha256sum` or `shasum -a 256`) and installs to `~/.local/bin` by default. If the destination is missing from `PATH`, it prints instructions without editing shell configuration. It does not use `sudo`. Reinstalling replaces the installed binary. The checksum detects corruption, not an attacker who can replace both the binary and its checksum.

### Windows x64 (PowerShell)

Once the latest release includes `install.ps1`, download it before running it so you can review it:

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
& "$env:LOCALAPPDATA\Loccle\bin\loccle.exe" --version
```

The installer checks the binary's SHA-256 before copying it to `%LOCALAPPDATA%\Loccle\bin`. It does not require administrator rights or change `PATH`; it prints instructions if needed. Use `-InstallDir <path>` or `LOCCLE_INSTALL_DIR` to choose another directory. If `VCRUNTIME140.dll` is missing, install the [Microsoft Visual C++ Redistributable (x64)](https://aka.ms/vc14/vc_redist.x64.exe).
