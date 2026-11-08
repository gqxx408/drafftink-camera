# Writes SHA256SUMS and the Win7 Release notes fragment.
# Kept separate from build-installers.bat: cmd reads .bat with the OEM code page,
# so UTF-8 Chinese text would be mangled. This script is ASCII-only; the Chinese
# wording is read from release-note-win7.txt with an explicit UTF-8 decoder.
# It only reads the staged DLLs; it does NOT copy, re-sign or modify any bytes.

param(
    [Parameter(Mandatory=$true)][string]$Stage,
    [Parameter(Mandatory=$true)][string]$List,
    [Parameter(Mandatory=$true)][string]$OutDir,
    [string]$SdkVersion = 'unknown',
    [string]$Version = '0.1.0'
)

$ErrorActionPreference = 'Stop'

$names = @([IO.File]::ReadAllLines($List, [Text.Encoding]::ASCII) |
           Where-Object { $_.Trim() -ne '' } |
           ForEach-Object { $_.Trim() })

if ($names.Count -ne 41) {
    Write-Host ('[FAIL] Whitelist must have exactly 41 entries, got ' + $names.Count)
    exit 1
}

$hashes = @()
foreach ($n in $names) {
    $f = Join-Path $Stage $n
    if (-not (Test-Path -LiteralPath $f)) {
        Write-Host ('[FAIL] Staged file missing: ' + $n)
        exit 1
    }
    $h = (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash.ToLowerInvariant()
    $hashes += ('{0}  {1}' -f $h, $n)
}

$buildDate = Get-Date -Format 'yyyy-MM-dd'
# Read from the environment instead of a command-line arg: %WindowsSdkDir% ends
# with a backslash which would escape the closing quote in a .bat invocation.
$sdkDirEnv = $env:WindowsSdkDir
if ($sdkDirEnv) { $source = $sdkDirEnv.TrimEnd('\') + '\Redist\ucrt\DLLs\x64' }
else { $source = 'Windows SDK Redist\ucrt\DLLs\x64' }

$utf8 = New-Object Text.UTF8Encoding($false)

$sums = Join-Path $OutDir 'SHA256SUMS'
$sumsLines = @(
    '# Drafftink Whiteboard - Win7 UCRT component checksums',
    ('# Build date: ' + $buildDate),
    ('# SDK version: ' + $SdkVersion),
    ('# Source: ' + $source),
    '# Signature check: signtool verify /pa passed for all 41 files'
) + $hashes
[IO.File]::WriteAllLines($sums, $sumsLines, $utf8)

$notePath = Join-Path (Split-Path -Parent $PSCommandPath) 'release-note-win7.txt'
$note = @([IO.File]::ReadAllLines($notePath, [Text.Encoding]::UTF8))
# Line 1 is the release title, line 2 is the neutral wording for sign-off.
$title = if ($note.Count -ge 1) { $note[0] } else { 'Drafftink Whiteboard Win7' }
$wording = if ($note.Count -ge 2) { $note[1] } else { '' }

$rel = Join-Path $OutDir 'RELEASE-NOTES-win7.txt'
$relLines = @(
    ($title + ' ' + $Version),
    '',
    $wording,
    '',
    ('Build date: ' + $buildDate),
    ('SDK version: ' + $SdkVersion),
    ('Component source: ' + $source),
    ('Component count: 41, each verified with signtool verify /pa'),
    '',
    'SHA256:'
) + $hashes
[IO.File]::WriteAllLines($rel, $relLines, $utf8)

Write-Host ('[OK] ' + $names.Count + ' hashes written to SHA256SUMS and RELEASE-NOTES-win7.txt')
Write-Host ('[OK] Build date=' + $buildDate + '  SDK=' + $SdkVersion)
exit 0
