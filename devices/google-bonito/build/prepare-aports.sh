#!/bin/sh
# Only on this build branch, never in the port: abuild 3.19.0_rc1 (14/12/2026)
# leaves the APKBUILD it rewrites readable by its owner alone, and pmbootstrap
# copies it as another user ("Permission denied"). Copy it as root.
# Delete this branch once a newer abuild is out.
f="$HOME/pmbootstrap/pmb/build/checksum.py"
sed -i 's/run\.user(\["cp", source, target\])/run.root(["cp", source, target])/' "$f"
grep -q 'run\.root(\["cp", source, target\])' "$f" || echo "::warning::pmbootstrap changed, the checksum fix was not applied"
