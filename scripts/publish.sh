#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<EOF
Usage: ${0##*/} [--build-only] [--attach] [--target <host|arm64|x86_64|all>]

Options:
  --build-only               Build and stage release assets locally without pushing or writing to GitHub.
  --attach                   Attach this platform's assets to an existing GitHub Release for the current tag.
  --target <arch>            macOS only: target architecture to build (host, arm64, x86_64, all). Default: host.

Environment:
  CONTAINER_ENGINE           Linux only: auto, podman, or docker (default: auto).
  MACOSX_DEPLOYMENT_TARGET   macOS only: minimum macOS version (default: 13.0).
  MACOS_CODESIGN_IDENTITY    macOS only: optional codesign identity (default: ad-hoc signature).
EOF
}
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

build_only=
attach=
macos_target=host

while [[ $# -gt 0 ]]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --build-only) build_only=1; shift ;;
    --attach) attach=1; shift ;;
    --target)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      macos_target=$2
      shift 2
      ;;
    --target=*)
      macos_target=${1#--target=}
      shift
      ;;
    *) usage >&2; exit 2 ;;
  esac
done

[[ -z $build_only || -z $attach ]] || die 'Cannot combine --build-only and --attach.'

host_os=$(uname -s)
host_arch=$(uname -m)
case "$host_os:$host_arch" in
  Linux:x86_64) platform=linux ;;
  Darwin:arm64|Darwin:x86_64) platform=macos ;;
  *) die "Unsupported host platform: $host_os $host_arch. Run this script on Linux x86_64 or macOS (arm64/x86_64)." ;;
esac

if [[ $platform == linux ]]; then
  [[ $macos_target == host ]] || die '--target is only supported on macOS.'
  target_arches=(x86_64)
else
  case "$macos_target" in
    host) target_arches=("$host_arch") ;;
    arm64) target_arches=(arm64) ;;
    x86_64) target_arches=(x86_64) ;;
    all) target_arches=(arm64 x86_64) ;;
    *) die '--target must be host, arm64, x86_64, or all.' ;;
  esac
fi

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
SDK="$ROOT/../loccle"
REPO=digitalmedika/loccle-cli
URL="https://github.com/$REPO"
IMAGE=docker.io/library/rust:1.100.1-bookworm@sha256:544d4010f765adba2f996d292a7c7e17ba6e980e9e55752568d861fa292bd601
OPENTUI=0.9.17
OPENTUI_COMMIT=cb9e089dc7df546336f04580886bb3277e4ac7bd
OPENTUI_SHA_LINUX_X64=1b0b60821192abe843acba8559d453c62ddfbdf11680c2cbdf6d34290039fb19
OPENTUI_SHA_DARWIN_ARM64=aabc662a451a102f143e726516de762c59f76625b5ca0bff530b31e30c49c5d9
OPENTUI_SHA_DARWIN_X64=27364fa2d8a8157d03e5e39ecf5878ccf4deb07769822431f9c2ed5178cd9e63
FFMPEG_VERSION=9.0.2
FFMPEG_SHA=8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e
ZLIB_VERSION=1.3.2
ZLIB_SHA=bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16

if command -v sha256sum >/dev/null 2>&1; then
  sha256_sum() { sha256sum "$@"; }
  sha256_check() { sha256sum --strict -c "$@"; }
elif command -v shasum >/dev/null 2>&1; then
  sha256_sum() { shasum -a 256 "$@"; }
  sha256_check() { shasum -a 256 -c "$@"; }
else
  die 'Missing command: sha256sum or shasum'
fi

for tool in git curl tar unzip; do
  command -v "$tool" >/dev/null || die "Missing command: $tool"
done

container_args=()
engine=
macos_deployment_target=
macos_sdk_version=
rustc_version=

if [[ $platform == linux ]]; then
  command -v readelf >/dev/null || die 'Missing command: readelf'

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

  if [[ $engine == docker ]]; then
    security_options=$(docker info --format '{{json .SecurityOptions}}')
    # Rootless Docker maps container root to the host user. For rootful Docker,
    # match the caller's UID and GID so the release files are not owned by root.
    if [[ $security_options != *name=rootless* ]]; then
      container_args+=(--user "$(id -u):$(id -g)")
    fi
    container_args+=(-e HOME=/build/home -e CARGO_HOME=/build/home/.cargo)
  fi
