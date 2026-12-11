<#
.SYNOPSIS
  Zero-dependency headless browser E2E test runner for OpenOutlookRust.
  Spins up a local loopback HTTP server serving `apps/desktop/frontend` with
  injected mock Tauri IPC + dummy accounts (never modifying production files)
  and runs real headless Microsoft Edge (WebView2/Chromium) across all 4 windows.
#>
param(
  [string]$Only = "",
  [string]$TestFilter = "",
  [int]$SuiteTimeoutSec = 120
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$frontendDir = Join-Path $repoRoot "apps\desktop\frontend"
$harnessDir = Join-Path $PSScriptRoot "headless-tests"

$browserCandidates = @(
  "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
  "C:\Program Files\Microsoft\Edge\Application\msedge.exe",
  "C:\Program Files\Google\Chrome\Application\chrome.exe"
)
$browserExe = $browserCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $browserExe) {
  throw "Could not find Microsoft Edge or Google Chrome for headless testing."
}

$mimeTypes = @{
  ".html" = "text/html; charset=utf-8"
  ".js"   = "application/javascript; charset=utf-8"
  ".mjs"  = "application/javascript; charset=utf-8"
  ".css"  = "text/css; charset=utf-8"
  ".wasm" = "application/wasm"
  ".svg"  = "image/svg+xml"
  ".png"  = "image/png"
  ".ico"  = "image/x-icon"
  ".json" = "application/json; charset=utf-8"
}

$suiteMap = @{
  "main"            = @{ path = "/index.html"; suite = "suite-main.js" }
  "compose"         = @{ path = "/compose.html?mode=new&storeId=acct:acct-ms-1"; suite = "suite-compose.js" }
  "compose-forward" = @{ path = "/compose.html?mode=forward&store=acct:acct-ms-1&source=1001"; suite = "suite-compose-forward.js" }
  "reader"          = @{ path = "/reader.html?store=acct:acct-ms-1&nid=1001"; suite = "suite-reader.js" }
  "reminders"       = @{ path = "/reminders.html"; suite = "suite-reminders.js" }
  "shortcuts"       = @{ path = "/index.html"; suite = "suite-shortcuts.js" }
}

$selectedKeys = if ($Only) { @($Only) } else { @("main", "shortcuts", "compose", "compose-forward", "reader", "reminders") }

# Find a free loopback TCP port
$probe = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$probe.Start()
$port = $probe.LocalEndpoint.Port
$probe.Stop()

$listener = [System.Net.HttpListener]::new()
$prefix = "http://127.0.0.1:$port/"
$listener.Prefixes.Add($prefix)
$listener.Start()

$totalPassed = 0
$totalFailed = 0

function Send-Bytes($resp, [byte[]]$bytes, [string]$ctype, [int]$status = 200) {
  $resp.StatusCode = $status
  $resp.ContentType = $ctype
  $resp.ContentLength64 = $bytes.Length
  $resp.OutputStream.Write($bytes, 0, $bytes.Length)
  $resp.OutputStream.Close()
}

