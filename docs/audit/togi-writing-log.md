# togi writing log

This log tracks mistakes you make while you write `.tg` and `.tgx` code. Each row pairs the code you wrote with the compiler message you got. You audit this log to find diagnostics that do not lead to the fix and docs that send you astray.

## Running a probe

1. Pick a small task and give a cheaper model `docs/cheatsheet.md` plus the task text. Give it nothing else about togi.
2. Run `sumu check <path> --json` on what the model wrote.
3. Copy each compiler `message` into the table word for word. Escape any `|` character as `\|` so the table stays intact.
4. Mark `Helped?` with `y` when the diagnostic led straight to the fix, `p` when it helped after a second look, and `n` when it did not help. Write the change you made in `Fix`.

`Kind` names where the mistake sat. Use `syntax` for a form the parser rejects, `type` for a type error, `effect` for an effect row error, `interop` for a JavaScript or `.d.ts` boundary error, and `api` for a wrong call to a standard library function.

## Entries

| Date | Task | Kind | Wrote | Compiler said (verbatim) | Helped? | Fix | Model |
| --- | --- | --- | --- | --- | --- | --- | --- |
|  |  |  |  |  |  |  |  |

## Recurring habits

No patterns yet. Add a bullet here when one pattern shows up in three or more rows. Name each pattern by the mistake, then list the dates that show it.
