"""Open the debugger like a double click does, in a console of its own.

Prints what a person sees there. Windows of the check stay hidden."""

import ctypes
from ctypes import wintypes
from pathlib import Path
import subprocess
import sys
import time

EXE = Path(__file__).resolve().parents[1] / "target/debug/delphi-debugger.exe"
LAST_LINE = "Naciśnij Enter, aby zamknąć okno."
KEY_EVENT = 1
kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.CreateFileW.restype = wintypes.HANDLE


class Key(ctypes.Structure):
    """INPUT_RECORD with a KEY_EVENT_RECORD."""

    _fields_ = [
        ("kind", wintypes.WORD),
        ("is_down", wintypes.BOOL),
        ("repeat", wintypes.WORD),
        ("key", wintypes.WORD),
        ("scan", wintypes.WORD),
        ("char", wintypes.WCHAR),
        ("state", wintypes.DWORD),
    ]


def main():
    if sys.argv[1:] == ["inside"]:
        # The console belongs to this script, so the debugger must not wait.
        return subprocess.run([EXE], timeout=10).returncode
    script = open_console([sys.executable, __file__, "inside"])
    code = script.wait(20)
    if code != 2:
        sys.exit(f"A script in a console got {code} instead of 2.")
    clicked = open_console([EXE])
    try:
        text = read_console(clicked.pid)
        time.sleep(1)
        if clicked.poll() is not None:
            sys.exit("The window closed by itself.")
        press_enter()
        code = clicked.wait(10)
    finally:
        clicked.kill()
    sys.stdout.reconfigure(encoding="utf-8")
    print(text)
    if code != 0:
        sys.exit(f"Enter ended the debugger with {code}.")


def open_console(command):
    hidden = subprocess.STARTUPINFO(dwFlags=subprocess.STARTF_USESHOWWINDOW, wShowWindow=0)
    return subprocess.Popen(
        command, creationflags=subprocess.CREATE_NEW_CONSOLE, startupinfo=hidden
    )


def read_console(process):
    """The text on the screen of that console, once it is complete."""
    kernel.FreeConsole()
    text = ""
    for _ in range(100):
        time.sleep(0.1)
        if not kernel.AttachConsole(process) and ctypes.get_last_error() != 5:
            continue
        text = read_screen()
        if LAST_LINE in text:
            return text
    sys.exit(f"The explanation is missing: {text!r}")


def read_screen():
    width, height = 120, 60
    screen = open_device("CONOUT$")
    lines = []
    for row in range(height):
        line = ctypes.create_unicode_buffer(width + 1)
        read = wintypes.DWORD()
        at = wintypes.DWORD(row << 16)
        kernel.ReadConsoleOutputCharacterW(screen, line, width, at, ctypes.byref(read))
        lines.append(line.value.rstrip())
    kernel.CloseHandle(screen)
    return "\n".join(lines).rstrip()


def press_enter():
    keyboard = open_device("CONIN$")
    key = Key(KEY_EVENT, True, 1, 13, 28, "\r", 0)
    kernel.WriteConsoleInputW(keyboard, ctypes.byref(key), 1, ctypes.byref(wintypes.DWORD()))
    kernel.CloseHandle(keyboard)


def open_device(name):
    read_and_write, shared, existing = 0xC0000000, 3, 3
    device = kernel.CreateFileW(name, read_and_write, shared, None, existing, 0, None)
    return wintypes.HANDLE(device)


if __name__ == "__main__":
    sys.exit(main())
