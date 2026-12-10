# Panduan publish Loccle CLI

Gunakan GitHub Releases untuk membagikan biner `loccle` siap pakai. Pengguna tidak perlu memasang Rust, mengunduh OpenTUI, atau clone Loccle SDK. Mulai dari **Linux x86_64**; tambahkan platform lain setelah biner dan installer lulus uji di platform tersebut.

Setelah rilis publik terbit, perintah instalasinya:

```bash
curl -fsSL https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.sh | bash
```

GitHub Releases harus bisa diakses tanpa login agar perintah instalasi ini berfungsi.

## 1. Siapkan sumber dan build

Jalankan dari root repo `loccle-cli` di mesin Linux x86_64. Siapkan toolchain Rust yang bisa membangun proyek, compiler C, `curl`, `unzip`, `git`, dan GitHub CLI (`gh auth login`). Gunakan lingkungan build yang kompatibel dengan versi Linux tertua yang ingin didukung; uji kompatibilitasnya, jangan mengandalkan linkage statis OpenTUI saja.

`Cargo.toml` masih menunjuk ke SDK di `../loccle`. Checkout **commit SDK yang sudah diuji bersama versi CLI ini** di direktori tersebut. Catat SHA lengkap SDK di catatan rilis agar build dapat diulang. Jangan mengganti checkout SDK dengan `master` yang bergerak saat mengulang build. Publikasi ke crates.io tidak diperlukan.

Pastikan versi di `Cargo.toml` sesuai dengan versi rilis. Contoh berikut menggunakan `0.1.0`; jika tag sudah pernah diterbitkan, gunakan versi baru, jangan timpa aset publik.

```bash
git status --short
git rev-parse HEAD
git -C ../loccle rev-parse HEAD
```

Build dari commit CLI yang bersih dan sudah di-push. Jalankan tes dan hentikan proses jika salah satu perintah gagal:

```bash
set -euo pipefail
./scripts/fetch-opentui.sh
cargo test --locked
cargo build --locked --release --bin loccle
./target/release/loccle --version
ldd ./target/release/loccle
```

Periksa `ldd` untuk dependensi runtime, lalu uji biner di lingkungan target bersih tanpa Rust atau OpenTUI. Pastikan `loccle --version` menampilkan versi yang akan ditag dan TUI dapat dibuka.

## 2. Siapkan aset dan installer

Buat aset biner dan checksum bernama tetap; versi ditentukan oleh tag GitHub Release. Direktori sementara mencegah file lokal seperti `.env` ikut terunggah.

```bash
DIST=$(mktemp -d)
install -m 0755 target/release/loccle "$DIST/loccle-linux-x86_64"
(cd "$DIST" && sha256sum loccle-linux-x86_64 > loccle-linux-x86_64.sha256)
```

Simpan contoh berikut sebagai `$DIST/install.sh`. Sesuaikan `TAG` untuk setiap rilis. Installer mengambil biner dan checksum dari tag yang sama, bukan dari `latest`.

```bash
#!/usr/bin/env bash
set -euo pipefail

TAG=v0.1.0
REPO=https://github.com/digitalmedika/loccle-cli

main() (

  case "$(uname -s):$(uname -m)" in
    Linux:x86_64) asset=loccle-linux-x86_64 ;;
    *) printf 'Platform belum didukung oleh installer Loccle.\n' >&2; return 1 ;;
  esac

  base="$REPO/releases/download/$TAG"
  dest="${LOCCLE_INSTALL_DIR:-$HOME/.local/bin}"
  tmp=$(mktemp -d)
  trap 'rm -rf -- "$tmp"' EXIT

  curl -fsSL "$base/$asset" -o "$tmp/$asset"
  curl -fsSL "$base/$asset.sha256" -o "$tmp/$asset.sha256"
  (cd "$tmp" && sha256sum --strict -c "$asset.sha256")

  mkdir -p -- "$dest"
  install -m 0755 -- "$tmp/$asset" "$dest/loccle"
  printf 'Terpasang: %s/loccle\n' "$dest"
)

main "$@"
```

Installer tidak memakai `sudo`. Instalasi ulang mengganti biner pada direktori tujuan. Checksum mendeteksi biner yang rusak atau tidak cocok, tetapi tidak melindungi dari pihak yang bisa mengganti biner dan checksum sekaligus. Kelola akses tulis ke rilis dan jangan mengganti aset rilis yang sudah dipublikasikan.

## 3. Buat draft dan publikasikan

Jalankan dari repo CLI dengan nilai `DIST` yang sama. Tag harus menunjuk ke commit yang menghasilkan biner. OpenTUI menautkan FFmpeg berlisensi LGPL secara statis. Siapkan aset `loccle-linux-x86_64-notices-and-source.tar.gz` berisi pemberitahuan lisensi, sumber OpenTUI dan FFmpeg yang sesuai, serta petunjuk membangun ulang biner dengan FFmpeg yang dimodifikasi. Lihat `FFMPEG-SOURCE.md` di paket native OpenTUI dan contoh aset pada [rilis v0.1.0](https://github.com/digitalmedika/loccle-cli/releases/tag/v0.1.0).

```bash
bash -n "$DIST/install.sh"
(cd "$DIST" && sha256sum --strict -c loccle-linux-x86_64.sha256)

TAG=v0.1.0
git tag -a "$TAG" -m "Loccle CLI $TAG"
git push origin "refs/tags/$TAG"

gh release create "$TAG" --draft --verify-tag --title "Loccle CLI $TAG" \
  --notes "Linux x86_64. Commit Loccle SDK: $(git -C ../loccle rev-parse HEAD)" \
  "$DIST/install.sh" \
  "$DIST/loccle-linux-x86_64" \
  "$DIST/loccle-linux-x86_64.sha256" \
  "$DIST/loccle-linux-x86_64-notices-and-source.tar.gz"
```

Periksa semua aset pada draft. Publikasikan sebagai rilis stabil dan tandai sebagai `latest`:

```bash
gh release edit "$TAG" --draft=false --latest
```

## 4. Uji URL publik sebelum diumumkan

Di Linux x86_64, tanpa autentikasi GitHub, uji di direktori sementara agar tidak menimpa instalasi lokal:

```bash
set -euo pipefail
TEST_DIR=$(mktemp -d)
curl -fsSL https://github.com/digitalmedika/loccle-cli/releases/latest/download/install.sh \
  | LOCCLE_INSTALL_DIR="$TEST_DIR" bash
"$TEST_DIR/loccle" --version
```

Cocokkan versi dengan tag. Setelah lolos, baru tambahkan perintah instalasi publik ke bagian instalasi README. Jika `loccle` belum ditemukan setelah instalasi ke lokasi default, tambahkan `export PATH="$HOME/.local/bin:$PATH"` ke konfigurasi shell pengguna. Untuk rilis berikutnya, ulangi dengan tag baru. Tambahkan dukungan platform hanya setelah tersedia biner dan checksum teruji untuk target tersebut.