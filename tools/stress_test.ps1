$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$distDir = Join-Path $repoRoot 'dist'
$targetDir = Join-Path $repoRoot 'target\release'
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

function Snapshot-Proc([string]$name) {
    $ps = @(Get-Process -Name $name -ErrorAction SilentlyContinue)
    if ($ps.Count -eq 0) { return $null }
    [PSCustomObject]@{
        Name    = $name
        Count   = $ps.Count
        PIDs    = ($ps.Id -join ',')
        WS_MB   = [math]::Round((($ps | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 2)
        Priv_MB = [math]::Round((($ps | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB), 2)
        Handles = ($ps | Measure-Object HandleCount -Sum).Sum
        Threads = ($ps | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum
    }
}

Write-Output '=== [0] Deploying fresh hardened binaries & restarting Explorer once ==='
Stop-Process -Name 'glassbar','TranslucentTB' -Force -ErrorAction SilentlyContinue
Stop-Process -Name 'explorer' -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 3
if (-not (Get-Process -Name 'explorer' -ErrorAction SilentlyContinue)) {
    Start-Process 'explorer.exe'
    Start-Sleep -Seconds 2
}
Copy-Item "$targetDir\glassbar.exe","$targetDir\glassbar_tap.dll" $distDir -Force
Start-Process -FilePath "$distDir\glassbar.exe" -WorkingDirectory $distDir
Start-Sleep -Seconds 3

$expBefore = Snapshot-Proc 'explorer'
$gbBefore  = Snapshot-Proc 'glassbar'
$expPid    = (Get-Process -Name 'explorer' | Select-Object -First 1).Id

Write-Output "Explorer PID=$expPid | Loaded TAP check:"
tasklist /m glassbar_tap.dll

Write-Output '=== [1] Verify embedded icon resource inside glassbar.exe ==='
Add-Type -AssemblyName System.Drawing
$ico = [System.Drawing.Icon]::ExtractAssociatedIcon("$distDir\glassbar.exe")
Write-Output ("Embedded Icon Extracted: {0}x{1}" -f $ico.Width, $ico.Height)
$ico.Dispose()

Write-Output '=== [2] Companion Apps Baseline ==='
$companions = @('wallpaper64','arke','argus-admin','argus-service','GameViewer','Filee')
$compBefore = @{}
foreach ($c in $companions) {
    $s = Snapshot-Proc $c
    if ($s) {
        $compBefore[$c] = $s
        Write-Output ("  BEFORE {0,-14} PIDs={1,-16} WS={2,6}MB Priv={3,6}MB Handles={4}" -f $s.Name,$s.PIDs,$s.WS_MB,$s.Priv_MB,$s.Handles)
    }
}
Write-Output ("  BEFORE explorer       PIDs={0,-16} WS={1,6}MB Priv={2,6}MB Handles={3}" -f $expBefore.PIDs,$expBefore.WS_MB,$expBefore.Priv_MB,$expBefore.Handles)
Write-Output ("  BEFORE glassbar       PIDs={0,-16} WS={1,6}MB Priv={2,6}MB Handles={3}" -f $gbBefore.PIDs,$gbBefore.WS_MB,$gbBefore.Priv_MB,$gbBefore.Handles)

Write-Output '=== [3] Running 50-Cycle Rapid XAML + DWM Stress Test ==='
$passCount = 0
$failCount = 0
$latencies = New-Object System.Collections.Generic.List[double]
$cmds = @('SET 1 1', 'SET 1 0', 'SET 0 0', 'SET 1 1')
$modes = @('clear', 'acrylic', 'blur', 'normal', 'clear')

for ($i = 1; $i -le 50; $i++) {
    $cmd = $cmds[($i - 1) % $cmds.Length]
    $r = Send-TapCmd $expPid $cmd
    $latencies.Add($r.Ms)
    if ($r.Ok -and $r.Resp -match 'op=0x00000000,vis=0x00000000') {
        $passCount++
    } else {
        $failCount++
        Write-Output "  [FAIL cycle $i ($cmd)]: $($r.Resp)"
    }
    if ($i % 10 -eq 0) {
        # Also invoke full DWM+TAP CLI path every 10th cycle
        $m = $modes[($i / 10 - 1) % $modes.Length]
        Start-Process -FilePath "$distDir\glassbar.exe" -ArgumentList "--apply $m" -WorkingDirectory $distDir -Wait -NoNewWindow
    }
}
# Ensure final Clear mode
$finalSet = Send-TapCmd $expPid 'SET 1 1'
$avgMs = [math]::Round((($latencies | Measure-Object -Average).Average), 2)
$maxMs = [math]::Round((($latencies | Measure-Object -Maximum).Maximum), 2)
$minMs = [math]::Round((($latencies | Measure-Object -Minimum).Minimum), 2)
Write-Output "50-Cycle Result: PASS=$passCount / 50, FAIL=$failCount | Latency min=${minMs}ms avg=${avgMs}ms max=${maxMs}ms"

Write-Output '=== [4] Transparency Guard Auto-Repair Test (Simulate UU远程 flipping EnableTransparency=0) ==='
Set-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize' -Name 'EnableTransparency' -Value 0 -Type DWord
Start-Sleep -Milliseconds 900
$transAfter = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize').EnableTransparency
Write-Output "EnableTransparency after simulated disable -> $transAfter (expected: 1)"

Write-Output '=== [5] Single-Instance Mutex Guard Test ==='
Start-Process -FilePath "$distDir\glassbar.exe" -WorkingDirectory $distDir
Start-Sleep -Milliseconds 800
$gbCount = @(Get-Process -Name 'glassbar' -ErrorAction SilentlyContinue).Count
Write-Output "GlassBar process count after duplicate launch: $gbCount (expected: 1)"

Write-Output '=== [6] 5x Rapid Controller Restart & Instant Reconnect Test ==='
$reconnectPass = 0
for ($r = 1; $r -le 5; $r++) {
    Stop-Process -Name 'glassbar' -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 250
    Start-Process -FilePath "$distDir\glassbar.exe" -WorkingDirectory $distDir
    Start-Sleep -Milliseconds 900
    $ping = Send-TapCmd $expPid 'PING'
    if ($ping.Ok -and $ping.Resp -match 'fills=1 strokes=1' -and $ping.Resp -match 'hide=true') {
        $reconnectPass++
    } else {
        Write-Output "  [Reconnect FAIL #$r]: $($ping.Resp)"
    }
}
Write-Output "Reconnect Test Result: PASS=$reconnectPass / 5"

# Wait 1.5s for steady state & WorkingSet trim
Start-Sleep -Milliseconds 1500

Write-Output '=== [7] After-Stress Memory, Handles & Companion App Interference Check ==='
$expAfter = Snapshot-Proc 'explorer'
$gbAfter  = Snapshot-Proc 'glassbar'
Write-Output ("  AFTER  explorer       PIDs={0,-16} WS={1,6}MB (delta {2,6}MB) Priv={3,6}MB (delta {4,6}MB) Handles={5} (delta {6})" -f `
    $expAfter.PIDs, $expAfter.WS_MB, [math]::Round($expAfter.WS_MB - $expBefore.WS_MB, 2), `
    $expAfter.Priv_MB, [math]::Round($expAfter.Priv_MB - $expBefore.Priv_MB, 2), `
    $expAfter.Handles, ($expAfter.Handles - $expBefore.Handles))
Write-Output ("  AFTER  glassbar       PIDs={0,-16} WS={1,6}MB Priv={2,6}MB Handles={3} Threads={4}" -f `
    $gbAfter.PIDs, $gbAfter.WS_MB, $gbAfter.Priv_MB, $gbAfter.Handles, $gbAfter.Threads)

$interference = 0
foreach ($c in $compBefore.Keys) {
    $b = $compBefore[$c]
    $a = Snapshot-Proc $c
    if (-not $a -or $a.PIDs -ne $b.PIDs) {
        $interference++
        Write-Output "  [INTERFERENCE!] $c PIDs changed: $($b.PIDs) -> $($a.PIDs)"
    } else {
        Write-Output ("  OK     {0,-14} PIDs={1,-16} (unchanged) WS={2,6}MB Priv={3,6}MB" -f $a.Name,$a.PIDs,$a.WS_MB,$a.Priv_MB)
    }
}

Write-Output '=== [8] Windows Application Event Log Crash Check ==='
$crashes = @(Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000,1001; StartTime=$testStart} -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'explorer|glassbar|wallpaper|arke|argus|GameViewer' })
Write-Output "Crash events during test: $($crashes.Count) (expected: 0)"

Write-Output '=== [9] Final TAP DUMP Verification ==='
$dump = Send-TapCmd $expPid 'DUMP'
Write-Output $dump.Resp
