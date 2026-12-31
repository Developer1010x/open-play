#requires -Version 7
<#
.SYNOPSIS
  Stage OpenPlay plus a GStreamer runtime and build the Windows installer.

.DESCRIPTION
  Run by CI (.github/workflows/windows-installer.yml). The installer it makes
  has been installed on one Windows 10 PC so far. Expects `cargo build --locked --release`
  to have produced openplay, openplay-sender and openplay-receiver, and a
  GStreamer MSVC x86_64 install (runtime is enough) at -GStreamerRoot.

  Output: dist\OpenPlay-<version>-windows-x64-setup.exe and a .sha256 file.

  Layout staged (mirrors GStreamer's own, which is relocatable):
    bin\                 openplay*.exe, every GStreamer DLL, gst-inspect-1.0.exe
    lib\gstreamer-1.0\   the plugin allowlist below
    libexec\gstreamer-1.0\gst-plugin-scanner.exe
#>
[CmdletBinding()]
param(
  [string]$GStreamerRoot = $env:GSTREAMER_1_0_ROOT_MSVC_X86_64,
  [string]$TargetDir = 'target\release',
  [string]$OutDir = 'dist',
  [switch]$SkipInstallSmoke
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $repo

# --- version: single source of truth is [workspace.package] in Cargo.toml ----
$inPkg = $false; $version = $null
foreach ($line in Get-Content Cargo.toml) {
  if ($line -match '^\[workspace\.package\]') { $inPkg = $true; continue }
  if ($inPkg -and $line -match '^\[') { break }
  if ($inPkg -and $line -match '^version\s*=\s*"([^"]+)"') { $version = $Matches[1]; break }
}
if (-not $version) { throw 'could not read version from [workspace.package] in Cargo.toml' }

if (-not $GStreamerRoot -or -not (Test-Path "$GStreamerRoot\bin\gstreamer-1.0-0.dll")) {
  throw "GStreamer MSVC x86_64 not found at '$GStreamerRoot' (set GSTREAMER_1_0_ROOT_MSVC_X86_64 or pass -GStreamerRoot)"
}
$gst = (Resolve-Path $GStreamerRoot).Path

$bins = 'openplay', 'openplay-sender', 'openplay-receiver'
foreach ($b in $bins) {
  if (-not (Test-Path "$TargetDir\$b.exe")) { throw "$TargetDir\$b.exe is missing; run 'cargo build --locked --release' first" }
}

# Plugins the code or the WebRTC path needs. A missing REQUIRED one fails the
# build (a cast would fail without it, with no useful error); a missing
# optional one only warns. File names are gst<plugin>.dll (MSVC build).
# `sctp` carries the data channels (protocol 3). A build without it still
# casts, but says so in SessionAccept and gets no abilities; ship it always.
$required = 'coreelements', 'app', 'videoconvertscale', 'audioconvert', 'audioresample',
  'playback', 'typefindfunctions', 'rtp', 'rtpmanager', 'webrtc', 'dtls', 'srtp', 'nice',
  'opus', 'x264', 'videoparsersbad', 'udp', 'tcp', 'sctp'
$optional = 'libav', 'd3d11', 'mediafoundation', 'nvcodec', 'wasapi', 'wasapi2',
  'videorate', 'videocrop', 'videotestsrc', 'audiotestsrc', 'mpegtsmux', 'mpegtsdemux',
  'autodetect', 'd3d12', 'rtpmanagerbad', 'compositor', 'audiomixer', 'volume'

# --- stage -------------------------------------------------------------------
$stage = Join-Path $repo 'target\windows-stage'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory "$stage\bin", "$stage\lib\gstreamer-1.0", "$stage\libexec\gstreamer-1.0" | Out-Null

foreach ($b in $bins) { Copy-Item "$TargetDir\$b.exe" "$stage\bin\" }
# Every GStreamer DLL, not a traced subset: plugin dependencies are loaded at
# runtime and a missed one fails only at cast time. Pruning is a later,
# measured step.
Copy-Item "$gst\bin\*.dll" "$stage\bin\"
Copy-Item "$gst\bin\gst-inspect-1.0.exe" "$stage\bin\"
Copy-Item "$gst\libexec\gstreamer-1.0\gst-plugin-scanner.exe" "$stage\libexec\gstreamer-1.0\"

foreach ($p in ($required + $optional)) {
  $src = "$gst\lib\gstreamer-1.0\gst$p.dll"
  if (Test-Path $src) { Copy-Item $src "$stage\lib\gstreamer-1.0\" }
  elseif ($required -contains $p) { throw "required GStreamer plugin gst$p.dll not found in $gst\lib\gstreamer-1.0" }
  else { Write-Warning "optional GStreamer plugin gst$p.dll not found; skipped" }
}

Copy-Item LICENSE "$stage\LICENSE.txt"
$gstLic = "$gst\share\licenses"
if (Test-Path $gstLic) { Copy-Item $gstLic "$stage\licenses-gstreamer" -Recurse }
@"
OpenPlay $version is licensed GPL-3.0-or-later (LICENSE.txt).
It bundles the GStreamer runtime and plugins (mostly LGPL, plus GPL plugins
such as x264) from https://gstreamer.freedesktop.org/ , unmodified, from the
official MSVC installer. Source for those is available from that site.
"@ | Set-Content "$stage\THIRD-PARTY.txt"

# --- smoke: run from a directory, with a clean environment -------------------
function Invoke-Clean([string]$exe, [string[]]$exeArgs) {
  $names = 'PATH', 'GSTREAMER_1_0_ROOT_MSVC_X86_64', 'GST_PLUGIN_PATH', 'GST_PLUGIN_SYSTEM_PATH', 'GST_REGISTRY'
  $saved = @{}
  foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n) }
  try {
    foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $null) }
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $out = & $exe @exeArgs 2>&1 | Out-String
    return [pscustomobject]@{ Code = $LASTEXITCODE; Output = $out }
  } finally {
    foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n]) }
  }
}
function Assert-Smoke([string]$root) {
  $r = Invoke-Clean "$root\bin\openplay.exe" @('--help')
  if ($r.Code -ne 0) { throw "openplay.exe --help exited $($r.Code):`n$($r.Output)" }
  $r = Invoke-Clean "$root\bin\gst-inspect-1.0.exe" @('nice')
  if ($r.Code -ne 0) { throw "gst-inspect-1.0 nice exited $($r.Code) (libnice plugin not found from $root):`n$($r.Output)" }
  Write-Host "smoke OK in $root"
}
Assert-Smoke $stage

