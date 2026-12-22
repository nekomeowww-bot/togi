#!/bin/bash
# usage: fmtrun.sh dir  -> per-file fmt, log status
B=bin
find "$1" \( -name '*.tg' -o -name '*.tgx' \) | sort | while read f; do
  out=$(timeout 20 $B/sumu fmt "$f" 2>&1); rc=$?
  echo "$rc $f $(echo "$out" | head -2 | tr '\n' ' ')"
done
