param(
	[Parameter(Mandatory)] [string] $OutDir,
	[ValidateRange(1, [int]::MaxValue)] [int] $Files = 300
)

$ErrorActionPreference = 'Stop'
# NOTE(2026-12-04): Tool results and pasted images make a transcript's last line hundreds of KiB long. A stale probe grows its buffers to read such a line whole, so these sizes straddle the 64 KiB retained buffer and stay under the 1 MiB probe limit.
$lastLineBytes = @(96KB, 384KB, 900KB)
$written = [datetime]::new(2026, 6, 15, 12, 0, 0, [DateTimeKind]::Utc)
$project = Join-Path $OutDir 'projects\large-last-lines'
New-Item -ItemType Directory -Force $project | Out-Null

function Get-Record([string] $session, [int] $index, [string] $text) {
	$message = [ordered]@{
		id = "msg_$session`_$index"
		type = 'message'
		role = 'assistant'
		model = 'claude-sonnet-4-5'
		content = @(@{ type = 'text'; text = $text })
		usage = @{ input_tokens = 12; output_tokens = 34 }
	}
	[ordered]@{
		type = 'assistant'
		sessionId = $session
		requestId = "req_$session`_$index"
		message = $message
		uuid = [guid]::NewGuid().ToString()
		timestamp = $written.AddSeconds($index).ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
	} | ConvertTo-Json -Compress -Depth 6
}

for ($i = 0; $i -lt $Files; $i++) {
	$session = [guid]::NewGuid().ToString()
	$lines = [System.Collections.Generic.List[string]]::new()
	for ($j = 0; $j -lt 20; $j++) { $lines.Add((Get-Record $session $j 'ok')) }
	$lines.Add((Get-Record $session 20 ('x' * $lastLineBytes[$i % $lastLineBytes.Count])))
	$file = Join-Path $project "$session.jsonl"
	[IO.File]::WriteAllText($file, ($lines -join "`n") + "`n")
	(Get-Item $file).LastWriteTimeUtc = $written
}
