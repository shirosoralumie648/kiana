[CmdletBinding()]
param(
    [string]$Version,
    [switch]$DryRun,
    [Alias('with-codex')][switch]$WithCodex,
    [Alias('no-modify-path')][switch]$NoModifyPath,
    [switch]$ModifyPath,
    [switch]$Uninstall,
    [Alias('h')][switch]$Help
)

$ErrorActionPreference = 'Stop'
if ($Help) {
    @'
Usage: install.ps1 [-Version TAG] [-WithCodex] [-ModifyPath | -NoModifyPath] [-DryRun] [-Help]
       install.ps1 -Uninstall [-DryRun]
Installs kiana, kiana-rpc and kiana-host. -WithCodex downloads the matching client.
User PATH changes require consent. Unattended installations skip the prompt.
KIANA_INSTALL_ROOT sets the install directory (default ~/.kiana).
KIANA_INSTALL_BASE_URL sets the asset directory (https:// or file://).
KIANA_RELEASE_PUBLIC_KEY verifies the signed release manifest with a 64-character
hex Ed25519 public key (requires OpenSSL with Ed25519 support).
'@
    return
}

$versionPattern = '\Av?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?\z'
if ($PSBoundParameters.ContainsKey('Version') -and $Version -cnotmatch $versionPattern) {
    throw "Invalid version: $Version"
}

if ($ModifyPath -and $NoModifyPath) { throw 'Choose -ModifyPath or -NoModifyPath' }
if ($Uninstall -and $WithCodex) { throw 'Cannot combine -Uninstall and -WithCodex' }

$root = if ($env:KIANA_INSTALL_ROOT) { $env:KIANA_INSTALL_ROOT } else { Join-Path $HOME '.kiana' }
$root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($root)
$managedBinaries = @('kiana', 'kiana-rpc', 'kiana-host', 'kiana-codex')
$codexMetadata = @('CODEX-LICENSE', 'CODEX-NOTICE', 'CODEX-REVISION')

function Open-InstallLock {
    [IO.File]::Open(
        (Join-Path $root 'install.lock'), [IO.FileMode]::OpenOrCreate,
        [IO.FileAccess]::ReadWrite, [IO.FileShare]::None
    )
}

function Get-LauncherText([string]$Binary) {
    $template = @'
@echo off
setlocal
set "kiana_version="
set /p "kiana_version=" < "%~dp0..\current"
if not defined kiana_version exit /b 1
"%~dp0..\releases\%kiana_version%\bin\@BIN@.exe" %*
exit /b %errorlevel%
'@
    ($template.Replace('@BIN@', $Binary) -replace '\r?\n', "`r`n") + "`r`n"
}

if ($Uninstall) {
    if ($PSBoundParameters.ContainsKey('Version')) { throw '-Uninstall cannot be combined with -Version' }
    if ($DryRun) {
        "Would uninstall Kiana from $root"
        return
    }
    if ([IO.Directory]::Exists($root)) {
        $lock = Open-InstallLock
        try {
            $bin = Join-Path $root 'bin'
            $releases = Join-Path $root 'releases'
            if ([IO.Directory]::Exists($releases) -and
                ([IO.File]::GetAttributes($releases) -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Expected a directory: $releases"
            }
            if ([IO.Directory]::Exists($bin) -and
                ([IO.File]::GetAttributes($bin) -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Expected a directory: $bin"
            }
            $current = Join-Path $root 'current'
            $currentItem = Get-Item -LiteralPath $current -Force -ErrorAction SilentlyContinue
            $releaseBin = $null
            if ($currentItem) {
                if ($currentItem.PSIsContainer) {
                    if (-not ($currentItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                        throw "Expected a release pointer: $current"
                    }
                    $releaseBin = Join-Path $current 'bin'
                } else {
                    $releaseVersion = [IO.File]::ReadAllText($current).Trim()
                    if ($releaseVersion -cnotmatch $versionPattern) {
                        throw "Unexpected release pointer: $current"
                    }
                    $releaseBin = Join-Path (Join-Path $releases $releaseVersion) 'bin'
                }
            }
            $managedLaunchers = @()
            foreach ($binary in $managedBinaries) {
                $executable = Join-Path $bin "$binary.exe"
                if ([IO.File]::Exists($executable)) {
                    $installed = if ($releaseBin) { Join-Path $releaseBin "$binary.exe" }
                    if (-not $installed -or -not [IO.File]::Exists($installed) -or
                        (Get-FileHash -LiteralPath $executable).Hash -cne (Get-FileHash -LiteralPath $installed).Hash) {
                        throw "Unexpected launcher: $executable"
                    }
                    $managedLaunchers += $executable
                }
                $launcher = Join-Path $bin "$binary.cmd"
                if ([IO.File]::Exists($launcher)) {
                    if ([IO.File]::ReadAllText($launcher) -cne (Get-LauncherText $binary)) {
                        throw "Unexpected launcher: $launcher"
                    }
                    $managedLaunchers += $launcher
                }
            }
            foreach ($launcher in $managedLaunchers) { [IO.File]::Delete($launcher) }
            if ($currentItem) {
                if ($currentItem.PSIsContainer) { [IO.Directory]::Delete($current) }
                else { [IO.File]::Delete($current) }
            }
            # Only versions carrying the Kiana payload and installer marker
            # belong to us. Preserve other contents under custom roots.
            if ([IO.Directory]::Exists($releases)) {
                foreach ($release in Get-ChildItem -LiteralPath $releases -Directory -Force) {
                    if ($release.Name -cnotmatch $versionPattern -or
                        ($release.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
                    $marker = Join-Path $release.FullName '.archive-sha256'
                    $payload = Join-Path (Join-Path $release.FullName 'bin') 'kiana.exe'
                    if ([IO.File]::Exists($payload) -and [IO.File]::Exists($marker) -and
                        -not ([IO.File]::GetAttributes($marker) -band [IO.FileAttributes]::ReparsePoint) -and
                        [IO.File]::ReadAllText($marker).Trim() -cmatch '\A[0-9a-fA-F]{64}\z') {
                        [IO.Directory]::Delete($release.FullName, $true)
                    }
                }
            }
            foreach ($directory in @('releases', '.self-update-staging')) {
                $path = Join-Path $root $directory
                if ([IO.Directory]::Exists($path) -and
                    -not ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) -and
                    [IO.Directory]::GetFileSystemEntries($path).Length -eq 0) {
                    [IO.Directory]::Delete($path)
                }
            }
        } finally {
            $lock.Dispose()
        }
    }
    "Uninstalled Kiana from $root"
    return
}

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
        Add-Type -AssemblyName System.Net.Http
        $handler = [Net.Http.HttpClientHandler]::new()
        $handler.AllowAutoRedirect = $false
        $client = [Net.Http.HttpClient]::new($handler)
        try {
            for ($hop = 0; $hop -le 10; $hop++) {
                if ($assetUri.Scheme -ne 'https') { throw 'Release downloads require HTTPS' }
                $response = $client.GetAsync($assetUri, [Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
                try {
                    if ([int]$response.StatusCode -in 301,302,303,307,308) {
                        if (-not $response.Headers.Location) { throw 'Missing redirect location' }
                        $assetUri = [Uri]::new($assetUri, $response.Headers.Location)
                        continue
                    }
                    $null = $response.EnsureSuccessStatusCode()
                    $stream = [IO.File]::Create($Destination)
                    try { $response.Content.CopyToAsync($stream).GetAwaiter().GetResult() } finally { $stream.Dispose() }
                    return
                } finally { $response.Dispose() }
            }
            throw 'Too many release download redirects'
        } finally { $client.Dispose() }
    }
}

function Confirm-ReleaseManifest([string]$PublicKey, [string]$ArchiveName, [string]$Checksum, [string]$ReleaseVersion) {
    if ($PublicKey -cnotmatch '\A[0-9a-fA-F]{64}\z') {
        throw 'KIANA_RELEASE_PUBLIC_KEY must be a 64-character hex Ed25519 public key'
    }
    $openssl = Get-Command openssl -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $openssl) { throw 'OpenSSL is required to verify the release manifest' }

    $manifest = Join-Path $scratch 'manifest.json'
    $signature = Join-Path $scratch 'manifest.json.sig'
    $der = Join-Path $scratch 'release-public-key.der'
    Save-Asset 'manifest.json' $manifest
    Save-Asset 'manifest.json.sig' $signature
    if ([IO.FileInfo]::new($signature).Length -ne 64) {
        throw 'manifest.json.sig must be a raw 64-byte Ed25519 signature'
    }

    # RFC 8410 SubjectPublicKeyInfo header followed by the 32-byte public key.
    $keyHex = '302a300506032b6570032100' + $PublicKey
    $keyDer = [byte[]]::new(44)
    for ($index = 0; $index -lt $keyDer.Length; $index++) {
        $keyDer[$index] = [Convert]::ToByte($keyHex.Substring($index * 2, 2), 16)
    }
    [IO.File]::WriteAllBytes($der, $keyDer)
    & $openssl.Source pkeyutl -verify -rawin -pubin -keyform DER -inkey $der -in $manifest -sigfile $signature | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Release manifest signature verification failed' }

    $json = [IO.File]::ReadAllText($manifest)
    if (-not $json.TrimStart().StartsWith('{')) { throw 'Invalid signed release manifest schema' }
    $releaseManifest = ConvertFrom-Json -InputObject $json
    $properties = $releaseManifest.PSObject.Properties
    $schema = $properties['schemaVersion']
    $artifacts = $properties['artifacts']
    if ($schema.Name -cne 'schemaVersion' -or ($schema.Value -isnot [int] -and $schema.Value -isnot [long]) -or
        $schema.Value -ne 1 -or $artifacts.Name -cne 'artifacts' -or $artifacts.Value -isnot [pscustomobject]) {
        throw 'Invalid signed release manifest schema'
    }
    $version = $properties['version']
    if ($version.Name -cne 'version' -or $version.Value -isnot [string] -or
        ($version.Value -creplace '\Av', '') -cne $ReleaseVersion) {
        throw 'Signed release manifest version does not match SHA256SUMS'
    }
    foreach ($name in @($ArchiveName, $clientName)) {
        if (-not $name) { continue }
        $digest = if ($name -ceq $ArchiveName) { $Checksum } else { $seen[$name] }
        $artifact = $artifacts.Value.PSObject.Properties[$name]
        if ($artifact.Name -cne $name -or $artifact.Value -isnot [string] -or
            $artifact.Value.ToLowerInvariant() -cne $digest) {
            throw "SHA256SUMS does not match the signed release manifest for $name"
        }
    }
}

function Expand-VerifiedAsset([string]$Name, [string]$Digest, [string]$Destination) {
    $archive = Join-Path $scratch $Name
    Save-Asset $Name $archive
    $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -cne $Digest) {
        throw "SHA256 mismatch for $Name (expected $Digest, got $actual)"
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $paths = @{}
        foreach ($entry in $zip.Entries) {
            $path = $entry.FullName.Replace('\', '/')
            $type = (($entry.ExternalAttributes -shr 16) -band 0xf000)
            if ($path -cnotmatch '\A[A-Za-z0-9._+/-]+\z' -or
                $path.StartsWith('/') -or ($path -split '/') -contains '..' -or
                $type -notin 0,0x4000,0x8000 -or $paths.ContainsKey($path)) {
                throw "Unsafe archive member: $path"
            }
            $paths[$path] = $true
        }
    } finally {
        $zip.Dispose()
    }
    Expand-Archive -LiteralPath $archive -DestinationPath $Destination
    $folder = Join-Path $Destination ([IO.Path]::GetFileNameWithoutExtension($Name))
    if ([IO.Directory]::Exists($folder)) { return $folder }
    return $Destination
}

function Add-UserPath([string]$Directory) {
    if ($NoModifyPath -or [Environment]::OSVersion.Platform -ne 'Win32NT') { return }
    if ($Directory -match '[;\r\n]') { Write-Warning 'Cannot add directory to PATH'; return }
    $old = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($old -split ';') -contains $Directory) { return }
    if (-not $ModifyPath) {
        if ([Console]::IsInputRedirected -or [Console]::IsErrorRedirected -or
            [Environment]::GetCommandLineArgs() -contains '-NonInteractive') { return }
        $answer = Read-Host "Add $Directory to user PATH? [y/N]"
        if ($answer -notmatch '^(y|yes)$') { return }
    }
    $updated = if ($old) { "$Directory;$old" } else { $Directory }
    [Environment]::SetEnvironmentVariable('Path', $updated, 'User')
    'Updated user PATH. Open a new terminal to use Kiana.'
}

$scratch = Join-Path ([IO.Path]::GetTempPath()) ("kiana-install." + [Guid]::NewGuid())
$stage = $null
$lock = $null
$newRelease = $null
$newLaunchers = @()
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
        $seen[$name] = $digest
        if ($name.StartsWith("kiana-codex-")) { continue }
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
    $clientName = $null
    if ($WithCodex) {
        $candidate = $archiveName -creplace '^kiana-', 'kiana-codex-'
        if ($seen.ContainsKey($candidate)) { $clientName = $candidate }
    }
    $publicKey = [Environment]::GetEnvironmentVariable('KIANA_RELEASE_PUBLIC_KEY')
    if ($null -ne $publicKey) {
        Confirm-ReleaseManifest $publicKey $archiveName $expected ($assetTag -creplace '\Av', '')
    }

    $payload = Expand-VerifiedAsset $archiveName $expected (Join-Path $scratch 'unpacked')
    $executable = Join-Path $payload 'kiana.exe'
    if (-not [IO.File]::Exists($executable)) { throw "$archiveName does not contain kiana.exe" }
    $marker = Join-Path $payload 'KIANA-MULTICALL'
    $multicall = [IO.File]::Exists($marker)
    if ($multicall) {
        if ([IO.File]::ReadAllText($marker) -cne "kiana-rpc`nkiana-host`n") {
            throw "Invalid KIANA-MULTICALL in $archiveName"
        }
        foreach ($name in @('kiana-rpc.exe', 'kiana-host.exe', 'kiana-codex.exe') + $codexMetadata) {
            if (Test-Path -LiteralPath (Join-Path $payload $name)) { throw "Unexpected $name in $archiveName" }
        }
    }
    if ($clientName) {
        if (-not $multicall) { throw "Unexpected separate client for legacy archive $archiveName" }
        $clientPayload = Expand-VerifiedAsset $clientName $seen[$clientName] (Join-Path $scratch 'compat')
        foreach ($name in @('kiana-codex.exe') + $codexMetadata) {
            $file = Join-Path $clientPayload $name
            if (-not [IO.File]::Exists($file) -or [IO.FileInfo]::new($file).Length -eq 0) {
                throw "$clientName is missing $name"
            }
            [IO.File]::Move($file, (Join-Path $payload $name))
        }
    } elseif ($WithCodex -and -not [IO.File]::Exists((Join-Path $payload 'kiana-codex.exe'))) {
        throw 'No matching kiana-codex in SHA256SUMS'
    }
    # Legacy archives contain none of these files. Never install a partial client bundle.
    $codex = Join-Path $payload 'kiana-codex.exe'
    foreach ($name in $codexMetadata) {
        $file = Join-Path $payload $name
        if ([IO.File]::Exists($codex) -ne [IO.File]::Exists($file) -or
            [IO.Directory]::Exists($codex) -or [IO.Directory]::Exists($file)) {
            throw "$archiveName must include kiana-codex.exe and $name together"
        }
    }
    $binaries = @($managedBinaries | Where-Object {
        [IO.File]::Exists((Join-Path $payload "$_.exe")) -or
            ($multicall -and $_ -in @('kiana-rpc', 'kiana-host'))
    })

    [IO.Directory]::CreateDirectory($root) | Out-Null
    $lock = Open-InstallLock
    $releases = Join-Path $root 'releases'
    $bin = Join-Path $root 'bin'
    $current = Join-Path $root 'current'
    $releaseVersion = $assetTag -creplace '\Av', ''
    $release = Join-Path $releases $releaseVersion
    [IO.Directory]::CreateDirectory($releases) | Out-Null
    [IO.Directory]::CreateDirectory($bin) | Out-Null

    $installedClient = Join-Path $release 'bin/kiana-codex.exe'
    $keepClient = $multicall -and -not $WithCodex -and [IO.File]::Exists($installedClient)
    if ($keepClient) { $binaries += 'kiana-codex' }
    # Stable launchers share the current release pointer.
    $launchers = [ordered]@{}
    foreach ($binary in $binaries) {
        $launcher = Join-Path $bin "$binary.cmd"
        $launcherText = Get-LauncherText $binary
        if ([IO.Directory]::Exists($launcher) -or
            ([IO.File]::Exists($launcher) -and [IO.File]::ReadAllText($launcher) -cne $launcherText)) {
            throw "Already exists: $launcher"
        }
        $launchers[$launcher] = $launcherText
    }
    if ([IO.Directory]::Exists($current)) { throw "Expected a release pointer file: $current" }

    $stage = Join-Path $releases ('.install.' + [Guid]::NewGuid())
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    if ([IO.Directory]::Exists($release)) {
        $marker = Join-Path $release '.archive-sha256'
        # The marker binds the version to the download, not to the current on-disk binaries.
        if (-not [IO.File]::Exists($marker) -or
            ([IO.File]::GetAttributes($release) -band [IO.FileAttributes]::ReparsePoint) -or
            ([IO.File]::GetAttributes((Join-Path $release 'bin')) -band [IO.FileAttributes]::ReparsePoint) -or
            ([IO.File]::GetAttributes($marker) -band [IO.FileAttributes]::ReparsePoint) -or
            [IO.File]::ReadAllText($marker).Trim() -cne $expected) {
            throw "Existing release differs from ${archiveName}: $release"
        }
        foreach ($binary in $binaries) {
            if ($binary -eq 'kiana-codex') { continue }
            $installed = Join-Path $release "bin\$binary.exe"
            $source = if ($multicall) { $executable } else { Join-Path $payload "$binary.exe" }
            if (-not [IO.File]::Exists($installed) -or
                ([IO.File]::GetAttributes($installed) -band [IO.FileAttributes]::ReparsePoint) -or
                (Get-FileHash -LiteralPath $source).Hash -cne (Get-FileHash -LiteralPath $installed).Hash) {
                throw "Existing release differs from ${archiveName}: $installed"
            }
        }
        $clientFiles = $codexMetadata + @('kiana-codex.exe')
        $addClient = $clientName -and -not [IO.File]::Exists($installedClient)
        foreach ($name in $clientFiles) {
            $source = Join-Path $payload $name
            $installed = Join-Path $release "bin\$name"
            if ($addClient) {
                if (Test-Path -LiteralPath $installed) { throw "Already exists: $installed" }
                [IO.File]::Copy($source, (Join-Path $stage $name))
                continue
            }
            if ([IO.Directory]::Exists($installed) -or
                ([IO.File]::Exists($source) -or $keepClient) -ne [IO.File]::Exists($installed) -or
                ([IO.File]::Exists($installed) -and
                    (([IO.File]::GetAttributes($installed) -band [IO.FileAttributes]::ReparsePoint) -or
                     (-not $keepClient -and
                      (Get-FileHash -LiteralPath $source).Hash -cne (Get-FileHash -LiteralPath $installed).Hash)))) {
                throw "Existing release differs from ${archiveName}: $installed"
            }
        }
        $clientMarker = Join-Path $release '.codex-sha256'
        if ($addClient) {
            if (Test-Path -LiteralPath $clientMarker) { throw "Already exists: $clientMarker" }
            [IO.File]::WriteAllText((Join-Path $stage 'marker'), $seen[$clientName])
            foreach ($name in $clientFiles) {
                [IO.File]::Move((Join-Path $stage $name), (Join-Path $release "bin\$name"))
            }
            [IO.File]::Move((Join-Path $stage 'marker'), $clientMarker)
        } elseif ($clientName -or $keepClient) {
            if (-not [IO.File]::Exists($clientMarker) -or
                ([IO.File]::GetAttributes($clientMarker) -band [IO.FileAttributes]::ReparsePoint) -or
                ($clientName -and [IO.File]::ReadAllText($clientMarker).Trim() -cne $seen[$clientName])) {
                throw "Optional client marker mismatch: $clientMarker"
            }
        }
    } else {
        $stagedRelease = Join-Path $stage 'release'
        $stagedBin = Join-Path $stagedRelease 'bin'
        [IO.Directory]::CreateDirectory($stagedBin) | Out-Null
        foreach ($binary in $binaries) {
            $name = "$binary.exe"
            if ($multicall -and $binary -in @('kiana-rpc', 'kiana-host')) {
                New-Item -ItemType HardLink -Path (Join-Path $stagedBin $name) -Target (Join-Path $stagedBin 'kiana.exe') | Out-Null
            } else {
                [IO.File]::Copy((Join-Path $payload $name), (Join-Path $stagedBin $name))
            }
        }
        foreach ($name in @('CHANGELOG.md', 'LICENSE', 'NOTICE') + $codexMetadata) {
            $source = Join-Path $payload $name
            if ([IO.File]::Exists($source)) {
                [IO.File]::Copy($source, (Join-Path $stagedBin $name))
            }
        }
        [IO.File]::WriteAllText((Join-Path $stagedRelease '.archive-sha256'), $expected)
        if ($clientName) {
            [IO.File]::WriteAllText((Join-Path $stagedRelease '.codex-sha256'), $seen[$clientName])
        }
        [IO.Directory]::Move($stagedRelease, $release)
        $newRelease = $release
    }

    foreach ($launcher in $launchers.Keys) {
        if ([IO.File]::Exists($launcher)) { continue }
        $stagedLauncher = Join-Path $bin ('.kiana.' + [Guid]::NewGuid() + '.tmp')
        try {
            [IO.File]::WriteAllText($stagedLauncher, $launchers[$launcher], [Text.Encoding]::ASCII)
            [IO.File]::Move($stagedLauncher, $launcher)
            $newLaunchers += $launcher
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
    # A version selected explicitly may predate the bundled client.
    $clientLauncher = Join-Path $bin 'kiana-codex.cmd'
    if (-not [IO.File]::Exists($installedClient) -and [IO.File]::Exists($clientLauncher) -and
        [IO.File]::ReadAllText($clientLauncher) -ceq (Get-LauncherText 'kiana-codex')) {
        [IO.File]::Delete($clientLauncher)
    }
    "Installed Kiana $releaseVersion at $(Join-Path $bin 'kiana.cmd')"
    Add-UserPath $bin
} finally {
    if (-not $activated) {
        foreach ($launcher in $newLaunchers) {
            Remove-Item -LiteralPath $launcher -Force -ErrorAction SilentlyContinue
        }
        if ($newRelease) { Remove-Item -LiteralPath $newRelease -Recurse -Force -ErrorAction SilentlyContinue }
    }
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    if ($lock) { $lock.Dispose() }
    Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue
}
