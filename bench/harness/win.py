"""Windows primitives for the harness (bench/harness.md, "Measurements"): job objects, which hold a
command's process tree and account for it, and the system-wide file-cache purge for cold runs.
Imported only on Windows.
"""

from __future__ import annotations

__lazy_modules__ = ["subprocess"]

import ctypes
import subprocess
from ctypes import wintypes

_kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
_advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
_ntdll = ctypes.WinDLL("ntdll")

CREATE_SUSPENDED = 0x00000004
_JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
_JOB_BASIC_ACCOUNTING = 1
_JOB_EXTENDED_LIMITS = 9
_ERROR_NOT_ALL_ASSIGNED = 1300
_TOKEN_ADJUST_PRIVILEGES = 0x0020
_TOKEN_QUERY = 0x0008
_SE_PRIVILEGE_ENABLED = 0x00000002
_SYSTEM_MEMORY_LIST_INFORMATION = 80  # SYSTEM_INFORMATION_CLASS
# SYSTEM_MEMORY_LIST_COMMAND
_MEMORY_EMPTY_WORKING_SETS = 2
_MEMORY_FLUSH_MODIFIED_LIST = 3
_MEMORY_PURGE_STANDBY_LIST = 4


def _check(ok: int, what: str) -> None:
    if not ok:
        raise ctypes.WinError(ctypes.get_last_error(), what)


class _BasicAccounting(ctypes.Structure):
    _fields_ = [
        ("TotalUserTime", ctypes.c_int64),
        ("TotalKernelTime", ctypes.c_int64),
        ("ThisPeriodTotalUserTime", ctypes.c_int64),
        ("ThisPeriodTotalKernelTime", ctypes.c_int64),
        ("TotalPageFaultCount", wintypes.DWORD),
        ("TotalProcesses", wintypes.DWORD),
        ("ActiveProcesses", wintypes.DWORD),
        ("TotalTerminatedProcesses", wintypes.DWORD),
    ]


class _BasicLimits(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", wintypes.DWORD),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", wintypes.DWORD),
        ("Affinity", ctypes.c_size_t),
        ("PriorityClass", wintypes.DWORD),
        ("SchedulingClass", wintypes.DWORD),
    ]


class _ExtendedLimits(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", _BasicLimits),
        ("IoInfo", ctypes.c_uint64 * 6),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


_kernel32.CreateJobObjectW.restype = wintypes.HANDLE
_kernel32.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
_kernel32.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
_kernel32.QueryInformationJobObject.argtypes = [
    wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD, ctypes.c_void_p,
]
_kernel32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
_kernel32.TerminateJobObject.argtypes = [wintypes.HANDLE, wintypes.UINT]
_kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
_ntdll.NtResumeProcess.argtypes = [wintypes.HANDLE]
_ntdll.NtSetSystemInformation.restype = ctypes.c_long
_ntdll.NtSetSystemInformation.argtypes = [ctypes.c_int, ctypes.c_void_p, wintypes.ULONG]


class Job:
    """A job object holding one command's process tree. Children join their parent's job, so it
    accounts for the whole tree: CPU time and peak committed private memory, both exact, including
    processes that already exited. Closing the job kills whatever is still running in it."""

    def __init__(self) -> None:
        self.handle = _kernel32.CreateJobObjectW(None, None)
        _check(self.handle, "CreateJobObjectW")
        limits = _ExtendedLimits()
        limits.BasicLimitInformation.LimitFlags = _JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        _check(_kernel32.SetInformationJobObject(self.handle, _JOB_EXTENDED_LIMITS, ctypes.byref(limits),
                                                 ctypes.sizeof(limits)), "SetInformationJobObject")

    def start(self, proc: subprocess.Popen) -> None:
        """Adds a process started with CREATE_SUSPENDED, then lets it run, so every process it
        starts is in the job from the beginning."""
        handle = int(proc._handle)  # Popen's process handle (Windows), the only one it keeps
        _check(_kernel32.AssignProcessToJobObject(self.handle, handle), "AssignProcessToJobObject")
        status = _ntdll.NtResumeProcess(handle)
        if status:
            raise OSError(f"NtResumeProcess failed: NTSTATUS {status & 0xFFFFFFFF:#010x}")

    def accounting(self) -> _BasicAccounting:
        info = _BasicAccounting()
        _check(_kernel32.QueryInformationJobObject(self.handle, _JOB_BASIC_ACCOUNTING, ctypes.byref(info),
                                                   ctypes.sizeof(info), None), "QueryInformationJobObject")
        return info

    def peak_memory(self) -> int:
        """The job's peak committed private memory (not file-backed), in bytes."""
        info = _ExtendedLimits()
        _check(_kernel32.QueryInformationJobObject(self.handle, _JOB_EXTENDED_LIMITS, ctypes.byref(info),
                                                   ctypes.sizeof(info), None), "QueryInformationJobObject")
        return info.PeakJobMemoryUsed

    def terminate(self) -> None:
        _kernel32.TerminateJobObject(self.handle, 1)

    def close(self) -> None:
        if self.handle:
            _kernel32.CloseHandle(self.handle)
            self.handle = None


class _LUID(ctypes.Structure):
    _fields_ = [("LowPart", wintypes.DWORD), ("HighPart", wintypes.LONG)]


class _TokenPrivileges(ctypes.Structure):
    _fields_ = [("PrivilegeCount", wintypes.DWORD), ("Luid", _LUID), ("Attributes", wintypes.DWORD)]


_advapi32.OpenProcessToken.argtypes = [wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(wintypes.HANDLE)]
_advapi32.LookupPrivilegeValueW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR, ctypes.POINTER(_LUID)]
_advapi32.AdjustTokenPrivileges.argtypes = [
    wintypes.HANDLE, wintypes.BOOL, ctypes.c_void_p, wintypes.DWORD, ctypes.c_void_p, ctypes.c_void_p,
]
_kernel32.GetCurrentProcess.restype = wintypes.HANDLE
_kernel32.SetSystemFileCacheSize.argtypes = [ctypes.c_size_t, ctypes.c_size_t, wintypes.DWORD]


