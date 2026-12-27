"""Send one keyboard message to the keyboard fixture's own Win32 window."""

import ctypes as ct
from ctypes import wintypes as win
import sys


KEYS = {
    "Tab": 0x09, "Enter": 0x0D, "Space": 0x20, "Escape": 0x1B, "Backspace": 0x08,
    "ArrowLeft": 0x25, "ArrowUp": 0x26, "ArrowRight": 0x27, "ArrowDown": 0x28,
    **{letter: ord(letter.upper()) for letter in "notes"},
}


def main(pid, *action):
    user = ct.WinDLL("user32", use_last_error=True)
    user.FindWindowExW.argtypes = [win.HWND, win.HWND, win.LPCWSTR, win.LPCWSTR]
    user.FindWindowExW.restype = win.HWND
    user.GetWindowThreadProcessId.argtypes = [win.HWND, ct.POINTER(win.DWORD)]
    user.IsWindowVisible.argtypes = [win.HWND]
    user.ShowWindow.argtypes = [win.HWND, ct.c_int]
    user.MapVirtualKeyW.argtypes = [win.UINT, win.UINT]
    user.PostMessageW.argtypes = [win.HWND, win.UINT, win.WPARAM, win.LPARAM]

    def owned(hwnd):
        owner = win.DWORD()
        return user.GetWindowThreadProcessId(hwnd, ct.byref(owner)) and owner.value == pid

    windows = []
    hwnd = None
    while hwnd := user.FindWindowExW(None, hwnd, "KrateNativeWindow", None):
        if owned(hwnd):
            windows.append(hwnd)
    if len(windows) != 1:
        raise RuntimeError(f"expected one Krate window for PID {pid}, got {windows}")
    hwnd = windows[0]
    if not action:
        # The SDK starts the process with windowsHide. Show only its main window.
        if not user.IsWindowVisible(hwnd):
            user.ShowWindow(hwnd, 4)  # SW_SHOWNOACTIVATE
        if not user.IsWindowVisible(hwnd):
            raise RuntimeError("test window is hidden")
        print(hwnd)
        return

    expected, phase, name = action
    vk = KEYS[name]
    message = {"keydown": 0x100, "keyup": 0x101}[phase]
    scan = user.MapVirtualKeyW(vk, 4)  # MAPVK_VK_TO_VSC_EX
    if not scan:
        raise RuntimeError(f"no scan code for {name}")
    flags = 1 | ((scan & 0xFF) << 16)
    if scan >> 8 == 0xE0:
        flags |= 1 << 24
    if phase == "keyup":
        flags |= 3 << 30
    if hwnd != int(expected) or not owned(hwnd) or not user.IsWindowVisible(hwnd):
        raise RuntimeError("test window changed")
    if not user.PostMessageW(hwnd, message, vk, flags):
        raise ct.WinError(ct.get_last_error())


if __name__ == "__main__":
    main(int(sys.argv[1]), *sys.argv[2:])
