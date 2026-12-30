#requires -Version 7
<#
.SYNOPSIS
  Pack the NekoDrop plugin: plugin.json and the plugin's .exe in a .nekoplugin.

.DESCRIPTION
  UNTESTED on a real Windows machine, and the package was never installed in
  NekoDrop. Expects `cargo build --locked --release -p openplay-nekodrop-plugin`
  to have run, or -Exe to name another build of the program.

  A .nekoplugin is a zip with plugin.json and the program at its root
  (NekoDrop's plugin documentation, "Package"). The licence goes in too, and
  a NOTICE.txt that says what the program is, where its source is and which
  commit it was built from.

  Output: <OutDir>\<id>-<version>.nekoplugin and a .sha256 file, with the id
  and the version read from tools\openplay-nekodrop-plugin\plugin.json.
#>
[CmdletBinding()]
param(
  [string]$Exe = 'target\release\openplay-nekodrop-plugin.exe',
  [string]$OutDir = 'dist'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $repo

$manifestPath = 'tools\openplay-nekodrop-plugin\plugin.json'
$manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json
$program = $manifest.entry.program
if (-not (Test-Path -PathType Leaf $Exe)) {
  throw "$Exe is missing; run 'cargo build --locked --release -p openplay-nekodrop-plugin' first"
}
if ((Split-Path -Leaf $Exe) -ne $program) {
  throw "plugin.json starts '$program', which is not the name of $Exe"
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$name = "$($manifest.id)-$($manifest.version)"
$stage = Join-Path $OutDir "$name.stage"
$zip = Join-Path $OutDir "$name.zip"
$package = Join-Path $OutDir "$name.nekoplugin"
# Only what this script made before, by its own names.
Remove-Item -Recurse -Force $stage, $zip, $package, "$package.sha256" -ErrorAction SilentlyContinue
New-Item -ItemType Directory $stage | Out-Null
Copy-Item $manifestPath, $Exe -Destination $stage
Copy-Item LICENSE -Destination (Join-Path $stage 'LICENSE.txt')

# The commit the program was built from, if this is a git checkout.
$commit = $null
if (Get-Command git -ErrorAction SilentlyContinue) {
  $commit = (& git rev-parse HEAD 2>$null)
  if ($LASTEXITCODE -ne 0) { $commit = $null }
}
if (-not $commit) { $commit = 'not known (packed outside a git checkout)' }
$source = $manifest.homepage
@"
$program is part of OpenPlay and is licensed GPL-3.0-or-later (LICENSE.txt).
Source: $source
Built from commit: $commit

The program contains Rust crates by other authors. Cargo.lock at that commit
names each one and its version ('cargo tree -p openplay-nekodrop-plugin' lists
those in this program). The licence text of a crate is in its source package
on https://crates.io/ , and deny.toml in the repository lists the licences
that are let in.

It contains no code of NekoDrop.
"@ | Set-Content (Join-Path $stage 'NOTICE.txt')

# Compress-Archive writes nothing but a .zip, so the name is changed after.
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
Move-Item $zip $package
Remove-Item -Recurse -Force $stage

$hash = (Get-FileHash -Algorithm SHA256 $package).Hash.ToLower()
Set-Content -NoNewline -Path "$package.sha256" -Value "$hash  $name.nekoplugin`n"
Write-Host "Packed $package"
Write-Host "SHA-256 $hash"
