#!/usr/bin/env python3
"""Proof for A1: menu titles switch on hover while a menu is open.

Driven by the real pointer, not by injected messages. It launches the debug
build over an empty scratch library with its own index, thumbnail cache,
settings and preferences (so it never contends with an instance the user is
running), opens File through the edit script, then posts real mouse-moved
events through the window server (CoreGraphics CGEventPost, the mechanism
cliclick uses) from the body onto the File title and then onto the Edit title
while the script waits. The app then prints the open menu. PASS means it
reports Edit open: the Edit title's own enter event switched the menu. It
then clicks the open Edit title for real and requires the menu closed, so the
click binding still toggles.

Recorded 2026-10-26: PASS with the click-away layer stacked above the titles
(the iced 0.14 stack still delivers the pointer to the titles beneath it);
with the title's on_enter removed as a control, the same run reports File
still open and FAILs.

Needs a window server and permission for this terminal to post events
(Accessibility). Build first: `cargo build -p fotella-app`. Run:
`python3 scripts/menu-hover-proof.py` (or scripts/menu-hover-proof.sh).
Exit 0 on PASS, 1 on FAIL, 2 if it could not run. Only the process this
script launched is ever killed, and the pointer is put back where it was.
"""
import ctypes
import ctypes.util
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "debug", "fotella")
WORK = os.path.join(ROOT, "target", "menu-hover-proof")
LOG = os.path.join(WORK, "stdout.txt")

cg = ctypes.cdll.LoadLibrary(ctypes.util.find_library("CoreGraphics"))
cf = ctypes.cdll.LoadLibrary(ctypes.util.find_library("CoreFoundation"))


class CGPoint(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]


cg.CGEventCreate.restype = ctypes.c_void_p
cg.CGEventCreate.argtypes = [ctypes.c_void_p]
cg.CGEventGetLocation.restype = CGPoint
cg.CGEventGetLocation.argtypes = [ctypes.c_void_p]
cg.CGEventCreateMouseEvent.restype = ctypes.c_void_p
cg.CGEventCreateMouseEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint32, CGPoint, ctypes.c_uint32]
cg.CGEventPost.argtypes = [ctypes.c_uint32, ctypes.c_void_p]
cg.CGWindowListCopyWindowInfo.restype = ctypes.c_void_p
cg.CGWindowListCopyWindowInfo.argtypes = [ctypes.c_uint32, ctypes.c_uint32]
cg.CGRectMakeWithDictionaryRepresentation.restype = ctypes.c_bool
cg.CGPreflightPostEventAccess.restype = ctypes.c_bool
cf.CFArrayGetCount.restype = ctypes.c_long
cf.CFArrayGetCount.argtypes = [ctypes.c_void_p]
cf.CFArrayGetValueAtIndex.restype = ctypes.c_void_p
cf.CFArrayGetValueAtIndex.argtypes = [ctypes.c_void_p, ctypes.c_long]
cf.CFDictionaryGetValue.restype = ctypes.c_void_p
cf.CFDictionaryGetValue.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
cf.CFStringCreateWithCString.restype = ctypes.c_void_p
cf.CFStringCreateWithCString.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_uint32]
cf.CFNumberGetValue.restype = ctypes.c_bool
cf.CFNumberGetValue.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p]
cf.CFRelease.argtypes = [ctypes.c_void_p]


class CGRect(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double),
                ("w", ctypes.c_double), ("h", ctypes.c_double)]


cg.CGRectMakeWithDictionaryRepresentation.argtypes = [ctypes.c_void_p, ctypes.POINTER(CGRect)]

MOUSE_MOVED = 5
HID_TAP = 0


def cfstr(s):
    return cf.CFStringCreateWithCString(None, s.encode(), 0x08000100)


def cfint(ref):
    v = ctypes.c_long(0)
    cf.CFNumberGetValue(ref, 4, ctypes.byref(v))  # kCFNumberSInt64Type... long
    return v.value


def window_bounds(pid):
    """The on-screen, layer-0 window owned by pid, in screen points."""
    arr = cg.CGWindowListCopyWindowInfo(1, 0)  # kCGWindowListOptionOnScreenOnly
    k_pid, k_layer, k_bounds = cfstr("kCGWindowOwnerPID"), cfstr("kCGWindowLayer"), cfstr("kCGWindowBounds")
    found = None
    for i in range(cf.CFArrayGetCount(arr)):
        d = cf.CFArrayGetValueAtIndex(arr, i)
        if cfint(cf.CFDictionaryGetValue(d, k_pid)) != pid:
            continue
        if cfint(cf.CFDictionaryGetValue(d, k_layer)) != 0:
            continue
        r = CGRect()
        if cg.CGRectMakeWithDictionaryRepresentation(cf.CFDictionaryGetValue(d, k_bounds), ctypes.byref(r)):
            found = (r.x, r.y, r.w, r.h)
    cf.CFRelease(arr)
    return found


def pointer():
    e = cg.CGEventCreate(None)
    p = cg.CGEventGetLocation(e)
    cf.CFRelease(e)
    return p.x, p.y


