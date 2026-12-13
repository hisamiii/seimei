#!/usr/bin/env python3
"""Unit and end-to-end harness tests for staged agy lifecycle hooks."""

import json
import os
import shutil
import stat
import subprocess
import tempfile
import time
import unittest

HOOKS_DIR = os.path.dirname(os.path.abspath(__file__))


def worker_env(extra=None):
    """Return an environment with SEIMEI_WORKER=1 set."""
    env = os.environ.copy()
    env["SEIMEI_WORKER"] = "1"
    if extra:
        env.update(extra)
    return env


def non_worker_env(value=None):
    """Return an environment with SEIMEI_WORKER unset (or set to value)."""
    env = os.environ.copy()
    if value is None:
        env.pop("SEIMEI_WORKER", None)
    else:
        env["SEIMEI_WORKER"] = value
    return env


def run_hook(script_name, payload, cwd=HOOKS_DIR, env=None):
    """Run a hook script with JSON (or raw string) stdin and return (rc, parsed, elapsed_ms, stderr)."""
    script_path = os.path.join(HOOKS_DIR, script_name)
    stdin_text = payload if isinstance(payload, str) else json.dumps(payload)
    run_env = worker_env() if env is None else env
    t0 = time.perf_counter()
    proc = subprocess.run(
        ["python3", "-BS", script_path],
        input=stdin_text,
        cwd=cwd,
        env=run_env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=5,
        check=False,
    )
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    parsed = json.loads(proc.stdout)
    return proc.returncode, parsed, elapsed_ms, proc.stderr


def run_shell_cmd(command, payload, cwd, env=None):
    """Run a hooks.json shell command string via sh -c from cwd."""
    stdin_text = payload if isinstance(payload, str) else json.dumps(payload)
    run_env = worker_env() if env is None else env
    t0 = time.perf_counter()
    proc = subprocess.run(
        ["sh", "-c", command],
        input=stdin_text,
        cwd=cwd,
        env=run_env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=5,
        check=False,
    )
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    parsed = json.loads(proc.stdout)
    return proc.returncode, parsed, elapsed_ms, proc.stderr


