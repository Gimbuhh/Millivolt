"""Review sensitive Windows API references and linked imports without running the binaries."""
from collections import Counter
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SOURCE_TYPES = {".rs", ".c", ".cpp", ".h", ".hpp", ".ts", ".js", ".mjs", ".html",
                ".ps1", ".nsi", ".nsh"}
SENSITIVE = re.compile(
    r"\b(?:OpenProcess|ReadProcessMemory|WriteProcessMemory|VirtualAllocEx(?:Numa)?|"
    r"VirtualProtectEx|CreateRemoteThread(?:Ex)?|QueueUserAPC2?|SetThreadContext|"
    r"GetThreadContext|DebugActiveProcess|SetWindowsHookEx[AW]?|SetWinEventHook|"
    r"SendInput|keybd_event|mouse_event|GetAsyncKeyState|SetWindowDisplayAffinity|"
    r"(?:Nt|Zw)(?:OpenProcess|ReadVirtualMemory|WriteVirtualMemory|AllocateVirtualMemory|"
    r"ProtectVirtualMemory|CreateThreadEx|QueueApcThread|MapViewOfSection)|"
    r"PROCESS_(?:ALL_ACCESS|VM_READ|VM_WRITE|VM_OPERATION|CREATE_THREAD))\b", re.I
)

# Exact source lines, counted once each. No file-wide exceptions.
REVIEWED = {
    "crates/win32/src/window.rs": [
        "GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,",
        "let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;",
        "let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {",
    ],
    "crates/win32/src/process.rs": [
        "GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_INFORMATION, PROCESS_NAME_FORMAT,",
        "let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;",
    ],
    "crates/win32/src/hotkey.rs": [
        "GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,",
        "let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) };",
    ],
}

QUERY = ("kernel32.dll", "OpenProcess")
IMPORTS = {
    # SendInput comes from muda's predefined edit actions. See docs/anti-cheat.md.
    "millivolt.exe": {QUERY, ("user32.dll", "SendInput"), ("user32.dll", "GetAsyncKeyState")},
    "millivolt-hw-service.exe": {QUERY},
    "millivolt-cli.exe": {QUERY},
    "millivolt-bench.exe": set(),
    "millivolt-overlay.exe": set(),
}


def source_issues(name, text):
    allowed = Counter(REVIEWED.get(name, []))
    for number, line in enumerate(text.splitlines(), 1):
        line = line.strip()
        if line.startswith("//") or not SENSITIVE.search(line):
            continue
        if allowed[line]:
            allowed[line] -= 1
        else:
            yield f"{name}:{number}: review {line}"


def find_dumpbin():
    if path := shutil.which("dumpbin.exe"):
        return path
    vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
    paths = subprocess.check_output([
        vswhere, "-latest", "-products", "*", "-utf8", "-find",
        r"VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe",
    ], encoding="utf-8").splitlines()
    if not paths:
        raise RuntimeError("Install Visual Studio x64 C++ build tools for dumpbin.exe")
    return paths[-1]


def import_issues(name, output):
    dll = None
    count = 0
    for line in output.splitlines():
        if match := re.fullmatch(r"\s+(\S+\.dll)\s*", line, re.I):
            dll = match[1].lower()
        elif match := re.fullmatch(r"\s+[0-9A-Fa-f]+\s+(\w+)\s*", line):
            symbol = match[1]
            if dll:
                count += 1
            if SENSITIVE.fullmatch(symbol) and (dll, symbol) not in IMPORTS[name]:
                yield f"{name}: review new import {dll}!{symbol}"
    if not count:
        raise ValueError(f"{name}: no named imports parsed, check dumpbin output")


def main(directory):
    files = subprocess.check_output([
        "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard",
        "--", "apps", "crates", "installer",
    ], cwd=ROOT).decode().split("\0")
    issues = []
    scanned = 0
    for name in files:
        if Path(name).suffix.lower() in SOURCE_TYPES:
            issues.extend(source_issues(name, (ROOT / name).read_text("utf-8-sig")))
            scanned += 1
    if not scanned:
        raise RuntimeError("No source files found")
    if directory.name == "stage":
        extra = {p.name for p in directory.glob("*.exe")} - IMPORTS.keys() - {"simple-nvidia-undervolt.exe"}
        if extra:
            issues.append(f"Unreviewed staged executables: {sorted(extra)}")
    dumpbin = find_dumpbin()
    for name in IMPORTS:
        output = subprocess.check_output([dumpbin, "/nologo", "/imports", directory / name])
        issues.extend(import_issues(name, output.decode("ascii", errors="replace")))
    print(f"Checked {scanned} sources and {len(IMPORTS)} Millivolt executables")
    if issues:
        print(*issues, sep="\n", file=sys.stderr)
        sys.exit("Game interaction policy failed. Review the call path before changing the baseline.")


if __name__ == "__main__":
    main(Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/release")
