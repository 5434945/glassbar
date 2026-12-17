$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$distDir = Join-Path $repoRoot 'dist'
$cfgPath = "$distDir\config.toml"
$testStart = Get-Date

function Send-TapCmd([int]$expPid, [string]$cmd) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', "glassbar-tap-$expPid", [System.IO.Pipes.PipeDirection]::InOut)
    try {
        $pipe.Connect(2000)
        $bytes = [System.Text.Encoding]::UTF8.GetBytes("$cmd`n")
        $pipe.Write($bytes, 0, $bytes.Length)
        $pipe.Flush()
        $sr = New-Object System.IO.StreamReader($pipe)
        $resp = $sr.ReadToEnd().Trim()
        $sw.Stop()
        return @{ Ok = $true; Resp = $resp; Ms = $sw.Elapsed.TotalMilliseconds }
    } catch {
        $sw.Stop()
        return @{ Ok = $false; Resp = $_.Exception.Message; Ms = $sw.Elapsed.TotalMilliseconds }
    } finally {
        $pipe.Dispose()
    }
}

function Snapshot([string]$name) {
    $ps = @(Get-Process -Name $name -ErrorAction SilentlyContinue)
    if ($ps.Count -eq 0) { return $null }
    [PSCustomObject]@{
        Name    = $name
        PIDs    = ($ps.Id -join ',')
        WS_MB   = [math]::Round((($ps | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 2)
        Priv_MB = [math]::Round((($ps | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB), 2)
        Handles = ($ps | Measure-Object HandleCount -Sum).Sum
        Threads = ($ps | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum
        CPU_s   = [math]::Round((($ps | Measure-Object CPU -Sum).Sum), 2)
    }
}

# Save user's original config.toml so we restore it verbatim at the end
$origCfg = Get-Content $cfgPath -Raw

# Enable BOTH maximized AND tiled rules during stress test so dynamic WinEvent hooks + 2D union scan are fully active!
$stressCfg = @"
guard_transparency = true

[desktop]
mode = "clear"
color = "#00000000"
hide_line = true

[maximized]
enabled = true
mode = "normal"
color = "#00000000"
hide_line = false

[tiled]
enabled = true
mode = "acrylic"
color = "#01000000"
hide_line = true
coverage_threshold = 0.88
"@

Set-Content -Path $cfgPath -Value $stressCfg -Encoding UTF8
Stop-Process -Name 'glassbar' -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Start-Process -FilePath "$distDir\glassbar.exe" -WorkingDirectory $distDir
Start-Sleep -Seconds 2

$expPid = (Get-Process -Name 'explorer' | Select-Object -First 1).Id
$expBefore = Snapshot 'explorer'
$gbBefore  = Snapshot 'glassbar'

Write-Output '=== [1] In-Process Zero-Alloc 500x Window-Union Scan Benchmark ==='
& "$distDir\glassbar.exe" --bench-scan 500 | Out-String

Write-Output '=== [2] Live Split-Screen Layout Detection ==='
& "$distDir\glassbar.exe" --layout | Out-String

Write-Output '=== [3] Baseline (With Tiled + Maximized Hooks Active) ==='
Write-Output ("  BEFORE explorer  PID={0} WS={1}MB Priv={2}MB Handles={3} Threads={4}" -f $expBefore.PIDs,$expBefore.WS_MB,$expBefore.Priv_MB,$expBefore.Handles,$expBefore.Threads)
Write-Output ("  BEFORE glassbar  PID={0} WS={1}MB Priv={2}MB Handles={3} Threads={4} CPU={5}s" -f $gbBefore.PIDs,$gbBefore.WS_MB,$gbBefore.Priv_MB,$gbBefore.Handles,$gbBefore.Threads,$gbBefore.CPU_s)

$companions = @('wallpaper64','arke','argus-admin','argus-service','GameViewer','Filee')
$compBefore = @{}
foreach ($c in $companions) {
    $s = Snapshot $c
    if ($s) { $compBefore[$c] = $s }
}

Write-Output '=== [4] Running 50 Rounds of Split-Screen + TAP + DWM + Config-Reload Stress ==='
$pass = 0
$fail = 0
$latencies = New-Object System.Collections.Generic.List[double]
$modes = @('clear','acrylic','blur','opaque','normal')

for ($round = 1; $round -le 50; $round++) {
    $m = $modes[($round - 1) % $modes.Length]
    $hideBg = if ($m -eq 'normal') { 0 } else { 1 }
    $hideLine = if ($m -eq 'normal') { 0 } else { ($round % 2) }

    $r = Send-TapCmd $expPid "SET $hideBg $hideLine"
    $latencies.Add($r.Ms)
    if ($r.Ok -and $r.Resp -match 'op=0x00000000,vis=0x00000000') {
        $pass++
    } else {
        $fail++
        Write-Output "  [FAIL round $round]: $($r.Resp)"
    }

    if ($round -eq 25) {
        $expMid = Snapshot 'explorer'
        $gbMid  = Snapshot 'glassbar'
        Write-Output ("  MID(25) explorer WS={0}MB (d={1}MB) Priv={2}MB (d={3}MB) Handles={4} (d={5})" -f `
            $expMid.WS_MB, [math]::Round($expMid.WS_MB - $expBefore.WS_MB, 2), `
            $expMid.Priv_MB, [math]::Round($expMid.Priv_MB - $expBefore.Priv_MB, 2), `
            $expMid.Handles, ($expMid.Handles - $expBefore.Handles))
        Write-Output ("  MID(25) glassbar WS={0}MB Priv={1}MB Handles={2} Threads={3} CPU={4}s" -f `
            $gbMid.WS_MB, $gbMid.Priv_MB, $gbMid.Handles, $gbMid.Threads, $gbMid.CPU_s)
    }

    # Every 10th round, also trigger full layout scan + DWM apply
    if ($round % 10 -eq 0) {
        $null = & "$distDir\glassbar.exe" --layout
        $null = & "$distDir\glassbar.exe" --apply $m
    }
}

$avgMs = [math]::Round((($latencies | Measure-Object -Average).Average), 2)
$maxMs = [math]::Round((($latencies | Measure-Object -Maximum).Maximum), 2)
$minMs = [math]::Round((($latencies | Measure-Object -Minimum).Minimum), 2)
Write-Output "50-Round Stress: PASS=$pass / 50, FAIL=$fail | TAP Latency min=${minMs}ms avg=${avgMs}ms max=${maxMs}ms"

Start-Sleep -Milliseconds 1200
$expAfter = Snapshot 'explorer'
$gbAfter  = Snapshot 'glassbar'

Write-Output '=== [5] Final Memory & Handle Leak Audit (Round 50 vs Baseline) ==='
Write-Output ("  AFTER  explorer  PID={0} WS={1}MB (delta {2}MB) Priv={3}MB (delta {4}MB) Handles={5} (delta {6})" -f `
    $expAfter.PIDs, $expAfter.WS_MB, [math]::Round($expAfter.WS_MB - $expBefore.WS_MB, 2), `
    $expAfter.Priv_MB, [math]::Round($expAfter.Priv_MB - $expBefore.Priv_MB, 2), `
    $expAfter.Handles, ($expAfter.Handles - $expBefore.Handles))
Write-Output ("  AFTER  glassbar  PID={0} WS={1}MB (delta {2}MB) Priv={3}MB (delta {4}MB) Handles={5} (delta {6}) Threads={7} CPU={8}s" -f `
    $gbAfter.PIDs, $gbAfter.WS_MB, [math]::Round($gbAfter.WS_MB - $gbBefore.WS_MB, 2), `
    $gbAfter.Priv_MB, [math]::Round($gbAfter.Priv_MB - $gbBefore.Priv_MB, 2), `
    $gbAfter.Handles, ($gbAfter.Handles - $gbBefore.Handles), $gbAfter.Threads, $gbAfter.CPU_s)

Write-Output '=== [6] Companion Software Zero-Interference Audit ==='
foreach ($c in $compBefore.Keys) {
    $b = $compBefore[$c]
    $a = Snapshot $c
    if (-not $a -or $a.PIDs -ne $b.PIDs) {
        Write-Output "  [INTERFERENCE!] $c PIDs: $($b.PIDs) -> $($a.PIDs)"
    } else {
        Write-Output ("  OK {0,-14} PID={1,-14} (unchanged) Priv={2,6}MB" -f $a.Name,$a.PIDs,$a.Priv_MB)
    }
}

$crashes = @(Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000,1001; StartTime=$testStart} -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'explorer|glassbar|wallpaper|arke|argus|GameViewer' })
Write-Output "Crash events in Application Log: $($crashes.Count) (expected: 0)"

# Restore user's original config.toml and restart glassbar cleanly in Clear mode
Set-Content -Path $cfgPath -Value $origCfg.TrimEnd() -Encoding UTF8
Stop-Process -Name 'glassbar' -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Start-Process -FilePath "$distDir\glassbar.exe" -WorkingDirectory $distDir
Start-Sleep -Milliseconds 1500
$gbFinal = Snapshot 'glassbar'
$pingFinal = Send-TapCmd $expPid 'PING'
Write-Output ("FINAL STEADY STATE: glassbar WS={0}MB Priv={1}MB Handles={2} Threads={3} | {4}" -f $gbFinal.WS_MB,$gbFinal.Priv_MB,$gbFinal.Handles,$gbFinal.Threads,$pingFinal.Resp)
