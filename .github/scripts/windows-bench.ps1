param(
	[Parameter(Mandatory)] [string] $Name,
	[Parameter(Mandatory)] [string] $Base,
	[Parameter(Mandatory)] [string] $Candidate,
	[Parameter(Mandatory)] [string[]] $Arguments,
	[Parameter(Mandatory)] [string] $ClaudeDir,
	[Parameter(Mandatory)] [string] $CodexDir,
	[Parameter(Mandatory)] [string] $OutDir,
	[ValidateRange(1, [int]::MaxValue)] [int] $Runs = 10,
	[switch] $FreshCopy
)

$ErrorActionPreference = 'Stop'
$binaries = [ordered]@{ base = $Base; candidate = $Candidate }
# NOTE(2026-12-04): A fresh copy hands Defender files it has not scanned yet, but the OS file cache may still hold their data. `fresh-copy` times the first scan rather than a cold disk.
$phases = if ($FreshCopy) { @('fresh-copy', 'rerun') } else { @('warm') }
$samples = @{}
foreach ($label in $binaries.Keys) {
	foreach ($phase in $phases) { $samples["$label-$phase"] = [System.Collections.Generic.List[double]]::new() }
}
$env:CODEX_HOME = $CodexDir
$env:CCUSAGE_TELEMETRY_DISABLED = '1'
$expected = $null

function Invoke-Ccusage([string] $binary, [string] $output) {
	$elapsed = Measure-Command {
		$script:process = Start-Process -FilePath $binary -ArgumentList $Arguments -Wait -PassThru -NoNewWindow -RedirectStandardOutput $output
	}
	if ($script:process.ExitCode -ne 0) { throw "$Name`: $binary exited with $($script:process.ExitCode)" }
	$hash = (Get-FileHash -Algorithm SHA256 $output).Hash
	if ($null -eq $script:expected) {
		$script:expected = $hash
		Copy-Item $output (Join-Path $OutDir "$Name-output.json")
	}
	if ($hash -ne $script:expected) { throw "$Name`: $binary printed a different report" }
	$elapsed.TotalMilliseconds
}

if (-not $FreshCopy) {
	$env:CLAUDE_CONFIG_DIR = $ClaudeDir
	foreach ($label in $binaries.Keys) { [void](Invoke-Ccusage $binaries[$label] (Join-Path $env:RUNNER_TEMP "$Name-$label-warmup.json")) }
}
$labels = @($binaries.Keys)
for ($i = 0; $i -lt $Runs; $i++) {
	$order = if ($i % 2 -eq 0) { $labels } else { $labels[($labels.Count - 1)..0] }
	foreach ($label in $order) {
		$copy = $null
		if ($FreshCopy) {
			$copy = Join-Path $env:RUNNER_TEMP "$Name-$label-$i"
			Copy-Item -Recurse -Path $ClaudeDir -Destination $copy
			Get-ChildItem -Recurse -File $copy | ForEach-Object { $_.CreationTime = $_.LastWriteTime }
			$env:CLAUDE_CONFIG_DIR = $copy
		}
		foreach ($phase in $phases) {
			$output = Join-Path $env:RUNNER_TEMP "$Name-$label-$i-$phase.json"
			$samples["$label-$phase"].Add((Invoke-Ccusage $binaries[$label] $output))
		}
		if ($copy) { Remove-Item -Recurse -Force $copy }
	}
}

function Get-Median([double[]] $values) {
	$sorted = @($values | Sort-Object)
	$middle = [math]::Floor($sorted.Count / 2)
	if ($sorted.Count % 2) { $sorted[$middle] } else { ($sorted[$middle - 1] + $sorted[$middle]) / 2 }
}

$results = foreach ($phase in $phases) {
	$base = Get-Median $samples["base-$phase"]
	$candidate = Get-Median $samples["candidate-$phase"]
	[pscustomobject]@{
		scenario = $Name
		phase = $phase
		base_median_ms = [math]::Round($base, 1)
		candidate_median_ms = [math]::Round($candidate, 1)
		change_pct = [math]::Round(($candidate - $base) / $base * 100, 1)
		base_samples_ms = @($samples["base-$phase"])
		candidate_samples_ms = @($samples["candidate-$phase"])
	}
}
$results | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 (Join-Path $OutDir "$Name.json")
foreach ($result in $results) {
	$line = "| $($result.scenario) | $($result.phase) | $($result.base_median_ms) | $($result.candidate_median_ms) | $($result.change_pct)% |"
	Write-Host "BENCH $line"
	$line | Add-Content $env:GITHUB_STEP_SUMMARY
}
