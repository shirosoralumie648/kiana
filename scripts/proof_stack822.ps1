param(
    [switch] $Release,
    [switch] $RelatedCli,
    [switch] $Config
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$failures = [System.Collections.Generic.List[string]]::new()
$profileArgs = @()
if ($Release) {
    $profileArgs += '--release'
}

function Invoke-CheckedTest($package, $target, $filter, [switch] $Exact) {
    Write-Host "Running $package / $target / $filter"
    $harnessArgs = @('--nocapture', '--test-threads=1')
    $expected = 'test result: ok\. [1-9][0-9]* passed;'
    if ($Exact) {
        $harnessArgs += '--exact'
        $expected = 'test result: ok\. 1 passed;'
    }

    cargo test --locked -j 2 @profileArgs -p $package --test $target $filter -- @harnessArgs 2>&1 |
        Tee-Object -Variable log |
        ForEach-Object { Write-Host $_ }
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne 0 -or ($log -join "`n") -notmatch $expected) {
        $failures.Add("$package/$filter (exit $exitCode)")
    }
}

Write-Host 'Product review snapshot ca31ffb2e2fd1775044fac1f5d9019e1f545664b'
Write-Host 'Related CLI fixture b7134983ca39d936971a4257cacf1eb95dccdfd4'
Invoke-CheckedTest kiana-coding-agent suite_cli cli_smoke::print_mode_work_command_reports_state_without_a_model_request -Exact
if ($RelatedCli) {
    foreach ($filter in @(
        'config_cli::configured_luna_and_thinking_are_sent_after_account_discovery',
        'headless_stdin::open_stdin_pipe_with_cli_question_starts_within_five_seconds',
        'headless_stdin::json_output_stays_valid_with_open_stdin'
    )) {
        Invoke-CheckedTest kiana-coding-agent suite_cli $filter -Exact
    }
}
if ($Config) {
    Invoke-CheckedTest kiana-config suite_settings 'config_schemas::'
    Invoke-CheckedTest kiana-config suite_settings 'settings_tools_schema::'
}

if ($IsWindows) {
    $profileDirectory = if ($Release) { 'release' } else { 'debug' }
    $binary = Join-Path 'target' "$profileDirectory/kiana.exe"
    $reader = [System.IO.BinaryReader]::new([System.IO.File]::OpenRead($binary))
    try {
        $reader.BaseStream.Position = 0x3c
        $peOffset = $reader.ReadUInt32()
        $reader.BaseStream.Position = $peOffset
        if ($reader.ReadUInt32() -ne 0x4550) {
            throw "Invalid PE signature in $binary"
        }
        $optionalHeader = $peOffset + 24
        $reader.BaseStream.Position = $optionalHeader
        if ($reader.ReadUInt16() -ne 0x20b) {
            throw "Expected a PE32+ optional header in $binary"
        }
        $reader.BaseStream.Position = $optionalHeader + 72
        $reserve = $reader.ReadUInt64()
        Write-Host "$binary stack reserve is $reserve bytes"
        if ($reserve -ne 1048576) {
            throw "Expected the 1 MiB default stack reserve in $binary"
        }
    } finally {
        $reader.Dispose()
    }
}
if ($failures.Count) {
    throw "Test failures: $($failures -join ', ')"
}
