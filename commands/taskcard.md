---
description: Run the taskcard CLI (task cards and shared facts for multi-agent work)
argument-hint: [new|show|lint|fact|list|path|init|cheatsheet] ...
allowed-tools: Bash(taskcard:*)
---

Run taskcard with these arguments: `$ARGUMENTS`. If they are empty, run `taskcard cheatsheet` instead.

Pass each argument single-quoted as one literal word (a `fact` text is one argument). If the arguments contain `;`, `&`, `|`, a backtick, `$(`, `)` or a newline outside the quoted fact text, do not run anything: say the arguments look like shell syntax and show the usage line from `taskcard cheatsheet`. Run exactly one `taskcard ...` command, nothing chained.

Then explain the output in a few lines: what was created or checked, the card path if one was printed, and the next step (for example `lint` before handing a card to a worker). If the command fails, show the error and the usage line. The `taskcard` binary must be on `PATH`.
