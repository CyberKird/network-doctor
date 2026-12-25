#requires -Version 7
<#
.SYNOPSIS
Builds the program, its installer and the portable zip into dist/.

.DESCRIPTION
The same commit with the same toolchain gives the same files: times come from the commit, and
paths of this computer do not end up in the program. The only download is NSIS, checked against
its SHA-256 and kept in target/tools. Nothing is installed on this computer.

.EXAMPLE
pwsh scripts/package.ps1
pwsh scripts/manifest.ps1
#>
param(
    [ValidateSet('x64', 'arm64')] [string] $Arch = 'x64',
    # A program that is already built, to work on the installer without compiling.
    [string] $Exe
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
. (Join-Path $PSScriptRoot 'nsis.ps1')

$version = [regex]::Match((Get-Content "$root/Cargo.toml" -Raw), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
if (-not $version) { throw 'No version in Cargo.toml' }
if ((Get-Content "$root/crates/nd-app/resources/app.rc" -Raw) -notmatch "`"ProductVersion`", `"$([regex]::Escape($version))`"") {
    throw "crates/nd-app/resources/app.rc does not say $version"
}
# The shortcuts must carry the same id that the app gives itself when it starts.
$appId = [regex]::Match((Get-Content "$root/crates/nd-app/src/app.rs" -Raw), 'set_app_identity\("([^"]+)"').Groups[1].Value
if (-not $appId) { throw 'No set_app_identity in crates/nd-app/src/app.rs' }

$epoch = git -C $root log -1 --format=%ct
if ($LASTEXITCODE) { throw 'Not a git checkout' }
$env:SOURCE_DATE_EPOCH = $epoch
$date = [DateTimeOffset]::FromUnixTimeSeconds([long]$epoch)
$triple = @{ x64 = 'x86_64-pc-windows-msvc'; arm64 = 'aarch64-pc-windows-msvc' }[$Arch]

if (-not $Exe) {
    $cargoHome = $env:CARGO_HOME ?? (Join-Path $HOME '.cargo')
    $rustHome = rustc --print sysroot
    # With the C runtime inside, the program starts on a Windows without the Visual C++ package.
    $flags = @(
        '-Ctarget-feature=+crt-static', '-Clink-arg=/Brepro'
        "--remap-path-prefix=$HOME=home", "--remap-path-prefix=$cargoHome=cargo"
        "--remap-path-prefix=$rustHome=rust", "--remap-path-prefix=$root=network-doctor"
    )
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
    # The C parts of the TLS library write their source path into the program (__FILE__), which the
    # Rust remapping does not reach. Their compiler sometimes sees the short (8.3) form of the path.
    $short = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($cargoHome).ShortPath
    $trim = $cargoHome, $short | Select-Object -Unique | ForEach-Object { "/d1trimfile:$_\" }
    $cflags = "CFLAGS_$($triple.Replace('-', '_'))"
    Set-Item "Env:$cflags" ($trim -join ' ')
    Push-Location $root
    try {
        cargo build --release --locked --package network-doctor --target $triple
        if ($LASTEXITCODE) { throw 'cargo build failed' }
        $folder = (cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    } finally {
        Pop-Location
        Remove-Item Env:CARGO_ENCODED_RUSTFLAGS
        Remove-Item "Env:$cflags"
    }
    $Exe = Join-Path $folder "$triple/release/network-doctor.exe"

    $bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Exe))
    if ($bytes -match '(?i)vcruntime\d+(_\d)?\.dll') { throw 'The program needs the Visual C++ package' }
    foreach ($path in $HOME, $HOME.Replace('\', '/')) {
        if ($bytes.Contains($path, 'OrdinalIgnoreCase')) { throw "The program contains the path $path" }
    }
}

$dist = Join-Path $root 'dist'
$stage = Join-Path $root "target/stage-$Arch"
Remove-Item $stage -Recurse -Force -ErrorAction Ignore
New-Item $dist, $stage -ItemType Directory -Force | Out-Null
Copy-Item $Exe "$stage/network-doctor.exe"
$licence = (Get-Content "$root/LICENSE" -Raw).Replace("`r", '').Replace("`n", "`r`n")
[IO.File]::WriteAllText("$stage/LICENSE.txt", $licence)
& "$PSScriptRoot/licenses.ps1" -Target $triple -Out "$stage/THIRD-PARTY.txt"

# No version in the names, so that a link to releases/latest/download/... stays good.
$setup = Join-Path $dist "Network-Doctor-Setup-$Arch.exe"
Invoke-Makensis "$root/packaging/windows/installer.nsi" @{
    VERSION = $version; ARCH = $Arch; SOURCE = $stage; OUT = $setup; APP_ID = $appId
}

$portable = Join-Path $dist "Network-Doctor-Portable-$Arch.zip"
Remove-Item $portable -ErrorAction Ignore
$zip = [IO.Compression.ZipFile]::Open($portable, 'Create')
try {
    $files = [ordered]@{
        'Network Doctor.exe' = 'network-doctor.exe'; 'LICENSE.txt' = 'LICENSE.txt'; 'THIRD-PARTY.txt' = 'THIRD-PARTY.txt'
    }
    foreach ($file in $files.GetEnumerator()) {
        $entry = $zip.CreateEntry($file.Key, 'SmallestSize')
        $entry.LastWriteTime = $date
        $stream = $entry.Open()
        $stream.Write([IO.File]::ReadAllBytes("$stage/$($file.Value)"))
        $stream.Dispose()
    }
} finally { $zip.Dispose() }
Remove-Item $stage -Recurse -Force
Get-Item $setup, $portable | Select-Object Name, Length
