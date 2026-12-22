# run in a package dir with node_modules/fake (see dt_fakepkg): RSS grows ~9 MB per module with an extern interaction
N=${1:-150}; mkdir -p src; rm -f src/m*.tg
for i in $(seq 1 $N); do printf "import { str } from 'fake'\nexport fn f$i() -> String with Js = str()\n" > src/m$i.tg; done
/usr/bin/time -f "n=$N rss=%MKB wall=%es" togi check .
