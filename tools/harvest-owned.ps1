# Reads logs\play.log for the add-on (durable) store ids the title asked about,
# and puts them in options.ini's owned_addons. Run this AFTER a play session.
#
#   .\harvest-owned.ps1          just list what the title asked, change nothing
#   .\harvest-owned.ps1 -apply   write them into options.ini (backs the file up first)
#
# Only ids the title itself asked for are ever listed: nothing is invented, and
# nothing is added that your copy never probed.
param([switch]$Apply)

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$log  = Join-Path $here 'logs\play.log'
$ini  = Join-Path $here 'options.ini'

if (-not (Test-Path $log)) { throw "no log at ${log} - play once first" }
$text = Get-Content -Raw -LiteralPath $log
# The log is colourised: escape sequences sit inside `name=value`, so take them out first.
$text = $text -replace ([char]27 + '\[[0-9;]*m'), ''

$found = [ordered]@{}
foreach ($m in [regex]::Matches($text, 'store: durable licence asked[^\r\n]*?store_id=([A-Za-z0-9]+)[^\r\n]*?owned=(true|false)')) {
    $found[$m.Groups[1].Value.ToUpperInvariant()] = $m.Groups[2].Value -eq 'true'
}
if ($found.Count -eq 0) {
    Write-Host 'The title asked about no add-on in this log. Play long enough to'
    Write-Host 'reach whatever shows the upgrade, then run this again.'
    exit 1
}

Write-Host "the title asked about $($found.Count) add-on id(s):"
foreach ($id in $found.Keys) {
    $state = if ($found[$id]) { 'owned (already in owned_addons)' } else { 'answered NOT owned: name it in options.ini if you bought it' }
    Write-Host ("  {0}  {1}" -f $id, $state)
}

$add = @($found.Keys | Where-Object { -not $found[$_] })
if ($add.Count -eq 0) { Write-Host 'nothing to add: every id asked is already named.'; exit 0 }
if (-not $Apply) { Write-Host "dry run: pass -apply to add $($add -join ', ')"; exit 0 }

$t = Get-Content -Raw -LiteralPath $ini
if ($t -notmatch '(?m)^owned_addons[ \t]*=[ \t]*(.*)$') { throw "$ini has no owned_addons line" }
$now = $Matches[1].Trim()
$all = @(@($now -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ }) + $add | Select-Object -Unique)
Copy-Item -LiteralPath $ini "$ini.bak" -Force
$new = 'owned_addons = ' + ($all -join ', ')
$t = [regex]::Replace($t, '(?m)^owned_addons[ \t]*=[ \t]*.*$', $new)
Set-Content -LiteralPath $ini -Value $t -NoNewline
Write-Host "wrote: $new  (old options.ini kept as options.ini.bak)"
