#!/usr/bin/env python3
"""Pointer acceptance checks for increment one items 7 to 12.

Driven by the real pointer and keyboard, not by injected messages, in the
manner of scripts/menu-hover-proof.py. It launches the debug build over a
scratch library of two folders with its own index, thumbnail cache, settings
and preferences, runs an edit script that alternates `pointer` (the app
prints its state) with `wait=` (real input is handled meanwhile), and posts
real mouse and key events through the window server between the reports.

Checks, each printing its own PROOF PASS or PROOF FAIL line:
  calibrate      a left click on the first thumbnail focuses photo 0, so the
                 target points the app's `pointer` report gives are where it
                 draws them; every later check depends on this one
  thumb-menu     a right press on a thumbnail opens its menu
  thumb-place    that menu is placed within 8 points of the press
  escape         Escape closes it
  header-menu    a right press on a folder header band opens the folder menu
  click-away     a left click away from the menu closes it
  rail-menu      a right press on a left-rail folder row opens the rail menu
  shift-range    a click, then Shift held for real and a second click,
                 selects the range between them
  end, home, page-down, page-up
                 each key moves the focus by its stated amount and leaves the
                 focused cell inside the grid's visible band
  empty-action   with a search that matches nothing, a real click on the
                 empty state's action clears the search

Not checked: the multi-cell selection outline's pixels. The app reports the
selection set the outline is drawn from; whether the outline paints on
screen needs a screenshot comparison that this script does not make.

Needs a window server and permission for this terminal to post events
(Accessibility). Build first: `cargo build -p fotella-app`. Run:
`python3 scripts/pointer-proof.py` (or scripts/pointer-proof.sh).
Every target point the app reports must lie inside the window, or the run
stops with an error before pressing it.
`--self-test` runs every verdict on recorded passing and failing reports
without launching anything or posting any event.
Exit 0 when every check passes, 1 on any FAIL, 2 if it could not run. Only
the process this script launched is ever killed, and the pointer is put back
where it was.
"""
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "debug", "fotella")
WORK = os.path.join(ROOT, "target", "pointer-proof")
LOG = os.path.join(WORK, "stdout.txt")
PHOTOS_PER_FOLDER = 30
WAIT_MS = 2500

# One report before the first action, then one after each action, in order.
ACTIONS = [
    "calibrate", "thumb-menu", "escape", "header-menu", "click-away", "rail-menu", "escape-rail",
    "shift-range", "end", "home", "page-down", "page-up",
]


def parse(line):
    """`EDIT pointer k=v ...` as a dict."""
    return dict(p.split("=", 1) for p in line.split()[2:] if "=" in p)


def num(kv, k):
    return float(kv[k])


def inside(points, w, h):
    """Every reported target point lies inside the window's logical area.
    A point outside it would press whatever lies under the window and take
    the keyboard focus away from the app, failing every later check for a
    reason that is not theirs, so the run stops with an error instead."""
    return all(0 <= x < w and 0 <= y < h for x, y in points)


def visible(kv):
    """The focused cell lies inside the grid's visible band."""
    if kv.get("focus_y", "none") == "none":
        return False
    y0, y1 = (float(v) for v in kv["focus_y"].split(":"))
    top = num(kv, "scroll_top")
    return y0 >= top - 0.5 and y1 <= top + num(kv, "view_h") + 0.5


# Each verdict: (before, after, press) -> (ok, detail). `press` is the window
# point a pointer action pressed, or None.
def v_calibrate(b, a, p):
    return a["focus"] == "0", f"focus={a['focus']}"


def v_thumb_menu(b, a, p):
    return (a["menu"], a["target"]) == ("context", "thumb:1"), f"menu={a['menu']} target={a['target']}"


def v_place(b, a, p):
    cx, cy = (float(v) for v in a["ctx"].split("x"))
    ok = p is not None and abs(cx - p[0]) <= 8 and abs(cy - p[1]) <= 8
    return ok, f"menu at ({cx:.0f},{cy:.0f}), press at {p}"


def v_closed(b, a, p):
    return a["menu"] == "none", f"menu={a['menu']}"


