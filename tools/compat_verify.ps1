<#
.SYNOPSIS
    GlassBar cross-version compatibility verification script (Windows 10 & Windows 11 21H2-26H2).
.DESCRIPTION
    Collects OS version/build, theme, transparency and DPI info, runs --status / --layout / --dump,
    cycles through Clear / Blur (20/60/100%) / Acrylic / Opaque / Normal with taskbar click + unfocus checks,
    captures physical taskbar strips, checks for black-bar anomalies, and saves a visual PNG + Markdown report.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\compat_verify.ps1
#>
param(
    [string]$ExePath = '',
    [string]$OutDir = '',
    [switch]$NoClick
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repoRoot = Split-Path $PSScriptRoot -Parent
if (-not $ExePath) {
    $candidates = @(
        (Join-Path $repoRoot 'dist\glassbar.exe'),
        (Join-Path $repoRoot 'target\release\glassbar.exe'),
        (Join-Path (Get-Location) 'glassbar.exe')
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { $ExePath = $c; break }
    }
}
if (-not $ExePath -or -not (Test-Path $ExePath)) {
    throw "glassbar.exe not found. Pass -ExePath <path-to-glassbar.exe>."
}
$ExePath = (Resolve-Path $ExePath).Path

if (-not $OutDir) {
    $OutDir = Join-Path $repoRoot 'compat-reports'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Add-Type -AssemblyName System.Drawing
$win32Code = @'
using System;
using System.Runtime.InteropServices;

public static class GlassBarCompatWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    [DllImport("user32.dll")]
    public static extern bool SetProcessDpiAwarenessContext(IntPtr value);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindowW(string lpClassName, string lpWindowName);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern uint GetDpiForWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool SetCursorPos(int X, int Y);

    [DllImport("user32.dll")]
    public static extern void mouse_event(uint dwFlags, uint dx, uint dy, uint dwData, UIntPtr dwExtraInfo);

    public static void EnablePerMonitorV2Dpi() {
        try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    }

    public static void ClickAt(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(40);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(30);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
}
'@
Add-Type -TypeDefinition $win32Code

[GlassBarCompatWin32]::EnablePerMonitorV2Dpi()

function Get-OsMeta {
    $cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $pers = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize' -ErrorAction SilentlyContinue
    $build = [int]$cv.CurrentBuildNumber
    $ubr = if ($null -ne $cv.UBR) { [int]$cv.UBR } else { 0 }
    $osLabel = if ($build -ge 22000) { 'Windows 11' } else { 'Windows 10' }
    $dispVer = if ($cv.DisplayVersion) { $cv.DisplayVersion } elseif ($cv.ReleaseId) { $cv.ReleaseId } else { 'Unknown' }
    $tb = [GlassBarCompatWin32]::FindWindowW('Shell_TrayWnd', $null)
    $rect = New-Object GlassBarCompatWin32+RECT
    [void][GlassBarCompatWin32]::GetWindowRect($tb, [ref]$rect)
    $dpi = 96
    try { $dpi = [int][GlassBarCompatWin32]::GetDpiForWindow($tb) } catch {}
    if ($dpi -le 0) { $dpi = 96 }
    [PSCustomObject]@{
        OsLabel            = $osLabel
        DisplayVersion     = $dispVer
        Build              = $build
        Ubr                = $ubr
        FullBuild          = "$build.$ubr"
        LightTheme         = ($pers.SystemUsesLightTheme -eq 1)
        EnableTransparency = ($pers.EnableTransparency -eq 1)
        Dpi                = $dpi
        DpiPct             = [math]::Round($dpi * 100.0 / 96.0)
        TaskbarHwnd        = $tb
        Rect               = $rect
    }
}

function Invoke-GlassBarCli([string[]]$CliArgs) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $psi.Arguments = ($CliArgs -join ' ')
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEnd()
    $stderr = $p.StandardError.ReadToEnd()
    $p.WaitForExit(15000) | Out-Null
    return [PSCustomObject]@{
        ExitCode = $p.ExitCode
        Output   = (($stdout + "`n" + $stderr).Trim())
    }
}

function Capture-TaskbarStrip([GlassBarCompatWin32+RECT]$rect) {
    $w = [Math]::Max(1, $rect.Right - $rect.Left)
    $h = [Math]::Max(1, $rect.Bottom - $rect.Top)
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size($w, $h)))
    } finally {
        $g.Dispose()
    }
    return $bmp
}