def move(x, y, steps=12, pause=0.02):
    """Glide the real pointer to (x, y) as a run of mouse-moved events."""
    sx, sy = pointer()
    for i in range(1, steps + 1):
        p = CGPoint(sx + (x - sx) * i / steps, sy + (y - sy) * i / steps)
        e = cg.CGEventCreateMouseEvent(None, MOUSE_MOVED, p, 0)
        cg.CGEventPost(HID_TAP, e)
        cf.CFRelease(e)
        time.sleep(pause)


def click(x, y):
    """A real left click at (x, y): down, then up."""
    p = CGPoint(x, y)
    for kind in (1, 2):  # kCGEventLeftMouseDown, kCGEventLeftMouseUp
        e = cg.CGEventCreateMouseEvent(None, kind, p, 0)
        cg.CGEventPost(HID_TAP, e)
        cf.CFRelease(e)
        time.sleep(0.05)


def wait_for(pred, seconds, child):
    end = time.time() + seconds
    while time.time() < end:
        text = open(LOG).read() if os.path.exists(LOG) else ""
        if pred(text):
            return text
        if child.poll() is not None:
            break
        time.sleep(0.2)
    return open(LOG).read() if os.path.exists(LOG) else ""


def write_png(path, w=64, h=48):
    """A plain grey PNG: a scripted run opens a photo before its first step."""
    import struct
    import zlib

    def chunk(kind, data):
        c = kind + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c) & 0xFFFFFFFF)

    rows = b"".join(b"\x00" + b"\x80\x80\x80" * w for _ in range(h))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def main():
    if not os.access(BIN, os.X_OK):
        print(f"PROOF error: build first, no {BIN}")
        return 2
    print(f"PROOF post-event access preflight={cg.CGPreflightPostEventAccess()}")
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(os.path.join(WORK, "photos"))
    write_png(os.path.join(WORK, "photos", "grey.png"))
    start = pointer()
    out = open(LOG, "w")
    child = subprocess.Popen(
        [BIN, os.path.join(WORK, "photos"),
         "--index", os.path.join(WORK, "idx.sqlite"), "--thumbs", os.path.join(WORK, "thumbs"),
         "--settings", os.path.join(WORK, "settings.json"), "--prefs", os.path.join(WORK, "prefs.json"),
         "--window", "900x600", "--edit-script", "open=0,back,menu=file,wait=6000,menu,wait=3000,menu"],
        stdout=out, stderr=open(os.path.join(WORK, "stderr.txt"), "w"))
    print(f"PROOF launched pid={child.pid}")
    try:
        text = wait_for(lambda t: "EDIT menu open=file" in t, 20, child)
        line = next((l for l in text.splitlines() if l.startswith("EDIT menu open=file")), None)
        if line is None:
            print("PROOF error: the app never opened File\n" + text)
            return 2
        print(line)
        kv = dict(p.split("=", 1) for p in line.split()[2:] if "=" in p)
        gutter, menu_w, menu_h = float(kv["gutter"]), float(kv["menu_w"]), float(kv["menu_h"])
        logical_h = float(kv["window"].split("x")[1])
        bounds = None
        for _ in range(25):
            bounds = window_bounds(child.pid)
            if bounds:
                break
            time.sleep(0.2)
        if not bounds:
            print("PROOF error: no on-screen window for the launched pid")
            return 2
        wx, wy, ww, wh = bounds
        print(f"PROOF window bounds x={wx} y={wy} w={ww} h={wh}")
        top = wy + (wh - logical_h)  # below the title bar
        ty = top + menu_h / 2
        fx, ex, body_y = wx + gutter + menu_w * 0.5, wx + gutter + menu_w * 1.5, top + logical_h / 2
        print(f"PROOF pointer: body ({fx:.0f},{body_y:.0f}) -> File ({fx:.0f},{ty:.0f}) -> Edit ({ex:.0f},{ty:.0f})")
        move(fx, body_y)
        time.sleep(0.3)
        move(fx, ty)
        time.sleep(0.4)
        move(ex, ty)
        print("PROOF pointer now at (%.0f,%.0f)" % pointer())
        menus = lambda t: [l for l in t.splitlines() if l.startswith("EDIT menu open=")]
        text = wait_for(lambda t: len(menus(t)) >= 2, 20, child)
        if len(menus(text)) < 2:
            print("PROOF error: no report after the hover")
            return 2
        hovered = menus(text)[1]
        print(hovered)
        # Then a real click on the open title, which must close it.
        click(ex, ty)
        print("PROOF clicked the open Edit title at (%.0f,%.0f)" % (ex, ty))
        text = wait_for(lambda t: "EDIT done" in t, 20, child)
        if "EDIT done" not in text or len(menus(text)) < 3:
            print("PROOF error: the script did not finish")
            return 2
        clicked = menus(text)[2]
        print(clicked)
        ok = True
        if hovered.startswith("EDIT menu open=edit "):
            print("PROOF PASS hover: hovering the Edit title switched File to Edit")
        else:
            print("PROOF FAIL hover: the open menu did not follow the pointer")
            ok = False
        if clicked.startswith("EDIT menu open=none "):
            print("PROOF PASS click: clicking the open title closed it")
        else:
            print("PROOF FAIL click: clicking the open title left a menu open")
            ok = False
        return 0 if ok else 1
    finally:
        if child.poll() is None:
            child.kill()
        child.wait()
        move(*start, steps=1)


if __name__ == "__main__":
    sys.exit(main())
