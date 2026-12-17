# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Fetch, check and build the terminal engine (libghostty-vt) on Windows, from the official source release: the twin of
# scripts/engine.sh for the two MSVC targets. Run it, do not source it:
#
#   .\scripts\engine.ps1 fetch                            download the two archives and their signatures, and check them
#   .\scripts\engine.ps1 build [-Target <rust-triple>]    build the static library for this machine, or for a target
#   .\scripts\engine.ps1 path [-Target <rust-triple>]     print the folder of a finished build, exit 1 when there is none
#
# Everything about the release comes from packaging\engine\pin.txt, as for engine.sh: the version, the two archives with
# their sizes and SHA-256 values, the Zig version and the optimize mode. Nothing can override the optimize mode.
# tools\engine-verify checks each archive against the pin and the upstream minisign signature before anything unpacks it.
# An archive with a link, a special file or a name that leads outside is refused as well. The Zig build reads its
# dependencies from the checked archive with an empty cache.
#
# `build` writes include\, lib\ and the stamp file holzwave-engine.txt into .engine\<version>-<optimize>\<name>, where
# <name> is `native` without -Target and the Rust triple with it. Every DLL and its import library are removed, so only
# the static library can be linked. When the stamp of a finished build matches the pin, `build` does nothing. The folder
# is the only pipeline output of `build` and `path`, so `$folder = .\scripts\engine.ps1 build` holds it.
#
# Targets: x86_64-pc-windows-msvc, aarch64-pc-windows-msvc. Every other target is built by scripts/engine.sh.
#
# Environment:
#   HOLZWAVE_ENGINE_DOWNLOADS  the folder of the archives (default .engine\downloads\<version>)
#   HOLZWAVE_ENGINE_ROOT       the folder of the finished builds (default .engine)
#   HOLZWAVE_ENGINE_OFFLINE=1  download nothing; the files must be in the downloads folder, which is only read
#
# Needs Zig (exactly the pinned version; found through scripts\env.ps1), cargo and the tar.exe of Windows.
#
# Exit status: 0 on success, 1 for every failure, with one sentence on standard error. It works in Windows PowerShell 5.1
# and in PowerShell 7.

[CmdletBinding()]
param(
    [Parameter(Position = 0)][string]$Command = '',
    [string]$Target = ''
)

$ErrorActionPreference = 'Stop'

$usage = 'usage: .\scripts\engine.ps1 fetch | build [-Target <rust-triple>] | path [-Target <rust-triple>]'
$repo = Split-Path -Parent $PSScriptRoot
$pinFile = Join-Path $repo 'packaging\engine\pin.txt'
# The largest signature file that is downloaded and read.
$signatureLimit = 4096

function Fail([string]$Message) {
    throw $Message
}

function Note([string]$Message) {
    Write-Host "engine.ps1: $Message"
}

function Get-Absolute([string]$Path) {
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
}

# The one value of a key in the pin. The characters are limited, so a value can be used in a path or an address.
function Get-PinValue([string]$Key) {
    $values = @()
    foreach ($line in [System.IO.File]::ReadAllLines($pinFile)) {
        if ($line.StartsWith("$Key=", [System.StringComparison]::Ordinal)) { $values += $line.Substring($Key.Length + 1) }
    }
    if ($values.Count -ne 1 -or $values[0] -cnotmatch '^[A-Za-z0-9._:/+=-]+$') {
        Fail "$pinFile needs exactly one plain value for $Key"
    }
    return $values[0]
}

function Read-Pin {
    $pin = @{}
    $keys = 'version', 'optimize', 'zig', 'base-url', 'source-file', 'source-bytes', 'source-sha256', 'deps-file',
        'deps-bytes', 'deps-sha256'
    foreach ($key in $keys) { $pin[$key] = Get-PinValue $key }
    foreach ($key in 'version', 'optimize', 'source-file', 'deps-file') {
        if ($pin[$key] -match '[/\\:]' -or $pin[$key] -match '^[-.]') {
            Fail "$pinFile holds '$($pin[$key])' where a plain file name belongs"
        }
    }
    foreach ($key in 'source-bytes', 'deps-bytes') {
        if ($pin[$key] -notmatch '^[0-9]{1,12}$') { Fail "$pinFile needs a number for $key" }
    }
    if ($pin['base-url'] -cnotmatch '^https://.*/$') {
        Fail "the base-url in $pinFile must be an https address that ends in a slash"
    }
    return $pin
}

