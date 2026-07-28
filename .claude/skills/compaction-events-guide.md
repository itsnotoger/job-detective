# Accessing Session Compaction Events

## Overview

Claude Code sessions store their full transcript in a JSONL file at:

```
C:\Users\<user>\.claude\projects\<project-slug>\<session-uuid>.jsonl
```

When a session grows large, Claude Code **compacts** the conversation by summarizing earlier turns and storing the summary inline. The compaction events mark boundaries between the compacted summary and the live conversation.

## Finding Compaction Boundaries

Compaction events have `"type": "system"` and `"subtype": "compact_boundary"`. They contain metadata about what was dropped and what was preserved.

### PowerShell

```powershell
$lines = Get-Content "C:\Users\<user>\.claude\projects\<project-slug>\<session-uuid>.jsonl"
Select-String -Path $lines -Pattern '"subtype":\s*"compact_boundary"' | Select-Object LineNumber
```

### Grep (bash)

```bash
grep -n '"subtype": "compact_boundary"' C:\Users\<user>\.claude\projects\<project-slug>\<session-uuid>.jsonl
```

## What Each Compaction Entry Contains

Each compaction entry has:

| Field | Description |
|-------|-------------|
| `compactMetadata.preTokens` | Tokens before compaction |
| `compactMetadata.postTokens` | Tokens after compaction |
| `compactMetadata.cumulativeDroppedTokens` | Total tokens dropped across all compactions |
| `compactMetadata.preservedSegment.anchorUuid` | UUID of the preserved anchor message |
| `compactMetadata.preservedSegment.tailUuid` | UUID of the preserved tail message |

The **preserved segment** (anchorUuid to tailUuid) contains the most recent conversation context that survives compaction.

## Reading Compacted Summaries

Each compaction entry contains a `message.content` field with a summary of the compacted portion. To read it:

### PowerShell

```powershell
$lines = Get-Content "<path>.jsonl"
$line = $lines[$lineNumberMinus1]  # PowerShell is 0-indexed
$json = $line | ConvertFrom-Json
$content = $json.message.content
if ($content -is [System.Array]) {
    $text = $content | ForEach-Object {
        if ($_.type -eq "text") { $_.text }
    } | Out-String
} else {
    $text = $content
}
Write-Output $text
```

### Grep + jq (bash)

```bash
sed -n '<lineNumber>p' <path>.jsonl | jq -r '.message.content[] | select(.type == "text") | .text'
```

## Key UUIDs for Context

- **anchorUuid**: The first message in the preserved segment. Its content often contains the compaction summary.
- **tailUuid**: The last message in the preserved segment.
- **headUuid**: The most recent message at the time of compaction.

To find messages between anchorUuid and tailUuid:

```powershell
$lines = Get-Content "<path>.jsonl"
$start = $null; $end = $null
$idx = 0
foreach ($line in $lines) {
    $json = $line | ConvertFrom-Json
    if ($json.uuid -eq $anchorUuid) { $start = $idx }
    if ($json.uuid -eq $tailUuid) { $end = $idx }
    $idx++
}
# Lines $start to $end are the preserved context
```

## Compaction Triggers

Compaction is triggered automatically when:

1. **Token budget**: The conversation exceeds ~235k pre-tokens
2. **Duration**: The session runs for an extended period (~10-14 hours in observed cases)
3. **Message count**: Hundreds of turns accumulate

## Best Practices

1. **Read compaction summaries first** — they contain the most recent comprehensive state of the conversation.
2. **Check the preserved segment** for the live context at the time of compaction.
3. **The anchorUuid message's content** is often the compaction summary itself — read it before diving into the raw transcript.
4. **Multiple compactions** may exist — read them in order to reconstruct the full conversation history.
5. **The compaction summary** in the anchorUuid message is self-contained and often includes the full session state needed to resume work.
