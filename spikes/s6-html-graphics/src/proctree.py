# SPDX-License-Identifier: GPL-3.0-or-later
"""Memory sampler and watchdog for a browser process tree (Windows, ctypes, no dependencies).

    python -I src/proctree.py --pid N [--interval 0.1] [--kill-above-mb M] [--max-seconds S]

Every interval it sums the working set and private bytes of N and all its descendants. It
prints one JSON line when N exits (or after --max-seconds): peak working set, peak private
bytes, peak process count, samples. With --kill-above-mb it kills the whole tree the first
time private bytes pass M and reports when. Bounded: it never outlives --max-seconds.
"""

import argparse
import ctypes
import ctypes.wintypes as wt
import json
import subprocess
import sys
import time

TH32CS_SNAPPROCESS = 0x2
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
PROCESS_VM_READ = 0x0010
STILL_ACTIVE = 259


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wt.DWORD), ("cntUsage", wt.DWORD), ("th32ProcessID", wt.DWORD),
        ("th32DefaultHeapID", ctypes.c_void_p), ("th32ModuleID", wt.DWORD), ("cntThreads", wt.DWORD),
        ("th32ParentProcessID", wt.DWORD), ("pcPriClassBase", ctypes.c_long), ("dwFlags", wt.DWORD),
        ("szExeFile", ctypes.c_wchar * 260),
    ]


class PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
    _fields_ = [
        ("cb", wt.DWORD), ("PageFaultCount", wt.DWORD), ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t), ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t), ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t), ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t), ("PrivateUsage", ctypes.c_size_t),
    ]


k32 = ctypes.WinDLL("kernel32", use_last_error=True)
k32.CreateToolhelp32Snapshot.restype = wt.HANDLE
k32.OpenProcess.restype = wt.HANDLE
k32.K32GetProcessMemoryInfo.argtypes = [wt.HANDLE, ctypes.POINTER(PROCESS_MEMORY_COUNTERS_EX), wt.DWORD]


def tree(root: int) -> list[int]:
    snap = k32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    entry = PROCESSENTRY32W()
    entry.dwSize = ctypes.sizeof(entry)
    children: dict[int, list[int]] = {}
    ok = k32.Process32FirstW(snap, ctypes.byref(entry))
    while ok:
        children.setdefault(entry.th32ParentProcessID, []).append(entry.th32ProcessID)
        ok = k32.Process32NextW(snap, ctypes.byref(entry))
    k32.CloseHandle(snap)
    out, todo = [], [root]
    while todo:
        p = todo.pop()
        if p in out:
            continue
        out.append(p)
        todo.extend(c for c in children.get(p, []) if c != p)
    return out


def mem(pid: int) -> tuple[int, int]:
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
    if not h:
        return 0, 0
    c = PROCESS_MEMORY_COUNTERS_EX()
    c.cb = ctypes.sizeof(c)
    ok = k32.K32GetProcessMemoryInfo(h, ctypes.byref(c), c.cb)
    k32.CloseHandle(h)
    return (c.WorkingSetSize, c.PrivateUsage) if ok else (0, 0)


def alive(pid: int) -> bool:
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not h:
        return False
    code = wt.DWORD()
    k32.GetExitCodeProcess(h, ctypes.byref(code))
    k32.CloseHandle(h)
    return code.value == STILL_ACTIVE


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--pid", type=int, required=True)
    ap.add_argument("--interval", type=float, default=0.1)
    ap.add_argument("--kill-above-mb", type=float, default=0)
    ap.add_argument("--max-seconds", type=float, default=900)
    a = ap.parse_args()
    t0 = time.perf_counter()
    peak_ws = peak_priv = peak_n = samples = 0
    killed = None
    while alive(a.pid) and time.perf_counter() - t0 < a.max_seconds:
        pids = tree(a.pid)
        ws = priv = 0
        for p in pids:
            w, pr = mem(p)
            ws += w
            priv += pr
        samples += 1
        peak_ws, peak_priv, peak_n = max(peak_ws, ws), max(peak_priv, priv), max(peak_n, len(pids))
        if a.kill_above_mb and priv > a.kill_above_mb * 2**20 and killed is None:
            killed = {"at_ms": round((time.perf_counter() - t0) * 1000), "private_mb": round(priv / 2**20)}
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(a.pid)], capture_output=True)
            print(json.dumps({"watchdog": "memory", **killed}), flush=True)
        time.sleep(a.interval)
    print(json.dumps({
        "peak_ws_mb": round(peak_ws / 2**20, 1), "peak_private_mb": round(peak_priv / 2**20, 1),
        "peak_processes": peak_n, "samples": samples, "killed": killed,
    }), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
