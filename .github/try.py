"""Uses the launcher on a computer nobody sits in front of and takes pictures.

    python3 .github/try.py <program> <folder for pictures>

The program has to be built with the feature `driver`. Its data goes into a folder of its own.
"""

import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading

STEPS = """
wait 4000
picture 1-empty
click label:"New instance"
wait 1500
picture 2-new
click label:"Create"
wait 2500
picture 3-instance
click id:instance-tabs-4
wait 1500
picture 4-options
click label:"Discover"
wait 6000
picture 5-discover
click label:"Library"
wait 1500
picture 6-library
desktop 7-desktop
"""


def main():
    program, pictures = map(pathlib.Path, sys.argv[1:3])
    pictures.mkdir(parents=True, exist_ok=True)
    data = pathlib.Path(tempfile.mkdtemp())
    (data / "config.toml").write_text('locale = "en"\n')
    # The setup only ends once somebody is signed in. Without a sign-in in the keyring, this one is
    # only good for looking at the pages: games do not start with it.
    player = {"id": "test", "username": "Test", "uuid": "", "active": True, "skin_url": None}
    accounts = {"accounts": [player | {"expires_at": 0, "created_at": 0}]}
    (data / "accounts.json").write_text(json.dumps(accounts))
    env = dict(
        os.environ,
        XCVOXEL_DATA_DIR=str(data),
        GPUI_KIT_DRIVER="stdin",
        GPUI_KIT_DRIVER_SIZE="1280x820",
        RUST_BACKTRACE="1",
    )
    app = subprocess.Popen(
        # Finds `xcvoxel.exe` on Windows.
        [shutil.which(program.resolve())],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        encoding="utf-8",
    )
    # Whatever hangs must not use up the time of the whole job.
    threading.Timer(180, app.kill).start()

    def send(line):
        app.stdin.write(line + "\n")
        app.stdin.flush()
        for answer in app.stdout:
            if answer.startswith("{"):
                return json.loads(answer)
        sys.exit(f"the launcher is gone after: {line}")

    failed = False
    for step in STEPS.split("\n"):
        command, _, name = step.partition(" ")
        if command == "picture":
            picture = pictures / f"{name}.png"
            if sys.platform == "linux":
                # GPUI cannot draw into a file there.
                subprocess.run(["import", "-window", "root", picture], check=True)
                answer = {"ok": True}
            else:
                answer = send(f'screenshot "{picture.resolve().as_posix()}"')
        elif command == "desktop":
            # With what the system draws around the window.
            if sys.platform != "darwin":
                continue
            subprocess.run(["screencapture", "-x", pictures / f"{name}.png"], check=True)
            answer = {"ok": True}
        elif command:
            answer = send(step)
        else:
            continue
        print(step, "->", "ok" if answer.get("ok") else answer.get("error"), flush=True)
        failed |= not answer.get("ok")
    app.stdin.write("quit\n")
    app.stdin.close()
    code = app.wait(20)
    print("ended with", code, flush=True)
    # A timer would keep the script alive.
    os._exit(1 if failed or code else 0)


main()
