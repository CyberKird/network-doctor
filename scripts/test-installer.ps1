#requires -Version 7
<#
.SYNOPSIS
Installs, updates and removes a stand-in with the real installer script.

.DESCRIPTION
The stand-in has its own name, ids and folders, so an installed Network Doctor is never touched.
Everything runs on a desktop of its own: no window shows up and nothing takes the focus.
What the tests make is removed at the end, also when one fails.

.PARAMETER Version4
Optional: an installer made by electron-builder with the appId and productName below, to test
the real change from version 4. docs/releasing.md says how to make one.
#>
param([string] $Version4, [switch] $Keep)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
. "$PSScriptRoot/nsis.ps1"

$name = 'ND Setup Test'
# UUIDv5 of com.cyberkird.ndsetuptest, as electron-builder makes it.
$guid = 'cac09acb-d55b-55a7-8ae6-a7b7653a780c'
$appId = 'com.cyberkird.ndsetuptest'
$work = Join-Path $env:TEMP 'nd-setup-test'
$folder = Join-Path $env:LOCALAPPDATA "Programs/$name".Replace('/', '\')
$exe = "$folder\$name.exe"
$appKey = "HKCU:\Software\$guid"
$machineKey = "HKCU:\Software\$guid-machine"
$entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$guid"
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startLink = Join-Path ([Environment]::GetFolderPath('Programs')) "$name.lnk"
$deskLink = Join-Path ([Environment]::GetFolderPath('Desktop')) "$name.lnk"
$data = "$env:APPDATA\NdSetupTest"
$oldData = "$env:APPDATA\nd-setup-test"
$cache = "$env:LOCALAPPDATA\nd-setup-test-updater"
$download = Join-Path $env:TEMP 'nd-setup-test-update'

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Hidden
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct STARTUPINFO {
        public int cb; public string r1, desktop, title;
        public int x, y, cx, cy, cc, ccy, fill, flags; public short show, r2;
        public IntPtr r3, i, o, e;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct PROCESS_INFORMATION { public IntPtr process, thread; public int pid, tid; }

    [DllImport("user32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktopW(string name, IntPtr a, IntPtr b, int flags, uint access, IntPtr c);
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string app, StringBuilder line, IntPtr a, IntPtr b, bool inherit,
        int flags, IntPtr env, string dir, ref STARTUPINFO start, out PROCESS_INFORMATION info);
    [DllImport("advapi32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessAsUserW(IntPtr token, string app, StringBuilder line, IntPtr a, IntPtr b, bool inherit,
        int flags, IntPtr env, string dir, ref STARTUPINFO start, out PROCESS_INFORMATION info);
    [DllImport("advapi32", SetLastError = true)]
    static extern bool SaferCreateLevel(int scope, int level, int flags, out IntPtr handle, IntPtr r);
    [DllImport("advapi32", SetLastError = true)]
    static extern bool SaferComputeTokenFromLevel(IntPtr level, IntPtr from, out IntPtr token, int flags, IntPtr r);
    [DllImport("kernel32")] static extern int WaitForSingleObject(IntPtr h, int ms);
    [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr h, out int code);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);

    static readonly IntPtr desktop = CreateDesktopW("NdSetupTest", IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero);

    static IntPtr UserToken() {
        IntPtr level, token;
        if (!SaferCreateLevel(2, 0x20000, 1, out level, IntPtr.Zero) // user scope, normal user
            || !SaferComputeTokenFromLevel(level, IntPtr.Zero, out token, 0, IntPtr.Zero)) throw new Win32Exception();
        return token;
    }

    // The exit code, or -1000 when it still runs after the given time. 0 does not wait.
    // Without administrator rights, like most people run it, unless told otherwise.
    public static int Run(string line, int ms, bool admin = false) {
        if (desktop == IntPtr.Zero) throw new Win32Exception();
        var start = new STARTUPINFO { desktop = "NdSetupTest" };
        start.cb = Marshal.SizeOf(start);
        PROCESS_INFORMATION info;
        var text = new StringBuilder(line);
        if (!(admin
            ? CreateProcessW(null, text, IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, null, ref start, out info)
            : CreateProcessAsUserW(UserToken(), null, text, IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, null, ref start, out info)))
            throw new Win32Exception();
        int code = -1000;
        if (WaitForSingleObject(info.process, ms) == 0) GetExitCodeProcess(info.process, out code);
        CloseHandle(info.process); CloseHandle(info.thread);
        return code;
    }
}
'@

function Test([string] $What, [bool] $Good) {
    if (-not $Good) { throw "FAILED: $What" }
    Write-Host "  ok  $What"
}
function Get-App { @(Get-Process $name -ErrorAction Ignore | Where-Object Path -eq $exe) }
function Wait-App([int] $Count) {
    foreach ($i in 1..40) { if ((Get-App).Count -eq $Count) { return $true }; Start-Sleep -Milliseconds 250 }
    $false
}
function Start-App { [void][Hidden]::Run("`"$exe`"", 0); Test 'the app runs' (Wait-App 1) }
function Get-LinkId([string] $Path) {
    $item = (New-Object -ComObject Shell.Application).Namespace((Split-Path $Path)).ParseName((Split-Path $Path -Leaf))
    $item.ExtendedProperty('System.AppUserModel.ID')
}
function Get-LinkTarget([string] $Path) { (New-Object -ComObject WScript.Shell).CreateShortcut($Path).TargetPath }
function New-Setup([string] $Version) {
    $out = "$work\setup-$Version.exe"
    Invoke-Makensis "$root/packaging/windows/installer.nsi" @{
        VERSION = $Version; ARCH = 'x64'; SOURCE = "$work\stage"; OUT = $out; APP_ID = $appId
        PRODUCT = $name; GUID = $guid; DATA_FOLDER = 'NdSetupTest'; OLD_DATA_FOLDER = 'nd-setup-test'
        OLD_UPDATER_FOLDER = 'nd-setup-test-updater'; UPDATE_FOLDER = 'nd-setup-test-update'
        MACHINE_ROOT = 'HKCU'; MACHINE_GUID = "$guid-machine"; MACHINE_VERB = 'open'
    }
    $out
}
function Clear-All {
    Get-Process $name -ErrorAction Ignore | Where-Object Path -like "*\$name\*" | Stop-Process -Force
    Start-Sleep -Milliseconds 300
    Remove-Item $folder, $startLink, $deskLink, $data, $oldData, $cache, $download -Recurse -Force -ErrorAction Ignore
    Remove-Item $appKey, $machineKey, $entry, "HKCU:\Software\Classes\AppUserModelId\$appId" -Recurse -Force -ErrorAction Ignore
    Remove-ItemProperty $run $name -ErrorAction Ignore
    if (-not $Keep) { Remove-Item $work -Recurse -Force -ErrorAction Ignore }
}

try {
    Clear-All
    New-Item "$work\stage" -ItemType Directory -Force | Out-Null
    $csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
    & $csc /nologo /target:winexe /r:System.Windows.Forms.dll "/out:$work\stage\network-doctor.exe" "$root\packaging\windows\TestApp.cs"
    if ($LASTEXITCODE) { throw 'csc failed' }
    'licence' | Set-Content "$work\stage\LICENSE.txt"
    'others' | Set-Content "$work\stage\THIRD-PARTY.txt"
    $first = New-Setup '5.0.0'
    $second = New-Setup '5.0.1'

    Write-Host 'The same input gives the same installer'
    $hash = (Get-FileHash $first).Hash
    Start-Sleep 2
    Test 'built twice' ((Get-FileHash (New-Setup '5.0.0')).Hash -eq $hash)

    Write-Host 'First install, silent'
    Test 'exit code 0' ([Hidden]::Run("`"$first`" /S", 60000) -eq 0)
    Test 'program and licences' ((Test-Path $exe) -and (Test-Path "$folder\LICENSE.txt") -and (Test-Path "$folder\THIRD-PARTY.txt"))
    Test 'entry in the list of apps' ((Get-ItemProperty $entry).DisplayVersion -eq '5.0.0')
    Test 'shortcuts' ((Get-LinkTarget $startLink) -eq $exe -and (Get-LinkTarget $deskLink) -eq $exe)
    Test 'shortcuts carry the app id' ((Get-LinkId $startLink) -eq $appId -and (Get-LinkId $deskLink) -eq $appId)
    Test 'not started without being asked' ((Get-App).Count -eq 0)

    Write-Host 'Update while the app runs, as electron-updater and nd-core start it'
    New-Item $data, $download -ItemType Directory -Force | Out-Null
    '{"theme":"dark"}' | Set-Content "$data\settings.json"
    Remove-Item $deskLink
    # A fresh Windows, like a build runner, has no Run key until something starts with it.
    if (-not (Test-Path $run)) { New-Item $run -Force | Out-Null }
    Set-ItemProperty $run $name "`"$exe`" --tray"
    Start-App
    $before = (Get-App).Id
    Copy-Item $second "$download\setup.exe"
    Test 'exit code 0' ([Hidden]::Run("`"$download\setup.exe`"", 60000) -eq 0)
    Test 'new version' ((Get-ItemProperty $entry).DisplayVersion -eq '5.0.1')
    Test 'the app was replaced and runs again' ((Wait-App 1) -and (Get-App).Id -ne $before)
    Test 'a deleted shortcut stays deleted' (-not (Test-Path $deskLink) -and (Test-Path $startLink))
    Test 'settings and autostart are kept' ((Test-Path "$data\settings.json") -and (Get-ItemProperty $run).$name)

    Write-Host 'Silent update with --force-run'
    Test 'exit code 0' ([Hidden]::Run("`"$first`" --updated /S --force-run", 60000) -eq 0)
    Test 'the app runs again' (Wait-App 1)

    Write-Host 'Version 4 for all users'
    New-Item "$work\machine" -ItemType Directory -Force | Out-Null
    Copy-Item "$work\stage\network-doctor.exe" "$work\machine\Uninstall $name.exe"
    "Software\$guid-machine" | Set-Content "$work\machine\key.txt"
    New-Item $machineKey -Force | Set-ItemProperty -Name InstallLocation -Value "$work\machine"
    Test 'silent leaves it alone' ([Hidden]::Run("`"$second`" --updated /S", 60000) -eq 0 -and (Test-Path $machineKey))
    if ([Environment]::IsPrivilegedProcess) {
        Test 'an administrator removes it' ([Hidden]::Run("`"$second`" --updated /S", 60000, $true) -eq 0 -and -not (Test-Path $machineKey))
    }

    Write-Host 'Uninstall while the app runs'
    Start-App
    Test 'exit code 0' ([Hidden]::Run("`"$folder\Uninstall $name.exe`" /S _?=$folder", 60000) -eq 0)
    Test 'program, shortcuts, registry and autostart are gone' (
        -not (Test-Path $exe) -and -not (Test-Path $startLink) -and -not (Test-Path $entry) -and
        -not (Test-Path $appKey) -and -not (Get-ItemProperty $run).$name)
    Test 'settings are kept' (Test-Path "$data\settings.json")

    Write-Host 'Uninstall like Windows does it, with the data'
    Test 'installed again' ([Hidden]::Run("`"$first`" /S --no-desktop-shortcut", 60000) -eq 0 -and -not (Test-Path $deskLink))
    'mine' | Set-Content "$folder\notes.txt"
    [void][Hidden]::Run("$((Get-ItemProperty $entry).QuietUninstallString) --delete-app-data", 60000)
    foreach ($i in 1..40) { if (-not (Test-Path $data)) { break }; Start-Sleep -Milliseconds 250 }
    Test 'settings are gone' (-not (Test-Path $data))
    Test 'a file that is not ours stays' ((Get-ChildItem $folder).Name -eq 'notes.txt')
    Remove-Item $folder -Recurse

    Write-Host 'Another folder, with a space'
    Test 'exit code 0' ([Hidden]::Run("`"$first`" /S /D=$work\other place\$name", 60000) -eq 0)
    Test 'installed there' (Test-Path "$work\other place\$name\$name.exe")
    Test 'moves when asked' ([Hidden]::Run("`"$second`" /S /D=$folder", 60000) -eq 0 -and (Test-Path $exe) -and
        -not (Test-Path "$work\other place\$name"))
    Test 'removed' ([Hidden]::Run("`"$folder\Uninstall $name.exe`" /S _?=$folder", 60000) -eq 0)
    Remove-Item $folder -Recurse -ErrorAction Ignore

    if ($Version4) {
        Write-Host 'Change from version 4'
        Test 'version 4 is installed' ([Hidden]::Run("`"$Version4`" /S /currentuser", 120000) -eq 0 -and
            (Test-Path "$folder\resources\app.asar") -and (Test-Path $deskLink))
        New-Item $oldData, "$cache\pending" -ItemType Directory -Force | Out-Null
        '{"theme":"light"}' | Set-Content "$oldData\settings.json"
        'old' | Set-Content "$cache\installer.exe"
        Copy-Item $first "$cache\pending\setup.exe"
        Remove-Item $deskLink
        Start-App
        Test 'exit code 0' ([Hidden]::Run("`"$cache\pending\setup.exe`" --updated --force-run", 120000) -eq 0)
        Test 'version 4 is gone' (-not (Test-Path "$folder\resources") -and -not (Test-Path "$folder\locales"))
        Test 'one entry, the new version' ((Get-ItemProperty $entry).DisplayVersion -eq '5.0.0')
        Test 'the new app runs' (Wait-App 1)
        Test 'its settings are still there to migrate' (Test-Path "$oldData\settings.json")
        Test 'shortcuts: one kept, one still deleted' ((Get-LinkId $startLink) -eq $appId -and -not (Test-Path $deskLink))
        Test 'the update cache is cleaned' (-not (Test-Path "$cache\installer.exe"))
        Test 'removed' ([Hidden]::Run("`"$folder\Uninstall $name.exe`" /S _?=$folder", 60000) -eq 0)
    }
    Write-Host 'All good'
} finally {
    Clear-All
}