# --- compile -----------------------------------------------------------------
$iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue)?.Source
if (-not $iscc) {
  $iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) { throw 'Inno Setup 6 (ISCC.exe) not found; install it (choco install innosetup)' }

New-Item -ItemType Directory $OutDir -Force | Out-Null
$outAbs = (Resolve-Path $OutDir).Path
$base = "OpenPlay-$version-windows-x64-setup"
& $iscc "/DAppVersion=$version" "/DStageDir=$stage" "/DOutDir=$outAbs" "/DOutputBase=$base" 'packaging\windows\openplay.iss'
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

$setup = Join-Path $outAbs "$base.exe"
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$hash  $base.exe" | Set-Content "$setup.sha256" -Encoding ascii
Write-Host "built $setup`nsha256 $hash"

# --- smoke 2: really install, run, uninstall ---------------------------------
if (-not $SkipInstallSmoke) {
  $dir = Join-Path ([IO.Path]::GetTempPath()) "openplay-smoke-$PID"
  $p = Start-Process $setup -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=$dir", '/MERGETASKS=!firewall,!desktopicon', "/LOG=$outAbs\install-smoke.log"
  if ($p.ExitCode -ne 0) { throw "silent install exited $($p.ExitCode); see install-smoke.log" }
  try { Assert-Smoke $dir }
  finally {
    $u = Start-Process "$dir\unins000.exe" -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    if ($u.ExitCode -ne 0) { Write-Warning "uninstall exited $($u.ExitCode)" }
  }
}