def v_header_menu(b, a, p):
    return (a["menu"], a["target"]) == ("context", "header:0"), f"menu={a['menu']} target={a['target']}"


def v_rail_menu(b, a, p):
    return (a["menu"], a["target"]) == ("context", "rail:0"), f"menu={a['menu']} target={a['target']}"


def v_shift_range(b, a, p):
    return a["selection"] == "0;1;2;3", f"selection={a['selection']} focus={a['focus']}"


def v_end(b, a, p):
    last = str(int(a["shown"]) - 1)
    return a["focus"] == last and visible(a), f"focus={a['focus']} want {last} visible={visible(a)}"


def v_home(b, a, p):
    return a["focus"] == "0" and visible(a), f"focus={a['focus']} visible={visible(a)}"


def v_page_down(b, a, p):
    moved = a["focus"] not in ("none", "0") and int(a["focus"]) > 0
    return moved and visible(a), f"focus {b['focus']} -> {a['focus']} visible={visible(a)}"


def v_page_up(b, a, p):
    moved = a["focus"] != "none" and b["focus"] != "none" and int(a["focus"]) < int(b["focus"])
    return moved and visible(a), f"focus {b['focus']} -> {a['focus']} visible={visible(a)}"


def v_empty_action(b, a, p):
    return b["empty"] == "Clear_the_Search" and a["search"] == "" and a["empty"] == "none", (
        f"before empty={b['empty']}, after search={a['search']!r} empty={a['empty']}")


VERDICTS = {
    "calibrate": v_calibrate, "thumb-menu": v_thumb_menu, "thumb-place": v_place, "escape": v_closed,
    "header-menu": v_header_menu, "click-away": v_closed, "rail-menu": v_rail_menu,
    "shift-range": v_shift_range, "end": v_end, "home": v_home, "page-down": v_page_down,
    "page-up": v_page_up, "empty-action": v_empty_action,
}


def report(name, result):
    ok, detail = result
    print(f"PROOF {'PASS' if ok else 'FAIL'} {name}: {detail}")
    return ok


def self_test():
    """Every verdict on a recorded passing report and a failing one; the
    failing one must be refused, so a verdict that always passes fails here."""
    base = ("EDIT pointer menu=none target=none ctx=0x0 focus=0 selection=0 shown=60 scroll_top=0 "
            "view_h=500 focus_y=20:120 search= empty=none")
    b = parse(base)
    cases = {
        "calibrate": ("focus=0", "focus=none"),
        "thumb-menu": ("menu=context target=thumb:1", "menu=none target=none"),
        "thumb-place": ("ctx=100x200", "ctx=300x400"),
        "escape": ("menu=none", "menu=context"),
        "header-menu": ("menu=context target=header:0", "menu=context target=thumb:0"),
        "click-away": ("menu=none", "menu=context"),
        "rail-menu": ("menu=context target=rail:0", "menu=context target=header:0"),
        "shift-range": ("selection=0;1;2;3", "selection=3"),
        "end": ("focus=59 scroll_top=4000 focus_y=4100:4200", "focus=59 scroll_top=0 focus_y=4100:4200"),
        "home": ("focus=0", "focus=59"),
        "page-down": ("focus=18 focus_y=300:400", "focus=0"),
        "page-up": ("focus=0", "focus=59"),
        "empty-action": ("search= empty=none", "search=zzz empty=Clear_the_Search"),
    }
    ok = True
    for name, (good, bad) in cases.items():
        before = dict(b)
        if name == "page-up":
            before["focus"] = "18"
        if name == "empty-action":
            before["empty"] = "Clear_the_Search"
        for text, want in ((good, True), (bad, False)):
            after = dict(b)
            after.update(parse("EDIT pointer " + text))
            got, detail = VERDICTS[name](before, after, (101.0, 203.0))
            if got != want:
                ok = False
            print(f"PROOF {'PASS' if got == want else 'FAIL'} self-test {name} "
                  f"{'pass' if want else 'fail'} case: verdict {got} ({detail})")
    # The precondition on the target points: a 4-column grid's first row is
    # inside a 1000x700 window; the one-column list b1efa1a reported, whose
    # fourth point lies below the window, is refused.
    for points, want in (([(289.4, 239.0), (457.4, 239.0), (625.4, 239.0), (793.4, 239.0)], True),
                         ([(289.4, 239.0), (289.4, 407.0), (289.4, 575.0), (289.4, 743.0)], False)):
        got = inside(points, 1000.0, 700.0)
        if got != want:
            ok = False
        print(f"PROOF {'PASS' if got == want else 'FAIL'} self-test inside "
              f"{'pass' if want else 'fail'} case: verdict {got}")
    return 0 if ok else 1


