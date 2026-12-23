#!/usr/bin/env python3
"""Run CPM Compose commands, expanding the boot shortcut to a waited start."""
import os
import subprocess
import sys

UP = ["up", "--detach", "--no-build", "--pull", "never"]
WAIT = ["--wait", "--wait-timeout", "240"]


def main():
    separator = sys.argv.index("--")
    compose, arguments = sys.argv[1:separator], sys.argv[separator + 1:]
    if arguments == ["boot"]:
        subprocess.run([*compose, *UP, *WAIT], check=True)
        return
    os.execvp(compose[0], [*compose, *arguments])


if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        sys.exit(str(error))
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
