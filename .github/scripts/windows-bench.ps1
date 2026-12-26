param(
	[Parameter(Mandatory)] [string] $Name,
	[Parameter(Mandatory)] [string] $Base,
	[Parameter(Mandatory)] [string] $Candidate,
	[Parameter(Mandatory)] [string[]] $Arguments,
	[Parameter(Mandatory)] [string] $ClaudeDir,
	[Parameter(Mandatory)] [string] $CodexDir,
	[Parameter(Mandatory)] [string] $OutDir,
	[ValidateRange(1, [int]::MaxValue)] [int] $Runs = 10,
	[switch] $FreshCopy,
	[string] $StagedDir,
	[string] $SameOutputAs
)

$ErrorActionPreference = 'Stop'
if ($FreshCopy) {
	if (-not $StagedDir) { throw "$Name`: -FreshCopy requires -StagedDir" }
	$status = Get-MpComputerStatus
	if (-not ($status.RealTimeProtectionEnabled -and $status.OnAccessProtectionEnabled)) { throw "$Name`: Defender real-time and on-access protection must both be on" }
}
if (-not ('BenchRun' -as [type])) {
	Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;

public static class BenchRun {
	[StructLayout(LayoutKind.Sequential)]
	struct MemoryCounters {
		public uint Size;
		public uint PageFaultCount;
		public UIntPtr PeakWorkingSetSize;
		public UIntPtr WorkingSetSize;
		public UIntPtr QuotaPeakPagedPoolUsage;
		public UIntPtr QuotaPagedPoolUsage;
		public UIntPtr QuotaPeakNonPagedPoolUsage;
		public UIntPtr QuotaNonPagedPoolUsage;
		public UIntPtr PagefileUsage;
		public UIntPtr PeakPagefileUsage;
	}

	[DllImport("psapi.dll", SetLastError = true)]
	static extern bool GetProcessMemoryInfo(IntPtr process, out MemoryCounters counters, uint size);

	public static double[] Run(string file, string[] arguments, string output) {
		var info = new ProcessStartInfo(file) { UseShellExecute = false, RedirectStandardOutput = true };
		foreach (var argument in arguments) info.ArgumentList.Add(argument);
		var watch = Stopwatch.StartNew();
		using (var process = Process.Start(info)) {
			using (var sink = File.Create(output)) process.StandardOutput.BaseStream.CopyTo(sink);
			process.WaitForExit();
			watch.Stop();
			MemoryCounters counters;
			if (!GetProcessMemoryInfo(process.Handle, out counters, (uint)Marshal.SizeOf(typeof(MemoryCounters)))) throw new Win32Exception();
			return new[] {
				process.ExitCode,
				watch.Elapsed.TotalMilliseconds,
				process.UserProcessorTime.TotalMilliseconds,
				process.PrivilegedProcessorTime.TotalMilliseconds,
				counters.PeakWorkingSetSize.ToUInt64() / 1048576.0,
				counters.PeakPagefileUsage.ToUInt64() / 1048576.0,
			};
		}
	}
}
'@
}

$metrics = [ordered]@{ wall_ms = 1; user_ms = 2; kernel_ms = 3; peak_working_set_mib = 4; peak_commit_mib = 5 }
$binaries = [ordered]@{ base = $Base; candidate = $Candidate }
# NOTE(2026-12-04): The OS file cache may still hold staged data. The first sample can also include scanning the executable.
$phases = if ($FreshCopy) { @('fresh-copy', 'rerun') } else { @('warm') }
$samples = @{}
foreach ($label in $binaries.Keys) {
	foreach ($phase in $phases) { $samples["$label-$phase"] = [System.Collections.Generic.List[double[]]]::new() }
}
$env:CODEX_HOME = $CodexDir
$env:CCUSAGE_TELEMETRY_DISABLED = '1'
# NOTE(2026-12-04): Other agents find their logs under the home, AppData, and XDG directories. Pointing them at an empty directory keeps runner files out of the timings and reports.
$emptyHome = Join-Path $env:RUNNER_TEMP 'bench-home'
New-Item -ItemType Directory -Force $emptyHome | Out-Null
foreach ($variable in 'HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME') { Set-Item "env:$variable" $emptyHome }
$expected = if ($SameOutputAs) {
	(Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $OutDir "$SameOutputAs-output.json")).Hash
}
$saved = $false

