#requires -Version 7
<#
.SYNOPSIS
Writes the files that go with a release: latest.yml, SHA256SUMS.txt and the notes for version 4
on Linux and macOS. Run it when dist/ holds the installers of all processors.

.DESCRIPTION
latest.yml has the format of electron-builder 26. electron-updater in version 4 reads it, and so
does crates/nd-core/src/update.rs. Both take the installer from the release with the tag
"v" + version, pick the file with their processor in its name, and compare the SHA-512.
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$dist = Join-Path $root 'dist'

$version = [regex]::Match((Get-Content "$root/Cargo.toml" -Raw), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
# x64 first: electron-updater takes the first one when none matches.
$setups = @('x64', 'arm64' | ForEach-Object { "$dist/Network-Doctor-Setup-$_.exe" } | Where-Object { Test-Path $_ } | Get-Item)
if (-not $setups -or $setups[0].Name -notlike '*x64*') { throw 'dist/ has no x64 installer' }
foreach ($s in $setups) {
    if ($s.VersionInfo.ProductVersion.Trim() -ne $version) { throw "$($s.Name) is not version $version" }
}

function Get-Sha512([IO.FileInfo] $File) {
    [Convert]::ToBase64String([Convert]::FromHexString((Get-FileHash $File -Algorithm SHA512).Hash))
}
$lines = @("version: $version", 'files:')
foreach ($s in $setups) {
    $lines += "  - url: $($s.Name)", "    sha512: $(Get-Sha512 $s)", "    size: $($s.Length)"
}
$lines += "path: $($setups[0].Name)", "sha512: $(Get-Sha512 $setups[0])"
$date = [DateTimeOffset]::FromUnixTimeSeconds([long](git -C $root log -1 --format=%ct))
$lines += "releaseDate: '$($date.UtcDateTime.ToString('yyyy-MM-ddTHH:mm:ss.fffZ'))'"
[IO.File]::WriteAllText("$dist/latest.yml", ($lines -join "`n") + "`n")

# Version 4 on Linux and macOS looks for its own file in every new release and shows an error
# when there is none. These say that 4.2.1 is still the last one for them.
Copy-Item "$root/packaging/legacy/*.yml" $dist

$sums = Get-ChildItem $dist -File | Where-Object Extension -in '.exe', '.zip' | Sort-Object Name |
    ForEach-Object { "$((Get-FileHash $_).Hash.ToLower())  $($_.Name)" }
[IO.File]::WriteAllText("$dist/SHA256SUMS.txt", ($sums -join "`n") + "`n")
Get-Content "$dist/latest.yml", "$dist/SHA256SUMS.txt"
