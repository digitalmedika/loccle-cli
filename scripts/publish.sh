#!/usr/bin/env bash
set -euo pipefail

usage() {
  printf 'Usage: %s [--build-only]\n' "${0##*/}"
  printf 'Set CONTAINER_ENGINE=podman or CONTAINER_ENGINE=docker to override auto-detection.\n'
}
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

case "${1:-}" in
  --help|-h) usage; exit 0 ;;
  --build-only) [[ $# == 1 ]] || { usage >&2; exit 2; } ;;
  '') [[ $# == 0 ]] || { usage >&2; exit 2; } ;;
  *) usage >&2; exit 2 ;;
esac
build_only=${1:-}
[[ $(uname -s):$(uname -m) == Linux:x86_64 ]] || die 'Run this script on Linux x86_64.'

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
SDK="$ROOT/../loccle"
REPO=digitalmedika/loccle-cli
URL="https://github.com/$REPO"
IMAGE=docker.io/library/rust:1.100.1-bookworm@sha256:544d4010f765adba2f996d292a7c7e17ba6e980e9e55752568d861fa292bd601
OPENTUI=0.9.17
OPENTUI_COMMIT=cb9e089dc7df546336f04580886bb3277e4ac7bd
ASSET=loccle-linux-x86_64
NOTICES=$ASSET-notices-and-source.tar.gz

for tool in git curl sha256sum tar unzip readelf; do
  command -v "$tool" >/dev/null || die "Missing command: $tool"
done

engine=${CONTAINER_ENGINE:-auto}
case "$engine" in
  auto)
    if command -v podman >/dev/null && podman info >/dev/null 2>&1; then
      engine=podman
    elif command -v docker >/dev/null && docker info >/dev/null 2>&1; then
      engine=docker
    else
      die 'No working container engine found. Install Podman or start Docker and check your permissions.'
    fi
    ;;
  podman|docker)
    command -v "$engine" >/dev/null || die "Container engine not installed: $engine"
    "$engine" info >/dev/null || die "Cannot use $engine. Check that it is running and that you have access."
    ;;
  *) die 'CONTAINER_ENGINE must be auto, podman, or docker.' ;;
esac

container_args=()
if [[ $engine == docker ]]; then
  security_options=$(docker info --format '{{json .SecurityOptions}}')
  # Rootless Docker maps container root to the host user. For rootful Docker,
  # match the caller's UID and GID so the release files are not owned by root.
  if [[ $security_options != *name=rootless* ]]; then
    container_args+=(--user "$(id -u):$(id -g)")
  fi
  container_args+=(-e HOME=/build/home -e CARGO_HOME=/build/home/.cargo)
fi

