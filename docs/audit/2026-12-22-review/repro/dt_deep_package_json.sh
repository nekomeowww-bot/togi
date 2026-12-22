# makes node_modules/deep/package.json that overflows the stack of togi check
mkdir -p node_modules/deep src
python3 -c "print('{\"name\":\"deep\",\"zzz\":' + '['*300000 + ']'*300000 + '}')" > node_modules/deep/package.json
echo 'export const x = 1' > node_modules/deep/index.js
printf "import { x } from 'deep'\nfn main() -> () with Js { console.log(x) }\nmain()\n" > src/deep.tg
# togi check src/deep.tg  -> "thread 'main' has overflowed its stack", exit 134
