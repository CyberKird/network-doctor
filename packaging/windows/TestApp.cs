// Stands in for the real program in scripts/test-installer.ps1: a hidden window that stays open
// and closes when Windows, or the Restart Manager, asks it to.
//   (no arguments)   runs
//   /S /allusers ... plays the uninstaller of an old version for all users: deletes the registry
//                    key named in key.txt next to it, a moment after it returned
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

class App : Form
{
    protected override void SetVisibleCore(bool value)
    {
        if (!IsHandleCreated) CreateHandle();
        base.SetVisibleCore(false);
    }

    // Like the real one, which leaves the message loop here.
    protected override void WndProc(ref Message m)
    {
        if (m.Msg == 0x16 && m.WParam != IntPtr.Zero) Environment.Exit(0);
        base.WndProc(ref m);
    }

    static void Main(string[] args)
    {
        string here = AppDomain.CurrentDomain.BaseDirectory;
        if (args.Length > 1 && args[1] == "/allusers")
        {
            Process.Start(new ProcessStartInfo(Application.ExecutablePath, "remove") { UseShellExecute = false });
            return;
        }
        if (args.Length > 0 && args[0] == "remove")
        {
            Thread.Sleep(1500);
            Registry.CurrentUser.DeleteSubKeyTree(File.ReadAllText(Path.Combine(here, "key.txt")).Trim(), false);
            return;
        }
        Application.Run(new App());
    }
}
