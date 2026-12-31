param([string]$dir)
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class RM {
  [StructLayout(LayoutKind.Sequential)] public struct UP { public int pid; public System.Runtime.InteropServices.ComTypes.FILETIME t; }
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct PI { public UP p;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=256)] public string app;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=64)] public string svc;
    public int type; public uint status; public uint ts; [MarshalAs(UnmanagedType.Bool)] public bool r; }
  [DllImport("rstrtmgr.dll", CharSet=CharSet.Unicode)] static extern int RmStartSession(out uint h, int f, string k);
  [DllImport("rstrtmgr.dll")] static extern int RmEndSession(uint h);
  [DllImport("rstrtmgr.dll", CharSet=CharSet.Unicode)] static extern int RmRegisterResources(uint h, uint n, string[] f, uint a, IntPtr b, uint c, string[] d);
  [DllImport("rstrtmgr.dll")] static extern int RmGetList(uint h, out uint need, ref uint n, [In,Out] PI[] a, ref uint why);
  public static List<string> Who(string f) { var o = new List<string>(); uint h; RmStartSession(out h, 0, Guid.NewGuid().ToString());
    RmRegisterResources(h, 1, new[]{f}, 0, IntPtr.Zero, 0, null); uint need=0, n=20, why=0; var a = new PI[20];
    int e = RmGetList(h, out need, ref n, a, ref why); for (int i=0;i<n && e==0;i++) o.Add(a[i].p.pid + " " + a[i].app); if (e!=0) o.Add("err " + e); RmEndSession(h); return o; }
}
"@
$left = @(Get-ChildItem -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue)
"left: $($left.Count)"
foreach ($f in $left | Where-Object { -not $_.PSIsContainer } | Select-Object -First 40) {
  $w = [RM]::Who($f.FullName); if ($w.Count) { "held: $($f.FullName.Substring($dir.Length)) by $($w -join ', ')" }
}
$left | Select-Object -First 15 | ForEach-Object { "  " + $_.FullName.Substring($dir.Length) }
Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -like "*$(Split-Path $dir -Leaf)*" } | ForEach-Object { "names it: $($_.ProcessId) $($_.Name) parent $($_.ParentProcessId)" }
Get-Process | Sort-Object CPU -Descending | Select-Object -First 6 | ForEach-Object { "busy: $($_.Id) $($_.Name) $([int]$_.CPU)" }
