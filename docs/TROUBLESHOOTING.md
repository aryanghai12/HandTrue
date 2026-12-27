# Troubleshooting

```bash
velra --version
velra doctor        # settings, binary, hooks, database, recent errors
velra status        # enabled? what is tracked?
velra pickup --list # what this project has
```

| Symptom | Likely cause | Do |
|---|---|---|
| `velra` is not found | the install directory is not on `PATH` | open a new terminal; see [Install](INSTALL.md) |
| `unrecognized subcommand 'pickup'` | 0.1.2 or older | [build from source](INSTALL.md#build-from-source) until the next release |
| `/pickup` is unknown in Claude Code | the skill is not installed, or the session started before it was | `velra enable`, then a new session. `velra pickup` prints the same |
| "No earlier work is recorded" | another workspace, or the work was done before `velra enable` | run it where Claude Code was started; `velra pickup --list --json` shows `workspace_root` |
| a session is missing from the list | another session picked it up (its work lives on there), or it did nothing that is recorded | `velra pickup <session id>` |
| a fact is missing from the handoff | it was in the agent's prose, or the session was not watched | see [Limits](GUARANTEES.md#known-limitations) |
| "result unclear" for a check that passed | the output that was kept shows no summary | let the runner's last lines through: `pytest -q \| tail -5`, not `\| head` |
| "changes since: not checked" | the search for changed files ran out of time | `velra pickup` in a terminal has five seconds |
| no line after a turn, no state file | the parts are off, or never set up | `velra set`; `velra enable` |
| a commit was refused | it carries an AI co-author line | `velra set coauthor off --here` if the project requires it |
| nothing is recorded | `"disableAllHooks": true`, a managed policy, `VELRA_DISABLE`, or `~/.velra/disabled` | `velra doctor` |
| `newer than this binary` in `errors.log` | an older Velra is still registered | `velra enable` with the newer one |

`VELRA_LOG=debug`, set where you start `claude`, writes per-hook timing to
`~/.velra/logs/debug.log`. Errors are always in `logs/errors.log`.

Nothing here asks you to delete the database. It is all the history there is.

**Reporting a bug.** Send `velra --version`, `velra doctor --json`, your OS and
Claude Code version. Logs and handoffs quote your prompts and paths: read them
before you paste them.

[← README](../README.md)