# The host triple of Rust: what a cargo build without --target links.
function Get-RustHost {
    if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) { Fail 'rustc is missing' }
    foreach ($line in @(& rustc -vV)) {
        if ($line -match '^host:\s*(\S+)\s*$') { return $Matches[1] }
    }
    Fail "'rustc -vV' names no host"
}

# Name, triple, Zig target and folder of one build, from -Target or the Rust host.
function Get-Selection($Pin, [string]$Root) {
    if ($Target) {
        $name = $Target
        $triple = $Target
    } else {
        $name = 'native'
        $triple = Get-RustHost
    }
    switch -CaseSensitive ($triple) {
        'x86_64-pc-windows-msvc' { $zigTarget = 'x86_64-windows-msvc' }
        'aarch64-pc-windows-msvc' { $zigTarget = 'aarch64-windows-msvc' }
        default {
            Fail "engine.ps1 builds x86_64-pc-windows-msvc and aarch64-pc-windows-msvc, not '$triple' (scripts/engine.sh builds the other targets)"
        }
    }
    return @{
        Name      = $name
        Triple    = $triple
        ZigTarget = $zigTarget
        Prefix    = Join-Path (Join-Path $Root "$($Pin['version'])-$($Pin['optimize'])") $name
    }
}

function Get-Stamp($Pin, $Selection) {
    return "version=$($Pin['version'])`noptimize=$($Pin['optimize'])`nzig=$($Pin['zig'])`ntarget=$($Selection.ZigTarget)`n" +
        "source-sha256=$($Pin['source-sha256'])`ndeps-sha256=$($Pin['deps-sha256'])`n"
}

# The name of the static library is the one the Rust binding links on Windows.
function Test-Current($Pin, $Selection) {
    $stampFile = Join-Path $Selection.Prefix 'holzwave-engine.txt'
    if (-not (Test-Path -LiteralPath $stampFile -PathType Leaf)) { return $false }
    return ([System.IO.File]::ReadAllText($stampFile) -ceq (Get-Stamp $Pin $Selection)) -and
        (Test-Path -LiteralPath (Join-Path $Selection.Prefix 'lib\ghostty-vt-static.lib') -PathType Leaf) -and
        (Test-Path -LiteralPath (Join-Path $Selection.Prefix 'include\ghostty\vt.h') -PathType Leaf)
}

# The archive $Name and its signature in $Folder. The verifier takes the name to check from the path, so the file must be
# there under its pinned name.
function Test-Signature([string]$Folder, [string]$Name) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Fail 'cargo is missing' }
    $file = Join-Path $Folder $Name
    Push-Location -LiteralPath $repo
    try {
        & cargo run --locked -q --release -p holzwave-engine-verify -- $pinFile $file "$file.minisig" | Out-Host
        if ($LASTEXITCODE -ne 0) { Fail "$Name in $Folder was not accepted; nothing was unpacked" }
    } finally {
        Pop-Location
    }
}

# Downloads one https address into a file and refuses a result larger than $Limit bytes.
function Save-Download([string]$Url, [string]$OutFile, [long]$Limit) {
    $ProgressPreference = 'SilentlyContinue'
    $request = @{ UseBasicParsing = $true; Uri = $Url; OutFile = $OutFile }
    $protocols = [Net.ServicePointManager]::SecurityProtocol
    try {
        # TLS 1.2 or newer and nothing older. Windows PowerShell 5.1 takes it from the process, PowerShell 7 from the call.
        if ($PSVersionTable.PSVersion.Major -ge 6) {
            $request['SslProtocol'] = 'Tls12, Tls13'
        } else {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        }
        Note "downloading $Url"
        Invoke-WebRequest @request
    } catch {
        Fail "the download of $Url failed: $($_.Exception.Message)"
    } finally {
        [Net.ServicePointManager]::SecurityProtocol = $protocols
    }
    $length = (Get-Item -LiteralPath $OutFile).Length
    if ($length -gt $Limit) { Fail "the download of $Url holds $length bytes, more than the $Limit it may hold" }
}

