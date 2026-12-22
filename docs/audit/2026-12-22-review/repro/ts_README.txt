Repros for areas/testing_std.md. Copy to a scratch dir before running anything with --update/--mutate.
ts_exit0.tg              sumu test <f>            (and --json)         -> exit 0 despite 2 FAIL
ts_unsupported_param.tg  sumu test <f>                                 -> ok (20 cases) with undefined args
ts_contract_nested.tg    sumu test <f>; sumu run ts_contract_main.tg   -> contract tests pass, run throws
ts_fuzz.tg               sumu test <f> --fuzz | sort | uniq -c         -> 20 distinct tuples x5
ts_boolfalse.tg / ts_doctest_bool.tg   sumu test <f>                   -> false results pass
ts_async.tg              sumu test <f>                                 -> lateThrow ok
ts_doctest_skipped.tg    sumu test <f>                                 -> 3 wrong @examples never run
ts_doctest_tsfence.tg    sumu test <f>                                 -> compile error at nonexistent line
ts_forge/                sumu test f.tg --update                       -> golden.snap overwritten, "3 passed"
ts_two_placeholders.tg   sumu test <f> --update (repeat)               -> never updates
ts_toctou.tg             TOCTOU_FILE=$PWD/ts_toctou.tg sumu test ts_toctou.tg --update -> appended lines lost
ts_symlink/proj          sumu test sym.tg --update                     -> ../outside/target.txt rewritten
ts_ansi.tg               sumu test <f> --update; sumu test <f>         -> update ok, plain run fails forever
ts_mutate.tg             sumu test <f> --mutate                        -> '+ -> -' in add "survives" despite doctest
ts_fname/                sumu test ts_fname                            -> silent exit 0
ts_refined.tg            sumu test <f>                                 -> spurious FAILs with undefined
ts_seeded.tg             sumu test <f>; rerun with --seed <printed>    -> round-trips (refuted item)
ts_record_clock.tg       sumu run --record t.jsonl <f>                 -> Clock frozen, sleep does not wait
                         then edit a "result" in t.jsonl to a string and --replay -> accepted
                         sumu run --record copy.tg copy.tg             -> source replaced by trace
ts_std_handlers.mjs      copy packages/std/src/*.ts next to it, rewrite relative imports to './x.ts', run with node 26
