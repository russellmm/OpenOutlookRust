<#
.SYNOPSIS
  Unified Daily-Driver Full-Stack Automated Test Suite for OpenOutlookRust.
  Runs BOTH:
    1) Full-Stack Rust Backend + Real PST Engine + AccountMirror + Live Loopback
       Mock Graph & Gmail Cloud Servers (`cargo test -p openoutlook-desktop --test daily_driver_e2e`)
    2) Headless Microsoft Edge (WebView2/Chromium) 100% Rust-WASM UI E2E Suite
       across all 4 windows (`scripts/test-frontend-headless.ps1`)
  Completely isolated — never touches real user accounts, PSTs, credentials, or config files.
#>
param(
  [switch]$SkipRust,
  [switch]$SkipBrowser
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$sw = [System.Diagnostics.Stopwatch]::StartNew()

Write-Host "==================================================================" -ForegroundColor Cyan
Write-Host " OpenOutlookRust — Daily-Driver Full-Stack Automated Test Suite" -ForegroundColor Cyan
Write-Host "==================================================================" -ForegroundColor Cyan

if (-not $SkipRust) {
  Write-Host "`n[Layer 1/2] Running Full-Stack Rust Daily-Driver E2E (Real PSTs + Mirrors + Mock Graph/Gmail)..." -ForegroundColor Yellow
  $vcvars = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
  if (Test-Path $vcvars) {
    cmd /c "`"$vcvars`" >nul && cd /d `"$repoRoot`" && cargo test --offline -p openoutlook-desktop --test daily_driver_e2e -- --nocapture"
  } else {
    Push-Location $repoRoot
    try {
      cargo test --offline -p openoutlook-desktop --test daily_driver_e2e -- --nocapture
    } finally {
      Pop-Location
    }
  }
  if ($LASTEXITCODE -ne 0) {
    throw "Layer 1 (Full-Stack Rust Daily-Driver E2E) failed with exit code $LASTEXITCODE"
  }
  Write-Host "[Layer 1/2] PASSED!" -ForegroundColor Green
}

if (-not $SkipBrowser) {
  Write-Host "`n[Layer 2/2] Running Headless Browser 100% Rust-WASM Daily-Driver UI E2E..." -ForegroundColor Yellow
  & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "test-frontend-headless.ps1")
  if ($LASTEXITCODE -ne 0) {
    throw "Layer 2 (Headless Browser WASM UI E2E) failed with exit code $LASTEXITCODE"
  }
  Write-Host "[Layer 2/2] PASSED!" -ForegroundColor Green
}

$sw.Stop()
Write-Host "`n==================================================================" -ForegroundColor Green
Write-Host (" ALL DAILY-DRIVER FULL-STACK TESTS PASSED in {0:N1}s!" -f $sw.Elapsed.TotalSeconds) -ForegroundColor Green
Write-Host "==================================================================" -ForegroundColor Green
