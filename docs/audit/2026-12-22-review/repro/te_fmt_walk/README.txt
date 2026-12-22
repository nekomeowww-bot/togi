mkdir -p proj/node_modules/dep/src proj/src outside
printf 'let  a=1\n' > proj/node_modules/dep/src/d.tg; printf 'let  b=1\n' > proj/src/b.tg; printf 'let  o=1\n' > outside/o.tg
ln -s ../outside proj/link
(cd proj && sumu fmt .)   # exit 0; rewrites node_modules/dep/src/d.tg AND ../outside/o.tg
