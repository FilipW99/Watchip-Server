# Runs the Windows app against a test server (make-test-server.ps1) the way
# a person would, through UI Automation: sign in, Home, a library, a movie's
# page, the player with subtitles, a show's episode and Next episode. Takes
# a screenshot at each step into -Shots, and prints each one into the log
# as base64 JPEG between "SCREENSHOT <name>" lines (artifacts can't always
# be downloaded where the log is read). Windows PowerShell 5.1.
#
#   .\smoke-test.ps1 -App ..\out\x64\Watchip.exe
param(
    [Parameter(Mandatory = $true)] [string]$App,
    [string]$Server = "127.0.0.1:8460",
    [string]$User = "filip",
    [string]$Password = "secret123",
    [string]$Shots = "screenshots",
    [string]$AppData = (Join-Path $env:TEMP "watchip-smoke-app")
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Native {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int x, int y, uint data, IntPtr extra);
}
"@
[Native]::SetProcessDPIAware() | Out-Null

$AE = [System.Windows.Automation.AutomationElement]
$Scope = [System.Windows.Automation.TreeScope]
New-Item -ItemType Directory -Force -Path $Shots | Out-Null
$failures = New-Object System.Collections.Generic.List[string]

function Condition($property, $value) { New-Object System.Windows.Automation.PropertyCondition($property, $value) }

function Find([string]$Id, [string]$Name, [string]$Match, [int]$Timeout = 20) {
    $deadline = (Get-Date).AddSeconds($Timeout)
    while ((Get-Date) -lt $deadline) {
        # The main window, and the app's popups (menus open in windows of their own).
        $windows = $AE::RootElement.FindAll($Scope::Children, (Condition $AE::ProcessIdProperty $script:process.Id))
        foreach ($top in $windows) {
            $found = $null
            # A popup (a menu, a tooltip) can close while it is being searched.
            try {
                if (-not $script:window -or $top.Current.Name -eq "Watchip") { $script:window = $top }
                if ($Id) { $found = $top.FindFirst($Scope::Descendants, (Condition $AE::AutomationIdProperty $Id)) }
                elseif ($Name) { $found = $top.FindFirst($Scope::Descendants, (Condition $AE::NameProperty $Name)) }
                else {
                    foreach ($candidate in $top.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
                        if ($candidate.Current.Name -match $Match) { $found = $candidate; break }
                    }
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] {
                $found = $null
            } catch {
                if ($_.Exception.InnerException -isnot [System.Windows.Automation.ElementNotAvailableException]) { throw }
                $found = $null
            }
            if ($found) { return $found }
        }
        if ($script:process.HasExited) { throw "The app quit (exit code $($script:process.ExitCode))" }
        Start-Sleep -Milliseconds 400
    }
    throw "Not found: $Id$Name$Match"
}

function Click($element) {
    $rect = $element.Current.BoundingRectangle
    [Native]::SetCursorPos([int]($rect.X + $rect.Width / 2), [int]($rect.Y + $rect.Height / 2)) | Out-Null
    Start-Sleep -Milliseconds 150
    [Native]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
    [Native]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
}

function Press($element) {
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) { $pattern.Invoke() }
    else { Click $element }
}

function Type-Into($element, [string]$text) {
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        $pattern.SetValue($text)
    } else {
        $element.SetFocus()
        [System.Windows.Forms.SendKeys]::SendWait($text)
    }
}

function Send([string]$keys) {
    [Native]::SetForegroundWindow($script:process.MainWindowHandle) | Out-Null
    [System.Windows.Forms.SendKeys]::SendWait($keys)
}

function Shot([string]$name) {
    $script:process.Refresh()
    $rect = New-Object Native+RECT
    [Native]::GetWindowRect($script:process.MainWindowHandle, [ref]$rect) | Out-Null
    $width = [Math]::Max(1, $rect.Right - $rect.Left)
    $height = [Math]::Max(1, $rect.Bottom - $rect.Top)
    $bitmap = New-Object System.Drawing.Bitmap $width, $height
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
    $graphics.Dispose()
    $bitmap.Save((Join-Path $Shots "$name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    # A smaller JPEG for the log.
    $scale = [Math]::Min(1.0, 960.0 / $width)
    $small = New-Object System.Drawing.Bitmap $bitmap, ([int]($width * $scale)), ([int]($height * $scale))
    $encoder = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq "image/jpeg" }
    $quality = New-Object System.Drawing.Imaging.EncoderParameters 1
    $quality.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Quality, [long]60)
    $stream = New-Object System.IO.MemoryStream
    $small.Save($stream, $encoder, $quality)
    $text = [Convert]::ToBase64String($stream.ToArray())
    Write-Host "SCREENSHOT $name BEGIN"
    for ($i = 0; $i -lt $text.Length; $i += 4000) { Write-Host $text.Substring($i, [Math]::Min(4000, $text.Length - $i)) }
    Write-Host "SCREENSHOT $name END"
    $small.Dispose(); $bitmap.Dispose()
}