# Puts one archive of exactly $Bytes bytes and its signature into the downloads folder, or checks the ones there.
function Get-Archive($Pin, [string]$Downloads, [string]$Name, [long]$Bytes) {
    $file = Join-Path $Downloads $Name
    if ((Test-Path -LiteralPath $file -PathType Leaf) -and (Test-Path -LiteralPath "$file.minisig" -PathType Leaf)) {
        Test-Signature $Downloads $Name
        return
    }
    if ($env:HOLZWAVE_ENGINE_OFFLINE -eq '1') {
        Fail "HOLZWAVE_ENGINE_OFFLINE is 1 and $Downloads does not hold $Name and $Name.minisig"
    }
    [System.IO.Directory]::CreateDirectory($Downloads) | Out-Null
    # A folder of its own instead of a temporary file name: the file is checked under its pinned name.
    $part = Join-Path $Downloads ('.part-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    [System.IO.Directory]::CreateDirectory($part) | Out-Null
    try {
        $partFile = Join-Path $part $Name
        Save-Download "$($Pin['base-url'])$Name" $partFile $Bytes
        $length = (Get-Item -LiteralPath $partFile).Length
        if ($length -ne $Bytes) { Fail "the download of $Name holds $length bytes and the pin says $Bytes" }
        Save-Download "$($Pin['base-url'])$Name.minisig" "$partFile.minisig" $signatureLimit
        Test-Signature $part $Name
        Move-Item -LiteralPath "$partFile.minisig" -Destination "$file.minisig" -Force
        Move-Item -LiteralPath $partFile -Destination $file -Force
    } finally {
        Remove-Item -LiteralPath $part -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Get-Archives($Pin, [string]$Downloads) {
    Get-Archive $Pin $Downloads $Pin['source-file'] ([long]$Pin['source-bytes'])
    Get-Archive $Pin $Downloads $Pin['deps-file'] ([long]$Pin['deps-bytes'])
}

# The tar of Windows by its full path: another tar on the PATH (Git's) reads "C:" as the name of a remote host.
function Get-Tar {
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
    if (-not (Test-Path -LiteralPath $tar -PathType Leaf)) { Fail "tar is missing: $tar" }
    return $tar
}

# Lists an archive before it is unpacked: it may hold only plain files and folders whose names stay inside the folder
# they are unpacked into. Links are refused too, because a later entry can be written through one. Windows also reads a
# backslash as a separator and a colon as a drive or a stream, so both lead to a refusal.
function Test-ArchiveEntries([string]$Archive) {
    $tar = Get-Tar
    $names = @(& $tar -tzf $Archive)
    if ($LASTEXITCODE -ne 0) { Fail "$Archive cannot be listed; nothing was unpacked" }
    if ($names.Count -eq 0) { Fail "$Archive holds no entry; nothing was unpacked" }
    foreach ($name in $names) {
        if ($name -match '^[/\\]|(^|[/\\])\.\.([/\\]|$)|:') {
            Fail "$Archive holds an entry with an absolute path, a colon or a '..' part; nothing was unpacked"
        }
    }
    $entries = @(& $tar -tvzf $Archive)
    if ($LASTEXITCODE -ne 0) { Fail "$Archive cannot be listed; nothing was unpacked" }
    foreach ($entry in $entries) {
        if ($entry -cnotmatch '^[-d]') { Fail "$Archive holds a link or a special file; nothing was unpacked" }
    }
}

function Expand-CheckedArchive([string]$Archive, [string]$Folder) {
    $tar = Get-Tar
    & $tar -xzf $Archive -C $Folder | Out-Host
    if ($LASTEXITCODE -ne 0) { Fail "unpacking $Archive failed" }
}

# zig build in the unpacked source, with a new cache of its own. The session's variables come back afterwards. The source is
# a release archive, not a checkout: its build asks git for a version, and without the ceiling git walks up into the
# repository around the work folder, where a release tag on HEAD ends the build.
function Invoke-ZigBuild($Pin, $Selection, [string]$SourceDir, [string]$Packages, [string]$Cache, [string]$Staged) {
    $saved = @{}
    foreach ($variable in 'ZIG_GLOBAL_CACHE_DIR', 'ZIG_LOCAL_CACHE_DIR', 'ZIG_LOCAL_PKG_DIR', 'GIT_CEILING_DIRECTORIES',
        'GIT_DIR', 'GIT_WORK_TREE') {
        $saved[$variable] = [System.Environment]::GetEnvironmentVariable($variable)
    }
    Push-Location -LiteralPath $SourceDir
    try {
        Remove-Item -Path Env:\ZIG_LOCAL_CACHE_DIR, Env:\ZIG_LOCAL_PKG_DIR, Env:\GIT_DIR, Env:\GIT_WORK_TREE -ErrorAction SilentlyContinue
        # Two folders up is the work folder of this build.
        $env:GIT_CEILING_DIRECTORIES = Split-Path -Parent (Split-Path -Parent $SourceDir)
        $env:ZIG_GLOBAL_CACHE_DIR = $Cache
        & zig build '-Demit-lib-vt=true' "-Doptimize=$($Pin['optimize'])" '-Dcpu=baseline' `
            '-Demit-xcframework=false' '-Dapp-runtime=none' "-Dtarget=$($Selection.ZigTarget)" `
            '--system' $Packages '--prefix' $Staged | Out-Host
        if ($LASTEXITCODE -ne 0) { Fail "zig build for $($Selection.Triple) failed" }
    } finally {
        Pop-Location
        foreach ($variable in @($saved.Keys)) {
            if ($null -eq $saved[$variable]) {
                Remove-Item -Path "Env:\$variable" -ErrorAction SilentlyContinue
            } else {
                Set-Item -Path "Env:\$variable" -Value $saved[$variable]
            }
        }
    }
}

function Build-Engine($Pin, $Selection, [string]$Downloads) {
    if (Test-Current $Pin $Selection) { return }
    if (-not (Get-Command zig -ErrorAction SilentlyContinue)) { Fail 'zig is missing (run  .\scripts\env.ps1 -InstallZig)' }
    $have = [string](& zig version | Select-Object -First 1)
    if ($have -cne $Pin['zig']) {
        Fail "the engine is built with Zig $($Pin['zig']) and 'zig version' says '$have' (run  .\scripts\env.ps1 -InstallZig)"
    }
    Get-Archives $Pin $Downloads

    $version = $Pin['version']
    $folder = Split-Path -Parent $Selection.Prefix
    # Short names: the build nests deeply below these folders.
    $work = Join-Path $repo ('.engine\work\b-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $staged = Join-Path $folder ('.staged-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        $in = Join-Path $work 'in'
        $source = Join-Path $work 'source'
        $deps = Join-Path $work 'deps'
        foreach ($new in $in, $source, $deps, $staged) { [System.IO.Directory]::CreateDirectory($new) | Out-Null }
        # What is checked is what is unpacked: copies that nothing else writes to.
        foreach ($archive in $Pin['source-file'], $Pin['deps-file']) {
            Copy-Item -LiteralPath (Join-Path $Downloads $archive) -Destination $in
            Copy-Item -LiteralPath (Join-Path $Downloads "$archive.minisig") -Destination $in
            Test-Signature $in $archive
        }
        $sourceArchive = Join-Path $in $Pin['source-file']
        $depsArchive = Join-Path $in $Pin['deps-file']
        Test-ArchiveEntries $sourceArchive
        Test-ArchiveEntries $depsArchive
        Expand-CheckedArchive $sourceArchive $source
        Expand-CheckedArchive $depsArchive $deps
        $sourceDir = Join-Path $source "libghostty-vt-$version"
        if (-not (Test-Path -LiteralPath (Join-Path $sourceDir 'build.zig') -PathType Leaf)) {
            Fail "$($Pin['source-file']) does not hold libghostty-vt-$version/build.zig"
        }
        $packages = Join-Path $deps "libghostty-vt-$version-deps"
        if (-not (Test-Path -LiteralPath $packages -PathType Container)) {
            Fail "$($Pin['deps-file']) does not hold libghostty-vt-$version-deps"
        }

        Note "building libghostty-vt $version ($($Pin['optimize'])) for $($Selection.ZigTarget)"
        Invoke-ZigBuild $Pin $Selection $sourceDir $packages (Join-Path $work 'zig-cache') $staged

        Get-ChildItem -LiteralPath $staged -Recurse -File | Where-Object { $_.Extension -ieq '.dll' } |
            Remove-Item -Force
        # The import library of the removed DLL stays behind under the name a linker looks for first. The pkg-config and
        # CMake files name the temporary folder and the removed DLL; nothing here reads them.
        foreach ($unused in 'lib\ghostty-vt.lib', 'lib\pkgconfig', 'lib\cmake', 'share\pkgconfig') {
            $path = Join-Path $staged $unused
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
        }
        if (-not (Test-Path -LiteralPath (Join-Path $staged 'lib\ghostty-vt-static.lib') -PathType Leaf)) {
            Fail "the build for $($Selection.Triple) made no lib/ghostty-vt-static.lib"
        }
        if (-not (Test-Path -LiteralPath (Join-Path $staged 'include\ghostty\vt.h') -PathType Leaf)) {
            Fail "the build for $($Selection.Triple) made no include/ghostty/vt.h"
        }
        [System.IO.File]::WriteAllText((Join-Path $staged 'holzwave-engine.txt'), (Get-Stamp $Pin $Selection))

        if (Test-Path -LiteralPath $Selection.Prefix) { Remove-Item -LiteralPath $Selection.Prefix -Recurse -Force }
        Move-Item -LiteralPath $staged -Destination $Selection.Prefix
    } finally {
        foreach ($temporary in $work, $staged) {
            if (Test-Path -LiteralPath $temporary) {
                Remove-Item -LiteralPath $temporary -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

try {
    if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
        Fail 'this script is for Windows; on macOS and Linux use scripts/engine.sh'
    }
    if (@('fetch', 'build', 'path') -cnotcontains $Command) { Fail $usage }
    if ($Command -ceq 'fetch' -and $Target) { Fail $usage }

    . (Join-Path $PSScriptRoot 'env.ps1')   # puts cargo and the pinned Zig on the PATH for this session

    $pin = Read-Pin
    if ($env:HOLZWAVE_ENGINE_DOWNLOADS) {
        $downloads = Get-Absolute $env:HOLZWAVE_ENGINE_DOWNLOADS
    } else {
        $downloads = Get-Absolute (Join-Path $repo ".engine\downloads\$($pin['version'])")
    }
    if ($env:HOLZWAVE_ENGINE_ROOT) {
        $root = Get-Absolute $env:HOLZWAVE_ENGINE_ROOT
    } else {
        $root = Get-Absolute (Join-Path $repo '.engine')
    }

    if ($Command -ceq 'fetch') {
        Get-Archives $pin $downloads
        Note "both archives are in $downloads and match the pin"
    } else {
        $selection = Get-Selection $pin $root
        if ($Command -ceq 'build') {
            Build-Engine $pin $selection $downloads
        } elseif (-not (Test-Current $pin $selection)) {
            Fail "no current build of the engine in $($selection.Prefix); run: .\scripts\engine.ps1 build"
        }
        Write-Output $selection.Prefix
    }
} catch {
    $sentence = $_.Exception.Message -replace '\s*[\r\n]+\s*', ' '
    [Console]::Error.WriteLine("engine.ps1: FAILED: $sentence")
    exit 1
}
# Not `exit 0`: a caller that reads the folder from the pipeline checks this.
$global:LASTEXITCODE = 0