cd -- "$ROOT"
[[ -z $(git status --porcelain) ]] || die 'Commit your CLI changes before packaging.'
[[ -d "$SDK" ]] || die 'Check out the Loccle SDK at ../loccle.'
[[ $(git -C "$SDK" rev-parse --show-toplevel) == "$(cd "$SDK" && pwd -P)" ]] || die '../loccle must be a separate Git checkout.'
[[ -z $(git -C "$SDK" status --porcelain --untracked-files=no) ]] || die 'Commit or discard tracked SDK changes first.'
cli_sha=$(git rev-parse HEAD)
sdk_sha=$(git -C "$SDK" rev-parse HEAD)
version=$(sed -nE 's/^version = "([0-9]+\.[0-9]+\.[0-9]+)"$/\1/p' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die 'Expected a stable version in Cargo.toml.'
tag=v$version
grep -Eq "^opentui = \{ version = \"${OPENTUI//./\\.}\"[, }]" Cargo.toml || die 'Update the pinned OpenTUI sources and checksums in this script.'

if [[ -z $build_only ]]; then
  command -v gh >/dev/null || die 'Install GitHub CLI and run gh auth login.'
  export GH_PROMPT_DISABLED=1 GIT_TERMINAL_PROMPT=0
  gh auth status --active >/dev/null
  [[ $(gh repo view "$REPO" --json visibility --jq .visibility) == PUBLIC ]] || die 'The installer requires a public release repository.'
  branch=$(git symbolic-ref --short HEAD)
  upstream=$(git ls-remote "$URL.git" "refs/heads/$branch")
  [[ ${upstream%%$'\t'*} == "$cli_sha" ]] || die "Push the current CLI commit to $REPO:$branch first."
  remote_tag=$(git ls-remote "$URL.git" "refs/tags/$tag")
  [[ -z $remote_tag ]] || die "$tag already exists. Bump the version before publishing."
  existing_release=$(gh api --paginate "repos/$REPO/releases?per_page=100" --jq ".[] | select(.tag_name == \"$tag\") | .id")
  [[ -z $existing_release ]] || die "A release for $tag already exists."
  gh api "repos/digitalmedika/loccle/git/commits/$sdk_sha" --silent
fi

mkdir -p target
work=$(mktemp -d "$ROOT/target/publish-$tag.XXXXXX")
dist="$work/dist"
mkdir -p "$dist" "$work/loccle-cli" "$work/loccle" "$work/notices/sources" "$work/home"
printf 'Staging release files in %s (using %s)\n' "$work" "$engine"
git archive "$cli_sha" | tar -x -C "$work/loccle-cli"
git -C "$SDK" archive "$sdk_sha" | tar -x -C "$work/loccle"

download() { curl -q --retry 3 --retry-all-errors --max-time 300 -fsSL "$1" -o "$2"; }
check() { printf '%s  %s\n' "$1" "$2" | sha256sum --strict -c -; }

native="$work/loccle-cli/vendor/opentui-native"
mkdir -p "$native"
archive="opentui-native-v$OPENTUI-linux-x64.zip"
download "https://github.com/anomalyco/opentui/releases/download/v$OPENTUI/$archive" "$work/$archive"
check 1b0b60821192abe843acba8559d453c62ddfbdf11680c2cbdf6d34290039fb19 "$work/$archive"
unzip -q "$work/$archive" -d "$native"

"$engine" run --rm "${container_args[@]}" -v "$work:/build:Z" -w /build/loccle-cli \
  -e "RELEASE_VERSION=$version" -e "RELEASE_ASSET=$ASSET" "$IMAGE" bash -euc '
    cargo test --locked
    cargo build --locked --release --bin loccle
    install -m 0755 target/release/loccle "/build/dist/$RELEASE_ASSET"
    test "$("/build/dist/$RELEASE_ASSET" --version)" = "loccle $RELEASE_VERSION"
    ldd "/build/dist/$RELEASE_ASSET"
  '

glibc=$(readelf --version-info "$dist/$ASSET" | awk '/Name: GLIBC_[0-9]/ {for(i=1;i<NF;i++) if($i=="Name:") print $(i+1)}' | sort -V | tail -n 1)
[[ -n $glibc ]] || die 'Could not determine the glibc requirement.'
sed "s/@TAG@/$tag/" scripts/install.sh.in > "$dist/install.sh"
bash -n "$dist/install.sh"
(cd "$dist" && sha256sum "$ASSET" > "$ASSET.sha256" && sha256sum --strict -c "$ASSET.sha256")

cp "$native"/{LICENSE*,AUTHORS-LIBWEBP,PATENTS-LIBWEBP,FFMPEG-SOURCE.md} "$work/notices/"
cp "$work/loccle/LICENSE" "$work/notices/LICENSE-LOCCLE-SDK"
sources="$work/notices/sources"
download https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz "$sources/ffmpeg-9.0.2.tar.xz"
check 8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e "$sources/ffmpeg-9.0.2.tar.xz"
download https://zlib.net/fossils/zlib-1.3.2.tar.gz "$sources/zlib-1.3.2.tar.gz"
check bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16 "$sources/zlib-1.3.2.tar.gz"
download "https://codeload.github.com/anomalyco/opentui/tar.gz/$OPENTUI_COMMIT" "$sources/opentui-v$OPENTUI-source.tar.gz"
tar -tzf "$sources/opentui-v$OPENTUI-source.tar.gz" > "$work/opentui-source-files"
grep -q '/packages/native/scripts/build-ffmpeg.ts$' "$work/opentui-source-files"
cat > "$work/notices/REBUILD.md" <<EOF
# Rebuilding Loccle CLI $tag with a modified FFmpeg

This binary links OpenTUI and its LGPL-licensed FFmpeg build. See LICENSE-FFMPEG and FFMPEG-SOURCE.md. You may modify the library for your own use and reverse engineer this executable to debug those modifications.

1. Check out Loccle CLI ($URL/tree/$cli_sha) and the Loccle SDK (https://github.com/digitalmedika/loccle/tree/$sdk_sha) in sibling directories named loccle-cli and loccle.
2. Extract the archives in sources/. Follow the OpenTUI native build instructions and FFMPEG-SOURCE.md to build the Linux x86_64 libopentui.a with your modified FFmpeg. Preserve the OpenTUI C header and ABI.
3. In loccle-cli, run \`OPENTUI_LIB_DIR=/absolute/path/to/native-output cargo build --locked --release --bin loccle\`. The directory must contain libopentui.a and the matching opentui.h.
EOF
tar -czf "$dist/$NOTICES" -C "$work/notices" .

if [[ -n $build_only ]]; then
  printf 'Built %s (requires glibc %s). Assets: %s\n' "$tag" "${glibc#GLIBC_}" "$dist"
  exit 0
fi

cat > "$work/release-notes.md" <<EOF
Loccle CLI for Linux x86_64 (glibc ${glibc#GLIBC_} or newer). Rust is not required.

\`\`\`bash
curl -fsSL $URL/releases/download/$tag/install.sh | bash
\`\`\`

- CLI commit: \`$cli_sha\`
- Loccle SDK commit: \`$sdk_sha\`
- Build image: \`$IMAGE\`
- License notices and corresponding OpenTUI and FFmpeg sources: \`$NOTICES\`
EOF

git -c credential.helper= -c 'credential.helper=!gh auth git-credential' push "$URL.git" "$cli_sha:refs/tags/$tag"
gh release create "$tag" -R "$REPO" --draft --verify-tag --title "Loccle CLI $tag" \
  --notes-file "$work/release-notes.md" "$dist/install.sh" "$dist/$ASSET" "$dist/$ASSET.sha256" "$dist/$NOTICES"
release_id=$(gh release view "$tag" -R "$REPO" --json databaseId --jq .databaseId)
gh api "repos/$REPO/releases/$release_id/assets" --jq '.[] | select(.state=="uploaded") | [.name,.digest] | @tsv' | sort > "$work/remote-digests"
(cd "$dist" && sha256sum -- * | awk '{print $2 "\tsha256:" $1}' | sort) > "$work/local-digests"
diff -u "$work/local-digests" "$work/remote-digests"
gh release edit "$tag" -R "$REPO" --draft=false --latest

mkdir -p "$work/smoke"
download "$URL/releases/latest/download/install.sh" "$work/public-install.sh"
cmp "$dist/install.sh" "$work/public-install.sh"
LOCCLE_INSTALL_DIR="$work/smoke" bash "$work/public-install.sh"
[[ $("$work/smoke/loccle" --version) == "loccle $version" ]]
printf 'Published and verified: %s/releases/tag/%s\n' "$URL" "$tag"