# Loccle CLI (`loccle`) — Rencana Pengembangan

Aplikasi CLI & Terminal UI (TUI) berbasis Rust untuk **Vibe Coding** bergaya **OpenCode**, dibangun di atas:
- **UI Engine**: [`opentui`](https://opentui.com/docs/bindings/rust/install) (`v0.9.17`, native Zig renderer + Rust bindings, static linking, `tree-sitter`, `tokio`, `keymap`).
- **AI Agent SDK**: `loccle` (`../loccle`, Rust AI Agent SDK setara Cline SDK harness dengan SSE streaming, host tools, hooks, policies, live steering, session persistence, dan git checkpoints).

---

## Keputusan Desain Utama

| Aspek | Keputusan | Detail Teknis |
| :--- | :--- | :--- |
| **Nama Binary CLI** | `loccle` | Package Cargo `loccle-cli` dengan `[[bin]] name = "loccle"`, dijalankan langsung sebagai `loccle` di terminal. |
| **Gaya Antarmuka TUI** | **OpenCode Style** | Full-screen TUI workspace: *Home Screen* minimalis saat sesi kosong, *Session View* dengan *left-accent message/tool blocks*, *collapsible right sidebar* (Context & Modified Files), *composer berbingkai warna mode*, `Ctrl+P` Command Palette, dan `<leader>` (`Ctrl+X`) key chords. |
| **Tool Edit Default** | `apply_patch` | Menggunakan `loccle::core::apply_patch_tool()` secara default untuk multi-file contextual patch (opsi fallback ke `editor_tool()` per profil model lewat konfigurasi `edit_tool = "editor"`). |
| **Cakupan Eksekusi Awal** | **Tahap 1 – Tahap 3** | Fokus merampungkan fondasi native OpenTUI, CLI `loccle`, async bridge, core TUI bergaya OpenCode (streaming + live steering), 4 mode kerja, preview `Diff` untuk `apply_patch`, serta *interactive tool approval* & `ask_question`. |

---

## Arsitektur & Tata Letak TUI (Gaya OpenCode)

### 1. Sketsa Visual TUI

**A. Home Screen (Sesi Baru / Kosong)**
```text
╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│                                                                                                               │
│                                                  l o c c l e                                                  │
│                                           v0.1.0 • vibe coding cli                                            │
│                                                                                                               │
│                      ╭── Prompt (VIBE) ────────────────────────────────────────────────╮                      │
│                      │ > Bangun endpoint healthcheck di src/api/mod.rs█                │                      │
│                      │                                                                 │                      │
│                      │ [VIBE]  openai-compatible / gpt-4.1                             │                      │
│                      ╰─────────────────────────────────────────────────────────────────╯                      │
│                                                                                                               │
│                            tab switch mode          ctrl+p command palette                                    │
│                            ctrl+x n new session     ctrl+x m select model                                     │
│                                                                                                               │
│  ~/Documents/project/my-app (git: main)                                                        loccle v0.1.0  │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
```

**B. Active Session View (Split Timeline + Collapsible Right Sidebar)**
```text
╭─ Refactor middleware autentikasi ─────────────────────────────────────────────────── 14.2k / 128k tokens (11%) ╮
│                                                                              │ Context                         │
│  ┃ You                                                                11:02  │   Tokens: 14,210 (11%)          │
│  ┃ Tambahkan rate limiter di src/api/router.rs lalu jalankan cargo test.     │   Input: 12.8k • Out: 1.4k      │
│                                                                              │   Mode: VIBE (auto-patch)       │
│  │ ▾ Thinking (1.2s)                                                         │                                 │
│  │   Memeriksa konfigurasi router Axum di src/api/router.rs...               │ Modified Files (1)              │
│                                                                              │   M src/api/router.rs  +24 -3   │
│  │ → Read src/api/router.rs (lines 1–80)                               10ms  │                                 │
│  │ ← Patch src/api/router.rs (+24 -3)                                  16ms  │ Session                         │
│  │   12   use axum::{Router, routing::post};                                 │   ID: ses_19b3f...              │
│  │   13 + use tower::limit::ConcurrencyLimitLayer;                           │   Turn: #1 (chk a91f3c)         │
│                                                                              │   Tools: apply_patch, shell     │
│  ┏━ Permission Required: run_commands ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓ │                                 │
│  ┃ $ cargo test api::router                                                ┃ │                                 │
│  ┃ [Enter/y] Allow once   [a] Always allow in session   [n/Esc] Reject     ┃ │                                 │
│  ┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛ │                                 │
│                                                                              │                                 │
│  ┏━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┓ │                                 │
│  ┃ > Tambahkan juga test untuk respons HTTP 429█                           ┃ │                                 │
│  ┃ [VIBE]  gpt-4.1                                     ⠋ running (esc stop)┃ │                                 │
│  ┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛ │                                 │
╰─ tab mode • enter send/steer • shift+enter newline • ctrl+p commands • ctrl+x b sidebar ───────────────────────╯
```

### 2. Aliran Data UI Thread (`opentui`) ↔ Worker Runtime (`tokio` + `loccle`)

- **Main Thread (`opentui::App`, `!Send`)**: Mengelola widget tree (`View`, `ScrollBox`, `Markdown`, `Diff`, `Code`, `Textarea`, `Select`), layered `opentui::keymap::Keymap`, serta animasi spinner (`on_animation_tick`).
- **Tokio Worker (`SessionController`)**: Menjalankan `loccle::core::ManagedSession`, `SessionStore` (SQLite/JSON), `checkpoint_hooks` (snapshot Git otomatis per turn), dan seluruh host tools.
- **Bridge Tanpa Backpressure**:
  - `TuiBridgePlugin` (`create_plugin("loccle-tui-bridge", ...)`) menangkap `AgentEvent` lewat `on_event` & metrik durasi lewat `on_after_tool`.
  - `EventCoalescer` menggabungkan delta streaming (`AssistantTextDelta`, `AssistantReasoningDelta`) per frame (~60fps) sebelum memanggil `AppProxy::post`, sehingga antrian internal `AppProxy` tidak pernah penuh (`ProxyError::Full`).
  - `AbortHandle` & `SteerHandle` dipanggil langsung dari UI thread agar tombol `Esc` (interrupt) dan `Enter` saat agent berjalan (**Live Vibe Steering**) merespons secara instan.
  - `request_tool_approval` & `ask_question_tool` menggunakan `tokio::sync::oneshot` untuk menangguhkan tool call sampai user memilih aksi di Permission / Question Dock TUI.

### 3. Struktur Modul Target (Tahap 1–3)

```text
loccle-cli/
├── .cargo/
│   └── config.toml              # OPENTUI_LIB_DIR & OPENTUI_LIB_HINT
├── scripts/
│   └── fetch-opentui.sh         # Unduh & ekstrak opentui-native-v0.9.17-<target>.zip
├── vendor/
│   └── opentui-native/          # (gitignored) opentui.h & libopentui.a
├── Cargo.toml                   # [[bin]] name = "loccle"
├── PLAN.md                      # Dokumen rencana & checklist ini
└── src/
    ├── main.rs                  # Entrypoint `loccle`: OSC7577 token, CLI parse, TUI/headless dispatch
    ├── cli.rs                   # Argumen Clap: `loccle`, `loccle run`, `--model`, `--mode`, `--cwd`
    ├── config.rs                # Config berlapis (.env, ~/.config/loccle/config.toml, .loccle.toml, AGENTS.md)
    ├── modes.rs                 # Mode kerja OpenCode (Vibe/Build, Plan, Safe, Auto) -> ToolPolicy & Prompt
    ├── headless.rs              # Runner non-interaktif (`loccle run "..."`) via `submit_and_exit`
    ├── workspace/
    │   ├── mod.rs
    │   └── git_info.rs          # Info branch Git, status dirty, & ringkasan file termodifikasi
    ├── agent/
    │   ├── mod.rs
    │   ├── bridge.rs            # UiCommand, UiEvent, EventCoalescer (~60fps), Approval & Ask gates
    │   ├── plugin.rs            # TuiBridgePlugin (on_event, on_after_tool) + integrasi checkpoint_hooks
    │   ├── controller.rs        # Lifecycle ManagedSession, tool registration (`apply_patch` default), steering
    │   └── diff_preview.rs      # Parser preview unified diff & statistik (+/-) dari payload `apply_patch` / `editor`
    └── ui/
        ├── mod.rs               # Bootstrap OpenTUI App, event handlers, syntax::prewarm
        ├── theme.rs             # Palet warna ala OpenCode (dark/light, aksen per mode) + Arc<SyntaxTheme>
        ├── keymap.rs            # opentui::keymap::Keymap (<leader> Ctrl+X, Tab mode, Ctrl+P palette)
        ├── layout.rs            # Switching Home Screen <-> Session View + Collapsible Right Sidebar
        └── widgets/
            ├── mod.rs
            ├── home.rs          # Tampilan awal OpenCode (logo `loccle`, prompt tengah, tips shortcut)
            ├── header.rs        # Judul sesi + indikator token/context window
            ├── timeline.rs      # ScrollBox percakapan (sticky bottom), User block, Markdown, Thinking block
            ├── tool_card.rs     # Blok tool inline: `opentui::Diff` untuk `apply_patch`, `Code` untuk shell/read
            ├── dock.rs          # Permission Approval Dock ([y]/[a]/[n]) & AskQuestion Dock (Select 2-5 opsi)
            ├── sidebar.rs       # Panel kanan: Context usage, Modified Files (+added -removed), Info Sesi
            ├── composer.rs      # Textarea berbingkai warna mode, badge mode/model, spinner status
            └── modal.rs         # Modal Command Palette (`Ctrl+P`), Model Switcher, & Session Switcher dasar
```

---

## Cakupan Awal: Checklist Implementasi (Tahap 1 – Tahap 3)

### Tahap 1 — Fondasi Build, Native OpenTUI, Binary `loccle`, Config & Headless Runner ✅ selesai
- [x] **Setup Native Library OpenTUI (`v0.9.17`)**
  - [x] Buat `scripts/fetch-opentui.sh` untuk mendeteksi OS/arsitektur (`linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`), mengunduh `opentui-native-v0.9.17-<target>.zip` dari GitHub Releases `anomalyco/opentui`, dan mengekstraknya ke `vendor/opentui-native/`.
  - [x] Buat `.cargo/config.toml` dengan `OPENTUI_LIB_DIR = { value = "vendor/opentui-native", relative = true }` dan `OPENTUI_LIB_HINT`.
  - [x] Perbarui `.gitignore` untuk mengabaikan `/target`, `/vendor/opentui-native`, dan `.env`.
  - [x] Jalankan `scripts/fetch-opentui.sh` dan pastikan file `opentui.h` serta `libopentui.a` tersedia.
- [x] **Konfigurasi `Cargo.toml` & Binary `loccle`**
  - [x] Konfigurasi `[[bin]] name = "loccle"` dengan `path = "src/main.rs"` agar perintah terminal bernama `loccle`.
  - [x] Tambahkan dependensi `loccle = { path = "../loccle", features = ["sqlite"] }`.
  - [x] Tambahkan dependensi `opentui = { version = "0.9.17", features = ["static", "tokio", "tree-sitter", "log"] }`.
  - [x] Tambahkan dependensi pendukung: `tokio`, `clap`, `serde`, `serde_json`, `toml`, `dotenvy`, `similar`, `thiserror`.
  - [x] Verifikasi `cargo check` dan smoke test `opentui::testing::TestApp::new(80, 24)` lulus kompilasi & linking statis.
- [x] **CLI Arguments & Layered Config (`cli.rs`, `config.rs`)**
  - [x] Implementasi argumen CLI: `loccle` (membuka TUI), `loccle [PROMPT]` (membuka TUI & langsung menjalankan prompt awal), `loccle run <PROMPT>` (mode headless non-interaktif), serta flag `--model`, `--provider-url`, `--mode`, `--session`, `--cwd`.
  - [x] Implementasi pemuat konfigurasi berlapis: environment variables (`PROVIDER_API_KEY` / `OPENAI_API_KEY`, `PROVIDER_BASE_URL`, `PROVIDER_MODEL`), `.env`, `~/.config/loccle/config.toml`, dan `.loccle/config.toml` di workspace.
  - [x] Set default konfigurasi editing tool ke `edit_tool = "apply_patch"` (dengan opsi `"editor"`).
  - [x] Tambahkan pemuat konteks instruksi proyek otomatis (`AGENTS.md` atau `CLAUDE.md` di root workspace) ke dalam `system_prompt` agent.
- [x] **Headless Runner (`headless.rs`) & Info Git Dasar (`workspace/git_info.rs`)**
  - [x] Implementasi `loccle run "<prompt>"` menggunakan `apply_patch_tool()`, `read_files_tool()`, `search_codebase_tool()`, `run_commands_tool()`, `submit_and_exit_tool()`, dan `CompletionPolicy::require_tool()`.
  - [x] Implementasi pembacaan metadata Git ringan (`branch`, status clean/dirty, root repo) untuk ditampilkan pada UI & system prompt.
  - [x] Tambahkan unit test parsing CLI & loader konfigurasi.

---

### Tahap 2 — Async Bridge (`loccle` ↔ `opentui`) & Core TUI Bergaya OpenCode ✅ selesai
- [x] **Async Bridge & Event Coalescer (`agent/bridge.rs`, `agent/plugin.rs`)**
  - [x] Definisikan kontrak pesan `UiCommand` (SubmitPrompt, SteerPrompt, AbortRun, SetMode, SetModel, NewSession, LoadSession) dan `UiEvent` (RunStarted, TextDelta, ReasoningDelta, ToolStarted, ToolUpdated, ToolFinished, UsageUpdated, StatusNotice, ApprovalRequested, QuestionRequested, RunFinished, RunFailed).
  - [x] Implementasi `EventCoalescer` berbasis buffer shared state + `AppProxy::send` (~60fps batching) untuk mencegah `ProxyError::Full` saat streaming SSE cepat.
  - [x] Implementasi `TuiBridgePlugin` (`loccle::create_plugin`) yang meneruskan seluruh `AgentEvent` (`on_event`) serta durasi eksekusi tool (`on_after_tool`) ke `EventCoalescer`.
- [x] **Session Controller di Tokio (`agent/controller.rs`)**
  - [x] Siapkan penyimpanan sesi default menggunakan `SessionStore` dengan `SqliteSessionPersistence` (di `~/.local/share/loccle/sessions`, fallback JSON).
  - [x] Jalankan `ManagedSession::reconcile_stale_sessions` saat startup untuk memulihkan status sesi yang sempat crash.
  - [x] Pasang `checkpoint_hooks` pada `AgentConfig::hooks` agar setiap turn user otomatis memiliki snapshot Git di workspace.
  - [x] Hubungkan **Live Vibe Steering**: antrian `VecDeque<String>` dengan `pending_user_message_handler` + `SteerHandle::notify_pending_user_message()` ketika user mengirim pesan saat status agent `Running`.
  - [x] Hubungkan `AbortHandle::abort()` untuk menghentikan streaming/tool seketika saat tombol `Esc` ditekan.
- [x] **Tema, Keymap & Layout OpenCode (`ui/theme.rs`, `ui/keymap.rs`, `ui/layout.rs`)**
  - [x] Buat palet warna ala OpenCode (`ui/theme.rs`): background bersih, border subtil, warna aksen berbeda per mode (`VIBE`, `PLAN`, `SAFE`, `AUTO`), serta `Arc<SyntaxTheme>` bersama untuk seluruh widget `Markdown`, `Diff`, dan `Code`.
  - [x] Jalankan `opentui::syntax::prewarm` di background thread untuk grammar bawaan (`rust`, `typescript`, `tsx`, `javascript`, `markdown`, `zig`).
  - [x] Konfigurasi `opentui::keymap::Keymap` (`ui/keymap.rs`) dengan dukungan leader key `ctrl+x` (`<leader>n` sesi baru, `<leader>l` daftar sesi, `<leader>m` pilih model, `<leader>b` toggle sidebar, `<leader>q` keluar), `ctrl+p` Command Palette, dan `tab` / `shift+tab` ganti mode.
  - [x] Bangun **Home Screen** (`widgets/home.rs`) saat sesi belum memiliki pesan, dan transisi otomatis ke **Active Session View** begitu prompt pertama dikirim.
- [x] **Timeline Streaming, Sidebar & Composer (`widgets/timeline.rs`, `widgets/sidebar.rs`, `widgets/composer.rs`)**
  - [x] Bangun `header.rs`: judul sesi otomatis + ringkasan pemakaian token & persentase context window.
  - [x] Bangun `timeline.rs`: `ScrollBox` dengan perilaku *sticky-bottom* cerdas (mengikuti teks baru saat di bawah, berhenti memaksa scroll saat user scroll ke atas), blok pesan user beraksen garis kiri, blok `Thinking` yang dapat dilipat (`AssistantReasoningDelta`), dan streaming `opentui::Markdown` (`AssistantTextDelta`).
  - [x] Bangun `sidebar.rs`: panel kanan yang menampilkan token breakdown, daftar *Modified Files*, dan info sesi/checkpoint; otomatis tersembunyi bila lebar terminal `< 115` kolom atau di-toggle lewat `Ctrl+X b` / `Ctrl+B`.
  - [x] Bangun `composer.rs`: `Textarea` multi-baris (`Enter` = kirim/steer, `Shift+Enter` / `Ctrl+J` = baris baru), border berwarna sesuai mode aktif, badge mode & model, spinner `on_animation_tick(12.5, ...)` saat running, dan baris hint shortcut di bagian paling bawah.

---

### Tahap 3 — Mode Kerja, Default `apply_patch` Diff Cards & Interactive Approval ✅ selesai
- [x] **4 Mode Kerja & Kebijakan Tool (`modes.rs`)**
  - [x] Implementasi definisi mode dan pemetaan `ToolPolicy` + instruksi tambahan pada system prompt:
    - [x] **PLAN**: Hanya mengaktifkan tool baca (`read_files`, `search_codebase`, `fetch_web_content`, `skills`, `ask_question`); menonaktifkan `apply_patch`/`editor` dan `run_commands` (`enabled: Some(false)`).
    - [x] **SAFE**: Auto-approve tool baca; mewajibkan approval interaktif (`ToolPolicy::require_approval()`) untuk `apply_patch`/`editor` dan `run_commands`.
    - [x] **VIBE**: Auto-approve tool baca **dan** `apply_patch`/`editor` untuk flow coding cepat; tetap mewajibkan approval interaktif untuk `run_commands` (kecuali perintah yang sudah di-*Always Allow* pada sesi aktif).
    - [x] **AUTO** *(default)*: Auto-approve seluruh tool (`"*" -> ToolPolicy::auto_approved()`).
  - [x] Pastikan pergantian mode lewat `Tab` / `Shift+Tab` atau Command Palette langsung memperbarui warna aksen UI, badge composer, dan kebijakan `SessionController`.
- [x] **Registrasi Host Tools & Preview Unified Diff (`agent/diff_preview.rs`, `widgets/tool_card.rs`)**
  - [x] Daftarkan host tools dari `loccle::core`: `read_files_tool()`, `search_codebase_tool()`, `apply_patch_tool()` (default, atau `editor_tool()` bila dikonfigurasi), `run_commands_tool()`, `fetch_web_content_tool()`, `skills_tool_for_workspace()`, dan `ask_question_tool(...)`.
  - [x] Implementasi `diff_preview.rs`: mem-parsing teks patch `*** Begin Patch` (`Add File`, `Update File`, `Delete File`, `Move to`) terhadap isi file workspace untuk menghasilkan unified diff standar beserta hitungan `+added` / `-removed` per file (serta dukungan ekuivalen untuk `editor`).
  - [x] Bangun `widgets/tool_card.rs` bergaya OpenCode:
    - [x] Kartu `apply_patch` / `editor`: menampilkan header file (`← Patch path/to/file (+N -M)`) + widget `opentui::Diff` dengan `filetype_for_path` syntax highlighting, serta memperbarui daftar *Modified Files* di Sidebar kanan.
    - [x] Kartu `run_commands`: menampilkan perintah `$ ...`, status spinner/exit, durasi `ms`, dan output dalam widget `opentui::Code` (memanggil `Code::finish()` saat selesai untuk membebaskan memori parse tree).
    - [x] Baris ringkas untuk `read_files`, `search_codebase`, `fetch_web_content`, dan `skills` yang dapat diklik/diperluas untuk melihat detail hasil.
- [x] **Interactive Permission Dock & Clarification Dock (`widgets/dock.rs`)**
  - [x] Hubungkan `AgentConfig::request_tool_approval` (`approval_handler`) dengan UI Permission Dock tepat di atas composer menggunakan channel `oneshot`:
    - [x] Tampilkan preview `opentui::Diff` (jika tool edit) atau command script (jika `run_commands`).
    - [x] Dukung aksi `[Enter / y]` *Allow once*, `[a]` *Always allow tool/command prefix di sesi ini*, dan `[n / Esc]` *Reject* (dengan opsi mengetik alasan penolakan agar agent menyesuaikan langkahnya).
  - [x] Hubungkan `ask_question_tool` dengan UI Question Dock menggunakan `opentui::Select` (2–5 pilihan dari agent + opsi mengetik jawaban kustom verbatim).
- [x] **Command Palette & Switcher Modal (`widgets/modal.rs`)**
  - [x] Bangun modal overlay `Ctrl+P` yang menampilkan seluruh command terdaftar di `Keymap` beserta shortcut-nya dan pencarian instan (`Input` + `Select`).
  - [x] Tambahkan modal *Switch Model* (`Ctrl+X m` / `/model`) dan *Switch/Resume Session* dasar (`Ctrl+X l` / `/sessions` membaca `store.list_history_records()`).
  - [x] Tambahkan dukungan slash command dasar di composer: `/new`, `/mode`, `/model`, `/sessions`, `/sidebar`, `/clear`, `/quit`.
- [x] **Pengujian Otomatis Tahap 1–3 (`tests/`)**
  - [x] Unit test `diff_preview` untuk berbagai skenario `apply_patch` (add, update multi-hunk, move, delete).
  - [x] UI test deterministik menggunakan `opentui::testing::TestApp`: verifikasi render Home Screen, transisi ke Session View, `Tab` mode switch, pembukaan `Ctrl+P` Command Palette, serta efisiensi `TestApp::idle` saat tidak ada animasi.
  - [x] Integration test end-to-end menggunakan `App::headless` + mock `AgentModel`: simulasi prompt user → streaming reasoning & markdown → eksekusi `apply_patch` di `tempdir` → prompt approval `run_commands` → verifikasi state UI & transcript tersimpan di `SessionStore`.

---

## Backlog Lanjutan (Di Luar Cakupan Awal)

### Tahap 4 — `@file` Atomic Mentions, Multimodal Paste, Time-Travel Rewind & Fork ✅ selesai
- [x] Indeks file workspace berbasis `ignore` + popup fuzzy `@file` yang menyisipkan `ExtmarkOptions::default().atomic()` di composer.
- [x] Paste gambar langsung dari clipboard (`App::read_clipboard_as("image/png")`) sebagai lampiran multimodal (`modelSupportsImages`).
- [x] Modal `/rewind` (`Ctrl+X u`) untuk rollback percakapan **dan/atau** file kerja Git via `ManagedSession::restore_checkpoint(run_count, restore_workspace)`.
- [x] Percabangan sesi `/fork` via `SessionStore::fork_session` & pencarian sesi full-text BM25 via `SessionStore::search_messages`.
- [x] Auto-compaction (`persisted_compaction` + `auto_basic_compaction`) & perintah manual `/compact`.

### Tahap 5 — Embedded PTY Terminal, Inline Split-Footer & Terminal Protocols ✅ selesai
- [x] Toggleable Embedded PTY Terminal (`opentui::TerminalView` dengan `opentui::pty::shell()`) di panel bawah.
- [x] Mode opsional `loccle --inline` menggunakan `opentui::split::{SplitFooter, Scrollback}`.
- [x] Integrasi penuh `OSC 7577` (`set_program_resume`), `OSC 7501` (`set_program_status`), dan tombol copy satu klik (`OSC 52`) di setiap blok kode & diff.