function Step([string]$name, [scriptblock]$body) {
    Write-Host "== $name"
    try {
        & $body
    } catch {
        Write-Host "FAILED: $name`: $_"
        $failures.Add("$name`: $_")
        try { Shot "failed-$($failures.Count)" } catch { }
        # What the window holds, to see why.
        if ($script:window) {
            try {
                foreach ($element in $script:window.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
                    $current = $element.Current
                    if ($current.Name -or $current.AutomationId) { Write-Host ("  {0} '{1}' #{2}" -f $current.ControlType.ProgrammaticName, $current.Name, $current.AutomationId) }
                }
            } catch { Write-Host "  (the window went away: $_)" }
        }
    }
}

# A fresh app: no saved servers.
Remove-Item -Recurse -Force $AppData -ErrorAction SilentlyContinue
$env:WATCHIP_APP_DATA = $AppData
$script:process = Start-Process -FilePath $App -PassThru
$script:window = $null

Step "Server list" {
    Find -Id "AddressBox" -Timeout 60 | Out-Null
    $pattern = $script:window.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
    $pattern.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Maximized)
    Start-Sleep -Seconds 2
    Shot "01-servers"
}

Step "Connect and sign in" {
    Type-Into (Find -Id "AddressBox") $Server
    Press (Find -Id "ConnectButton")
    Type-Into (Find -Id "UsernameBox") $User
    # Past the page's entrance animation.
    Start-Sleep -Seconds 1
    Shot "02-sign-in"
    Type-Into (Find -Id "PasswordBox") $Password
    Press (Find -Id "SignInButton")
    Find -Id "NavHome" | Out-Null
    Find -Match "^Tone Film" | Out-Null
    Start-Sleep -Seconds 2
    Shot "03-home"
}

Step "A library" {
    Press (Find -Name "Movies")
    Find -Id "LibraryItems" | Out-Null
    Start-Sleep -Seconds 2
    Shot "04-library"
}

Step "A movie's page" {
    Click (Find -Match "^Tone Film(,|$)")
    Find -Id "PlayButton" | Out-Null
    Start-Sleep -Seconds 1
    Shot "05-movie"
}

Step "Playing it" {
    Press (Find -Id "PlayButton")
    Find -Id "SeekBar" | Out-Null
    Start-Sleep -Seconds 6
    Shot "06-player"
}

Step "Subtitles" {
    Press (Find -Id "SubtitlesButton")
    Start-Sleep -Seconds 1
    Shot "07-subtitle-menu"
    Press (Find -Match "^English")
    # Back to the beginning: the first cue shows from 1 s to 4 s.
    Send "{HOME}"
    Find -Match "^Hello there$" -Timeout 8 | Out-Null
    Shot "08-subtitles"
}

Step "Controls hide" {
    Start-Sleep -Seconds 5
    Shot "09-playing"
}

Step "Back to the movie" {
    Press (Find -Id "PlayerBack")
    Find -Id "PlayButton" | Out-Null
    Start-Sleep -Seconds 1
    Shot "10-movie-again"
}

Step "An episode" {
    Press (Find -Name "Shows")
    Click (Find -Match "^Test Show(,|$)")
    Click (Find -Match "^Season 1(,|$)")
    Press (Find -Match "E1 . Episode 1$")
    Find -Id "PlayButton" | Out-Null
    Start-Sleep -Seconds 1
    Shot "11-episode"
}

Step "Next episode" {
    Press (Find -Id "PlayButton")
    Find -Id "EndButton" | Out-Null
    Start-Sleep -Seconds 4
    Press (Find -Id "EndButton")
    Find -Match "E2 . Episode 2$" | Out-Null
    Start-Sleep -Seconds 4
    Shot "12-next-episode"
}

Step "Close" {
    $pattern = $script:window.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
    $pattern.Close()
    if (-not $script:process.WaitForExit(15000)) { throw "The app didn't quit" }
}

Write-Host "== The app's log"
Get-Content (Join-Path $AppData "watchip.log") -ErrorAction SilentlyContinue
if (-not $script:process.HasExited) { Stop-Process -Id $script:process.Id -Force }
if ($failures.Count -gt 0) {
    Write-Host "Steps that failed:"
    $failures | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "All steps passed"
