<#
.SYNOPSIS
    Zero-intrusion Windows performance & I/O profiler for Lumina EXIF (exif-studio.exe).
.DESCRIPTION
    Polls WMI Win32_PerfFormattedData_* counters (locale-independent across Chinese/English Windows),
    logs CPU, Private/WorkingSet RAM, Threads, Handles, exact process Read/Write MB/s & Read Ops/s,
    network throughput, and GPU 3D / VideoDecode / VRAM usage into CSV, and writes a Mean/P95/Max summary
    on exit or Ctrl+C.
.EXAMPLE
    .\scripts\perf_monitor.ps1
.EXAMPLE
    .\scripts\perf_monitor.ps1 -Launch -TargetPath "\\Desktop-od4dtj9\j\Captures"
#>
[CmdletBinding()]
param(
    [string]$ProcessName = "exif-studio",
    [double]$IntervalSec = 1.0,
    [string]$OutDir = "perf_logs",
    [switch]$Launch,
    [string]$ExePath = "",
    [string]$TargetPath = "",
    [int]$MaxSamples = 0
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ($IntervalSec -lt 0.25) {
    $IntervalSec = 0.25
}

$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $ExePath = Join-Path $repoRoot "target\release\exif-studio.exe"
}
$resolvedOutDir = if ([System.IO.Path]::IsPathRooted($OutDir)) {
    $OutDir
} else {
    Join-Path $repoRoot $OutDir
}
if (-not (Test-Path -LiteralPath $resolvedOutDir)) {
    New-Item -ItemType Directory -Path $resolvedOutDir -Force | Out-Null
}

$stamp = Get-Date -Format "yyyyMMdd_HHmmss"
$csvPath = Join-Path $resolvedOutDir ("perf_{0}.csv" -f $stamp)
$summaryPath = Join-Path $resolvedOutDir ("perf_{0}_summary.txt" -f $stamp)

if ($Launch) {
    if (-not (Test-Path -LiteralPath $ExePath)) {
        throw "Executable not found: $ExePath"
    }
    $launchArgs = @()
    if (-not [string]::IsNullOrWhiteSpace($TargetPath)) {
        $launchArgs += $TargetPath
    }
    if ($launchArgs.Count -gt 0) {
        $started = Start-Process -FilePath $ExePath -ArgumentList $launchArgs -PassThru
    } else {
        $started = Start-Process -FilePath $ExePath -PassThru
    }
    $targetPid = [int]$started.Id
    Write-Host ("Launched {0} (PID {1})" -f $ExePath, $targetPid) -ForegroundColor Cyan
} else {
    $targetPid = 0
    Write-Host ("Waiting for process '{0}' (press Ctrl+C to abort)..." -f $ProcessName) -ForegroundColor Yellow
    while ($targetPid -eq 0) {
        $proc = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Sort-Object StartTime -Descending | Select-Object -First 1
        if ($null -ne $proc) {
            $targetPid = [int]$proc.Id
            break
        }
        Start-Sleep -Milliseconds 300
    }
    Write-Host ("Attached to {0} (PID {1})" -f $ProcessName, $targetPid) -ForegroundColor Cyan
}

$logicalCores = [int]([Environment]::ProcessorCount)
if ($logicalCores -lt 1) { $logicalCores = 1 }

$cim = New-CimSession
$utf8Bom = New-Object System.Text.UTF8Encoding($true)
$csvWriter = New-Object System.IO.StreamWriter($csvPath, $false, $utf8Bom)
$csvWriter.AutoFlush = $true

$header = "Timestamp,ElapsedSec,CpuPct,PrivateMemMB,WorkingSetMB,Threads,Handles,IoReadMBs,IoReadOps,IoWriteMBs,TotalIoReadMB,NetRecvMBs,NetSentMBs,GpuProc3DPct,GpuProcVidDecPct,GpuProcCopyPct,GpuSys3DPct,GpuSysVidDecPct,VramDedMB,VramSharedMB"
$csvWriter.WriteLine($header)

$samples = New-Object System.Collections.Generic.List[object]
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$startTransferBytes = $null
$lastTransferBytes = $null
$accumulatedIoMB = 0.0
$prevElapsed = 0.0

function Get-Win32ReadTransfer {
    param([int]$ProcId, $Session)
    try {
        $w = Get-CimInstance -CimSession $Session -ClassName Win32_Process -Filter ("ProcessId = {0}" -f $ProcId) -Property ReadTransferCount -ErrorAction SilentlyContinue
        if ($null -ne $w -and $null -ne $w.ReadTransferCount) {
            return [double]$w.ReadTransferCount
        }
    } catch {}
    return $null
}