else
  for tool in cargo rustc otool lipo codesign xcrun; do
    command -v "$tool" >/dev/null || die "Missing command: $tool"
  done

  macos_deployment_target=${MACOSX_DEPLOYMENT_TARGET:-13.0}
  [[ $macos_deployment_target =~ ^[0-9]+(\.[0-9]+)?$ ]] || die "Invalid MACOSX_DEPLOYMENT_TARGET: $macos_deployment_target"
  xcrun --show-sdk-path >/dev/null || die 'Xcode Command Line Tools SDK is required. Run: xcode-select --install'
  macos_sdk_version=$(xcrun --show-sdk-version)
  rustc_version=$(rustc --version)
  rust_host=$(rustc -vV | awk '/^host:/ {print $2}')

  for arch in "${target_arches[@]}"; do
    case "$arch" in
      arm64) rust_target=aarch64-apple-darwin ;;
      x86_64) rust_target=x86_64-apple-darwin ;;
    esac
    if command -v rustup >/dev/null 2>&1; then
      if ! rustup target list --installed | grep -Fxq "$rust_target"; then
        die "Rust target $rust_target is not installed. Run: rustup target add $rust_target"
      fi
    elif [[ $rust_target != "$rust_host" ]]; then
      die "Cannot cross-compile $rust_target without rustup (host is $rust_host)."
    fi
  done
fi

asset_name_for() {
  local plat=$1 arch=$2
  if [[ $plat == linux ]]; then
    printf 'loccle-linux-x86_64\n'
  else
    printf 'loccle-darwin-%s\n' "$arch"
  fi
}

opentui_info_for() {
  local plat=$1 arch=$2
  if [[ $plat == linux ]]; then
    printf 'linux-x64 %s\n' "$OPENTUI_SHA_LINUX_X64"
  elif [[ $arch == arm64 ]]; then
    printf 'darwin-arm64 %s\n' "$OPENTUI_SHA_DARWIN_ARM64"
  else
    printf 'darwin-x64 %s\n' "$OPENTUI_SHA_DARWIN_X64"
  fi
}

planned_platform_assets=()
for arch in "${target_arches[@]}"; do
  asset=$(asset_name_for "$platform" "$arch")
  planned_platform_assets+=("$asset" "$asset.sha256" "$asset-notices-and-source.tar.gz")
done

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

existing_release=
if [[ -z $build_only ]]; then
  command -v gh >/dev/null || die 'Install GitHub CLI and run gh auth login.'
  export GH_PROMPT_DISABLED=1 GIT_TERMINAL_PROMPT=0
  gh auth status --active >/dev/null
  [[ $(gh repo view "$REPO" --json visibility --jq .visibility) == PUBLIC ]] || die 'The installer requires a public release repository.'
  branch=$(git symbolic-ref --short HEAD)
  upstream=$(git ls-remote "$URL.git" "refs/heads/$branch")
  [[ ${upstream%%$'\t'*} == "$cli_sha" ]] || die "Push the current CLI commit to $REPO:$branch first."
  gh api "repos/digitalmedika/loccle/git/commits/$sdk_sha" --silent

  if [[ -n $attach ]]; then
    tag_refs=$(git ls-remote "$URL.git" "refs/tags/$tag^{}" "refs/tags/$tag")
    [[ -n $tag_refs ]] || die "Remote tag $tag does not exist. Publish a release first before using --attach."
    remote_tag_sha=$(printf '%s\n' "$tag_refs" | awk -v t="refs/tags/$tag" '$2 == t "^{}" { peeled=$1 } $2 == t { direct=$1 } END { print (peeled != "" ? peeled : direct) }')
    [[ $remote_tag_sha == "$cli_sha" ]] || die "Remote tag $tag points to $remote_tag_sha, not HEAD ($cli_sha)."
    existing_release=$(gh api --paginate "repos/$REPO/releases?per_page=100" --jq ".[] | select(.tag_name == \"$tag\") | .id" | head -n 1)
    [[ -n $existing_release ]] || die "No GitHub release found for $tag. Publish a release first before using --attach."
    existing_asset_names=$(gh api "repos/$REPO/releases/$existing_release/assets" --jq '.[].name')
    for expected_asset in "${planned_platform_assets[@]}"; do
      if printf '%s\n' "$existing_asset_names" | grep -Fxq "$expected_asset"; then
        die "Asset $expected_asset already exists on release $tag."
      fi
    done
  else
    remote_tag=$(git ls-remote "$URL.git" "refs/tags/$tag")
    [[ -z $remote_tag ]] || die "$tag already exists. Bump the version before publishing (or use --attach to add platform assets)."
    existing_release=$(gh api --paginate "repos/$REPO/releases?per_page=100" --jq ".[] | select(.tag_name == \"$tag\") | .id" | head -n 1)
    [[ -z $existing_release ]] || die "A release for $tag already exists (use --attach to add platform assets)."
  fi
