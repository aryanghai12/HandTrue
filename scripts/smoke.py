"""A full product pass against a locally built release binary.

    cargo build --release -p handtrue && python scripts/smoke.py

Drives the hook path exactly as Claude Code would - enable, a task with a
failing test and an abandoned edit, `/pickup` in a new session, then status,
doctor and disable. It
touches nothing outside a temporary directory and never reads or writes the
real Claude Code settings.

This is the automated half of docs/E2E_CHECKLIST.md; the checklist still
covers what only a real Claude Code session can show.
"""
import io, json, os, shutil, subprocess, sys, tempfile

# HandTrue's own output carries U+2713. Windows still hands Python a
# cp1252 stdout by default, which raises UnicodeEncodeError on the first line
# this script prints, so reconfigure rather than ask every caller to export
# PYTHONUTF8=1.
for stream in (sys.stdout, sys.stderr):
    if hasattr(stream, 'reconfigure'):
        stream.reconfigure(encoding='utf-8', errors='replace')

exe = os.path.abspath('target/release/handtrue.exe' if os.name == 'nt' else 'target/release/handtrue')
root = os.path.join(tempfile.gettempdir(), 'handtrue-e2e')
shutil.rmtree(root, ignore_errors=True)
home, proj, cfg = (os.path.join(root, d) for d in ('home', 'proj', 'claude'))
os.makedirs(os.path.join(proj, 'src')); os.makedirs(cfg)
env = dict(os.environ, HANDTRUE_HOME=home, CLAUDE_CONFIG_DIR=cfg, CLAUDE_PROJECT_DIR=proj,
           HANDTRUE_CLAUDE_VERSION='2.1.268', TZ='UTC')
settings = os.path.join(cfg, 'settings.json')
io.open(settings, 'w', encoding='utf-8', newline='').write('{\n  // my settings\n  "model": "opus"\n}\n')
before = io.open(settings, encoding='utf-8', newline='').read()

def write(text):
    # Bytes exactly as a tool would leave them: no CRLF translation.
    io.open(f, 'w', newline='').write(text)

def cli(*args, stdin=None):
    r = subprocess.run([exe, *args], input=(stdin or '').encode(), capture_output=True, env=env)
    return r.returncode, r.stdout.decode('utf-8', 'replace'), r.stderr.decode('utf-8', 'replace')

def hook(name, payload):
    code, out, err = cli('hook', name, stdin=json.dumps(payload))
    assert code == 0 and not err, (name, code, err)
    return out

print('== enable'); print(cli('enable')[1].strip())
S = {"session_id": "e2e-1", "cwd": proj, "transcript_path": os.path.join(root, 't.jsonl')}
f = os.path.join(proj, 'src', 'auth.py')
ORIGINAL, TRIED = 'max_age = None\n', 'max_age = 0\n'
write(ORIGINAL)

hook('session-start', {**S, "hook_event_name": "SessionStart", "source": "startup"})
hook('user-prompt-submit', {**S, "hook_event_name": "UserPromptSubmit", "prompt_id": "p1",
     "prompt": "fix the flaky logout test and keep the session cookie behaviour intact"})

# PostToolUse fires after the edit is on disk.
write(TRIED)
hook('post-tool-use', {**S, "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_use_id": "t1",
     "tool_input": {"file_path": f, "old_string": "max_age = None", "new_string": "max_age = 0"},
     "tool_response": {"filePath": f, "originalFile": ORIGINAL}})
hook('post-tool-use', {**S, "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": "t2",
     "tool_input": {"command": "pytest tests/test_auth.py -x"},
     "tool_response": {"stdout": 'E   assert response.cookies["session"] is None\ntests/test_auth.py:88: AssertionError\n',
                       "stderr": "", "exit_code": 1, "interrupted": False}})
# The approach is abandoned: the file goes back to what it was.
write(ORIGINAL)
hook('post-tool-use', {**S, "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_use_id": "t3",
     "tool_input": {"file_path": f, "old_string": "max_age = 0", "new_string": "max_age = None"},
     "tool_response": {"filePath": f, "originalFile": TRIED}})
hook('stop', {**S, "hook_event_name": "Stop"})
cli('reduce', stdin='{}')

print('\n== /pickup in a new session')
N = {**S, "session_id": "e2e-2"}
hook('session-start', {**N, "hook_event_name": "SessionStart", "source": "startup"})
got = hook('user-prompt-submit', {**N, "hook_event_name": "UserPromptSubmit",
                                  "prompt_id": "p2", "prompt": "/pickup"})
if got.strip():
    handoff = json.loads(got)["hookSpecificOutput"]["additionalContext"]
else:
    # Out of time, on a busy machine: the skill then has the agent run this.
    print('(the hook ran out of time; using `handtrue pickup`)')
    handoff = cli('pickup', 'e2e-1')[1]
print(handoff)
for wanted in ('fix the flaky logout test', 'FAILED `pytest tests/test_auth.py -x`',
               'changed `max_age = None` to `max_age = 0`'):
    assert wanted in handoff, wanted

print('\n== nothing is added that was not asked for')
out = hook('user-prompt-submit', {**N, "hook_event_name": "UserPromptSubmit", "prompt_id": "p3", "prompt": "go on"})
assert not out.strip(), out

print('\n== status'); print(cli('status')[1].strip())
print('\n== doctor'); code, out, _ = cli('doctor'); print(out.strip()); print('exit', code)
print('\n== disable'); print(cli('disable', '--yes')[1].strip())
assert io.open(settings, encoding='utf-8', newline='').read() == before, 'the settings file is not what it was'
print('\nOK: the settings file is byte for byte what it was')
