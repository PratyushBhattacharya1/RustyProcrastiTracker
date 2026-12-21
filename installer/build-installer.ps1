<#
.SYNOPSIS
Builds the Windows installer, target\installer\ProcrastiTracker_Setup_<version>.exe.

.DESCRIPTION
Builds procrastitracker.exe in release mode and compiles installer\procrastitracker.nsi
with NSIS (makensis), which must be on PATH or in its default folder. The version is
the workspace's, from Cargo.toml.

The installer replaces an installed C++ ProcrastiTracker in place; see the notes at the
top of procrastitracker.nsi. Building it installs nothing.
#>
[CmdletBinding()]
param(
    # Use an exe that is already built instead of building one.
    [string]$Exe
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) {
    $default = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
    if (Test-Path $default) { $makensis = $default }
}
if (-not $makensis) {
    throw 'makensis not found: install NSIS 3 (https://nsis.sourceforge.io) or put it on PATH.'
}

$cargoToml = Get-Content (Join-Path $repo 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
    throw 'no x.y.z workspace version in Cargo.toml'
}
$version = $Matches[1]

if (-not $Exe) {
    Push-Location $repo
    try {
        cargo build --release -p pt-win
        if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    } finally {
        Pop-Location
    }
    $Exe = Join-Path $repo 'target\release\procrastitracker.exe'
}
$Exe = (Resolve-Path $Exe).Path

$outDir = Join-Path $repo 'target\installer'
New-Item -ItemType Directory -Force $outDir | Out-Null
$out = Join-Path $outDir "ProcrastiTracker_Setup_$version.exe"

& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DEXE=$Exe" "/DOUTFILE=$out" `
    (Join-Path $PSScriptRoot 'procrastitracker.nsi')
if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
Write-Host "Built $out"