function Get-MetricStats {
    param([double[]]$Values)
    if ($null -eq $Values -or $Values.Count -eq 0) {
        return [pscustomobject]@{ Mean = 0.0; P95 = 0.0; Max = 0.0 }
    }
    $sorted = $Values | Sort-Object
    $sum = 0.0
    foreach ($v in $sorted) { $sum += $v }
    $mean = $sum / $sorted.Count
    $idx95 = [int][math]::Floor(($sorted.Count - 1) * 0.95)
    return [pscustomobject]@{
        Mean = [math]::Round($mean, 2)
        P95  = [math]::Round($sorted[$idx95], 2)
        Max  = [math]::Round($sorted[$sorted.Count - 1], 2)
    }
}

$startTransferBytes = Get-Win32ReadTransfer -ProcId $targetPid -Session $cim
$lastTransferBytes = $startTransferBytes

Write-Host ("Logging every {0:N2}s -> {1}" -f $IntervalSec, $csvPath) -ForegroundColor DarkCyan
Write-Host "Press Ctrl+C when finished to stop and save summary." -ForegroundColor Gray

try {
    while ($true) {
        $loopStart = $sw.Elapsed.TotalSeconds
        $procObj = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
        if ($null -eq $procObj) {
            Write-Host ("`nTarget process PID {0} exited." -f $targetPid) -ForegroundColor Yellow
            break
        }

        $procPerf = $null
        try {
            $procPerf = Get-CimInstance -CimSession $cim -ClassName Win32_PerfFormattedData_PerfProc_Process -Filter ("IDProcess = {0}" -f $targetPid) -ErrorAction SilentlyContinue | Select-Object -First 1
        } catch {}

        $elapsed = [math]::Round($sw.Elapsed.TotalSeconds, 2)
        $dt = [math]::Max(0.05, $elapsed - $prevElapsed)
        $prevElapsed = $elapsed

        if ($null -ne $procPerf) {
            $cpuPct = [math]::Round([math]::Min(100.0, ([double]$procPerf.PercentProcessorTime) / $logicalCores), 1)
            $privMB = [math]::Round(([double]$procPerf.WorkingSetPrivate) / 1MB, 1)
            $wsMB = [math]::Round(([double]$procPerf.WorkingSet) / 1MB, 1)
            $threads = [int]$procPerf.ThreadCount
            $handles = [int]$procPerf.HandleCount
            $ioReadMBs = [math]::Round(([double]$procPerf.IOReadBytesPersec) / 1MB, 2)
            $ioReadOps = [int]$procPerf.IOReadOperationsPersec
            $ioWriteMBs = [math]::Round(([double]$procPerf.IOWriteBytesPersec) / 1MB, 2)
        } else {
            $cpuPct = 0.0
            $privMB = [math]::Round(([double]$procObj.PrivateMemorySize64) / 1MB, 1)
            $wsMB = [math]::Round(([double]$procObj.WorkingSet64) / 1MB, 1)
            $threads = $procObj.Threads.Count
            $handles = $procObj.HandleCount
            $ioReadMBs = 0.0
            $ioReadOps = 0
            $ioWriteMBs = 0.0
        }

        $curTransfer = Get-Win32ReadTransfer -ProcId $targetPid -Session $cim
        if ($null -ne $curTransfer -and $null -ne $startTransferBytes) {
            $lastTransferBytes = $curTransfer
            $totalReadMB = [math]::Round([math]::Max(0.0, ($curTransfer - $startTransferBytes) / 1MB), 2)
        } else {
            $accumulatedIoMB += $ioReadMBs * $dt
            $totalReadMB = [math]::Round($accumulatedIoMB, 2)
        }

        $netRecvMBs = 0.0
        $netSentMBs = 0.0
        try {
            $nics = Get-CimInstance -CimSession $cim -ClassName Win32_PerfFormattedData_Tcpip_NetworkInterface -ErrorAction SilentlyContinue
            foreach ($n in $nics) {
                $netRecvMBs += ([double]$n.BytesReceivedPersec) / 1MB
                $netSentMBs += ([double]$n.BytesSentPersec) / 1MB
            }
        } catch {}
        $netRecvMBs = [math]::Round($netRecvMBs, 2)
        $netSentMBs = [math]::Round($netSentMBs, 2)

        $gpuProc3D = 0.0
        $gpuProcVidDec = 0.0
        $gpuProcCopy = 0.0
        $gpuSys3D = 0.0
        $gpuSysVidDec = 0.0
        $pidPrefix = "pid_{0}_" -f $targetPid
        try {
            $engines = Get-CimInstance -CimSession $cim -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -ErrorAction SilentlyContinue
            foreach ($e in $engines) {
                $ename = [string]$e.Name
                $util = [double]$e.UtilizationPercentage
                if ($util -le 0) { continue }
                $isProc = $ename.StartsWith($pidPrefix, [System.StringComparison]::OrdinalIgnoreCase)
                if ($ename -like "*engtype_3D*") {
                    $gpuSys3D += $util
                    if ($isProc) { $gpuProc3D += $util }
                } elseif ($ename -like "*engtype_VideoDecode*") {
                    $gpuSysVidDec += $util
                    if ($isProc) { $gpuProcVidDec += $util }
                } elseif ($ename -like "*engtype_Copy*" -and $isProc) {
                    $gpuProcCopy += $util
                }
            }
        } catch {}
        $gpuProc3D = [math]::Round([math]::Min(100.0, $gpuProc3D), 1)
        $gpuProcVidDec = [math]::Round([math]::Min(100.0, $gpuProcVidDec), 1)
        $gpuProcCopy = [math]::Round([math]::Min(100.0, $gpuProcCopy), 1)
        $gpuSys3D = [math]::Round([math]::Min(100.0, $gpuSys3D), 1)
        $gpuSysVidDec = [math]::Round([math]::Min(100.0, $gpuSysVidDec), 1)

        $vramDedMB = 0.0
        $vramSharedMB = 0.0
        try {
            $mems = Get-CimInstance -CimSession $cim -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -Filter ("Name LIKE '{0}%'" -f $pidPrefix) -ErrorAction SilentlyContinue
            foreach ($m in $mems) {
                $vramDedMB += ([double]$m.DedicatedUsage) / 1MB
                $vramSharedMB += ([double]$m.SharedUsage) / 1MB
            }
        } catch {}
        $vramDedMB = [math]::Round($vramDedMB, 1)
        $vramSharedMB = [math]::Round($vramSharedMB, 1)

        $ts = Get-Date -Format "yyyy-MM-dd HH:mm:ss.fff"
        $line = "{0},{1},{2},{3},{4},{5},{6},{7},{8},{9},{10},{11},{12},{13},{14},{15},{16},{17},{18},{19}" -f `
            $ts, $elapsed, $cpuPct, $privMB, $wsMB, $threads, $handles, `
            $ioReadMBs, $ioReadOps, $ioWriteMBs, $totalReadMB, `
            $netRecvMBs, $netSentMBs, `
            $gpuProc3D, $gpuProcVidDec, $gpuProcCopy, $gpuSys3D, $gpuSysVidDec, `
            $vramDedMB, $vramSharedMB
        $csvWriter.WriteLine($line)

        $row = [pscustomobject]@{
            ElapsedSec     = $elapsed
            CpuPct         = $cpuPct
            PrivateMemMB   = $privMB
            WorkingSetMB   = $wsMB
            Threads        = $threads
            Handles        = $handles
            IoReadMBs      = $ioReadMBs
            IoReadOps      = $ioReadOps
            IoWriteMBs     = $ioWriteMBs
            TotalIoReadMB  = $totalReadMB
            NetRecvMBs     = $netRecvMBs
            NetSentMBs     = $netSentMBs
            GpuProc3DPct   = $gpuProc3D
            GpuProcVidDec  = $gpuProcVidDec
            GpuSys3DPct    = $gpuSys3D
            GpuSysVidDec   = $gpuSysVidDec
            VramDedMB      = $vramDedMB
            VramSharedMB   = $vramSharedMB
        }
        $samples.Add($row)

        Write-Host ("[{0,6:N1}s] CPU:{1,5:N1}% | Priv:{2,6:N1}MB WS:{3,6:N1}MB | Thr:{4,3} Hnd:{5,5} | Read:{6,6:N2}MB/s ({7,5} ops) | Net:{8,6:N2}MB/s | GPU 3D:{9,4:N1}% Vid:{10,4:N1}% VRAM:{11,5:N1}MB" -f `
            $elapsed, $cpuPct, $privMB, $wsMB, $threads, $handles, $ioReadMBs, $ioReadOps, $netRecvMBs, $gpuProc3D, $gpuSysVidDec, $vramDedMB)

        if ($MaxSamples -gt 0 -and $samples.Count -ge $MaxSamples) {
            break
        }

        $loopCost = $sw.Elapsed.TotalSeconds - $loopStart
        $sleepMs = [int][math]::Max(10, ($IntervalSec - $loopCost) * 1000)
        Start-Sleep -Milliseconds $sleepMs
    }
} finally {
    $sw.Stop()
    $csvWriter.Flush()
    $csvWriter.Dispose()
    $cim.Dispose()

    $durationSec = [math]::Round($sw.Elapsed.TotalSeconds, 2)
    $finalReadMB = if ($samples.Count -gt 0) { $samples[$samples.Count - 1].TotalIoReadMB } else { 0.0 }
    if ($null -ne $startTransferBytes -and $null -ne $lastTransferBytes) {
        $finalReadMB = [math]::Round([math]::Max(0.0, ($lastTransferBytes - $startTransferBytes) / 1MB), 2)
    }

    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add("============================================================")
    $lines.Add(("Lumina EXIF Perf Summary - {0}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss")))
    $lines.Add(("Process: {0} (PID {1}) | Logical Cores: {2}" -f $ProcessName, $targetPid, $logicalCores))
    $lines.Add(("Samples: {0} | Duration: {1}s | Interval: {2}s" -f $samples.Count, $durationSec, $IntervalSec))
    $lines.Add(("Cumulative Process Read: {0:N2} MB" -f $finalReadMB))
    $lines.Add(("CSV Log: {0}" -f $csvPath))
    $lines.Add("------------------------------------------------------------")

    if ($samples.Count -gt 0) {
        $metrics = @(
            @{ Label = "CPU (%)";               Vals = @($samples | ForEach-Object { [double]$_.CpuPct }) },
            @{ Label = "Private Memory (MB)";   Vals = @($samples | ForEach-Object { [double]$_.PrivateMemMB }) },
            @{ Label = "Working Set (MB)";      Vals = @($samples | ForEach-Object { [double]$_.WorkingSetMB }) },
            @{ Label = "Threads";               Vals = @($samples | ForEach-Object { [double]$_.Threads }) },
            @{ Label = "Handles";               Vals = @($samples | ForEach-Object { [double]$_.Handles }) },
            @{ Label = "Process Read (MB/s)";   Vals = @($samples | ForEach-Object { [double]$_.IoReadMBs }) },
            @{ Label = "Process Read (Ops/s)";  Vals = @($samples | ForEach-Object { [double]$_.IoReadOps }) },
            @{ Label = "Process Write (MB/s)";  Vals = @($samples | ForEach-Object { [double]$_.IoWriteMBs }) },
            @{ Label = "NIC Recv (MB/s)";       Vals = @($samples | ForEach-Object { [double]$_.NetRecvMBs }) },
            @{ Label = "NIC Sent (MB/s)";       Vals = @($samples | ForEach-Object { [double]$_.NetSentMBs }) },
            @{ Label = "GPU Proc 3D (%)";       Vals = @($samples | ForEach-Object { [double]$_.GpuProc3DPct }) },
            @{ Label = "GPU Sys VidDec (%)";    Vals = @($samples | ForEach-Object { [double]$_.GpuSysVidDec }) },
            @{ Label = "GPU Sys 3D (%)";        Vals = @($samples | ForEach-Object { [double]$_.GpuSys3DPct }) },
            @{ Label = "VRAM Dedicated (MB)";   Vals = @($samples | ForEach-Object { [double]$_.VramDedMB }) },
            @{ Label = "VRAM Shared (MB)";      Vals = @($samples | ForEach-Object { [double]$_.VramSharedMB }) }
        )
        foreach ($m in $metrics) {
            $st = Get-MetricStats -Values $m.Vals
            $lines.Add(("{0,-24} Mean={1,8:N2}   P95={2,8:N2}   Max={3,8:N2}" -f $m.Label, $st.Mean, $st.P95, $st.Max))
        }
    } else {
        $lines.Add("No samples collected.")
    }
    $lines.Add("============================================================")

    [System.IO.File]::WriteAllLines($summaryPath, $lines, $utf8Bom)
    Write-Host ""
    foreach ($l in $lines) {
        Write-Host $l -ForegroundColor Green
    }
}
