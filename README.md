# loccle

A Rust-based CLI and Terminal UI (TUI) for **Vibe Coding**, styled after **OpenCode**.

Built on:
- **[OpenTUI](https://opentui.com/docs/bindings/rust/install) (`opentui` v0.9.17)** — native Zig-powered terminal renderer with flexbox layout, streaming `Markdown`, `tree-sitter` syntax-highlighted `Diff` & `Code`, atomic `Extmark` mentions, embedded PTY `TerminalView`, `SplitFooter`, and `TestApp` / `App::headless`.
- **[Loccle SDK](https://github.com/digitalmedika/loccle)** — a Rust AI Agent SDK modeled after the Cline SDK harness, providing SSE streaming, opt-in host tools, 7-stage hooks, tool policies & interactive approval, live steering, SQLite/JSON session persistence with BM25 search, sidecar auto-compaction, and per-turn Git workspace checkpoints.

---

## Features

- **OpenCode-Style TUI**: Minimalist Home Screen for new sessions, Active Session View with left-accented message & tool blocks, collapsible Right Sidebar (Modified Files, Session), mode-colored prompt composer, `Ctrl+P` Command Palette, and a 2-second timed `<leader>` key (`Ctrl+X`).
- **4 Working Modes (`Tab` / `Shift+Tab`)**:
  - **`VIBE`** — Auto-approves read tools and file edits (`apply_patch`), prompts before running shell commands (`run_commands`).
  - **`PLAN`** — Read-only mode for codebase exploration & architecture (`read_files`, `search_codebase`, `fetch_web_content`, `skills`, `ask_question`).
  - **`SAFE`** — Prompts with an interactive `Diff` / command preview before any file edit or shell command.
  - **`AUTO`** *(default)* — Auto-approves all tools, including shell commands (still protected by per-turn Git checkpoints).
- **Live Vibe Steering**: The composer stays active while the agent is running. Press `Enter` to steer the agent mid-run, or `Esc` to interrupt immediately.
- **Default `apply_patch` & Inline Diff Cards**: Syntax-highlighted unified diffs (`tree-sitter`) render directly inside tool cards and the Permission Approval Dock (`[y]` Allow once, `[a]` Always allow in session, `[n]` Reject with feedback).
- **Atomic `@file` Mentions & Multimodal Paste**: Type `@` for a `.gitignore`-aware fuzzy workspace file picker that inserts atomic `Extmark` tokens, and press `Ctrl+V` (or `/attach <image>`) to attach clipboard PNG/JPEG/GIF/WebP screenshots.
- **Time-Travel `/rewind`, `/fork`, BM25 `/search`, & `/compact`**:
  - Automatic per-turn Git snapshots (`checkpoint_hooks`); `/rewind` (`Ctrl+X u`) restores **Chat + Git Workspace Files** or **Chat Only**.
  - `/fork` (`Ctrl+X f`) branches the active conversation; `/search` (`Ctrl+X l`) runs BM25 full-text search across session history.
  - Persisted sidecar auto-compaction (`persisted_compaction` + `auto_basic_compaction`) plus manual `/compact` (`Ctrl+X c`).
- **Embedded PTY Terminal & `--inline` Mode**:
  - Toggleable embedded shell drawer (`Alt+T` / `Ctrl+\`` / `/term`).
  - `loccle --inline` (`SplitFooter` + `Scrollback`) keeps a compact footer pinned at the bottom while writing transcripts to native terminal scrollback.
  - `loccle run "<prompt>"` runs autonomously in headless/CI mode (`submit_and_exit` + `CompletionPolicy::require_tool()`).
- **Modern Terminal Protocols**: `OSC 7577` (auto-resume session on terminal restart), `OSC 7501` (working/blocked/done status reports), and `OSC 52` (one-click `[Copy]` buttons on every code block, diff card, and assistant response).

---

## Installation

Install the [latest release](https://github.com/digitalmedika/loccle-cli/releases/latest). Rust is not required.

### Linux and macOS

Supported platforms: Linux `x86_64` (glibc 2.35 or newer) and macOS `arm64` / `x86_64` (macOS 13 or newer).

```bash
curl -fsSL https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.sh | bash
loccle -v
```

The installer verifies the SHA-256 checksum and installs to `~/.local/bin` without `sudo`. If `loccle` is not found, add `export PATH="$HOME/.local/bin:$PATH"` to your shell configuration.

### Windows x64 (PowerShell)

Download the installer, review it, then run it in PowerShell:

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
& "$env:LOCALAPPDATA\Loccle\bin\loccle.exe" --version
```

The installer verifies the SHA-256 checksum and installs to `%LOCALAPPDATA%\Loccle\bin` without administrator rights. It does not change `PATH`. To use `loccle` in the current PowerShell session:

```powershell
$env:Path = "$env:LOCALAPPDATA\Loccle\bin;$env:Path"
loccle --version
```

To make this permanent, open **Edit environment variables for your account**, select **Path** under **User variables**, add `%LOCALAPPDATA%\Loccle\bin`, then open a new terminal. If `VCRUNTIME140.dll` is missing, install the [Microsoft Visual C++ Redistributable (x64)](https://aka.ms/vc14/vc_redist.x64.exe).

## Build Prerequisites

- **Rust `1.90+`** (`edition = "2024"`, required by `opentui`'s `tree-sitter` feature).
- **`curl` & `unzip`** to fetch the prebuilt OpenTUI native library.
- **`git`** (optional, for per-turn checkpoints and workspace `/rewind`).
- Local `loccle` SDK repository at `../loccle` (as configured in `Cargo.toml`).

---

## Build from Source

Maintainers: see the [publishing guide](PUBLISH.md) for distributing prebuilt binaries and installers.

1. **Fetch the OpenTUI native library (`v0.9.17`)** into `vendor/opentui-native/` (automatically picked up via `.cargo/config.toml` and statically linked):

```bash
./scripts/fetch-opentui.sh
```

2. **Build or install the `loccle` binary**:

```bash
# Debug build
cargo build

# Or install to ~/.cargo/bin to invoke `loccle` directly in your terminal
cargo install --path .
```

> OpenTUI is linked statically, so its shared library is not required at runtime. The Linux release still depends on system libraries, including glibc.

---

## Configuration

`loccle` loads configuration in layered order (highest to lowest priority):

1. **CLI flags** (`--model`, `--provider-url`, `--api-key`, `--mode`, `--edit-tool`, etc.)
2. **Environment variables & `.env`**
3. **Project config**: `<cwd>/.loccle.toml` and `<cwd>/.loccle/config.toml`
4. **Global config**: `~/.config/loccle/config.toml`

Workspace instruction files (**`AGENTS.md`**, **`CLAUDE.md`**, or **`.loccle/instructions.md`**) are automatically discovered and appended to the system prompt.

### Example Environment Variables (`.env`)

The three provider settings below can also be passed as CLI flags. A flag overrides its `.env` value for that invocation; omitted flags still use the normal configuration fallback.

```bash
loccle --model gpt-4.1 --provider-url https://api.openai.com/v1 --api-key '<KEY>'
```

Prefer `.env` or a securely injected `PROVIDER_API_KEY` for real keys. Keys passed as flags can appear in shell history and process arguments.

```bash
PROVIDER_API_KEY="sk-..."
PROVIDER_BASE_URL="https://api.openai.com/v1"
PROVIDER_MODEL="gpt-4.1"
# Optional:
# LOCCLE_MODE="vibe"             # vibe | plan | safe | auto
# LOCCLE_EDIT_TOOL="apply_patch" # apply_patch | editor
```

### Example `~/.config/loccle/config.toml`

```toml
provider_id = "openai-compatible"
model_id = "gpt-4.1"
base_url = "https://api.openai.com/v1"
mode = "vibe"
edit_tool = "apply_patch"
context_window = 128000
max_iterations = 200
supports_images = true

[[models]]
name = "Claude Sonnet 4"
model_id = "anthropic/claude-sonnet-4"
base_url = "https://openrouter.ai/api/v1"
context_window = 200000
edit_tool = "apply_patch"

[[models]]
name = "Qwen2.5 Coder (Local Ollama)"
model_id = "qwen2.5-coder:32b"
base_url = "http://127.0.0.1:11434/v1"
context_window = 32768
```

---

## Usage

```bash
# Launch full-screen OpenCode-style TUI (default)
loccle

# Launch TUI and immediately submit an initial prompt
loccle "Add a /health endpoint and unit tests"

# Run in compact inline split-footer mode (writes to native terminal scrollback)
loccle --inline

# Resume or create a named session in SAFE mode
loccle --session auth-feature --mode safe

# Run an autonomous one-shot task in headless mode
loccle run "Fix all compiler warnings and run cargo test"
```

### CLI Options

| Flag | Description |
| :--- | :--- |
| `-v, -V, --version` | Print the installed Loccle version |
| `-m, --model <MODEL>` | Model ID (env: `PROVIDER_MODEL`) |
| `--provider <ID>` | Provider ID, defaults to `openai-compatible` (env: `PROVIDER_ID`) |
| `--provider-url <URL>` | OpenAI-compatible base URL (alias `--base-url`; env: `PROVIDER_BASE_URL`) |
| `--api-key <KEY>` | Provider API key (env: `PROVIDER_API_KEY`) |
| `--mode <MODE>` | Initial mode: `vibe`, `plan`, `safe`, or `auto` |
| `--edit-tool <TOOL>` | File editing tool: `apply-patch` (default) or `editor` |
| `-s, --session <ID>` | Session ID to resume or create |
| `-C, --cwd <PATH>` | Target workspace directory |
| `--context-window <N>` | Context window token budget (default `128000`) |
| `--max-iterations <N>` | Max tool iterations per user turn (default `200`, env: `LOCCLE_MAX_ITERATIONS`) |
| `--inline` | Run in compact inline split-footer mode |

---

## Keybindings & Slash Commands

### Keybindings

| Shortcut | Action |
| :--- | :--- |
| `Enter` | Send prompt (or **Live Steer** while the agent is running) |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Insert newline in composer |
| `Tab` / `Shift+Tab` | Cycle mode (`VIBE` ↔ `PLAN` ↔ `SAFE` ↔ `AUTO`), or accept item in `@file` popup |
| `Esc` | Interrupt active agent run / close active modal or popup |
| `Ctrl+P` | Open Command Palette |
| `Ctrl+V` | Paste image (PNG/JPEG/WebP/GIF) or text from clipboard |
| `Alt+T` / `Ctrl+\`` | Toggle Embedded PTY Terminal drawer |
| `Ctrl+B` | Toggle Right Sidebar |
| `Ctrl+X n` | New session |
| `Ctrl+X l` | List sessions & BM25 full-text search |
| `Ctrl+X m` | Select model preset |
| `Ctrl+X u` | Open Git Checkpoint Rewind modal |
| `Ctrl+X f` | Fork active session into a new branch |
| `Ctrl+X c` | Compact session context now (`/compact`) |
| `Ctrl+X y` | Copy last assistant response to clipboard (`OSC 52`) |
| `Ctrl+X t` | Toggle Thinking / reasoning blocks |
| `Ctrl+X q` | Quit `loccle` |

### Slash Commands

- `/mode [vibe|plan|safe|auto]` — Switch working mode & tool policy live
- `/model [model-id]` — Open model picker or switch model directly
- `/rewind [turn]` — Open Git checkpoint picker or roll back directly to a turn
- `/fork [name]` — Branch the current conversation into a new session
- `/search <query>` — BM25 full-text search across past sessions
- `/sessions [id]` — Browse sessions or resume a specific session
- `/compact` — Compact context and update the persisted compaction sidecar
- `/term` — Toggle the embedded PTY terminal drawer
- `/copy` — Copy the last assistant response (`OSC 52`)
- `/paste` / `/attach <image-path>` — Attach a multimodal image
- `/sidebar`, `/thinking`, `/new`, `/clear`, `/help`, `/quit`

---

## Testing

All unit and integration tests run **100% locally with no network access and no physical TTY**, using `opentui::testing::TestApp`, `App::headless`, and mock `AgentModel` implementations:

```bash
cargo test
```

---

## Architecture Overview

```text
src/
├── main.rs            # `loccle` binary entrypoint (OSC7577 capture, TUI / inline / headless dispatch)
├── cli.rs             # Clap CLI arguments & subcommands
├── config.rs          # Layered TOML/env config loader + AGENTS.md/CLAUDE.md discovery
├── modes.rs           # 4 working modes & loccle::ToolPolicy mapping
├── headless.rs        # Non-interactive autonomous runner (`loccle run`)
├── workspace/         # `ignore`-based workspace file index (`@file`) & Git metadata
├── agent/             # Tokio SessionController, EventCoalescer, TuiBridgePlugin, diff preview, context
└── ui/                # OpenTUI theme, layered Keymap, full-screen layout, inline SplitFooter, & widgets
```

See [PLAN.md](PLAN.md) for the full architecture blueprint and development checklist.
