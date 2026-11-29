[CmdletBinding()]
param(
    [string]$Version,
    [switch]$DryRun,
    [Alias('h')][switch]$Help
)

$ErrorActionPreference = 'Stop'
if ($Help) {
    @'
Usage: install.ps1 [-Version TAG] [-DryRun] [-Help]
Installs Kiana from the latest release or the requested tag.
KIANA_INSTALL_ROOT sets the install directory (default ~/.kiana).
KIANA_INSTALL_BASE_URL sets the asset directory (https:// or file://).
'@
    return
}

$versionPattern = '\Av?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?\z'
if ($PSBoundParameters.ContainsKey('Version') -and $Version -cnotmatch $versionPattern) {
    throw "Invalid version: $Version"
}

$root = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($root)
$base = $env:KIANA_INSTALL_BASE_URL
if (-not $base) {
    $base = 'https://github.com/shirosoralumie648/kiana/releases'
    if ($Version) {
        $base += '/download/v' + ($Version -creplace '\Av', '')
    } else {
        $base += '/latest/download'
    }
}
$base = $base.TrimEnd('/')
$baseUri = [Uri]::new($base, [UriKind]::Absolute)
if ($baseUri.Scheme -notin @('file', 'https') -or $base -notmatch '\A(?:file|https)://') {
    throw 'KIANA_INSTALL_BASE_URL must be an HTTPS or file:// URL'
}
$requested = if ($Version) { $Version } else { 'latest' }
if ($DryRun) {
    "Would install Kiana $requested (windows-x64) from $base into $root"
    return
}

function Save-Asset([string]$Name, [string]$Destination) {
    $assetUri = [Uri]::new("$base/$Name", [UriKind]::Absolute)
    if ($assetUri.IsFile) {
        [IO.File]::Copy($assetUri.LocalPath, $Destination)
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri $assetUri -OutFile $Destination
    }
}

$scratch = Join-Path ([IO.Path]::GetTempPath()) ("kiana-install." + [Guid]::NewGuid())
$stage = $null
$lock = $null
$newRelease = $null
$newLauncher = $null
$activated = $false
try {
    [IO.Directory]::CreateDirectory($scratch) | Out-Null
    $sums = Join-Path $scratch 'SHA256SUMS'
    Save-Asset 'SHA256SUMS' $sums
    $seen = @{}
    $archiveName = $null
    $assetTag = $null
    $expected = $null
    $rank = 0
    foreach ($line in [IO.File]::ReadLines($sums)) {
        if ($line -cnotmatch '\A([0-9a-fA-F]{64})[ \t]+\*?([A-Za-z0-9._+-]+)\z') {
            throw 'Malformed SHA256SUMS'
        }
        $digest = $Matches[1].ToLowerInvariant()
        $name = $Matches[2]
        if ($seen.ContainsKey($name)) { throw "Duplicate checksum for $name" }
        $seen[$name] = $true
        if ($name -cnotmatch '\Akiana-(.+)-(windows-x64|windows-x86_64)\.zip\z') { continue }

        $candidate = $Matches[1]
        $platform = $Matches[2]
        if ($candidate -cnotmatch $versionPattern) { throw "Invalid release tag: $candidate" }
        $normalized = $candidate -creplace '\Av', ''
        if ($Version -and ($Version -creplace '\Av', '') -cne $normalized) { continue }
        if ($assetTag -and ($assetTag -creplace '\Av', '') -cne $normalized) {
            throw 'Multiple release versions in SHA256SUMS'
        }
        $priority = if ($platform -ceq 'windows-x64') { 2 } else { 1 }
        if ($candidate -ceq $Version) { $priority += 2 }
        if ($priority -gt $rank) {
            $archiveName = $name
            $expected = $digest
            $assetTag = $candidate
            $rank = $priority
        }
    }
    if (-not $archiveName) { throw "No Windows archive for $requested in SHA256SUMS" }

    $archive = Join-Path $scratch $archiveName
    Save-Asset $archiveName $archive
    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -cne $expected) {
        throw "SHA256 mismatch for $archiveName (expected $expected, got $actual)"
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName.Replace('\', '/')
            if ($name -cnotmatch '\A[A-Za-z0-9._+/-]+\z' -or
                $name.StartsWith('/') -or ($name -split '/') -contains '..') {
                throw "Unsafe archive member: $name"
            }
        }
    } finally {
        $zip.Dispose()
    }
    $unpacked = Join-Path $scratch 'unpacked'
    Expand-Archive -LiteralPath $archive -DestinationPath $unpacked
    $payload = Join-Path $unpacked ([IO.Path]::GetFileNameWithoutExtension($archiveName))
    if (-not [IO.Directory]::Exists($payload)) { $payload = $unpacked }
    $executable = Join-Path $payload 'kiana.exe'
    if (-not [IO.File]::Exists($executable)) { throw "$archiveName does not contain kiana.exe" }

    [IO.Directory]::CreateDirectory($root) | Out-Null
    $lock = [IO.File]::Open(
        (Join-Path $root 'install.lock'), [IO.FileMode]::OpenOrCreate,
        [IO.FileAccess]::ReadWrite, [IO.FileShare]::None
    )
    $releases = Join-Path $root 'releases'
    $bin = Join-Path $root 'bin'
    $current = Join-Path $root 'current'
    $launcher = Join-Path $bin 'kiana.cmd'
    $releaseVersion = $assetTag -creplace '\Av', ''
    $release = Join-Path $releases $releaseVersion
    [IO.Directory]::CreateDirectory($releases) | Out-Null
    [IO.Directory]::CreateDirectory($bin) | Out-Null

    # A stable command launcher reads the current release pointer on each invocation.
    $launcherText = @'
@echo off
setlocal
set "kiana_version="
set /p "kiana_version=" < "%~dp0..\current"
if not defined kiana_version exit /b 1
"%~dp0..\releases\%kiana_version%\bin\kiana.exe" %*
exit /b %errorlevel%
'@
    $launcherText = ($launcherText -replace '\r?\n', "`r`n") + "`r`n"
    if ([IO.File]::Exists($launcher) -and [IO.File]::ReadAllText($launcher) -cne $launcherText) {
        throw "Already exists: $launcher"
    }
    if ([IO.Directory]::Exists($current)) { throw "Expected a release pointer file: $current" }

    $stage = Join-Path $releases ('.install.' + [Guid]::NewGuid())
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    if ([IO.Directory]::Exists($release)) {
        $marker = Join-Path $release '.archive-sha256'
        if (-not [IO.File]::Exists((Join-Path $release 'bin\kiana.exe')) -or
            -not [IO.File]::Exists($marker) -or [IO.File]::ReadAllText($marker).Trim() -cne $expected) {
            throw "Existing release differs from ${archiveName}: $release"
        }
    } else {
        $stagedRelease = Join-Path $stage 'release'
        $stagedBin = Join-Path $stagedRelease 'bin'
        [IO.Directory]::CreateDirectory($stagedBin) | Out-Null
        [IO.File]::Copy($executable, (Join-Path $stagedBin 'kiana.exe'))
        foreach ($name in @('kiana-rpc.exe', 'CHANGELOG.md')) {
            $source = Join-Path $payload $name
            if ([IO.File]::Exists($source)) {
                [IO.File]::Copy($source, (Join-Path $stagedBin $name))
            }
        }
        [IO.File]::WriteAllText((Join-Path $stagedRelease '.archive-sha256'), $expected)
        [IO.Directory]::Move($stagedRelease, $release)
        $newRelease = $release
    }

    if (-not [IO.File]::Exists($launcher)) {
        $stagedLauncher = Join-Path $bin ('.kiana.' + [Guid]::NewGuid() + '.tmp')
        try {
            [IO.File]::WriteAllText($stagedLauncher, $launcherText, [Text.Encoding]::ASCII)
            [IO.File]::Move($stagedLauncher, $launcher)
            $newLauncher = $launcher
        } finally {
            [IO.File]::Delete($stagedLauncher)
        }
    }

    if (-not [IO.File]::Exists($current) -or [IO.File]::ReadAllText($current).Trim() -cne $releaseVersion) {
        $pointer = Join-Path $root ('.current.' + [Guid]::NewGuid() + '.tmp')
        try {
            [IO.File]::WriteAllText($pointer, "$releaseVersion`r`n", [Text.Encoding]::ASCII)
            if ([IO.File]::Exists($current)) {
                [IO.File]::Replace($pointer, $current, [NullString]::Value)
            } else {
                [IO.File]::Move($pointer, $current)
            }
            $activated = $true
        } finally {
            [IO.File]::Delete($pointer)
        }
    }
    $activated = $true
    "Installed Kiana $releaseVersion at $launcher"
} finally {
    if (-not $activated) {
        if ($newLauncher) { Remove-Item -LiteralPath $newLauncher -Force -ErrorAction SilentlyContinue }
        if ($newRelease) { Remove-Item -LiteralPath $newRelease -Recurse -Force -ErrorAction SilentlyContinue }
    }
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    if ($lock) { $lock.Dispose() }
    Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue
}
