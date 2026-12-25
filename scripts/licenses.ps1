#requires -Version 7
<#
.SYNOPSIS
Collects the licences of everything that ends up inside the program into one text file.

.DESCRIPTION
Reads the crates that Cargo.lock names, from the local cargo cache. Build and test
dependencies are left out, because none of their code is shipped.
#>
param(
    [Parameter(Mandatory)] [string] $Target,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

Push-Location $root
try { $json = cargo metadata --locked --format-version 1 --filter-platform $Target } finally { Pop-Location }
if ($LASTEXITCODE) { throw 'cargo metadata failed' }
$meta = $json | ConvertFrom-Json -AsHashtable

$packages = @{}; foreach ($p in $meta.packages) { $packages[$p.id] = $p }
$nodes = @{}; foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$seen = [Collections.Generic.HashSet[string]]::new()
$queue = [Collections.Generic.Queue[string]]::new()
$queue.Enqueue(($meta.packages | Where-Object name -eq 'network-doctor').id)
while ($queue.Count) {
    $id = $queue.Dequeue()
    if (-not $seen.Add($id)) { continue }
    # Macros run while compiling, and so does all they need.
    if ($packages[$id].targets.kind -contains 'proc-macro') { [void]$seen.Remove($id); continue }
    foreach ($d in $nodes[$id].deps) {
        if ($d.dep_kinds.kind -contains $null) { $queue.Enqueue($d.pkg) }
    }
}

# The same text is printed once, with all the crates it covers.
$texts = [ordered]@{}
$without = @()
foreach ($p in $seen | ForEach-Object { $packages[$_] } | Sort-Object { $_.name }, { $_.version }) {
    if ($p.name -in 'network-doctor', 'nd-core') { continue }
    $label = "$($p.name) $($p.version) ($($p.license ?? 'see below'))"
    $folder = Split-Path $p.manifest_path
    $files = @(Get-ChildItem $folder -File | Where-Object Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)')
    if (-not $files -and $folder.Replace('\', '/') -like '*/vendor/gpui/*') {
        $files = @(Get-Item (Join-Path $root 'vendor/gpui/LICENSE-APACHE'))
    }
    if (-not $files) { $without += "$label $($p.repository)".Trim(); continue }
    foreach ($f in $files) {
        $text = (Get-Content $f -Raw).Replace("`r", '').Trim()
        if (-not $texts.Contains($text)) { $texts[$text] = [Collections.Generic.List[string]]::new() }
        $texts[$text].Add($label)
    }
}

$rule = '-' * 78
$parts = @(
    'Network Doctor is free software under the GNU General Public License, version 3 or'
    'later (LICENSE.txt). It contains the work of others, under the licences below.'
    ''
    'The Rust standard library: MIT or Apache-2.0, https://github.com/rust-lang/rust'
)
if ($without) {
    $parts += '', 'These name their licence without shipping its text:', ''
    $parts += $without | ForEach-Object { "  $_" }
}
$font = (Get-Content (Join-Path $root 'crates/nd-app/assets/fonts/OFL.txt') -Raw).Replace("`r", '').Trim()
$parts += '', $rule, 'Atkinson Hyperlegible Next and Mono (fonts)', $rule, '', $font
foreach ($t in $texts.Keys) { $parts += '', $rule, ($texts[$t] -join "`n"), $rule, '', $t }
[IO.File]::WriteAllText($Out, (($parts -join "`n") + "`n").Replace("`n", "`r`n"))
Write-Host "$($seen.Count - 2) crates, $($texts.Count) texts, $($without.Count) without a text"
