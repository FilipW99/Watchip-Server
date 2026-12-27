# Starts a Watchip server with a small test library, for the smoke test and
# the live tests: a movie (two audio tracks, English subtitles) and a show
# with three episodes, all made by ffmpeg. Windows PowerShell 5.1 or later.
#
#   .\make-test-server.ps1 -Server path\to\watchip.exe -Work $env:TEMP\watchip-test
#
# Needs ffmpeg and ffprobe on PATH. Leaves the server running.
param(
    [Parameter(Mandatory = $true)] [string]$Server,
    [Parameter(Mandatory = $true)] [string]$Work,
    [string]$Bind = "127.0.0.1:8460",
    [string]$User = "filip",
    [string]$Password = "secret123"
)
$ErrorActionPreference = "Stop"

$media = Join-Path $Work "media"
$movie = Join-Path $media "Movies\Tone Film (2024)"
$season = Join-Path $media "Shows\Test Show (2023)\Season 01"
New-Item -ItemType Directory -Force -Path $movie, $season, (Join-Path $Work "data") | Out-Null

function Invoke-Ffmpeg([string[]]$arguments) {
    & ffmpeg -hide_banner -loglevel error -y @arguments
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed: $arguments" }
}

# The movie: 60 s of H.264 with an English and a Swedish AAC track.
Invoke-Ffmpeg @(
    "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=24:duration=60",
    "-f", "lavfi", "-i", "sine=frequency=440:duration=60",
    "-f", "lavfi", "-i", "sine=frequency=660:duration=60",
    "-map", "0:v", "-map", "1:a", "-map", "2:a",
    "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
    "-c:a", "aac", "-b:a", "96k",
    "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=swe",
    (Join-Path $movie "Tone Film (2024).mkv"))
Set-Content -Encoding ASCII -Path (Join-Path $movie "Tone Film (2024).en.srt") -Value @"
1
00:00:01,000 --> 00:00:04,000
Hello <i>there</i>

2
00:00:05,000 --> 00:00:08,000
Second line
"@

# The show: three 50 s episodes.
foreach ($n in 1..3) {
    Invoke-Ffmpeg @(
        "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=24:duration=50",
        "-f", "lavfi", "-i", "sine=frequency=$(300 + 100 * $n):duration=50",
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "96k",
        (Join-Path $season ("Test Show - S01E0{0}.mkv" -f $n)))
}

$env:WATCHIP_DATA_DIR = Join-Path $Work "data"
$env:WATCHIP_BIND = $Bind
# Release builds come with keys for the subtitle sites; point them at a
# closed port, so tests don't download real subtitles (or use up the keys).
$config = Join-Path $Work "watchip.toml"
Set-Content -Encoding ASCII -Path $config -Value @"
[subtitles]
opensubtitles_api_url = "http://127.0.0.1:9"
subdl_api_url = "http://127.0.0.1:9"
subdl_download_url = "http://127.0.0.1:9"
"@
$env:WATCHIP_CONFIG = $config
$log = Join-Path $Work "server.log"
Start-Process -FilePath $Server -RedirectStandardOutput $log -RedirectStandardError "$log.err" -WindowStyle Hidden | Out-Null

$base = "http://$Bind"
$deadline = (Get-Date).AddSeconds(60)
while ($true) {
    try {
        Invoke-RestMethod "$base/api/server" | Out-Null
        break
    } catch {
        if ((Get-Date) -gt $deadline) { Get-Content $log, "$log.err" -ErrorAction SilentlyContinue; throw "The server didn't start" }
        Start-Sleep -Milliseconds 500
    }
}

$setup = Invoke-RestMethod -Method Post "$base/api/setup" -ContentType "application/json" `
    -Body (@{ username = $User; password = $Password } | ConvertTo-Json)
$headers = @{ Authorization = "Bearer $($setup.token)" }
$libraries = @(
    @{ name = "Movies"; kind = "movies"; paths = @((Join-Path $media "Movies")) },
    @{ name = "Shows"; kind = "shows"; paths = @((Join-Path $media "Shows")) }
)
foreach ($library in $libraries) {
    $created = Invoke-RestMethod -Method Post "$base/api/libraries" -Headers $headers -ContentType "application/json" `
        -Body ($library | ConvertTo-Json)
    $deadline = (Get-Date).AddSeconds(120)
    while ($true) {
        # Scanned: no task running, and a scan finished.
        $state = Invoke-RestMethod "$base/api/libraries/$($created.id)" -Headers $headers
        $page = Invoke-RestMethod "$base/api/libraries/$($created.id)/items?offset=0&limit=10" -Headers $headers
        if ($null -eq $state.task -and $state.last_scan_at -and $page.total -gt 0) { break }
        if ((Get-Date) -gt $deadline) { throw "The $($library.name) library wasn't scanned" }
        Start-Sleep -Seconds 1
    }
    Write-Host "$($library.name): $($page.total) item(s)"
}
Write-Host "Watchip test server at $base (user $User)"
