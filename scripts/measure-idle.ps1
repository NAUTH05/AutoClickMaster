param([int]$Seconds = 15)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root 'target\release\AUTO_CLICK.exe'
$p = Start-Process -FilePath $exe -WorkingDirectory $root -WindowStyle Hidden -PassThru
try {
    Start-Sleep -Seconds 3
    $p.Refresh()
    $cpuStart = $p.TotalProcessorTime.TotalSeconds
    $watch = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds $Seconds
    $p.Refresh()
    [PSCustomObject]@{
        SampleSeconds = $watch.Elapsed.TotalSeconds
        CpuPercent = 100 * ($p.TotalProcessorTime.TotalSeconds - $cpuStart) / $watch.Elapsed.TotalSeconds / [Environment]::ProcessorCount
        WorkingSetMiB = $p.WorkingSet64 / 1MB
        PrivateMiB = $p.PrivateMemorySize64 / 1MB
        ExeBytes = (Get-Item -LiteralPath $exe).Length
        LogicalProcessors = [Environment]::ProcessorCount
    } | ConvertTo-Json
} finally {
    $p.Refresh()
    if (-not $p.HasExited) {
        $null = $p.CloseMainWindow()
        if (-not $p.WaitForExit(5000)) { $p.Kill(); $p.WaitForExit() }
    }
}
