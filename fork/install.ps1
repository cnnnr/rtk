# rtk FORK installer for Windows - https://github.com/cnnnr/rtk
# Usage (PowerShell):
#   irm https://raw.githubusercontent.com/cnnnr/rtk/refs/heads/develop/fork/install.ps1 | iex
#
# Installs the fork build from the rolling `fork-latest` release, adds it to your user PATH, writes
# the fork pipeline (path-fold) into rtk's config directory and registers the Claude Code hooks
# with `rtk init`. $env:RTK_SKIP_SETUP = '1' installs the binary only; $env:RTK_VERSION pins a tag;
# $env:RTK_INSTALL_DIR changes the install folder (default %LOCALAPPDATA%\rtk\bin).

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'cnnnr/rtk'
$Version = if ($env:RTK_VERSION) { $env:RTK_VERSION } else { 'fork-latest' }
$InstallDir = if ($env:RTK_INSTALL_DIR) { $env:RTK_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'rtk\bin' }

function Info($m) { Write-Host "[INFO] $m" -ForegroundColor Green }
function Warn($m) { Write-Host "[WARN] $m" -ForegroundColor Yellow }
function Fail($m) { Write-Host "[ERROR] $m" -ForegroundColor Red; throw $m }

$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne 'AMD64') { Fail "Unsupported architecture for Windows: $arch (only x86_64 builds exist)" }

$Target = 'x86_64-pc-windows-msvc'
$Asset = "rtk-$Target.zip"
$BaseUrl = "https://github.com/$Repo/releases/download/$Version"
Info "Installing rtk (fork build) $Version for $Target"

$Temp = Join-Path ([System.IO.Path]::GetTempPath()) ("rtk-install-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $Temp | Out-Null
try {
    $ChecksumsFile = Join-Path $Temp 'checksums.txt'
    $ZipFile = Join-Path $Temp $Asset
    Info 'Downloading checksums...'
    Invoke-WebRequest -Uri "$BaseUrl/checksums.txt" -OutFile $ChecksumsFile -UseBasicParsing
    Info "Downloading $Asset..."
    Invoke-WebRequest -Uri "$BaseUrl/$Asset" -OutFile $ZipFile -UseBasicParsing

    Info 'Verifying SHA-256 checksum...'
    $line = Get-Content $ChecksumsFile | Where-Object { $_ -match "\s$([regex]::Escape($Asset))$" } | Select-Object -First 1
    if (-not $line) { Fail "No checksum for $Asset in checksums.txt - refusing to install" }
    $expected = ($line -split '\s+')[0].ToLower()
    $actual = (Get-FileHash -Algorithm SHA256 -Path $ZipFile).Hash.ToLower()
    if ($expected -ne $actual) { Fail "Checksum mismatch (expected $expected, got $actual) - refusing to install" }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($ZipFile)
    try {
        foreach ($e in $zip.Entries) {
            if ($e.FullName -match '^/|^[A-Za-z]:|(^|/|\\)\.\.(/|\\|$)') { Fail "Archive contains unsafe path '$($e.FullName)' - refusing to extract" }
        }
    } finally { $zip.Dispose() }

    $Extract = Join-Path $Temp 'out'
    Expand-Archive -Path $ZipFile -DestinationPath $Extract -Force
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $Bin = Join-Path $InstallDir 'rtk.exe'
    Copy-Item -Path (Join-Path $Extract 'rtk.exe') -Destination $Bin -Force
    Info "Installed $Bin"
} finally {
    Remove-Item -Recurse -Force $Temp -ErrorAction SilentlyContinue
}

$ver = & $Bin --version
if ($LASTEXITCODE -ne 0) { Fail "$Bin was installed but does not run on this system" }
Info "Verification: $ver"

# Put the install folder first on the user PATH (and in this session) so it wins over any other rtk.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$parts = @(); if ($userPath) { $parts = $userPath -split ';' | Where-Object { $_ } }
if (-not ($parts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') })) {
    [Environment]::SetEnvironmentVariable('Path', (@($InstallDir) + $parts) -join ';', 'User')
    Info "Added $InstallDir to your user PATH"
}
$env:Path = "$InstallDir;$env:Path"

if ($env:RTK_SKIP_SETUP -eq '1') {
    Warn 'RTK_SKIP_SETUP=1 set - skipping pipeline and hook setup'
} else {
    $cfgLine = (& $Bin config 2>$null | Where-Object { $_ -like 'Config: *' } | Select-Object -First 1)
    if (-not $cfgLine) { Fail "Could not find rtk's config directory ('rtk config' printed no Config: line)" }
    $ConfigDir = Split-Path -Parent ($cfgLine -replace '^Config:\s*', '').Trim()
    New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
    $PipelineFile = Join-Path $ConfigDir 'pipeline.toml'
    $Pipeline = @'
# Fork pipeline: path-fold only. Folds the directory prefix shared by a run of path-first lines
# (git ls-files, du -a, file lists, path:line<TAB>... tables) in any Bash output, including
# rtk own commands. Lossless. Does not extend rtk:posthook, so cap, dedup and the rest of the
# term chain stay off.
[pipeline]
name    = "path-fold-only"
extends = "rtk:default"

[[hook.after_tool.shell]]
name = "path-fold"
use  = ["path-fold"]
'@
    if ((Test-Path $PipelineFile) -and -not (Select-String -Path $PipelineFile -Pattern 'path-fold' -Quiet)) {
        Warn "Existing $PipelineFile has no path-fold rule - leaving it alone."
        Warn "Add the rule from fork/pipeline.toml yourself, then run: rtk init -g --auto-patch"
    } else {
        [System.IO.File]::WriteAllText($PipelineFile, $Pipeline.Replace("`r`n", "`n"), (New-Object System.Text.UTF8Encoding($false)))
        Info "Wrote $PipelineFile"
        & $Bin pipeline validate
        if ($LASTEXITCODE -ne 0) { Fail 'The fork pipeline did not validate' }
        & $Bin init -g --auto-patch
        if ($LASTEXITCODE -ne 0) { Fail 'rtk init failed' }
        Info 'Hooks registered. Restart Claude Code to pick them up.'
    }
}
Info "Done. Open a new terminal, then run 'rtk --version' and 'rtk init --show'."