def enable_privilege(name: str) -> bool:
    """Enables a privilege in this process's token; False if the token doesn't hold it (the
    session isn't elevated)."""
    token = wintypes.HANDLE()
    _check(_advapi32.OpenProcessToken(_kernel32.GetCurrentProcess(), _TOKEN_ADJUST_PRIVILEGES | _TOKEN_QUERY,
                                      ctypes.byref(token)), "OpenProcessToken")
    try:
        tp = _TokenPrivileges(PrivilegeCount=1, Attributes=_SE_PRIVILEGE_ENABLED)
        _check(_advapi32.LookupPrivilegeValueW(None, name, ctypes.byref(tp.Luid)), f"LookupPrivilegeValueW {name}")
        ctypes.set_last_error(0)
        _check(_advapi32.AdjustTokenPrivileges(token, False, ctypes.byref(tp), 0, None, None), "AdjustTokenPrivileges")
        return ctypes.get_last_error() != _ERROR_NOT_ALL_ASSIGNED
    finally:
        _kernel32.CloseHandle(token)


def _memory_list(command: int) -> None:
    cmd = ctypes.c_int(command)
    status = _ntdll.NtSetSystemInformation(_SYSTEM_MEMORY_LIST_INFORMATION, ctypes.byref(cmd), ctypes.sizeof(cmd))
    if status:
        raise OSError(f"NtSetSystemInformation(memory list command {command}): NTSTATUS {status & 0xFFFFFFFF:#010x}")


def purge_file_cache() -> None:
    """Empties every cache of file data, as RAMMap's "Empty" menu does: trims all working sets
    (including mapped views of files), trims the system file cache, writes modified pages back,
    then purges the standby list, where the trimmed pages went. Needs an elevated session."""
    for privilege in ("SeProfileSingleProcessPrivilege", "SeIncreaseQuotaPrivilege"):
        if not enable_privilege(privilege):
            raise PermissionError(f"{privilege} is not held; cold runs on Windows need an elevated session")
    _memory_list(_MEMORY_EMPTY_WORKING_SETS)
    # (SIZE_T)-1 for both sizes asks the cache manager to trim the system file cache's working set.
    _check(_kernel32.SetSystemFileCacheSize(ctypes.c_size_t(-1).value, ctypes.c_size_t(-1).value, 0),
           "SetSystemFileCacheSize")
    _memory_list(_MEMORY_FLUSH_MODIFIED_LIST)
    _memory_list(_MEMORY_PURGE_STANDBY_LIST)


def is_elevated() -> bool:
    return bool(ctypes.windll.shell32.IsUserAnAdmin())