function Measure-BackgroundRgb([System.Drawing.Bitmap]$bmp) {
    # Sample clean background area on the left side (x = 4%..18%, y = 25%..75%) avoiding icons
    $x0 = [Math]::Max(4, [int]($bmp.Width * 0.04))
    $x1 = [Math]::Min($bmp.Width - 4, [int]($bmp.Width * 0.18))
    $y0 = [Math]::Max(2, [int]($bmp.Height * 0.25))
    $y1 = [Math]::Min($bmp.Height - 2, [int]($bmp.Height * 0.75))
    $rSum = 0L; $gSum = 0L; $bSum = 0L; $cnt = 0L
    for ($x = $x0; $x -lt $x1; $x += 3) {
        for ($y = $y0; $y -lt $y1; $y += 2) {
            $c = $bmp.GetPixel($x, $y)
            $rSum += $c.R; $gSum += $c.G; $bSum += $c.B; $cnt++
        }
    }
    if ($cnt -eq 0) { return @(0, 0, 0) }
    return @([int]($rSum / $cnt), [int]($gSum / $cnt), [int]($bSum / $cnt))
}

$meta = Get-OsMeta
$tbW = $meta.Rect.Right - $meta.Rect.Left
$tbH = $meta.Rect.Bottom - $meta.Rect.Top
Write-Host "=== GlassBar Cross-Version Compatibility Verification ===" -ForegroundColor Cyan
Write-Host "OS: $($meta.OsLabel) $($meta.DisplayVersion) (Build $($meta.FullBuild)) | Theme: $(if($meta.LightTheme){'Light'}else{'Dark'}) | DPI: $($meta.DpiPct)% | Taskbar: ${tbW}x${tbH}"

$runningProcs = @(Get-Process -Name 'glassbar' -ErrorAction SilentlyContinue)
$wasRunningPath = $null
if ($runningProcs.Count -gt 0) {
    try { $wasRunningPath = $runningProcs[0].Path } catch { $wasRunningPath = $ExePath }
    Write-Host "Pausing running GlassBar tray instance for isolated CLI visual tests..." -ForegroundColor Yellow
    $runningProcs | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
}

$statusRes = Invoke-GlassBarCli @('--status')
$layoutRes = Invoke-GlassBarCli @('--layout')
$dumpRes   = Invoke-GlassBarCli @('--dump')

$cases = @(
    @{ Name = 'clear';       Args = @('--apply', 'clear',   '#00000000', '40') },
    @{ Name = 'blur-20%';    Args = @('--apply', 'blur',    '#00000000', '20') },
    @{ Name = 'blur-60%';    Args = @('--apply', 'blur',    '#00000000', '60') },
    @{ Name = 'blur-100%';   Args = @('--apply', 'blur',    '#00000000', '100') },
    @{ Name = 'acrylic-40%'; Args = @('--apply', 'acrylic', '#00000000', '40') },
    @{ Name = 'opaque';      Args = @('--apply', 'opaque',  '#00000000', '40') },
    @{ Name = 'normal';      Args = @('--apply', 'normal',  '#00000000', '40') }
)

$rows = @()
$strips = New-Object System.Collections.ArrayList
$clearLuma = $null

try {
    $tbClickX = $meta.Rect.Left + [Math]::Min(100, [Math]::Max(20, [int]($tbW * 0.08)))
    $tbClickY = $meta.Rect.Top + [int]($tbH / 2)
    $deskClickY = [Math]::Max(20, $meta.Rect.Top - 80)

    foreach ($c in $cases) {
        $applyRes = Invoke-GlassBarCli $c.Args
        Start-Sleep -Milliseconds 250

        if (-not $NoClick) {
            [GlassBarCompatWin32]::ClickAt($tbClickX, $tbClickY)
            Start-Sleep -Milliseconds 280
        }
        $bmpFocused = Capture-TaskbarStrip $meta.Rect
        $rgbFocused = Measure-BackgroundRgb $bmpFocused

        if (-not $NoClick) {
            [GlassBarCompatWin32]::ClickAt($tbClickX, $deskClickY)
            Start-Sleep -Milliseconds 280
        }
        $bmpUnfocused = Capture-TaskbarStrip $meta.Rect
        $rgbUnfocused = Measure-BackgroundRgb $bmpUnfocused

        $lumaF = [math]::Round(0.299 * $rgbFocused[0] + 0.587 * $rgbFocused[1] + 0.114 * $rgbFocused[2], 1)
        $lumaU = [math]::Round(0.299 * $rgbUnfocused[0] + 0.587 * $rgbUnfocused[1] + 0.114 * $rgbUnfocused[2], 1)
        if ($c.Name -eq 'clear') { $clearLuma = $lumaU }

        $blackAnomaly = ($c.Name -ne 'opaque' -and $c.Name -ne 'normal' -and $clearLuma -gt 25 -and ($lumaF -lt 12 -or $lumaU -lt 12))
        $verdict = if ($applyRes.ExitCode -ne 0) { 'FAIL (CLI)' } elseif ($blackAnomaly) { 'WARN (BLACK?)' } else { 'PASS' }

        $rgbFStr = "RGB($($rgbFocused[0]),$($rgbFocused[1]),$($rgbFocused[2]))"
        $rgbUStr = "RGB($($rgbUnfocused[0]),$($rgbUnfocused[1]),$($rgbUnfocused[2]))"

        $rows += [PSCustomObject]@{
            Mode         = $c.Name
            CliExit      = $applyRes.ExitCode
            FocusedRgb   = $rgbFStr
            UnfocusedRgb = $rgbUStr
            Verdict      = $verdict
            CliOutput    = ($applyRes.Output -replace "`r?`n", ' | ')
        }

        [void]$strips.Add(@{ Label = "$($c.Name) [CLICKED] $rgbFStr - $verdict"; Bitmap = $bmpFocused })
        [void]$strips.Add(@{ Label = "$($c.Name) [UNFOCUSED] $rgbUStr - $verdict"; Bitmap = $bmpUnfocused })
        Write-Host ("  [{0,-11}] {1,-14} -> Clicked {2,-16} Unfocused {3,-16}" -f $verdict, $c.Name, $rgbFStr, $rgbUStr)
    }
} finally {
    [void](Invoke-GlassBarCli @('--restore'))
    if ($wasRunningPath -and (Test-Path $wasRunningPath)) {
        Write-Host "Restoring GlassBar tray instance..." -ForegroundColor Green
        Start-Process 'explorer.exe' -ArgumentList $wasRunningPath
    }
}