try {
  foreach ($key in $selectedKeys) {
    $entry = $suiteMap[$key]
    if (-not $entry) { throw "Unknown suite key: $key" }

    $tmpProfile = Join-Path $env:TEMP ("oo-headless-" + $key + "-" + [guid]::NewGuid().ToString("N"))
    $url = "http://127.0.0.1:$port$($entry.path)"
    if ($TestFilter) {
      $sep = if ($url.Contains("?")) { "&" } else { "?" }
      $url = "${url}${sep}__oo_filter=$([Uri]::EscapeDataString($TestFilter))"
    }
    Write-Host "`n=== Running headless suite: $key ($url) ===" -ForegroundColor Cyan

    $proc = Start-Process -FilePath $browserExe -ArgumentList @(
      "--headless=new",
      "--disable-gpu",
      "--no-first-run",
      "--no-default-browser-check",
      "--window-size=1440,900",
      "--user-data-dir=$tmpProfile",
      $url
    ) -PassThru -NoNewWindow

    $reportJson = $null
    $progress = [System.Collections.Generic.List[object]]::new()
    $deadline = [DateTime]::UtcNow.AddSeconds($SuiteTimeoutSec)

    try {
      while (-not $reportJson -and [DateTime]::UtcNow -lt $deadline) {
        $asyncCtx = $listener.GetContextAsync()
        while (-not $asyncCtx.Wait(150)) {
          if ([DateTime]::UtcNow -ge $deadline -or $proc.HasExited) { break }
        }
        if (-not $asyncCtx.IsCompleted) { break }

        $ctx = $asyncCtx.Result
        $req = $ctx.Request
        $resp = $ctx.Response
        $reqPath = $req.Url.AbsolutePath

        if ($reqPath -eq "/__harness/report" -and $req.HttpMethod -eq "POST") {
          $sr = [System.IO.StreamReader]::new($req.InputStream, [System.Text.Encoding]::UTF8)
          $reportJson = $sr.ReadToEnd()
          $sr.Dispose()
          Send-Bytes $resp ([System.Text.Encoding]::UTF8.GetBytes('{"ok":true}')) "application/json" 200
          continue
        }

        if ($reqPath -eq "/__harness/progress" -and $req.HttpMethod -eq "POST") {
          $sr = [System.IO.StreamReader]::new($req.InputStream, [System.Text.Encoding]::UTF8)
          $progress.Add(($sr.ReadToEnd() | ConvertFrom-Json))
          $sr.Dispose()
          Send-Bytes $resp ([System.Text.Encoding]::UTF8.GetBytes('{"ok":true}')) "application/json" 200
          continue
        }

        if ($reqPath.StartsWith("/__harness/")) {
          $fname = $reqPath.Substring("/__harness/".Length)
          $fpath = Join-Path $harnessDir $fname
          if (Test-Path $fpath) {
            $bytes = [System.IO.File]::ReadAllBytes($fpath)
            Send-Bytes $resp $bytes "application/javascript; charset=utf-8" 200
          } else {
            Send-Bytes $resp ([System.Text.Encoding]::UTF8.GetBytes("Not found")) "text/plain" 404
          }
          continue
        }

        $rel = $reqPath.TrimStart("/").Replace("/", "\")
        if ([string]::IsNullOrEmpty($rel)) { $rel = "index.html" }
        $diskPath = Join-Path $frontendDir $rel

        if (-not (Test-Path $diskPath -PathType Leaf)) {
          Send-Bytes $resp ([System.Text.Encoding]::UTF8.GetBytes("Not found: $rel")) "text/plain" 404
          continue
        }

        $ext = [System.IO.Path]::GetExtension($diskPath).ToLowerInvariant()
        $ctype = if ($mimeTypes.ContainsKey($ext)) { $mimeTypes[$ext] } else { "application/octet-stream" }

        if ($ext -eq ".html") {
          $html = [System.IO.File]::ReadAllText($diskPath, [System.Text.Encoding]::UTF8)
          # Inject mock-tauri.js right after <head> and suite script right before </body>
          $html = $html -replace "(?i)<head>", "<head>`n  <script src=`"/__harness/mock-tauri.js`"></script>"
          $html = $html -replace "(?i)</body>", "  <script src=`"/__harness/$($entry.suite)`"></script>`n</body>"
          Send-Bytes $resp ([System.Text.Encoding]::UTF8.GetBytes($html)) $ctype 200
        } else {
          $bytes = [System.IO.File]::ReadAllBytes($diskPath)
          Send-Bytes $resp $bytes $ctype 200
        }
      }
    } finally {
      if (-not $proc.HasExited) {
        try { $proc.Kill() } catch {}
        try { $proc.WaitForExit(3000) | Out-Null } catch {}
      }
      Remove-Item -Recurse -Force $tmpProfile -ErrorAction SilentlyContinue
    }

    if (-not $reportJson) {
      Write-Host "  [FAIL] Suite '$key' timed out after ${SuiteTimeoutSec}s without posting a report. Completed tests:" -ForegroundColor Red
      foreach ($r in $progress) {
        if ($r.ok) { Write-Host "    [PASS] $($r.name)" -ForegroundColor Green; $totalPassed++ }
        else { Write-Host "    [FAIL] $($r.name)" -ForegroundColor Red; Write-Host "           $($r.detail)" -ForegroundColor Yellow; $totalFailed++ }
      }
      $totalFailed++
      continue
    }

    $rep = $reportJson | ConvertFrom-Json
    Write-Host "  Suite: $($rep.suite)" -ForegroundColor White
    foreach ($r in $rep.results) {
      if ($r.ok) {
        Write-Host "    [PASS] $($r.name)" -ForegroundColor Green
      } else {
        Write-Host "    [FAIL] $($r.name)" -ForegroundColor Red
        if ($r.detail) {
          Write-Host "           $($r.detail)" -ForegroundColor Yellow
        }
      }
    }
    $totalPassed += [int]$rep.passed
    $totalFailed += [int]$rep.failed
  }
} finally {
  $listener.Stop()
  $listener.Close()
}

Write-Host "`n==========================================" -ForegroundColor Cyan
Write-Host "Headless E2E Summary: $totalPassed passed, $totalFailed failed" -ForegroundColor $(if ($totalFailed -eq 0) { "Green" } else { "Red" })
Write-Host "==========================================" -ForegroundColor Cyan

if ($totalFailed -gt 0) { exit 1 } else { exit 0 }