fi

mkdir -p target
work=$(mktemp -d "$ROOT/target/publish-$tag.XXXXXX")
dist="$work/dist"
sources_cache="$work/sources-cache"
mkdir -p "$dist" "$work/loccle-cli" "$work/loccle" "$sources_cache" "$work/home"
if [[ $platform == linux ]]; then
  printf 'Staging release files in %s (using %s)\n' "$work" "$engine"
else
  printf 'Staging release files in %s (macOS %s, target: %s)\n' "$work" "$host_arch" "${target_arches[*]}"
fi
git archive "$cli_sha" | tar -x -C "$work/loccle-cli"
git -C "$SDK" archive "$sdk_sha" | tar -x -C "$work/loccle"

download() { curl -q --retry 3 --retry-all-errors --max-time 300 -fsSL "$1" -o "$2"; }
check() { printf '%s  %s\n' "$1" "$2" | sha256_check -; }

fetch_opentui_native() {
  local target=$1 sha=$2 dest=$3
  local archive="opentui-native-v$OPENTUI-$target.zip"
  if [[ ! -f "$work/$archive" ]]; then
    download "https://github.com/anomalyco/opentui/releases/download/v$OPENTUI/$archive" "$work/$archive"
    check "$sha" "$work/$archive"
  fi
  rm -rf "$dest"
  mkdir -p "$dest"
  unzip -q "$work/$archive" -d "$dest"
}

fetch_common_sources() {
  if [[ ! -f "$sources_cache/ffmpeg-$FFMPEG_VERSION.tar.xz" ]]; then
    download "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz" "$sources_cache/ffmpeg-$FFMPEG_VERSION.tar.xz"
    check "$FFMPEG_SHA" "$sources_cache/ffmpeg-$FFMPEG_VERSION.tar.xz"
  fi
  if [[ ! -f "$sources_cache/zlib-$ZLIB_VERSION.tar.gz" ]]; then
    download "https://zlib.net/fossils/zlib-$ZLIB_VERSION.tar.gz" "$sources_cache/zlib-$ZLIB_VERSION.tar.gz"
    check "$ZLIB_SHA" "$sources_cache/zlib-$ZLIB_VERSION.tar.gz"
  fi
  if [[ ! -f "$sources_cache/opentui-v$OPENTUI-source.tar.gz" ]]; then
    download "https://codeload.github.com/anomalyco/opentui/tar.gz/$OPENTUI_COMMIT" "$sources_cache/opentui-v$OPENTUI-source.tar.gz"
    tar -tzf "$sources_cache/opentui-v$OPENTUI-source.tar.gz" > "$work/opentui-source-files"
    grep -q '/packages/native/scripts/build-ffmpeg.ts$' "$work/opentui-source-files"
  fi
}

