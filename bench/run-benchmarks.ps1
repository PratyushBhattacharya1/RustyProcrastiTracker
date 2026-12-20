<#
.SYNOPSIS
Generates the benchmark databases and benchmarks one ProcrastiTracker build.

.DESCRIPTION
Builds pt-gen and pt-bench, generates the preset databases into bench\data (same seed,
so the same trees every time; only the dates follow the calendar), and runs pt-bench.
Reports land in bench\results as <date>-<label>.json and .md.

With no -Exe it benchmarks the C++ baseline (building it first if needed) and checks
that what the C++ app saves still matches the input. -ExtraArgs passes more options to
pt-bench; for the Rust app:

    -ExtraArgs --data-file, db.sqlite, --reuse-data, --no-stats-window

Don't use the computer while it runs: input wakes the app's sampling and hooks, which
shows up in the idle numbers. The benchmark copy opens its statistics window a few
times and shows a second tray icon; an installed ProcrastiTracker is left alone.
#>
[CmdletBinding()]
param(
    [string]$Exe,
    [string]$Label,
    [string[]]$Presets = @('1y', '3y', '10x'),
    [int]$Runs = 7,
    [int]$Warmup = 1,
    [int]$IdleSecs = 30,
    [int]$Seed = 1,
    [switch]$VerifyPt,
    [string[]]$ExtraArgs = @()
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Push-Location $repo
try {
    if (-not $Exe) {
        $Exe = 'target\cpp-baseline\procrastitracker.exe'
        if (-not (Test-Path $Exe)) { & (Join-Path $PSScriptRoot 'build-cpp-baseline.ps1') }
        if (-not $Label) { $Label = 'cpp-6400c8f' }
        $VerifyPt = $true
    }
    if (-not $Label) { throw 'Give -Label when benchmarking your own -Exe' }

    cargo build --release -p pt-gen -p pt-bench
    if ($LASTEXITCODE) { throw 'cargo build failed' }

    New-Item -ItemType Directory -Force 'bench\data' | Out-Null
    $dbArgs = @()
    foreach ($preset in $Presets) {
        $db = "bench\data\$preset.PT"
        & target\release\pt-gen.exe generate --preset $preset --seed $Seed --out $db
        if ($LASTEXITCODE) { throw "generating $preset failed" }
        $dbArgs += @('--db', $db)
    }

    $benchArgs = @('--exe', $Exe, '--label', $Label, '--runs', $Runs, '--warmup', $Warmup,
        '--idle-secs', $IdleSecs) + $dbArgs
    if ($VerifyPt) { $benchArgs += '--verify-pt' }
    $benchArgs += $ExtraArgs
    & target\release\pt-bench.exe @benchArgs
    if ($LASTEXITCODE) { throw 'pt-bench failed' }
}
finally {
    Pop-Location
}
