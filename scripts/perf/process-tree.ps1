if (-not ('OverlayPerf.ProcessTree' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace OverlayPerf {
    public static class ProcessTree {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct Entry {
            public uint Size, Usage, Id;
            public IntPtr Heap;
            public uint ModuleId, Threads, ParentId;
            public int Priority;
            public uint Flags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
            public string Name;
        }

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint processId);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool Process32First(IntPtr snapshot, ref Entry entry);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool Process32Next(IntPtr snapshot, ref Entry entry);
        [DllImport("kernel32.dll")]
        private static extern bool CloseHandle(IntPtr handle);

        public static int[] WebViewChildren(int root) {
            IntPtr snapshot = CreateToolhelp32Snapshot(2, 0);
            if (snapshot == new IntPtr(-1)) throw new Win32Exception();
            var entries = new Dictionary<uint, Entry>();
            try {
                var entry = new Entry { Size = (uint)Marshal.SizeOf(typeof(Entry)) };
                if (!Process32First(snapshot, ref entry)) throw new Win32Exception();
                do { entries.Add(entry.Id, entry); } while (Process32Next(snapshot, ref entry));
                if (Marshal.GetLastWin32Error() != 18) throw new Win32Exception();
            } finally {
                CloseHandle(snapshot);
            }

            var result = new List<int>();
            foreach (Entry child in entries.Values) {
                if (!string.Equals(child.Name, "msedgewebview2.exe", StringComparison.OrdinalIgnoreCase))
                    continue;
                uint parent = child.ParentId;
                var visited = new HashSet<uint>();
                while (parent != 0 && visited.Add(parent)) {
                    if (parent == root) {
                        result.Add((int)child.Id);
                        break;
                    }
                    Entry next;
                    if (!entries.TryGetValue(parent, out next)) break;
                    parent = next.ParentId;
                }
            }
            result.Sort();
            return result.ToArray();
        }
    }
}
'@
}

function Get-ProcessReading([int]$ProcessId) {
    $process = [Diagnostics.Process]::GetProcessById($ProcessId)
    try {
        [pscustomobject]@{
            Id = $ProcessId
            Name = $process.ProcessName
            Start = $process.StartTime.ToUniversalTime()
            CpuSeconds = $process.TotalProcessorTime.TotalSeconds
            WorkingBytes = $process.WorkingSet64
            PrivateBytes = $process.PrivateMemorySize64
            Handles = $process.HandleCount
        }
    } finally {
        $process.Dispose()
    }
}

function Get-OverlayReading($Root, $Previous) {
    $app = Get-ProcessReading $Root.Id
    if ($app.Start -ne $Root.Start) { throw 'Overlay process identity changed.' }
    $webviews = @{}
    $missing = 0
    foreach ($childId in [OverlayPerf.ProcessTree]::WebViewChildren($app.Id)) {
        try {
            $child = Get-ProcessReading $childId
            if ($child.Start -ge $Root.Start -and $child.Name -ieq 'msedgewebview2') {
                $webviews["$childId/$($child.Start.Ticks)"] = $child
            } else {
                $missing++
            }
        } catch [ArgumentException], [InvalidOperationException], [ComponentModel.Win32Exception] {
            $missing++
        }
    }
    $now = [DateTime]::UtcNow
    $stamp = [Diagnostics.Stopwatch]::GetTimestamp()
    $row = [ordered]@{
        utc = $now.ToString('o')
        elapsed_s = ($stamp - $Root.Stamp) / [Diagnostics.Stopwatch]::Frequency
        interval_s = $null
        app_cpu_s = $null
        webview_cpu_s = $null
        app_cpu_pct = $null
        webview_cpu_pct = $null
        app_pid = $app.Id
        app_working_bytes = $app.WorkingBytes
        app_private_bytes = $app.PrivateBytes
        app_handles = $app.Handles
        webview_count = $webviews.Count
        webview_pids = ($webviews.Values.Id | Sort-Object) -join ';'
        webview_working_bytes = 0L
        webview_private_bytes = 0L
        webview_handles = 0L
        webview_started = 0
        webview_lost = 0
        webview_unreadable = $missing
    }
    foreach ($key in $webviews.Keys) {
        $child = $webviews[$key]
        $row.webview_working_bytes += $child.WorkingBytes
        $row.webview_private_bytes += $child.PrivateBytes
        $row.webview_handles += $child.Handles
    }
    if ($Previous) {
        $row.interval_s = ($stamp - $Previous.Stamp) / [Diagnostics.Stopwatch]::Frequency
        $row.app_cpu_s = $app.CpuSeconds - $Previous.AppCpu
        $row.webview_cpu_s = 0.0
        foreach ($key in $webviews.Keys) {
            $child = $webviews[$key]
            if ($Previous.WebViews.ContainsKey($key)) {
                $row.webview_cpu_s += $child.CpuSeconds - $Previous.WebViews[$key].CpuSeconds
            } else {
                $row.webview_started++
                if ($child.Start -ge $Previous.Now) { $row.webview_cpu_s += $child.CpuSeconds }
            }
        }
        foreach ($key in $Previous.WebViews.Keys) {
            if (-not $webviews.ContainsKey($key)) { $row.webview_lost++ }
        }
        $capacity = $row.interval_s * [Environment]::ProcessorCount
        $row.app_cpu_pct = 100 * $row.app_cpu_s / $capacity
        $row.webview_cpu_pct = 100 * $row.webview_cpu_s / $capacity
    }
    [pscustomobject]@{ Row = [pscustomobject]$row; Now = $now; Stamp = $stamp; AppCpu = $app.CpuSeconds; WebViews = $webviews }
}
