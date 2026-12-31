#!/usr/bin/env python3
"""Discord's builds for phones (task 5.4.6), run by `.github/workflows/mobile-watch.yml`.

Discord's manifest API knows no phones, so the version comes from where users get the app: its
public page in the Play Store (Android) and Apple's lookup API (iPhone). Both show Stable only, and
a release that goes out in steps may be on some phones earlier. The apps cannot be had there without
a phone, so nothing is taken apart here: a new version gets an issue, somebody with a phone checks
it, and closing the issue as completed says that PhoeCord works on it.

    python scripts/mobile_watch.py version PLATFORM          # android or ios; what the store has now
    python scripts/mobile_watch.py report PLATFORM VERSION   # JSON: name, prefix, title, body, tried, works
    python scripts/mobile_watch.py closed                    # JSON for the closed issue in $TITLE

Standard library only.
"""

import json
import os
import re
import sys
import time
import urllib.request

AGENT = "app-version-watch/1.0"
SIGNATURES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "signatures")
VERSION = r"\d{1,5}\.\d{1,5}(?:\.\d{1,5})?"
IOS_APP = "com.hammerandchisel.discord"


def android_version(page):
    """The version in the page's data, `[[["359.24 - Stable"]]`; None if the page has none."""
    found = set(re.findall(r'\[\[\["(' + VERSION + r')(?: - Stable)?"\]\]', page))
    return found.pop() if len(found) == 1 else None


def ios_version(answer):
    """The version in the lookup API's answer; None if it is not about Discord."""
    try:
        apps = [a for a in json.loads(answer)["results"] if a.get("bundleId") == IOS_APP]
        version = apps[0]["version"]
    except (ValueError, KeyError, IndexError, TypeError, AttributeError):
        return None
    return version if isinstance(version, str) and re.fullmatch(VERSION, version) else None


PLATFORMS = {
    "android": {
        "name": "Android",
        "store": "the Play Store",
        "url": "https://play.google.com/store/apps/details?id=com.discord&hl=en&gl=US",
        "read": android_version,
        "tried": "android-tried.txt",
        "works": "PhoeCord works on it.",
        "check": (
            "To check, on a phone or emulator that got this version from the Play Store:\n\n"
            "1. `cargo run -p phoecord-android-check -- <folder with its APKs>` says that PhoeCord fits "
            "(`docs/phase-5/ai/android-new-build.md`).\n"
            "2. Patch and install it (`docs/phase-5/ai/android-build-windows.md` or the installer).\n"
            "3. Phoenix starts, `adb logcat -s PhoeCord` says `alive` and `engine ready`.\n"
            "4. The PhoeCord row is in Discord's settings, `/phoecord plugins` answers, NoTrack works.\n\n"
        ),
    },
    "ios": {
        "name": "iPhone",
        "store": "the App Store",
        "url": "https://itunes.apple.com/lookup?id=985746746&country=us",
        "read": ios_version,
        "tried": "ios-tried.txt",
        "works": "PhoeCord works on it, as an experiment: through PhoeCord on a computer in the same Wi-Fi.",
        "check": (
            "PhoeCord on an iPhone is an experiment: the app is not changed, its traffic goes through "
            "PhoeCord on a computer. To check, on an iPhone with this version from the App Store:\n\n"
            "1. `phoecord dev phone` on the computer, then its steps on the phone "
            "(`docs/phase-5/ai/ios-facts.md`, section 6).\n"
            "2. Discord connects: PhoeCord says so in its output.\n"
            "3. MessageLogger keeps a deleted message on the phone's screen.\n"
            "4. Say here which client it was, the old one or Phoenix.\n\n"
        ),
    },
}


def platform(key):
    if key not in PLATFORMS:
        sys.exit("not a platform: " + ", ".join(PLATFORMS))
    return PLATFORMS[key]


def cmd_version(p):
    for attempt in range(3):
        try:
            req = urllib.request.Request(p["url"], headers={"User-Agent": AGENT})
            with urllib.request.urlopen(req, timeout=60) as resp:
                version = p["read"](resp.read(16 << 20).decode("utf-8", "replace"))
        except OSError as e:
            print(f"{p['store']} did not answer: {e}", file=sys.stderr)
            version = None
        if version:
            print(version)
            return
        if attempt < 2:
            time.sleep(10)
    # Not a quiet run: the answer may have changed, and then new builds would be missed unseen.
    sys.exit(f"no version from {p['store']}")


def tried(version, path):
    with open(path, encoding="utf-8") as f:
        lines = [line.split("#")[0].strip() for line in f]
    return version in lines


def report(p, version, known):
    if not re.fullmatch(VERSION, version):
        sys.exit("not a version")
    prefix = f"Discord build {version} ({p['name']})"
    if known:
        state, body = "PhoeCord works", f"PhoeCord was tried on this build and works (`signatures/{p['tried']}`)."
    else:
        state = "not checked yet"
        body = (
            f"{p['store'][0].upper()}{p['store'][1:]} has Discord {version} for {p['name']}. "
            f"PhoeCord has not been tried on it.\n\n{p['check']}"
            f"If it works, add the version to `signatures/{p['tried']}` and close this issue as completed: "
            "#discord-builds is told then. If it does not, write here what is missing."
        )
    return {"name": p["name"], "prefix": prefix, "title": f"{prefix}: {state}", "body": body,
            "tried": known, "works": p["works"]}


def closed(title):
    names = "|".join(p["name"] for p in PLATFORMS.values())
    m = re.match(rf"^Discord build ({VERSION}) \(({names})\):", title)
    if not m:
        return {"version": "", "name": "", "works": ""}
    works = next(p["works"] for p in PLATFORMS.values() if p["name"] == m.group(2))
    return {"version": m.group(1), "name": m.group(2), "works": works}


def main():
    cmd, args = (sys.argv[1] if len(sys.argv) > 1 else ""), sys.argv[2:]
    if cmd == "version" and len(args) == 1:
        cmd_version(platform(args[0]))
    elif cmd == "report" and len(args) == 2:
        p = platform(args[0])
        print(json.dumps(report(p, args[1], tried(args[1], os.path.join(SIGNATURES, p["tried"])))))
    elif cmd == "closed" and not args:
        print(json.dumps(closed(os.environ.get("TITLE", ""))))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