function Invoke-Ccusage([string] $binary, [string] $output) {
	$sample = [BenchRun]::Run($binary, $Arguments, $output)
	if ($sample[0] -ne 0) { throw "$Name`: $binary exited with $($sample[0])" }
	$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $output).Hash
	if ($null -eq $script:expected) { $script:expected = $hash }
	if ($hash -ne $script:expected) {
		$reference = if ($SameOutputAs) { $SameOutputAs } else { $Name }
		throw "$Name`: $binary printed a different report from $reference"
	}
	if (-not $script:saved) {
		Copy-Item -LiteralPath $output -Destination (Join-Path $OutDir "$Name-output.json")
		$script:saved = $true
	}
	, $sample
}

if (-not $FreshCopy) {
	$env:CLAUDE_CONFIG_DIR = $ClaudeDir
	foreach ($label in $binaries.Keys) { [void](Invoke-Ccusage $binaries[$label] (Join-Path $env:RUNNER_TEMP "$Name-$label-warmup.json")) }
}
$labels = @($binaries.Keys)
if ($FreshCopy) {
	# NOTE(2026-12-25): The workflow stages fresh copies while protection is inactive, before enabling it. This script requires those copies and leaves Defender settings untouched.
	foreach ($label in $labels) {
		for ($i = 0; $i -lt $Runs; $i++) {
			$copy = Join-Path $StagedDir "$label-$i"
			if (-not (Test-Path -LiteralPath $copy -PathType Container)) { throw "$Name`: missing staged copy $copy" }
		}
	}
}
for ($i = 0; $i -lt $Runs; $i++) {
	$order = if ($i % 2 -eq 0) { $labels } else { $labels[($labels.Count - 1)..0] }
	foreach ($label in $order) {
		$copy = $null
		if ($FreshCopy) {
			$copy = Join-Path $StagedDir "$label-$i"
			$env:CLAUDE_CONFIG_DIR = $copy
		}
		foreach ($phase in $phases) {
			$output = Join-Path $env:RUNNER_TEMP "$Name-$label-$i-$phase.json"
			$samples["$label-$phase"].Add((Invoke-Ccusage $binaries[$label] $output))
		}
		if ($copy) { Remove-Item -LiteralPath $copy -Recurse -Force }
	}
}

function Get-Median([double[]] $values) {
	$sorted = @($values | Sort-Object)
	$middle = [math]::Floor($sorted.Count / 2)
	if ($sorted.Count % 2) { $sorted[$middle] } else { ($sorted[$middle - 1] + $sorted[$middle]) / 2 }
}

# NOTE(2026-12-04): Windows charges CPU time in 15.6 ms ticks, so a median of short runs lands on a tick and swings by 50%. CPU metrics use the mean, which averages the ticks out.
$meanMetrics = @('user_ms', 'kernel_ms')
$results = foreach ($phase in $phases) {
	foreach ($metric in $metrics.Keys) {
		$column = $metrics[$metric]
		$baseSamples = @($samples["base-$phase"] | ForEach-Object { $_[$column] })
		$candidateSamples = @($samples["candidate-$phase"] | ForEach-Object { $_[$column] })
		$summarize = if ($metric -in $meanMetrics) { { param($values) ($values | Measure-Object -Average).Average } } else { { param($values) Get-Median $values } }
		[double] $baseValue = & $summarize $baseSamples
		[double] $candidateValue = & $summarize $candidateSamples
		[pscustomobject]@{
			scenario = $Name
			phase = $phase
			metric = $metric
			statistic = if ($metric -in $meanMetrics) { 'mean' } else { 'median' }
			processors = [Environment]::ProcessorCount
			base = [math]::Round($baseValue, 1)
			candidate = [math]::Round($candidateValue, 1)
			change_pct = if ($baseValue -ne 0) { [math]::Round(($candidateValue - $baseValue) / $baseValue * 100, 1) } elseif ($candidateValue -eq 0) { 0 } else { $null }
			base_samples = $baseSamples
			candidate_samples = $candidateSamples
		}
	}
}
$results | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 (Join-Path $OutDir "$Name.json")
foreach ($result in $results) {
	$change = if ($null -eq $result.change_pct) { 'n/a' } else { "$($result.change_pct)%" }
	$line = "| $($result.scenario) | $($result.processors) | $($result.phase) | $($result.metric) ($($result.statistic)) | $($result.base) | $($result.candidate) | $change |"
	Write-Host "BENCH $line"
	$line | Add-Content $env:GITHUB_STEP_SUMMARY
}