package_notices() {
  local native_dir=$1 asset=$2 platform_label=$3
  local notices="$asset-notices-and-source.tar.gz"
  local stage="$work/notices-$asset"

  fetch_common_sources
  rm -rf "$stage"
  mkdir -p "$stage/sources"
  cp "$native_dir"/{LICENSE*,AUTHORS-LIBWEBP,PATENTS-LIBWEBP,FFMPEG-SOURCE.md} "$stage/"
  cp "$work/loccle/LICENSE" "$stage/LICENSE-LOCCLE-SDK"
  cp "$sources_cache/ffmpeg-$FFMPEG_VERSION.tar.xz" \
     "$sources_cache/zlib-$ZLIB_VERSION.tar.gz" \
     "$sources_cache/opentui-v$OPENTUI-source.tar.gz" \
     "$stage/sources/"

  cat > "$stage/REBUILD.md" <<EOF
# Rebuilding Loccle CLI $tag ($platform_label) with a modified FFmpeg

This binary links OpenTUI and its LGPL-licensed FFmpeg build. See LICENSE-FFMPEG and FFMPEG-SOURCE.md. You may modify the library for your own use and reverse engineer this executable to debug those modifications.

1. Check out Loccle CLI ($URL/tree/$cli_sha) and the Loccle SDK (https://github.com/digitalmedika/loccle/tree/$sdk_sha) in sibling directories named loccle-cli and loccle.
2. Extract the archives in sources/. Follow the OpenTUI native build instructions and FFMPEG-SOURCE.md to build the $platform_label libopentui.a with your modified FFmpeg. Preserve the OpenTUI C header and ABI.
3. In loccle-cli, run \`OPENTUI_LIB_DIR=/absolute/path/to/native-output cargo build --locked --release --bin loccle\`. The directory must contain libopentui.a and the matching opentui.h.
EOF
  COPYFILE_DISABLE=1 tar -czf "$dist/$notices" -C "$stage" .
}

sed "s/@TAG@/$tag/" scripts/install.sh.in > "$dist/install.sh"
bash -n "$dist/install.sh"

built_assets=()
built_notices=()
glibc=
macos_minos_list=()
host_arch_built=

if [[ $platform == linux ]]; then
  ASSET=$(asset_name_for linux x86_64)
  NOTICES=$ASSET-notices-and-source.tar.gz
  native="$work/loccle-cli/vendor/opentui-native"
  fetch_opentui_native linux-x64 "$OPENTUI_SHA_LINUX_X64" "$native"

  "$engine" run --rm ${container_args[@]+"${container_args[@]}"} -v "$work:/build:Z" -w /build/loccle-cli \
    -e "RELEASE_VERSION=$version" -e "RELEASE_ASSET=$ASSET" "$IMAGE" bash -euc '
      cargo test --locked
      cargo build --locked --release --bin loccle
      install -m 0755 target/release/loccle "/build/dist/$RELEASE_ASSET"
      test "$("/build/dist/$RELEASE_ASSET" --version)" = "loccle $RELEASE_VERSION"
      ldd "/build/dist/$RELEASE_ASSET"
    '

  glibc=$(readelf --version-info "$dist/$ASSET" | awk '/Name: GLIBC_[0-9]/ {for(i=1;i<NF;i++) if($i=="Name:") print $(i+1)}' | sort -V | tail -n 1)
  [[ -n $glibc ]] || die 'Could not determine the glibc requirement.'
  (cd "$dist" && sha256_sum "$ASSET" > "$ASSET.sha256" && sha256_check "$ASSET.sha256")
  package_notices "$native" "$ASSET" "Linux x86_64"
  built_assets+=("$ASSET")
  built_notices+=("$NOTICES")
  host_arch_built=1
else
  read -r host_opentui_target host_opentui_sha <<EOF
$(opentui_info_for macos "$host_arch")
EOF
  host_native="$work/native-$host_opentui_target"
  fetch_opentui_native "$host_opentui_target" "$host_opentui_sha" "$host_native"

  printf 'Running cargo test --locked on macOS %s...\n' "$host_arch"
  (
    cd "$work/loccle-cli"
    MACOSX_DEPLOYMENT_TARGET="$macos_deployment_target" \
      OPENTUI_LIB_DIR="$host_native" \
      cargo test --locked
  )

  for arch in "${target_arches[@]}"; do
    case "$arch" in
      arm64) rust_target=aarch64-apple-darwin ;;
      x86_64) rust_target=x86_64-apple-darwin ;;
    esac
    read -r opentui_target opentui_sha <<EOF
$(opentui_info_for macos "$arch")
EOF
    asset=$(asset_name_for macos "$arch")
    notices="$asset-notices-and-source.tar.gz"
    native_dir="$work/native-$opentui_target"
    fetch_opentui_native "$opentui_target" "$opentui_sha" "$native_dir"

    printf 'Building %s (%s, MACOSX_DEPLOYMENT_TARGET=%s)...\n' "$asset" "$rust_target" "$macos_deployment_target"
    (
      cd "$work/loccle-cli"
      MACOSX_DEPLOYMENT_TARGET="$macos_deployment_target" \
        OPENTUI_LIB_DIR="$native_dir" \
        cargo build --locked --release --target "$rust_target" --bin loccle
    )
    install -m 0755 "$work/loccle-cli/target/$rust_target/release/loccle" "$dist/$asset"

    actual_arch=$(lipo -archs "$dist/$asset")
    [[ $actual_arch == "$arch" ]] || die "Expected $asset architecture $arch, got $actual_arch."

    otool -L "$dist/$asset"
    bad_dylibs=$(otool -L "$dist/$asset" | tail -n +2 | awk '{print $1}' | grep -Ev '^(/usr/lib/|/System/Library/)' || true)
    [[ -z $bad_dylibs ]] || die "Unexpected non-system dynamic libraries in $asset: $bad_dylibs"

    minos=$(otool -l "$dist/$asset" | awk '$1 == "cmd" && $2 == "LC_BUILD_VERSION" { in_bv=1; next } in_bv && $1 == "minos" { print $2; exit }')
    [[ -n $minos ]] || die "Could not determine minimum macOS version for $asset."
    macos_minos_list+=("$arch:$minos")

    if [[ -n ${MACOS_CODESIGN_IDENTITY:-} ]]; then
      codesign --force --options runtime --timestamp --sign "$MACOS_CODESIGN_IDENTITY" "$dist/$asset"
    else
      codesign --force --sign - "$dist/$asset"
    fi
    codesign --verify --strict "$dist/$asset"

    if [[ $arch == "$host_arch" ]]; then
      [[ $("$dist/$asset" --version) == "loccle $version" ]] || die "Unexpected --version output from $asset."
      host_arch_built=1
    fi

    (cd "$dist" && sha256_sum "$asset" > "$asset.sha256" && sha256_check "$asset.sha256")
    package_notices "$native_dir" "$asset" "macOS $arch"
    built_assets+=("$asset")
    built_notices+=("$notices")
  done
fi

if [[ -n $build_only ]]; then
  if [[ $platform == linux ]]; then
    printf 'Built %s (requires glibc %s). Assets: %s\n' "$tag" "${glibc#GLIBC_}" "$dist"
  else
    printf 'Built %s for macOS (%s). Assets: %s\n' "$tag" "${macos_minos_list[*]}" "$dist"
  fi
  exit 0
fi

build_platform_notes() {
  if [[ $platform == linux ]]; then
    cat <<EOF
- Linux x86_64 (glibc ${glibc#GLIBC_} or newer)
  - Build image: \`$IMAGE\`
  - License notices and corresponding OpenTUI and FFmpeg sources: \`${built_notices[0]}\`
EOF
  else
    local i
    for i in "${!target_arches[@]}"; do
      local arch=${target_arches[$i]}
      local minos_entry=${macos_minos_list[$i]}
      local minos=${minos_entry#*:}
      local notices=${built_notices[$i]}
      printf -- '- macOS %s (macOS %s or newer)\n' "$arch" "$minos"
      printf -- '  - Toolchain: `%s`, macOS SDK `%s`\n' "$rustc_version" "$macos_sdk_version"
      printf -- '  - License notices and corresponding OpenTUI and FFmpeg sources: `%s`\n' "$notices"
    done
  fi
}

if [[ -z $attach ]]; then
  if [[ $platform == linux ]]; then
    headline="Loccle CLI for Linux x86_64 (glibc ${glibc#GLIBC_} or newer). Rust is not required."
  else
    headline="Loccle CLI for macOS (${target_arches[*]}, macOS ${macos_minos_list[0]#*:} or newer). Rust is not required."
  fi

  {
    printf '%s\n\n' "$headline"
    printf '```bash\ncurl -fsSL %s/releases/download/%s/install.sh | bash\n```\n\n' "$URL" "$tag"
    printf -- '- CLI commit: `%s`\n' "$cli_sha"
    printf -- '- Loccle SDK commit: `%s`\n' "$sdk_sha"
    build_platform_notes
  } > "$work/release-notes.md"

  upload_files=("$dist/install.sh")
  for asset in "${built_assets[@]}"; do
    upload_files+=("$dist/$asset" "$dist/$asset.sha256" "$dist/$asset-notices-and-source.tar.gz")
  done

  git -c credential.helper= -c 'credential.helper=!gh auth git-credential' push "$URL.git" "$cli_sha:refs/tags/$tag"
  gh release create "$tag" -R "$REPO" --draft --verify-tag --title "Loccle CLI $tag" \
    --notes-file "$work/release-notes.md" "${upload_files[@]}"
  release_id=$(gh release view "$tag" -R "$REPO" --json databaseId --jq .databaseId)
  gh api "repos/$REPO/releases/$release_id/assets" --jq '.[] | select(.state=="uploaded") | [.name,.digest] | @tsv' | sort > "$work/remote-digests"
  (cd "$dist" && sha256_sum -- * | awk '{print $2 "\tsha256:" $1}' | sort) > "$work/local-digests"
  diff -u "$work/local-digests" "$work/remote-digests"
  gh release edit "$tag" -R "$REPO" --draft=false --latest

  if [[ -n $host_arch_built ]]; then
    mkdir -p "$work/smoke"
    download "$URL/releases/latest/download/install.sh" "$work/public-install.sh"
    cmp "$dist/install.sh" "$work/public-install.sh"
    LOCCLE_INSTALL_DIR="$work/smoke" bash "$work/public-install.sh"
    [[ $("$work/smoke/loccle" --version) == "loccle $version" ]]
    printf 'Published and verified: %s/releases/tag/%s\n' "$URL" "$tag"
  else
    printf 'Published (cross-compiled target; skipped native installer smoke test): %s/releases/tag/%s\n' "$URL" "$tag"
  fi
else
  remote_install_digest=$(gh api "repos/$REPO/releases/$existing_release/assets" --jq '.[] | select(.name=="install.sh" and .state=="uploaded") | .digest' | head -n 1)
  local_install_digest="sha256:$(sha256_sum "$dist/install.sh" | awk '{print $1}')"

  upload_files=()
  if [[ -z $remote_install_digest ]]; then
    upload_files+=("$dist/install.sh")
  elif [[ $remote_install_digest != "$local_install_digest" ]]; then
    die "Existing install.sh on release $tag differs from local install.sh ($remote_install_digest vs $local_install_digest)."
  fi

  for asset in "${built_assets[@]}"; do
    upload_files+=("$dist/$asset" "$dist/$asset.sha256" "$dist/$asset-notices-and-source.tar.gz")
  done

  gh release upload "$tag" -R "$REPO" "${upload_files[@]}"

  gh api "repos/$REPO/releases/$existing_release/assets" --jq '.[] | select(.state=="uploaded") | [.name,.digest] | @tsv' | sort > "$work/remote-digests"
  : > "$work/local-digests"
  for f in "${upload_files[@]}"; do
    fname=${f##*/}
    fhash=$(sha256_sum "$f" | awk '{print $1}')
    printf '%s\tsha256:%s\n' "$fname" "$fhash" >> "$work/local-digests"
  done
  sort -o "$work/local-digests" "$work/local-digests"

  awk -F'\t' 'NR==FNR { want[$1]=1; next } ($1 in want)' "$work/local-digests" "$work/remote-digests" | sort > "$work/remote-subset"
  diff -u "$work/local-digests" "$work/remote-subset"

  existing_body=$(gh release view "$tag" -R "$REPO" --json body --jq .body)
  {
    printf '%s\n' "$existing_body"
    build_platform_notes
  } > "$work/release-notes.md"
  gh release edit "$tag" -R "$REPO" --notes-file "$work/release-notes.md"

  is_draft=$(gh release view "$tag" -R "$REPO" --json isDraft --jq .isDraft)
  if [[ $is_draft == false && -n $host_arch_built ]]; then
    mkdir -p "$work/smoke"
    download "$URL/releases/download/$tag/install.sh" "$work/public-install.sh"
    cmp "$dist/install.sh" "$work/public-install.sh"
    LOCCLE_INSTALL_DIR="$work/smoke" bash "$work/public-install.sh"
    [[ $("$work/smoke/loccle" --version) == "loccle $version" ]]
    printf 'Attached and verified: %s/releases/tag/%s\n' "$URL" "$tag"
  elif [[ $is_draft == true ]]; then
    printf 'Attached to draft release (skipped public installer smoke test): %s/releases/tag/%s\n' "$URL" "$tag"
  else
    printf 'Attached (cross-compiled target; skipped native installer smoke test): %s/releases/tag/%s\n' "$URL" "$tag"
  fi
fi