$tag = "$($meta.Build).$($meta.Ubr)"
$pngPath = Join-Path $OutDir "compat_report_$tag.png"
$mdPath  = Join-Path $OutDir "compat_report_$tag.md"

if ($strips.Count -gt 0) {
    $stripW = $strips[0].Bitmap.Width
    $stripH = $strips[0].Bitmap.Height
    $labelH = 24
    $totalH = $strips.Count * ($stripH + $labelH)
    $canvas = New-Object System.Drawing.Bitmap($stripW, $totalH)
    $g = [System.Drawing.Graphics]::FromImage($canvas)
    $font = New-Object System.Drawing.Font('Consolas', 11, [System.Drawing.FontStyle]::Bold)
    $bgBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(24, 24, 28))
    $fgBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(240, 240, 245))
    try {
        $g.Clear([System.Drawing.Color]::FromArgb(24, 24, 28))
        $y = 0
        foreach ($s in $strips) {
            $g.FillRectangle($bgBrush, 0, $y, $stripW, $labelH)
            $g.DrawString($s.Label, $font, $fgBrush, 8, $y + 3)
            $y += $labelH
            $g.DrawImage($s.Bitmap, 0, $y)
            $y += $stripH
            $s.Bitmap.Dispose()
        }
        $canvas.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $bgBrush.Dispose(); $fgBrush.Dispose(); $font.Dispose(); $g.Dispose(); $canvas.Dispose()
    }
}

$bt = [char]96
$fence = "$bt$bt$bt"
$md = New-Object System.Text.StringBuilder
[void]$md.AppendLine("# GlassBar Compatibility Report ($($meta.OsLabel) $($meta.DisplayVersion) / Build $($meta.FullBuild))")
[void]$md.AppendLine("")
[void]$md.AppendLine("- **OS**: $($meta.OsLabel) $($meta.DisplayVersion) (Build $bt$($meta.FullBuild)$bt)")
[void]$md.AppendLine("- **Theme**: $(if($meta.LightTheme){'Light'}else{'Dark'}) | **EnableTransparency**: $($meta.EnableTransparency) | **DPI**: $($meta.DpiPct)% ($($meta.Dpi))")
[void]$md.AppendLine("- **Taskbar Rect**: ${tbW}x${tbH}")
[void]$md.AppendLine("- **Visual Sheet**: $bt$(Split-Path $pngPath -Leaf)$bt")
[void]$md.AppendLine("")
[void]$md.AppendLine("## Visual Mode Results")
[void]$md.AppendLine("")
[void]$md.AppendLine("| Mode | Focused RGB | Unfocused RGB | Result |")
[void]$md.AppendLine("| :--- | :--- | :--- | :--- |")
foreach ($r in $rows) {
    [void]$md.AppendLine("| $($r.Mode) | $bt$($r.FocusedRgb)$bt | $bt$($r.UnfocusedRgb)$bt | **$($r.Verdict)** |")
}
[void]$md.AppendLine("")
[void]$md.AppendLine("## ${bt}glassbar --status${bt}")
[void]$md.AppendLine("${fence}text")
[void]$md.AppendLine($statusRes.Output)
[void]$md.AppendLine($fence)
[void]$md.AppendLine("")
[void]$md.AppendLine("## ${bt}glassbar --layout${bt}")
[void]$md.AppendLine("${fence}text")
[void]$md.AppendLine($layoutRes.Output)
[void]$md.AppendLine($fence)
[void]$md.AppendLine("")
[void]$md.AppendLine("## ${bt}glassbar --dump${bt}")
[void]$md.AppendLine("${fence}text")
[void]$md.AppendLine($dumpRes.Output)
[void]$md.AppendLine($fence)

[System.IO.File]::WriteAllText($mdPath, $md.ToString(), [System.Text.UTF8Encoding]::new($false))

Write-Host ""
Write-Host "Report saved: $mdPath" -ForegroundColor Green
Write-Host "Visual sheet: $pngPath" -ForegroundColor Green
