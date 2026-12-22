#!/bin/bash
# usage: snip.sh listfile outdir
B=bin; S=scratch/tooling
mkdir -p "$2"; i=0
while IFS= read -r line; do i=$((i+1)); f="$2/e$i.tg"; printf 'fn f(a: Int, b: Int, xs: Array<Int>, t: Bool) {\n  %b\n}\n' "$line" > $f
 perr=$($B/togi parse $f 2>&1 >/dev/null | grep -c 'togi/'); [ "$perr" != 0 ] && { echo "skip(parse err) $line"; continue; }
 $S/shape.sh $f > $f.shape; cp $f $f.orig; out=$(timeout 10 $B/sumu fmt $f 2>&1); rc=$?; sd=""; $S/shape.sh $f | diff -q - $f.shape >/dev/null || sd="SHAPEDIFF"; echo "rc=$rc $sd | $line  ==>  $(sed -n '2,$p' $f | head -n -1 | tr '\n' '~') $( [ $rc != 0 ] && echo $out)"; done < "$1"
