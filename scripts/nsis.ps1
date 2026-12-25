# NSIS, the compiler of the installer: https://nsis.sourceforge.io, zlib licence.
# Runs from target/tools and is not installed. Dot source this file.

$NsisVersion = '3.13'
$NsisSha256 = 'ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8'

function Get-Makensis {
    $tools = Join-Path (Split-Path $PSScriptRoot) 'target/tools'
    $exe = Join-Path $tools "nsis-$NsisVersion/makensis.exe"
    if (Test-Path $exe) { return $exe }
    New-Item $tools -ItemType Directory -Force | Out-Null
    $zip = Join-Path $tools 'nsis.zip'
    $url = "https://downloads.sourceforge.net/project/nsis/NSIS%203/$NsisVersion/nsis-$NsisVersion.zip"
    # SourceForge sends browsers to a page with a countdown, and everything else to the file.
    Invoke-WebRequest $url -OutFile $zip -UserAgent 'curl/8' -MaximumRetryCount 5 -RetryIntervalSec 5
    if ((Get-FileHash $zip).Hash -ne $NsisSha256) {
        Remove-Item $zip
        throw 'The NSIS download is not the file we expect'
    }
    Expand-Archive $zip $tools
    Remove-Item $zip
    $exe
}

function Invoke-Makensis([string] $Script, [hashtable] $Defines) {
    $options = foreach ($d in $Defines.GetEnumerator()) { "/D$($d.Key)=$($d.Value)" }
    & (Get-Makensis) /V2 /WX /INPUTCHARSET UTF8 $options $Script | Out-Host
    if ($LASTEXITCODE) { throw 'makensis failed' }
}