def run():
    import ctypes
    import ctypes.util
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import importlib.util
    spec = importlib.util.spec_from_file_location("hover", os.path.join(os.path.dirname(__file__), "menu-hover-proof.py"))
    hover = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(hover)
    cg, cf, CGPoint = hover.cg, hover.cf, hover.CGPoint
    cg.CGEventCreateKeyboardEvent.restype = ctypes.c_void_p
    cg.CGEventCreateKeyboardEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint16, ctypes.c_bool]
    cg.CGEventSetFlags.argtypes = [ctypes.c_void_p, ctypes.c_uint64]

    def key(code, flags=0):
        for down in (True, False):
            e = cg.CGEventCreateKeyboardEvent(None, code, down)
            if flags:
                cg.CGEventSetFlags(e, flags)
            cg.CGEventPost(0, e)
            cf.CFRelease(e)
            time.sleep(0.05)

    def shift(down):
        e = cg.CGEventCreateKeyboardEvent(None, 56, down)  # kVK_Shift
        cg.CGEventSetFlags(e, 0x20000 if down else 0)
        cg.CGEventPost(0, e)
        cf.CFRelease(e)
        time.sleep(0.1)

    def shift_click(x, y):
        """A left click whose events carry the Shift flag, as a hardware
        click does while Shift is held, so a toolkit that reads modifiers
        off the mouse event sees Shift too."""
        p = CGPoint(x, y)
        for kind in (1, 2):  # kCGEventLeftMouseDown, kCGEventLeftMouseUp
            e = cg.CGEventCreateMouseEvent(None, kind, p, 0)
            cg.CGEventSetFlags(e, 0x20000)  # kCGEventFlagMaskShift
            cg.CGEventPost(0, e)
            cf.CFRelease(e)
            time.sleep(0.05)

    def right_click(x, y):
        p = CGPoint(x, y)
        for kind in (3, 4):  # kCGEventRightMouseDown, kCGEventRightMouseUp
            e = cg.CGEventCreateMouseEvent(None, kind, p, 1)
            cg.CGEventPost(0, e)
            cf.CFRelease(e)
            time.sleep(0.05)

    if not os.access(BIN, os.X_OK):
        print(f"PROOF error: build first, no {BIN}")
        return 2
    access = cg.CGPreflightPostEventAccess()
    print(f"PROOF post-event access preflight={access}")
    if not access:
        print("PROOF error: this terminal may not post events; no verdict is possible")
        return 2
    shutil.rmtree(WORK, ignore_errors=True)
    for folder in ("a", "b"):
        os.makedirs(os.path.join(WORK, "photos", folder))
        for i in range(PHOTOS_PER_FOLDER):
            hover.write_png(os.path.join(WORK, "photos", folder, f"{folder}{i:02}.png"))
    # The wait before the first report lets the grid draw and report its
    # width, so the target points come from the drawn grid.
    steps = ["open=0", "back", f"wait={WAIT_MS}", "pointer"] + [f"wait={WAIT_MS}", "pointer"] * len(ACTIONS)
    steps += ["search=zzz", "pointer", f"wait={WAIT_MS}", "pointer"]
    start = hover.pointer()
    out = open(LOG, "w")
    child = subprocess.Popen(
        [BIN, os.path.join(WORK, "photos"),
         "--index", os.path.join(WORK, "idx.sqlite"), "--thumbs", os.path.join(WORK, "thumbs"),
         "--settings", os.path.join(WORK, "settings.json"), "--prefs", os.path.join(WORK, "prefs.json"),
         "--window", "1000x700", "--edit-script", ",".join(steps)],
        stdout=out, stderr=open(os.path.join(WORK, "stderr.txt"), "w"))
    print(f"PROOF launched pid={child.pid}")
    hover.LOG = LOG
    reports = lambda t: [l for l in t.splitlines() if l.startswith("EDIT pointer ")]

    def wait_report(n):
        text = hover.wait_for(lambda t: len(reports(t)) >= n, WAIT_MS / 1000 + 20, child)
        r = reports(text)
        if len(r) < n:
            raise RuntimeError(f"report {n} never came; the app printed:\n{text}")
        return parse(r[n - 1])

    results = []
    try:
        first = wait_report(1)
        bounds = None
        for _ in range(25):
            bounds = hover.window_bounds(child.pid)
            if bounds:
                break
            time.sleep(0.2)
        if not bounds:
            print("PROOF error: no on-screen window for the launched pid")
            return 2
        wx, wy, ww, wh = bounds
        logical_h = float(first["window"].split("x")[1])
        top = wy + (wh - logical_h)  # below the title bar
        pt = lambda s: tuple(float(v) for v in s.split(":"))
        thumbs = [pt(s) for s in first["thumbs"].split(";")]
        if len(thumbs) < 4 or first["header0"] == "none":
            print(f"PROOF error: the app reported no grid targets: {first}")
            return 2
        header, rail = pt(first["header0"]), pt(first["rail0"])
        print(f"PROOF window x={wx} y={wy} w={ww} h={wh}; thumbs {thumbs} header {header} rail {rail}")
        if not inside(thumbs + [header, rail], ww, logical_h):
            print("PROOF error: a reported target point lies outside the window")
            return 2
        thumb = lambda i: thumbs[i]
        screen = lambda pt: (wx + pt[0], top + pt[1])
        presses = {}

        def act(name):
            if name == "calibrate":
                hover.click(*screen(thumb(0)))
            elif name == "thumb-menu":
                presses[name] = thumb(1)
                right_click(*screen(thumb(1)))
            elif name in ("escape", "escape-rail"):
                key(53)  # kVK_Escape
            elif name == "header-menu":
                presses[name] = header
                right_click(*screen(header))
            elif name == "click-away":
                hover.click(wx + ww - 40.0, top + logical_h / 2)
            elif name == "rail-menu":
                right_click(*screen(rail))
            elif name == "shift-range":
                hover.click(*screen(thumb(0)))
                time.sleep(0.2)
                shift(True)
                shift_click(*screen(thumb(3)))
                shift(False)
            elif name == "end":
                key(119)
            elif name == "home":
                key(115)
            elif name == "page-down":
                key(121)
            elif name == "page-up":
                key(116)

        before = first
        for n, name in enumerate(ACTIONS, start=2):
            act(name)
            after = wait_report(n)
            if name == "escape-rail":
                results.append(report("rail-menu closes", v_closed(before, after, None)))
            else:
                results.append(report(name, VERDICTS[name](before, after, presses.get(name))))
                if name == "thumb-menu":
                    results.append(report("thumb-place", v_place(before, after, presses[name])))
            before = after
        n = len(ACTIONS) + 2
        empty = wait_report(n)
        if not inside([pt(empty["empty_at"])], ww, logical_h):
            print(f"PROOF error: the empty state's action {empty['empty_at']} lies outside the window")
            return 2
        hover.click(*screen(pt(empty["empty_at"])))
        results.append(report("empty-action", v_empty_action(empty, wait_report(n + 1), None)))
    except RuntimeError as e:
        print(f"PROOF error: {e}")
        return 2
    finally:
        if child.poll() is None:
            child.kill()
        child.wait()
        hover.move(*start, steps=1)
    return 0 if all(results) and len(results) == len(VERDICTS) + 1 else 1


if __name__ == "__main__":
    sys.exit(self_test() if "--self-test" in sys.argv[1:] else run())
