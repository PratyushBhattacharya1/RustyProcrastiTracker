<#
.SYNOPSIS
Builds the upstream C++ ProcrastiTracker at the pinned parity commit, for benchmarking.

.DESCRIPTION
Exports the C++ sources at -Commit from git (this branch no longer has them, and later
changes can't leak in), applies bench\cpp-baseline.patch, and builds Release|Win32 like
upstream's CI.

The patch only adds two environment variables, PT_WINDOW_CLASS and PT_DATA_DIR, so the
benchmark copy can run next to an installed ProcrastiTracker without touching its window
or database.

Needs Visual Studio 2022 (or its Build Tools) with the C++ desktop workload (v143).

Output: target\cpp-baseline\procrastitracker.exe
#>
[CmdletBinding()]
param(
    # Milestone 1 parity target: the upstream commit the Rust port must match.
    [string]$Commit = '6400c8f'
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'target\cpp-baseline'
$src = Join-Path $out 'src'

if (Test-Path $src) { Remove-Item -Recurse -Force $src }
New-Item -ItemType Directory -Force $src | Out-Null

# Export with the line endings stored in git, which the patch was made against.
$zip = Join-Path $out 'src.zip'
git -C $repo -c core.autocrlf=false archive --format=zip -o $zip $Commit src procrastitracker zlib
if ($LASTEXITCODE) { throw "git archive of $Commit failed" }
Expand-Archive -Path $zip -DestinationPath $src -Force
Remove-Item $zip

git -C $repo apply --directory=target/cpp-baseline/src (Join-Path $PSScriptRoot 'cpp-baseline.patch')
if ($LASTEXITCODE) { throw 'applying bench\cpp-baseline.patch failed' }

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) { throw 'Visual Studio is not installed (vswhere.exe not found)' }
$msbuild = & $vswhere -latest -products * `
    -requires Microsoft.Component.MSBuild Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
    -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1
if (-not $msbuild) { throw 'Visual Studio with the C++ desktop workload (v143) is required' }

& $msbuild (Join-Path $src 'procrastitracker\procrastitracker.sln') `
    /p:Configuration=Release /p:Platform=Win32 /m /nologo /verbosity:minimal
if ($LASTEXITCODE) { throw 'msbuild failed' }

$exe = Join-Path $out 'procrastitracker.exe'
Copy-Item (Join-Path $src 'PT\procrastitracker.exe') $exe -Force
$size = (Get-Item $exe).Length
Write-Host "Built $Commit (+ benchmark patch): $exe ($([math]::Round($size / 1KB)) KiB)"
