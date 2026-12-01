#!/usr/bin/env pwsh
# TokenMoth CLI installer for Windows (PowerShell). Downloads a prebuilt
# tokenmoth.exe from the latest GitHub Release and puts it on PATH
# (no Rust needed). Mirror of install.sh for Unix.
#
#   irm https://get.tokenmoth.com/install.ps1 | iex
#
# Env: TOKENMOTH_BIN_DIR  (default %LOCALAPPDATA%\tokenmoth)
#      TOKENMOTH_DIST_BASE (override the download base, e.g. a self-hosted mirror)
$ErrorActionPreference = 'Stop'

$Base     = if ($env:TOKENMOTH_DIST_BASE) { $env:TOKENMOTH_DIST_BASE } else { 'https://github.com/martin-dehlan/tokenmoth/releases/latest/download' }
$BinDir   = if ($env:TOKENMOTH_BIN_DIR) { $env:TOKENMOTH_BIN_DIR } else { Join-Path $env:LOCALAPPDATA 'tokenmoth' }

switch ($env:PROCESSOR_ARCHITECTURE) {
  'AMD64' { $target = 'x86_64-pc-windows-msvc' }
  'ARM64' {
    # No native ARM64 build yet — x64 runs under Windows emulation.
    $target = 'x86_64-pc-windows-msvc'
    Write-Host 'tokenmoth: no native ARM64 build yet - installing x64 (runs under emulation).'
  }
  default { throw "tokenmoth: unsupported architecture $($env:PROCESSOR_ARCHITECTURE)" }
}

Write-Host "-> downloading tokenmoth ($target)..."
$tmp = Join-Path $env:TEMP ('tokenmoth-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
  $archive = Join-Path $tmp 'tokenmoth.tar.gz'
  $shaFile = Join-Path $tmp 'tokenmoth.tar.gz.sha256'
  Invoke-WebRequest -Uri "$Base/tokenmoth-$target.tar.gz" -OutFile $archive -UseBasicParsing
  Invoke-WebRequest -Uri "$Base/tokenmoth-$target.tar.gz.sha256" -OutFile $shaFile -UseBasicParsing

  # Verify the archive against the published .sha256 sidecar before extracting.
  $expected = ((Get-Content -Path $shaFile -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
  $actual = (Get-FileHash -Path $archive -Algorithm SHA256).Hash.ToLowerInvariant()
  if (-not $expected -or $actual -ne $expected) {
    throw "tokenmoth: SHA-256 MISMATCH for tokenmoth-$target.tar.gz (expected $expected, got $actual). The download is corrupted or has been tampered with. Aborting."
  }
  Write-Host '  + sha256 verified'

  # tar ships with Windows 10 1803+ and extracts .tar.gz natively.
  tar -xzf $archive -C $tmp
  if ($LASTEXITCODE -ne 0) { throw 'tokenmoth: failed to extract archive (is `tar` available? Windows 10 1803+ required).' }
  New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
  Copy-Item -Path (Join-Path $tmp 'tokenmoth.exe') -Destination (Join-Path $BinDir 'tokenmoth.exe') -Force
} finally {
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

Write-Host "+ installed -> $BinDir\tokenmoth.exe"

# Add to the user PATH (persistent) if missing; also update the current session.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $BinDir) {
  [Environment]::SetEnvironmentVariable('Path', "$userPath;$BinDir", 'User')
  $env:Path = "$env:Path;$BinDir"
  Write-Host "  added $BinDir to your user PATH (restart your terminal to pick it up)."
}

# Every tokenmoth on PATH, like `which -a`, with its version; the first one is
# what a new terminal runs. An older build there (cargo install, npm -g)
# shadows this one, so say exactly what to remove (#263).
$installed = Join-Path $BinDir 'tokenmoth.exe'
$found = @(Get-Command tokenmoth -CommandType Application -All -ErrorAction SilentlyContinue |
  Select-Object -ExpandProperty Source -Unique)
Write-Host '  tokenmoth on PATH (first one wins):'
for ($i = 0; $i -lt $found.Count; $i++) {
  $ver = try { ((& $found[$i] --version 2>$null) -split '\s+')[-1] } catch { $null }
  if (-not $ver) { $ver = 'version unknown' }
  $mark = if ($i -eq 0) { '->' } else { '  ' }
  Write-Host "  $mark $($found[$i])  $ver"
}
if ($found.Count -eq 0) { Write-Host "    none yet (open a new terminal so PATH includes $BinDir)" }
$resolve = { param($p) try { (Resolve-Path -LiteralPath $p).ProviderPath } catch { $p } }
$newVer = try { ((& $installed --version 2>$null) -split '\s+')[-1] } catch { $null }
$firstVer = if ($found.Count -gt 0) { try { ((& $found[0] --version 2>$null) -split '\s+')[-1] } catch { $null } }
$older = (-not ($firstVer -as [version])) -or (($newVer -as [version]) -and ([version]$firstVer -lt [version]$newVer))
if ($found.Count -gt 0 -and (& $resolve $found[0]) -ne (& $resolve $installed) -and $older) {
  $first = $found[0]
  $fix = if ($first -like '*\.cargo\bin\*') { 'cargo uninstall tokenmoth-cli' }
    elseif ($first -like '*\npm\tokenmoth*' -or $first -like '*\node_modules\tokenmoth\*' -or
      (Test-Path (Join-Path (Split-Path $first) 'node_modules\tokenmoth'))) { 'npm uninstall -g tokenmoth' }
    else { "Remove-Item '$($first.Replace("'", "''"))'" }
  $shownFirst = if ($firstVer -as [version]) { $firstVer } else { 'version unknown' }
  $shownNew = if ($newVer) { $newVer } else { 'unknown' }
  Write-Host "! $first ($shownFirst) runs when you type ``tokenmoth``, not the $shownNew just installed."
  Write-Host "  remove it:  $fix"
}
Write-Host '  next:  tokenmoth setup --key <your-key> --api-url https://api.tokenmoth.com'