class TestHooksManifest(unittest.TestCase):
    def test_hooks_json_contract(self):
        manifest_path = os.path.join(HOOKS_DIR, "hooks.json")
        with open(manifest_path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
        self.assertIn("seimei-lifecycle", data)
        entry = data["seimei-lifecycle"]

        # PreToolUse read_file truncation is removed.
        self.assertNotIn("PreToolUse", entry)
        self.assertFalse(os.path.exists(os.path.join(HOOKS_DIR, "pre_tool_use.py")))

        # Flat handler lists.
        for flat_event in ("SessionStart", "PreInvocation", "Stop"):
            self.assertIsInstance(entry[flat_event], list)
            self.assertGreaterEqual(len(entry[flat_event]), 1)
            for handler in entry[flat_event]:
                self.assertEqual(handler.get("type"), "command")
                self.assertIn("command", handler)
                self.assertNotIn("matcher", handler)

        # PostToolUse matches all tools so inspectStreak resets across tool types.
        self.assertIsInstance(entry["PostToolUse"], list)
        self.assertEqual(len(entry["PostToolUse"]), 1)
        group = entry["PostToolUse"][0]
        self.assertEqual(group["matcher"], "*")
        self.assertEqual(group["hooks"][0]["timeout"], 5)


class TestHooksBehavior(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="agy-hooks-test-")
        self.repo = os.path.join(self.tmp, "repo")
        self.artifacts = os.path.join(self.tmp, "artifacts")
        os.makedirs(self.repo, exist_ok=True)
        os.makedirs(self.artifacts, exist_ok=True)
        self.conv_id = "conv-test-001"

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def base_payload(self, event_name, extra=None):
        data = {
            "conversationId": self.conv_id,
            "workspacePaths": [self.repo],
            "artifactDirectoryPath": self.artifacts,
            "modelName": "gemini-4-neon-high",
            "hookEventName": event_name,
            "cwd": self.repo,
        }
        if extra:
            data.update(extra)
        return data

    def test_worker_scoping_fail_open_when_unset(self):
        # Populate state under SEIMEI_WORKER=1 so both PreInvocation and Stop would fire.
        bad_py = os.path.join(self.repo, "bad.py")
        with open(bad_py, "w", encoding="utf-8") as fh:
            fh.write("def oops(:\n")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": bad_py}}}),
        )

        stop_payload = self.base_payload(
            "Stop",
            {"executionNum": 0, "terminationReason": "NO_TOOL_CALL", "fullyIdle": True, "continuationActive": False},
        )
        for env in (non_worker_env(None), non_worker_env("0")):
            for script, payload in (
                ("session_start.py", self.base_payload("SessionStart")),
                ("post_tool_use.py", self.base_payload("PostToolUse", {"toolCall": {"id": "t2", "name": "edit_file", "args": {"Path": bad_py}}})),
                ("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1})),
                ("stop.py", stop_payload),
            ):
                rc, out, _, err = run_hook(script, payload, env=env)
                self.assertEqual(rc, 0, err)
                self.assertEqual(out, {}, f"{script} must stay silent when SEIMEI_WORKER != 1")

    def test_session_start_snapshot_generic_tools_and_latency(self):
        subprocess.run(["git", "init", "-q"], cwd=self.repo, check=True)
        for i in range(35):
            os.makedirs(os.path.join(self.repo, f"dir_{i:02d}"), exist_ok=True)
        with open(os.path.join(self.repo, "dirty.txt"), "w", encoding="utf-8") as fh:
            fh.write("dirty\n")

        payload = self.base_payload("SessionStart")
        run_hook("session_start.py", payload)
        rc, out, elapsed_ms, err = run_hook("session_start.py", payload)
        self.assertEqual(rc, 0, err)
        self.assertLess(elapsed_ms, 50.0, f"SessionStart took {elapsed_ms:.1f}ms")
        msg = out["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn(self.repo, msg)
        self.assertIn("git: dirty=1", msg)
        self.assertIn("(+6 more)", msg)
        self.assertIn("tools:", msg)
        allowed_tools = {"cargo", "pytest", "ruff", "node", "none"}
        for part in msg.split(" | "):
            if part.startswith("tools: ") or part.startswith("missing: "):
                names = {n.strip() for n in part.split(": ", 1)[1].split(",") if n.strip()}
                self.assertTrue(names.issubset(allowed_tools), f"Unexpected tool names: {names}")

    def test_clean_edits_zero_tokens_and_fast(self):
        py_file = os.path.join(self.repo, "clean.py")
        json_file = os.path.join(self.repo, "clean.json")
        toml_file = os.path.join(self.repo, "clean.toml")
        js_file = os.path.join(self.repo, "clean.js")
        with open(py_file, "w", encoding="utf-8") as fh:
            fh.write("def add(a, b):\n    return a + b\n")
        with open(json_file, "w", encoding="utf-8") as fh:
            fh.write('{"ok": true}\n')
        with open(toml_file, "w", encoding="utf-8") as fh:
            fh.write('name = "demo"\n')
        with open(js_file, "w", encoding="utf-8") as fh:
            fh.write("export function ok() { return 1; }\n")

        for path in (py_file, json_file, toml_file, js_file):
            payload = self.base_payload(
                "PostToolUse",
                {"toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": path}}},
            )
            rc, out, elapsed_ms, err = run_hook("post_tool_use.py", payload)
            self.assertEqual(rc, 0, err)
            self.assertEqual(out, {})
            self.assertLess(elapsed_ms, 100.0, f"Clean edit {os.path.basename(path)} took {elapsed_ms:.1f}ms")

        rc, pre_out, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1}))
        self.assertEqual(rc, 0)
        self.assertEqual(pre_out, {})

    def test_broken_python_json_toml_js_and_jsonc_skip(self):
        bad_py = os.path.join(self.repo, "broken.py")
        with open(bad_py, "w", encoding="utf-8") as fh:
            fh.write("def oops(:\n    pass\n")
        rc, out, _, _ = run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t1", "name": "write_file", "args": {"Path": bad_py}}}),
        )
        self.assertEqual(rc, 0)
        self.assertEqual(out, {})

        # PreInvocation injects the diagnostic once, then clears it.
        rc, pre1, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1}))
        self.assertEqual(rc, 0)
        msg = pre1["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("broken.py", msg)
        self.assertIn("SyntaxError", msg)
        self.assertLess(len(msg.splitlines()), 10)

        rc, pre2, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 2}))
        self.assertEqual(rc, 0)
        self.assertEqual(pre2, {})

        # JSONC files with comments and trailing commas are skipped cleanly.
        for name in ("tsconfig.json", "jsconfig.json", "tsconfig.app.json", "settings.jsonc"):
            jsonc_path = os.path.join(self.repo, name)
            with open(jsonc_path, "w", encoding="utf-8") as fh:
                fh.write("// comment\n{\n  \"compilerOptions\": { \"strict\": true, },\n}\n")
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": "jc", "name": "edit_file", "args": {"Path": jsonc_path}}}),
            )
        _, pre_jsonc, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 3}))
        self.assertEqual(pre_jsonc, {})

        # Strict broken JSON still fails.
        bad_json = os.path.join(self.repo, "broken.json")
        with open(bad_json, "w", encoding="utf-8") as fh:
            fh.write('{"a": 1,}\n')
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t2", "name": "edit_file", "args": {"Path": bad_json}}}),
        )
        _, pre_json, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 4}))
        msg_json = pre_json["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("broken.json", msg_json)
        self.assertIn("JSONDecodeError", msg_json)

        # Broken TOML.
        bad_toml = os.path.join(self.repo, "broken.toml")
        with open(bad_toml, "w", encoding="utf-8") as fh:
            fh.write("key = [1, 2\n")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t3", "name": "edit_file", "args": {"Path": bad_toml}}}),
        )
        _, pre_toml, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 5}))
        msg_toml = pre_toml["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("broken.toml", msg_toml)
        self.assertIn("TOMLDecodeError", msg_toml)

        # Broken JS (if node is installed).
        if shutil.which("node"):
            bad_js = os.path.join(self.repo, "broken.js")
            with open(bad_js, "w", encoding="utf-8") as fh:
                fh.write("function f( { return 1; }\n")
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": "t4", "name": "edit_file", "args": {"Path": bad_js}}}),
            )
            _, pre_js, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 6}))
            msg_js = pre_js["injectSteps"][0]["systemMessage"]["systemMessage"]
            self.assertIn("broken.js", msg_js)
            self.assertLess(len(msg_js.splitlines()), 10)

    def test_ruff_hard_error_select_and_truncation(self):
        fake_bin = os.path.join(self.tmp, "fakebin")
        args_log = os.path.join(self.tmp, "ruff_args.txt")
        os.makedirs(fake_bin, exist_ok=True)
        fake_ruff = os.path.join(fake_bin, "ruff")
        with open(fake_ruff, "w", encoding="utf-8") as fh:
            fh.write(
                f"#!/usr/bin/env sh\nprintf '%s\\n' \"$@\" > {args_log}\n"
                "for i in $(seq 1 15); do echo \"lint.py:$i:1: F821 undef $i\"; done\nexit 1\n"
            )
        os.chmod(fake_ruff, 0o755)

        py_file = os.path.join(self.repo, "lint.py")
        with open(py_file, "w", encoding="utf-8") as fh:
            fh.write("print(missing_name)\n")

        env = worker_env({"PATH": fake_bin + os.pathsep + os.environ.get("PATH", "")})
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": py_file}}}),
            env=env,
        )
        with open(args_log, "r", encoding="utf-8") as fh:
            ruff_args = fh.read()
        self.assertIn("E9,F63,F7,F82", ruff_args)
        self.assertNotIn("F401", ruff_args)

        _, pre_out, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1}), env=env)
        msg = pre_out["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("F821", msg)
        diag_lines = msg.splitlines()[1:]
        self.assertLess(len(diag_lines), 10)
        self.assertIn("more lines", diag_lines[-1])

    def test_doom_loop_guard_thresholds(self):
        target = os.path.join(self.repo, "loop.py")
        with open(target, "w", encoding="utf-8") as fh:
            fh.write("x = 1\n")

        for i in range(1, 6):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"e{i}", "name": "edit_file", "args": {"Path": target}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": i}))
            self.assertEqual(pre, {}, f"Edit {i} should stay silent")

        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "e6", "name": "edit_file", "args": {"Path": target}}}),
        )
        _, pre6, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 6}))
        msg6 = pre6["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("Loop guard", msg6)
        self.assertIn("loop.py", msg6)
        self.assertIn("6 times", msg6)

        for i in range(7, 12):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"e{i}", "name": "edit_file", "args": {"Path": target}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": i}))
            self.assertEqual(pre, {}, f"Edit {i} should stay silent")

        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "e12", "name": "edit_file", "args": {"Path": target}}}),
        )
        _, pre12, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 12}))
        msg12 = pre12["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("12 times", msg12)

    def test_sequential_inspection_batching_and_non_inspect_reset(self):
        run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 0}))
        for turn in range(1, 4):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"r{turn}", "name": "read_file", "args": {"Path": "a.py"}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": turn}))
            self.assertEqual(pre, {}, f"Inspection turn {turn} should stay silent")

        # A non-inspection tool (like invoke_subagent or MCP call) resets the streak.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "s1", "name": "invoke_subagent", "args": {}}}),
        )
        _, pre_reset, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 4}))
        self.assertEqual(pre_reset, {})

        # Now run 4 consecutive sequential inspection turns -> fires once on turn 4.
        for idx, tool in enumerate(("read_file", "grep_search", "read_file", "run_command"), start=5):
            args = {"CommandLine": "rg foo"} if tool == "run_command" else {"Path": "a.py"}
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"i{idx}", "name": tool, "args": args}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": idx}))
            if idx < 8:
                self.assertEqual(pre, {})
            else:
                msg = pre["injectSteps"][0]["systemMessage"]["systemMessage"]
                self.assertIn("4 sequential inspection turns", msg)

        # Turn after threshold stays silent.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "r9", "name": "read_file", "args": {"Path": "b.py"}}}),
        )
        _, pre9, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 9}))
        self.assertEqual(pre9, {})

        # Batched turn (>=3 tools in one round) resets the streak.
        for idx in range(3):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"b{idx}", "name": "read_file", "args": {"Path": f"f{idx}.py"}}}),
            )
        _, pre_batch, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 10}))
        self.assertEqual(pre_batch, {})

    def test_stop_gate_verification_rules(self):
        stop_normal = self.base_payload(
            "Stop",
            {"executionNum": 0, "terminationReason": "NO_TOOL_CALL", "fullyIdle": True, "continuationActive": False},
        )

        # Read-only session stays silent.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "r1", "name": "read_file", "args": {"Path": "README.md"}}}),
        )
        _, out_ro, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_ro, {})

        # Markdown-only edit stays silent.
        md_file = os.path.join(self.repo, "notes.md")
        with open(md_file, "w", encoding="utf-8") as fh:
            fh.write("# notes\n")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "m1", "name": "write_file", "args": {"Path": md_file}}}),
        )
        _, out_md, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_md, {})

        # Code file edit without check blocks once.
        py_file = os.path.join(self.repo, "app.py")
        with open(py_file, "w", encoding="utf-8") as fh:
            fh.write("x = 42\n")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "c1", "name": "edit_file", "args": {"Path": py_file}}}),
        )
        _, out_block, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_block.get("decision"), "continue")
        self.assertIn("app.py", out_block.get("reason", ""))

        # Second Stop with continuationActive=true allows stop.
        stop_cont = dict(stop_normal, continuationActive=True, executionNum=1)
        _, out_cont, _, _ = run_hook("stop.py", stop_cont)
        self.assertEqual(out_cont, {})

        # Non-normal terminationReason allows stop.
        stop_cancel = dict(stop_normal, terminationReason="USER_CANCELED")
        _, out_cancel, _, _ = run_hook("stop.py", stop_cancel)
        self.assertEqual(out_cancel, {})

        # Daemon or backgrounded run_command does NOT clear needsVerification.
        for bg_args in (
            {"CommandLine": "cargo test", "IsDaemon": True, "WaitMsBeforeAsync": 5000},
            {"CommandLine": "pytest -q", "WaitMsBeforeAsync": 500},
            {"CommandLine": "make", "WaitMsBeforeAsync": 250},
        ):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": "bg", "name": "run_command", "args": bg_args}}),
            )
            _, out_bg, _, _ = run_hook("stop.py", stop_normal)
            self.assertEqual(out_bg.get("decision"), "continue", f"Background cmd {bg_args} should not clear gate")

        # Foreground attempted verification clears needsVerification EVEN if failing (so blocked reports are not trapped).
        run_hook(
            "post_tool_use.py",
            self.base_payload(
                "PostToolUse",
                {
                    "toolCall": {"id": "cmd_fail", "name": "run_command", "args": {"CommandLine": "pytest -q", "WaitMsBeforeAsync": 10000}},
                    "error": "exit status 1",
                },
            ),
        )
        _, out_attempted_fail, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_attempted_fail, {})

        # Every widened verification command clears needsVerification on a fresh edit.
        widened_cmds = (
            "python3 app.py",
            "bash -n script.sh",
            "make",
            "cmake --build build",
            "zig build test",
            "javac Main.java",
            "tests/live.sh smoke",
            "lint --all",
        )
        for cmd in widened_cmds:
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": "ed", "name": "edit_file", "args": {"Path": py_file}}}),
            )
            _, out_need, _, _ = run_hook("stop.py", stop_normal)
            self.assertEqual(out_need.get("decision"), "continue")

            run_hook(
                "post_tool_use.py",
                self.base_payload(
                    "PostToolUse",
                    {"toolCall": {"id": "chk", "name": "run_command", "args": {"CommandLine": cmd, "WaitMsBeforeAsync": 5000}}},
                ),
            )
            _, out_clear, _, _ = run_hook("stop.py", stop_normal)
            self.assertEqual(out_clear, {}, f"Command {cmd!r} should clear Stop gate")

    def test_fallback_state_dir_permissions(self):
        fake_home = os.path.join(self.tmp, "fake-home")
        os.makedirs(fake_home, exist_ok=True)
        py_file = os.path.join(self.repo, "f.py")
        with open(py_file, "w", encoding="utf-8") as fh:
            fh.write("x = 1\n")

        payload = {
            "conversationId": "fallback-conv-42",
            "cwd": self.repo,
            "hookEventName": "PostToolUse",
            "toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": py_file}},
        }
        env = worker_env({"HOME": fake_home})
        rc, out, _, err = run_hook("post_tool_use.py", payload, env=env)
        self.assertEqual(rc, 0, err)
        self.assertEqual(out, {})

        cache_dir = os.path.join(fake_home, ".cache", "agy-hooks")
        state_file = os.path.join(cache_dir, "state-fallback-conv-42.json")
        self.assertTrue(os.path.isdir(cache_dir))
        self.assertTrue(os.path.isfile(state_file))
        self.assertEqual(stat.S_IMODE(os.stat(cache_dir).st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(os.stat(state_file).st_mode), 0o600)

    def test_malformed_stdin_fails_open(self):
        scripts = ("session_start.py", "post_tool_use.py", "pre_invocation.py", "stop.py")
        bad_inputs = ("", "{not valid json", "[]", "null", '{"unexpected": 123}')
        for script in scripts:
            for bad in bad_inputs:
                rc, out, _, _ = run_hook(script, bad)
                self.assertEqual(rc, 0, f"{script} non-zero exit on {bad!r}")
                self.assertEqual(out, {}, f"{script} did not fail open on {bad!r}")

    def test_install_and_uninstall_preserve_existing_hooks(self):
        target_dir = os.path.join(self.tmp, "fake-config")
        os.makedirs(target_dir, exist_ok=True)
        target = os.path.join(target_dir, "hooks.json")

        existing = {"custom-other": {"enabled": False, "Stop": []}}
        with open(target, "w", encoding="utf-8") as fh:
            json.dump(existing, fh)

        subprocess.run(
            [os.path.join(HOOKS_DIR, "install.sh"), "--target", target],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        with open(target, "r", encoding="utf-8") as fh:
            installed = json.load(fh)
        self.assertIn("custom-other", installed)
        self.assertIn("seimei-lifecycle", installed)
        self.assertNotIn("PreToolUse", installed["seimei-lifecycle"])

        # Execute installed SessionStart from target_dir with and without SEIMEI_WORKER.
        cmd = installed["seimei-lifecycle"]["SessionStart"][0]["command"]
        rc, out_worker, _, err = run_shell_cmd(cmd, self.base_payload("SessionStart"), cwd=target_dir, env=worker_env())
        self.assertEqual(rc, 0, err)
        self.assertIn("injectSteps", out_worker)

        rc, out_plain, _, err = run_shell_cmd(cmd, self.base_payload("SessionStart"), cwd=target_dir, env=non_worker_env())
        self.assertEqual(rc, 0, err)
        self.assertEqual(out_plain, {})

        # Uninstall removes seimei-lifecycle and scripts while preserving custom-other.
        subprocess.run(
            [os.path.join(HOOKS_DIR, "uninstall.sh"), "--target", target],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        with open(target, "r", encoding="utf-8") as fh:
            after = json.load(fh)
        self.assertEqual(after, existing)
        self.assertFalse(os.path.exists(os.path.join(target_dir, "agy-hooks")))

        # Standalone install + uninstall removes hooks.json cleanly when no other hooks exist.
        solo_target = os.path.join(self.tmp, "solo-config", "hooks.json")
        subprocess.run(
            [os.path.join(HOOKS_DIR, "install.sh"), "--target", solo_target],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.assertTrue(os.path.isfile(solo_target))
        subprocess.run(
            [os.path.join(HOOKS_DIR, "uninstall.sh"), "--target", solo_target],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.assertFalse(os.path.exists(solo_target))


if __name__ == "__main__":
    unittest.main(verbosity=2)
