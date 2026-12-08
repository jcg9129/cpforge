# A test-owned fixed NTFS volume makes the shell's per-volume bin policy explicit.
$ErrorActionPreference = 'Stop'
$testName = 'trash::real_windows_trash_on_a_disposable_volume'
$artifacts = cargo test --all-features --locked --test cli_archive --no-run --message-format=json
if ($LASTEXITCODE -ne 0) { throw 'archive test compilation failed' }
$binaries = @($artifacts | ForEach-Object {
    $record = $_ | ConvertFrom-Json
    if ($record.reason -eq 'compiler-artifact' -and $record.target.name -eq 'cli_archive' -and $record.profile.test) {
        $record.executable
    }
})
if ($binaries.Count -ne 1 -or !(Test-Path -LiteralPath $binaries[0])) {
    throw 'expected exactly one archive test executable'
}
$testBinary = $binaries[0]
$letter = @('R', 'S', 'T', 'U', 'V', 'W', 'Y', 'Z') | Where-Object {
    !(Test-Path "${_}:\")
} | Select-Object -First 1
if (!$letter) { throw 'no unused drive letter for disposable volume' }
$volumeRoot = "${letter}:\"
$vhd = Join-Path $env:RUNNER_TEMP ('cpf-trash-' + [guid]::NewGuid().ToString() + '.vhd')
$diskScript = Join-Path $env:RUNNER_TEMP ('cpf-diskpart-' + [guid]::NewGuid().ToString() + '.txt')
$policyKey = $null
$attached = $false
$policyCreated = $false
function Invoke-DiskPart([string[]] $Lines) {
    $Lines | Set-Content -LiteralPath $diskScript -Encoding ascii
    $output = & diskpart.exe /s $diskScript
    $output | Write-Host
    if ($LASTEXITCODE -ne 0) { throw 'diskpart failed' }
}
try {
    Invoke-DiskPart @(
        "create vdisk file=`"$vhd`" maximum=512 type=expandable",
        "select vdisk file=`"$vhd`"",
        'attach vdisk',
        'create partition primary',
        'format fs=ntfs label=CPF_TRASH_TEST quick',
        "assign letter=$letter"
    )
    $attached = $true
    $volume = Get-Volume -DriveLetter $letter
    if ($volume.FileSystem -ne 'NTFS' -or $volume.DriveType -ne 'Fixed') {
        throw 'fixture must be a fixed NTFS volume'
    }
    $guidMatch = [regex]::Match($volume.UniqueId, '\{[0-9a-fA-F-]{36}\}')
    if (!$guidMatch.Success) { throw 'volume has no GUID for Recycle Bin policy' }
    $policyKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\' + $guidMatch.Value
    if (Test-Path -LiteralPath $policyKey) { throw 'test-owned volume already has bin policy' }
    New-Item -Path $policyKey -Force | Out-Null
    $policyCreated = $true
    $env:CPF_TRASH_WINDOWS_VOLUME = $volumeRoot
    foreach ($policy in @('normal', 'disabled', 'small')) {
        $nuke = if ($policy -eq 'disabled') { 1 } else { 0 }
        # The fixture discards a 2 MiB notes file: 1 MiB cannot hold its bundle.
        $capacity = if ($policy -eq 'small') { 1 } else { 128 }
        New-ItemProperty -LiteralPath $policyKey -Name NukeOnDelete -Value $nuke -PropertyType DWord -Force | Out-Null
        New-ItemProperty -LiteralPath $policyKey -Name MaxCapacity -Value $capacity -PropertyType DWord -Force | Out-Null
        $actual = Get-ItemProperty -LiteralPath $policyKey
        if ($actual.NukeOnDelete -ne $nuke -or $actual.MaxCapacity -ne $capacity) {
            throw 'Recycle Bin policy readback mismatch'
        }
        Write-Host "NTFS $($volume.UniqueId): policy=$policy NukeOnDelete=$nuke MaxCapacity=$capacity MiB"
        $env:CPF_TRASH_WINDOWS_POLICY = $policy
        $result = & $testBinary --exact $testName --ignored --test-threads=1 --nocapture 2>&1
        $testExit = $LASTEXITCODE
        $result | Write-Host
        $cases = if ($policy -eq 'normal') { 3 } else { 1 }
        if ($testExit -ne 0 -or !($result -match '1 passed') -or
            !($result -match "Windows trash fixture completed: policy=$policy, cases=$cases")) {
            throw "Windows trash observation failed or did not execute: $policy"
        }
    }
}
finally {
    Remove-Item Env:CPF_TRASH_WINDOWS_VOLUME -ErrorAction SilentlyContinue
    Remove-Item Env:CPF_TRASH_WINDOWS_POLICY -ErrorAction SilentlyContinue
    if ($policyCreated -and (Test-Path -LiteralPath $policyKey)) {
        Remove-Item -LiteralPath $policyKey -Recurse -Force
    }
    if ($attached -or (Test-Path -LiteralPath $vhd)) {
        Invoke-DiskPart @("select vdisk file=`"$vhd`"", 'detach vdisk')
    }
    Remove-Item -LiteralPath $vhd -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $diskScript -Force -ErrorAction SilentlyContinue
}
