# Troubleshooting

```bash
handtrue --version
handtrue doctor        # settings, binary, hooks, database, recent errors
handtrue status        # enabled? what is tracked?
handtrue pickup --list # what this project has
```

| Symptom | Likely cause | Do |
|---|---|---|
| `handtrue` is not found | the install directory is not on `PATH` | open a new terminal; see [Install](INSTALL.md) |
| "the hooks of Velra … are registered" | HandTrue has not taken over from its earlier name, or `velra enable` was run again | `handtrue enable` ([From Velra](INSTALL.md#from-velra)) |
| `Could not copy Velra's record` | `~/.velra/velra.db` is damaged or in use | try again; to start without it, move `~/.velra` away |
| `/pickup` is unknown in Claude Code | the skill is not installed, or the session started before it was | `handtrue enable`, then a new session. `handtrue pickup` prints the same |
| "No earlier work is recorded" | another workspace, or the work was done before `handtrue enable` | run it where Claude Code was started; `handtrue pickup --list --json` shows `workspace_root` |
| a session is missing from the list | another session picked it up (its work lives on there), or it did nothing that is recorded | `handtrue pickup <session id>` |
| a fact is missing from the handoff | it was in the agent's prose, or the session was not watched | see [Limits](GUARANTEES.md#known-limitations) |
| "result unclear" for a check that passed | the output that was kept shows no summary | let the runner's last lines through: `pytest -q \| tail -5`, not `\| head` |
| "changes since: not checked" | the search for changed files ran out of time | `handtrue pickup` in a terminal has five seconds |
| no line after a turn, no state file | the parts are off, or never set up | `handtrue set`; `handtrue enable` |
| a commit was refused | it carries an AI co-author line | `handtrue set coauthor off --here` if the project requires it |
| nothing is recorded | `"disableAllHooks": true`, a managed policy, `HANDTRUE_DISABLE`, or `~/.handtrue/disabled` | `handtrue doctor` |
| `newer than this binary` in `errors.log` | an older HandTrue is still registered | `handtrue enable` with the newer one |

`HANDTRUE_LOG=debug`, set where you start `claude`, writes per-hook timing to
`~/.handtrue/logs/debug.log`. Errors are always in `logs/errors.log`.

Nothing here asks you to delete the database. It is all the history there is.

**Reporting a bug.** Send `handtrue --version`, `handtrue doctor --json`, your OS and
Claude Code version. Logs and handoffs quote your prompts and paths: read them
before you paste them.

[← README](../README.md)
