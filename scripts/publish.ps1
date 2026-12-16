#Requires -Version 5.1
[CmdletBinding()]
param(
    [switch]$BuildOnly,
    [switch]$Attach
)

$ErrorActionPreference = 'Stop'
if ($BuildOnly -and $Attach) { throw 'Cannot combine -BuildOnly and -Attach.' }
if ($env:OS -ne 'Windows_NT') { throw 'Run this script on Windows x64.' }

$root = Split-Path -Parent $PSScriptRoot
$sdk = Join-Path (Split-Path -Parent $root) 'loccle'
$repo = 'digitalmedika/loccle-cli'
$url = "https://github.com/$repo"
$api = "repos/$repo"
$rustTarget = 'x86_64-pc-windows-msvc'
$asset = 'loccle-windows-x86_64.exe'
$checksum = "$asset.sha256"
$notices = 'loccle-windows-x86_64-notices-and-source.tar.gz'
$installer = 'install.ps1'
$assetNames = @($asset, $checksum, $notices, $installer)

$openTui = '0.9.17'
$openTuiCommit = 'cb9e089dc7df546336f04580886bb3277e4ac7bd'
$openTuiSha = 'b8a641e9bcaba07156b724cb4ab78e4e5554a3bb1b020ec9fa0fd382b42c1426'
$ffmpeg = 'ffmpeg-9.0.2.tar.xz'
$ffmpegSha = '8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e'
$zlib = 'zlib-1.3.2.tar.gz'
$zlibSha = 'bb329a0a2cd0274d05519d61c667c062e06990d72e125ee2dfa8de64f0119d16'

function Invoke-Tool($Tool, [string[]]$Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool exited with code $LASTEXITCODE ($($Arguments -join ' '))." }
}

