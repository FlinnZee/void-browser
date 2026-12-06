# Starts Void with a throwaway profile, lets it load a page and take a few
# screenshots of itself, then checks the exit code. Used by CI.
param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $Out = "smoke"
)
$ErrorActionPreference = "Stop"
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$env:VOID_HOME = Join-Path $Out "profile"
$watch = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Exe -ArgumentList "--smoke", "`"$Out`"" -PassThru
if (-not $p.WaitForExit(120000)) {
    Stop-Process -Id $p.Id -Force
    Write-Host "timed out"
}
"exit code $($p.ExitCode) after $($watch.ElapsedMilliseconds) ms"
$log = Join-Path $env:VOID_HOME "local\logs\void.log"
if (Test-Path $log) { Get-Content $log }

Add-Type -AssemblyName System.Drawing
Get-ChildItem $Out -Filter *.bmp | ForEach-Object {
    $img = [System.Drawing.Image]::FromFile($_.FullName)
    $png = [IO.Path]::ChangeExtension($_.FullName, ".png")
    $img.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
    $img.Dispose()
    Remove-Item $_.FullName
    "saved $png"
}
Remove-Item -Recurse -Force $env:VOID_HOME -ErrorAction SilentlyContinue
if ($p.ExitCode -ne 0) { throw "smoke test failed with exit code $($p.ExitCode)" }
