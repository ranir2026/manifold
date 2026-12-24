# Puts Manifold in the Start menu. The shortcut carries the app id that the window and its
# notifications use, so Windows treats a pinned icon and the open window as one app.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class Shortcut {
  [ComImport, Guid("00021401-0000-0000-C000-000000000046")] class Link {}
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
  interface IShellLinkW {
    void GetPath(IntPtr f, int n, IntPtr d, uint fl); void GetIDList(out IntPtr p); void SetIDList(IntPtr p);
    void GetDescription(IntPtr s, int n); void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetWorkingDirectory(IntPtr s, int n); void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetArguments(IntPtr s, int n); void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetHotkey(out short k); void SetHotkey(short k); void GetShowCmd(out int c); void SetShowCmd(int c);
    void GetIconLocation(IntPtr s, int n, out int i); void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string s, int i);
    void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string s, uint r); void Resolve(IntPtr h, uint f);
    void SetPath([MarshalAs(UnmanagedType.LPWStr)] string s);
  }
  [StructLayout(LayoutKind.Sequential, Pack = 4)] struct Key { public Guid fmt; public uint pid; }
  [StructLayout(LayoutKind.Sequential)] struct Var { public ushort vt, a, b, c; public IntPtr p, q; }
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99")]
  interface IPropertyStore {
    void GetCount(out uint n); void GetAt(uint i, out Key k); void GetValue(ref Key k, out Var v);
    void SetValue(ref Key k, ref Var v); void Commit();
  }
  static Key AppId = new Key { fmt = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 5 };
  public static void Create(string file, string exe, string dir, string about, string id) {
    var l = (IShellLinkW)new Link();
    l.SetPath(exe); l.SetWorkingDirectory(dir); l.SetDescription(about); l.SetIconLocation(exe, 0);
    var v = new Var { vt = 31, p = Marshal.StringToCoTaskMemUni(id) };
    var s = (IPropertyStore)l; s.SetValue(ref AppId, ref v); s.Commit();
    Marshal.FreeCoTaskMem(v.p);
    ((IPersistFile)l).Save(file, true);
  }
}
'@
$file = Join-Path ([Environment]::GetFolderPath('Programs')) 'Manifold.lnk'
[Shortcut]::Create($file, $Exe, $env:USERPROFILE, 'Run several Claude sessions side by side', 'Manifold.App')
"Start menu: $file -> $Exe"