function Get-Sha256($Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-Download($DownloadUrl, $Path, $ExpectedHash) {
    Invoke-Tool curl.exe @('-q', '-fsSL', '--retry', '3', '--max-time', '300', '-o', $Path, $DownloadUrl)
    if ($ExpectedHash -and (Get-Sha256 $Path) -ne $ExpectedHash) {
        throw "SHA-256 mismatch for $Path."
    }
}

function Export-Checkout($Checkout, $Commit, $Destination, $Archive) {
    Invoke-Tool git @('-C', $Checkout, 'archive', '--format=tar', "--output=$Archive", $Commit)
    Invoke-Tool tar.exe @('-xf', $Archive, '-C', $Destination)
    Remove-Item -LiteralPath $Archive
}

function Test-Binary($Path) {
    $reported = Invoke-Tool $Path @('--version')
    if ($reported -cne "loccle $version") { throw "Unexpected --version output from ${Path}: $reported" }
}

function Get-ReleaseAssets($ReleaseId) {
    Invoke-Tool gh @('api', '--paginate', "$api/releases/$ReleaseId/assets?per_page=100", '--jq',
        '.[] | [.name, .state, .digest] | @tsv')
}

function Assert-ReleaseAssets($ReleaseId, [switch]$Exact) {
    $remote = @{}
    foreach ($line in (Get-ReleaseAssets $ReleaseId)) {
        $name, $state, $digest = $line -split "`t", 3
        if ($state -eq 'uploaded') { $remote[$name] = $digest }
    }
    if ($Exact -and $remote.Count -ne $assetNames.Count) { throw 'Unexpected assets on the new draft release.' }
    foreach ($name in $assetNames) {
        $digest = 'sha256:' + (Get-Sha256 (Join-Path $dist $name))
        if ($remote[$name] -cne $digest) { throw "GitHub SHA-256 mismatch for $name." }
    }
}

$tools = @('git', 'curl.exe', 'tar.exe', 'cargo', 'rustc')
if (-not $BuildOnly) { $tools += 'gh' }
foreach ($tool in $tools) { $null = Get-Command $tool -CommandType Application }
$rustInfo = @(Invoke-Tool rustc @('-vV'))
if ($rustInfo -notcontains "host: $rustTarget") { throw "Use the $rustTarget Rust toolchain." }
$rustVersion = $rustInfo[0]

$savedEnv = @{}
foreach ($name in @('OPENTUI_LIB_DIR', 'CARGO_TARGET_DIR', 'GH_PROMPT_DISABLED', 'GIT_TERMINAL_PROMPT')) {
    $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name)
}
Push-Location $root
try {
    if (-not (Test-Path -LiteralPath $sdk -PathType Container) -or
        (Invoke-Tool git @('-C', $sdk, 'rev-parse', '--show-toplevel')).Replace('/', '\') -ne $sdk) {
        throw 'Check out the Loccle SDK as a separate repository at ../loccle.'
    }
    if (-not $BuildOnly) {
        if (Invoke-Tool git @('status', '--porcelain')) { throw 'Clean the CLI working tree before publishing.' }
        if (Invoke-Tool git @('-C', $sdk, 'status', '--porcelain', '--untracked-files=no')) {
            throw 'Commit or discard tracked SDK changes before publishing.'
        }
    }

    $cliSha = Invoke-Tool git @('rev-parse', 'HEAD')
    $sdkSha = Invoke-Tool git @('-C', $sdk, 'rev-parse', 'HEAD')
    $manifest = (Invoke-Tool git @('show', "${cliSha}:Cargo.toml")) -join "`n"
    if ($manifest -notmatch '(?m)^version = "([0-9]+\.[0-9]+\.[0-9]+)"$') { throw 'Expected a stable version in Cargo.toml at HEAD.' }
    $version = $Matches[1]
    $tag = "v$version"
    if ($manifest -notmatch ('(?m)^opentui = \{ version = "' + [regex]::Escape($openTui) + '"[, }]')) {
        throw 'Update the OpenTUI source and checksum pins in scripts/publish.ps1.'
    }

    if (-not $BuildOnly) {
        $env:GH_PROMPT_DISABLED = '1'
        $env:GIT_TERMINAL_PROMPT = '0'
        Invoke-Tool gh @('auth', 'status', '--active') | Out-Null
        if ((Invoke-Tool gh @('repo', 'view', $repo, '--json', 'visibility', '--jq', '.visibility')) -ne 'PUBLIC') {
            throw 'The release repository must be public.'
        }
        $branch = Invoke-Tool git @('symbolic-ref', '--short', 'HEAD')
        $upstream = Invoke-Tool git @('ls-remote', "$url.git", "refs/heads/$branch")
        if (-not $upstream -or ($upstream -split "`t")[0] -ne $cliSha) {
            throw "Push the current CLI commit to ${repo}:$branch first."
        }
        Invoke-Tool gh @('api', "repos/digitalmedika/loccle/git/commits/$sdkSha", '--silent')

        $tagRef = "refs/tags/$tag"
        $remoteTags = @(Invoke-Tool git @('ls-remote', "$url.git", $tagRef, "${tagRef}^{}"))
        $releases = @(Invoke-Tool gh @('api', '--paginate', "$api/releases?per_page=100", '--jq',
            '.[] | [.tag_name, .id, .draft] | @tsv') | Where-Object { ($_ -split "`t", 2)[0] -ceq $tag })
        if ($Attach) {
            $tagLine = $remoteTags | Where-Object { ($_ -split "`t")[1] -eq "${tagRef}^{}" } | Select-Object -First 1
            if (-not $tagLine) { $tagLine = $remoteTags | Select-Object -First 1 }
            if (-not $tagLine -or ($tagLine -split "`t")[0] -ne $cliSha) {
                throw "Remote tag $tag must exist and point to HEAD ($cliSha)."
            }
            if ($releases.Count -ne 1) { throw "Expected an existing GitHub Release for $tag." }
            $null, $releaseId, $isDraft = $releases[0] -split "`t", 3
            foreach ($line in (Get-ReleaseAssets $releaseId)) {
                $name = ($line -split "`t", 2)[0]
                if ($name -in $assetNames) { throw "Asset $name already exists on release $tag." }
            }
        } elseif ($remoteTags.Count -or $releases.Count) {
            throw "$tag already exists. Bump the version or use -Attach to add Windows assets."
        }
    }

    $work = Join-Path $root ('target\publish-' + $tag + '.' + [IO.Path]::GetRandomFileName())
    $dist = Join-Path $work 'dist'
    $cliSource = Join-Path $work 'loccle-cli'
    $sdkSource = Join-Path $work 'loccle'
    $native = Join-Path $work 'native'
    $noticeStage = Join-Path $work 'notices'
    $sources = Join-Path $noticeStage 'sources'
    $null = New-Item -ItemType Directory -Path $dist, $cliSource, $sdkSource, $native, $sources -Force
    Write-Host "Staging $tag from CLI $cliSha and SDK $sdkSha in $work"
    Export-Checkout $root $cliSha $cliSource (Join-Path $work 'cli.tar')
    Export-Checkout $sdk $sdkSha $sdkSource (Join-Path $work 'sdk.tar')
    $templatePath = Join-Path $cliSource 'scripts/install.ps1.in'
    if (-not (Test-Path -LiteralPath $templatePath -PathType Leaf)) {
        throw 'Commit scripts/install.ps1.in before building from HEAD.'
    }
    $template = [IO.File]::ReadAllText($templatePath)
    $installerPath = Join-Path $dist $installer
    [IO.File]::WriteAllText($installerPath, $template.Replace('@TAG@', $tag))
    $tokens = $null
    $parseErrors = $null
    $null = [System.Management.Automation.Language.Parser]::ParseFile($installerPath, [ref]$tokens, [ref]$parseErrors)
    if ($parseErrors) { throw "Invalid installer script: $parseErrors" }

    $nativeZip = "opentui-native-v$openTui-windows-x64.zip"
    $zipPath = Join-Path $work $nativeZip
    Get-Download "https://github.com/anomalyco/opentui/releases/download/v$openTui/$nativeZip" $zipPath $openTuiSha
    Invoke-Tool tar.exe @('-xf', $zipPath, '-C', $native)
    foreach ($file in @('opentui-static.lib', 'opentui.h')) {
        if (-not (Test-Path -LiteralPath (Join-Path $native $file) -PathType Leaf)) { throw "Missing $file in OpenTUI archive." }
    }

    $env:OPENTUI_LIB_DIR = $native
    $env:CARGO_TARGET_DIR = Join-Path $work 'build'
    Push-Location $cliSource
    try {
        Invoke-Tool cargo @('test', '--locked', '--target', $rustTarget)
        Invoke-Tool cargo @('build', '--locked', '--release', '--target', $rustTarget, '--bin', 'loccle')
    } finally {
        Pop-Location
    }
    $binary = Join-Path $dist $asset
    Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR "$rustTarget\release\loccle.exe") -Destination $binary
    Test-Binary $binary
    $hash = Get-Sha256 $binary
    [IO.File]::WriteAllText((Join-Path $dist $checksum), "$hash  $asset`n")

    Get-ChildItem -LiteralPath $native -File -Filter 'LICENSE*' | Copy-Item -Destination $noticeStage
    foreach ($file in @('LICENSE', 'LICENSE-FFMPEG', 'AUTHORS-LIBWEBP', 'PATENTS-LIBWEBP', 'FFMPEG-SOURCE.md')) {
        Copy-Item -LiteralPath (Join-Path $native $file) -Destination $noticeStage
    }
    Copy-Item -LiteralPath (Join-Path $sdkSource 'LICENSE') -Destination (Join-Path $noticeStage 'LICENSE-LOCCLE-SDK')
    Get-Download "https://ffmpeg.org/releases/$ffmpeg" (Join-Path $sources $ffmpeg) $ffmpegSha
    Get-Download "https://zlib.net/fossils/$zlib" (Join-Path $sources $zlib) $zlibSha
    $openTuiSource = Join-Path $sources "opentui-v$openTui-source.tar.gz"
    Get-Download "https://codeload.github.com/anomalyco/opentui/tar.gz/$openTuiCommit" $openTuiSource
    $sourceFiles = Invoke-Tool tar.exe @('-tzf', $openTuiSource)
    if (-not ($sourceFiles -match '/packages/native/scripts/build-ffmpeg\.ts$')) { throw 'Incomplete OpenTUI sources.' }
    @"
# Rebuilding Loccle CLI $tag (Windows x64) with a modified FFmpeg

This binary links OpenTUI and its LGPL-licensed FFmpeg build. See LICENSE-FFMPEG and FFMPEG-SOURCE.md.
You may modify the library for your own use and reverse engineer this executable to debug those modifications.

1. Check out Loccle CLI ($url/tree/$cliSha) and the Loccle SDK (https://github.com/digitalmedika/loccle/tree/$sdkSha) in sibling directories named loccle-cli and loccle.
2. Extract the archives in sources/. Follow OpenTUI's native build instructions and FFMPEG-SOURCE.md to rebuild the x86_64-windows library with your modified FFmpeg. Preserve the OpenTUI C header and ABI. FFmpeg's Windows prefix must be built on Linux or macOS.
3. In loccle-cli, set OPENTUI_LIB_DIR to the directory containing opentui-static.lib and opentui.h, then run cargo build --locked --release --target $rustTarget --bin loccle.
"@ | Set-Content -LiteralPath (Join-Path $noticeStage 'REBUILD.md') -Encoding Ascii
    Invoke-Tool tar.exe @('-czf', (Join-Path $dist $notices), '-C', $noticeStage, '.')

    if ($BuildOnly) {
        Write-Host "Built $tag for Windows x64. Assets: $dist"
        return
    }

    $platformNotes = @"
### Windows x64

Download and run the PowerShell installer: $url/releases/download/$tag/$installer
It verifies the SHA-256 checksum and installs loccle.exe for the current user.
Rust and the OpenTUI DLL are not required. Install the Microsoft Visual C++ Redistributable (x64) if VCRUNTIME140.dll is missing.

- Toolchain: $rustVersion ($rustTarget)
- CLI commit: $cliSha
- Loccle SDK commit: $sdkSha
- License notices and corresponding OpenTUI and FFmpeg sources: $notices
"@
    $uploadFiles = @($assetNames | ForEach-Object { Join-Path $dist $_ })
    $notesFile = Join-Path $work 'release-notes.md'
    if ($Attach) {
        $oldNotes = (Invoke-Tool gh @('release', 'view', $tag, '-R', $repo, '--json', 'body', '--jq', '.body')) -join "`n"
        [IO.File]::WriteAllText($notesFile, "${oldNotes}`n`n${platformNotes}`n")
        Invoke-Tool gh (@('release', 'upload', $tag, '-R', $repo) + $uploadFiles)
        Assert-ReleaseAssets $releaseId
        Invoke-Tool gh @('release', 'edit', $tag, '-R', $repo, '--notes-file', $notesFile)
    } else {
        [IO.File]::WriteAllText($notesFile, "$platformNotes`n")
        Invoke-Tool git @('-c', 'credential.helper=', '-c', 'credential.helper=!gh auth git-credential',
            'push', "$url.git", "${cliSha}:refs/tags/$tag")
        Invoke-Tool gh (@('release', 'create', $tag, '-R', $repo, '--draft', '--verify-tag',
            '--title', "Loccle CLI $tag", '--notes-file', $notesFile) + $uploadFiles)
        $releaseId = Invoke-Tool gh @('release', 'view', $tag, '-R', $repo, '--json', 'databaseId', '--jq', '.databaseId')
        Assert-ReleaseAssets $releaseId -Exact
        Invoke-Tool gh @('release', 'edit', $tag, '-R', $repo, '--draft=false', '--latest')
    }

    if ($Attach -and $isDraft -eq 'true') {
        Write-Host "Attached and verified Windows assets on draft $tag (skipped public installer test)."
    } else {
        $publicInstaller = Join-Path $work 'public-install.ps1'
        $smokeDir = Join-Path $work 'smoke'
        Get-Download "$url/releases/download/$tag/$installer" $publicInstaller (Get-Sha256 $installerPath)
        & $publicInstaller -InstallDir $smokeDir
        Test-Binary (Join-Path $smokeDir 'loccle.exe')
        Write-Host "Windows assets published and verified: $url/releases/tag/$tag"
    }
} finally {
    Pop-Location
    foreach ($name in $savedEnv.Keys) { [Environment]::SetEnvironmentVariable($name, $savedEnv[$name]) }
}