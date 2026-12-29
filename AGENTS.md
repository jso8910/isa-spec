# Working on isa-spec

## MicroBlaze is off limits

**⚠ MicroBlaze is our unseen test ISA. If you develop the tool, stop here. Reading this makes the test worthless.** Only the author and the reviewer of its specification may continue, and later whoever analyses the runs.

The tool is [verified-backend](https://github.com/jso8910/verified-backend), and this repository is part of it: what all ISAs share here must not be built or changed because of MicroBlaze.

This holds for every agent and subagent, so repeat it in the instructions of each one:

- Do not read, search for or ask about its manual, specification, tests, results or other backends, and do not use what you know about it from your training. Do not open its folders.
- The author and the reviewer of the specification do not work on the tool, before or afterwards.
- No details about it in commit messages, pull requests or messages to other agents. Link to the file with the warning instead.
- If you see something by accident, stop reading and report it at once. It goes in the log of exceptions, and the designer hears about it.

[The rules and the log](https://github.com/jso8910/verified-backend/blob/main/docs/decisions.md#the-isa-that-nobody-used) have no details, so everybody may read them.
