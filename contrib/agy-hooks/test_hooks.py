#!/usr/bin/env python3
"""Unit and end-to-end harness tests for staged agy lifecycle hooks."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

HOOKS_DIR = os.path.dirname(os.path.abspath(__file__))


def run_hook(script_name, payload, cwd=HOOKS_DIR, env=None):
    """Run a hook script with JSON (or raw string) stdin and return (rc, parsed_or_raw, elapsed_ms)."""
    script_path = os.path.join(HOOKS_DIR, script_name)
    stdin_text = payload if isinstance(payload, str) else json.dumps(payload)
    t0 = time.perf_counter()
    proc = subprocess.run(
        ["python3", "-BS", script_path],
        input=stdin_text,
        cwd=cwd,
        env=env,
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
    t0 = time.perf_counter()
    proc = subprocess.run(
        ["sh", "-c", command],
        input=stdin_text,
        cwd=cwd,
        env=env,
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

        # Flat handler lists.
        for flat_event in ("SessionStart", "PreInvocation", "Stop"):
            self.assertIsInstance(entry[flat_event], list)
            self.assertGreaterEqual(len(entry[flat_event]), 1)
            for handler in entry[flat_event]:
                self.assertEqual(handler.get("type"), "command")
                self.assertIn("command", handler)
                self.assertNotIn("matcher", handler)

        # Grouped matcher lists.
        for grouped_event in ("PreToolUse", "PostToolUse"):
            self.assertIsInstance(entry[grouped_event], list)
            self.assertGreaterEqual(len(entry[grouped_event]), 1)
            for group in entry[grouped_event]:
                self.assertIn("matcher", group)
                self.assertIsInstance(group["hooks"], list)
                self.assertGreaterEqual(len(group["hooks"]), 1)

        post_matchers = [g["matcher"] for g in entry["PostToolUse"]]
        self.assertIn("edit_file|write_file", post_matchers)
        edit_group = next(g for g in entry["PostToolUse"] if g["matcher"] == "edit_file|write_file")
        self.assertEqual(edit_group["hooks"][0]["timeout"], 5)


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

    def test_session_start_snapshot_and_latency(self):
        subprocess.run(["git", "init", "-q"], cwd=self.repo, check=True)
        # Create 35 entries so top-level capping at 30 is exercised.
        for i in range(35):
            os.makedirs(os.path.join(self.repo, f"dir_{i:02d}"), exist_ok=True)
        with open(os.path.join(self.repo, "dirty.txt"), "w", encoding="utf-8") as fh:
            fh.write("dirty\n")

        # Warm OS page cache once, then assert <50ms latency.
        payload = self.base_payload("SessionStart")
        run_hook("session_start.py", payload)
        rc, out, elapsed_ms, err = run_hook("session_start.py", payload)
        self.assertEqual(rc, 0, err)
        self.assertLess(elapsed_ms, 50.0, f"SessionStart took {elapsed_ms:.1f}ms")
        self.assertIn("injectSteps", out)
        msg = out["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn(self.repo, msg)
        self.assertIn("git: dirty=1", msg)
        self.assertIn("(+6 more)", msg)
        self.assertIn("tools:", msg)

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

    def test_broken_python_and_json_and_toml_and_js(self):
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

        # Broken JSON.
        bad_json = os.path.join(self.repo, "broken.json")
        with open(bad_json, "w", encoding="utf-8") as fh:
            fh.write('{"a": 1,}\n')
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t2", "name": "edit_file", "args": {"Path": bad_json}}}),
        )
        _, pre_json, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 3}))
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
        _, pre_toml, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 4}))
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
            _, pre_js, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 5}))
            msg_js = pre_js["injectSteps"][0]["systemMessage"]["systemMessage"]
            self.assertIn("broken.js", msg_js)
            self.assertLess(len(msg_js.splitlines()), 10)

    def test_ruff_oracle_and_line_truncation(self):
        fake_bin = os.path.join(self.tmp, "fakebin")
        os.makedirs(fake_bin, exist_ok=True)
        fake_ruff = os.path.join(fake_bin, "ruff")
        with open(fake_ruff, "w", encoding="utf-8") as fh:
            fh.write("#!/usr/bin/env sh\nfor i in $(seq 1 15); do echo \"lint.py:$i:1: F401 unused $i\"; done\nexit 1\n")
        os.chmod(fake_ruff, 0o755)

        py_file = os.path.join(self.repo, "lint.py")
        with open(py_file, "w", encoding="utf-8") as fh:
            fh.write("import os\n")

        env = os.environ.copy()
        env["PATH"] = fake_bin + os.pathsep + env.get("PATH", "")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "t1", "name": "edit_file", "args": {"Path": py_file}}}),
            env=env,
        )
        _, pre_out, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1}), env=env)
        msg = pre_out["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("F401", msg)
        # Header line + at most 9 diagnostic lines = at most 10 lines total; diagnostic itself is <10 lines.
        diag_lines = msg.splitlines()[1:]
        self.assertLess(len(diag_lines), 10)
        self.assertIn("more lines", diag_lines[-1])

    def test_doom_loop_guard_thresholds(self):
        target = os.path.join(self.repo, "loop.py")
        with open(target, "w", encoding="utf-8") as fh:
            fh.write("x = 1\n")

        # Edits 1 through 5 stay completely silent.
        for i in range(1, 6):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"e{i}", "name": "edit_file", "args": {"Path": target}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": i}))
            self.assertEqual(pre, {}, f"Edit {i} should stay silent")

        # Edit 6 triggers doom-loop guard once.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "e6", "name": "edit_file", "args": {"Path": target}}}),
        )
        _, pre6, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 6}))
        msg6 = pre6["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("Loop guard", msg6)
        self.assertIn("loop.py", msg6)
        self.assertIn("6 times", msg6)

        # Edits 7 through 11 stay silent.
        for i in range(7, 12):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"e{i}", "name": "edit_file", "args": {"Path": target}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": i}))
            self.assertEqual(pre, {}, f"Edit {i} should stay silent")

        # Edit 12 triggers second doom-loop guard.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "e12", "name": "edit_file", "args": {"Path": target}}}),
        )
        _, pre12, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 12}))
        msg12 = pre12["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("12 times", msg12)

    def test_sequential_inspection_batching_hint(self):
        run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 0}))
        for turn in range(1, 4):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"r{turn}", "name": "read_file", "args": {"Path": "a.py"}}}),
            )
            _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": turn}))
            self.assertEqual(pre, {}, f"Inspection turn {turn} should stay silent")

        # Turn 4 triggers batching hint once.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "r4", "name": "run_command", "args": {"CommandLine": "rg foo"}}}),
        )
        _, pre4, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 4}))
        msg4 = pre4["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("4 sequential inspection turns", msg4)

        # Turn 5 stays silent.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "r5", "name": "read_file", "args": {"Path": "b.py"}}}),
        )
        _, pre5, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 5}))
        self.assertEqual(pre5, {})

        # Batched turn (>=3 tools in one round) resets the streak.
        for idx in range(3):
            run_hook(
                "post_tool_use.py",
                self.base_payload("PostToolUse", {"toolCall": {"id": f"b{idx}", "name": "read_file", "args": {"Path": f"f{idx}.py"}}}),
            )
        _, pre_batch, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 6}))
        self.assertEqual(pre_batch, {})

    def test_pre_tool_use_large_code_outline_guard(self):
        big_py = os.path.join(self.repo, "big.py")
        with open(big_py, "w", encoding="utf-8") as fh:
            fh.write("class Alpha:\n    pass\n")
            for i in range(400):
                if i % 50 == 0:
                    fh.write(f"def func_{i}(x):\n")
                else:
                    fh.write(f"    value = {i} # padding line for size\n")

        big_md = os.path.join(self.repo, "big.md")
        with open(big_md, "w", encoding="utf-8") as fh:
            for i in range(450):
                fh.write(f"# Heading {i} with plenty of markdown text to exceed twelve kilobytes\n")

        small_py = os.path.join(self.repo, "small.py")
        with open(small_py, "w", encoding="utf-8") as fh:
            fh.write("def tiny():\n    return 1\n")

        # Range-less read on large code file rewrites to L1-L150 and queues outline.
        rc, out, _, _ = run_hook(
            "pre_tool_use.py",
            self.base_payload("PreToolUse", {"toolCall": {"id": "p1", "name": "read_file", "args": {"Path": big_py}}}),
        )
        self.assertEqual(rc, 0)
        self.assertEqual(out.get("decision"), "allow")
        self.assertEqual(out.get("overwrite"), {"StartLine": 1, "EndLine": 150})

        _, pre, _, _ = run_hook("pre_invocation.py", self.base_payload("PreInvocation", {"invocationNum": 1}))
        outline = pre["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertIn("Code outline for big.py", outline)
        self.assertIn("class Alpha", outline)
        self.assertIn("def func_0", outline)

        # Ranged reads on the same large code file are never touched.
        for extra_args in ({"StartLine": 151}, {"EndLine": 200}, {"StartLine": 1, "EndLine": 300}):
            args = {"Path": big_py, **extra_args}
            _, out_ranged, _, _ = run_hook(
                "pre_tool_use.py",
                self.base_payload("PreToolUse", {"toolCall": {"id": "p2", "name": "read_file", "args": args}}),
            )
            self.assertEqual(out_ranged, {})

        # Large markdown and small code files are never touched.
        for untouched in (big_md, small_py):
            _, out_skip, _, _ = run_hook(
                "pre_tool_use.py",
                self.base_payload("PreToolUse", {"toolCall": {"id": "p3", "name": "read_file", "args": {"Path": untouched}}}),
            )
            self.assertEqual(out_skip, {})

    def test_stop_gate_read_only_vs_untested_edits(self):
        stop_normal = self.base_payload(
            "Stop",
            {"executionNum": 0, "terminationReason": "NO_TOOL_CALL", "fullyIdle": True, "continuationActive": False},
        )

        # Read-only session: Stop stays silent.
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "r1", "name": "read_file", "args": {"Path": "README.md"}}}),
        )
        _, out_ro, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_ro, {})

        # Markdown-only edit: Stop stays silent.
        md_file = os.path.join(self.repo, "notes.md")
        with open(md_file, "w", encoding="utf-8") as fh:
            fh.write("# notes\n")
        run_hook(
            "post_tool_use.py",
            self.base_payload("PostToolUse", {"toolCall": {"id": "m1", "name": "write_file", "args": {"Path": md_file}}}),
        )
        _, out_md, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_md, {})

        # Code file edit without check: Stop blocks once.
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

        # Failing test command keeps verification required.
        run_hook(
            "post_tool_use.py",
            self.base_payload(
                "PostToolUse",
                {
                    "toolCall": {"id": "cmd1", "name": "run_command", "args": {"CommandLine": "pytest -q"}},
                    "error": "exit status 1",
                },
            ),
        )
        _, out_still, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_still.get("decision"), "continue")

        # Passing test command clears verification requirement.
        run_hook(
            "post_tool_use.py",
            self.base_payload(
                "PostToolUse",
                {"toolCall": {"id": "cmd2", "name": "run_command", "args": {"CommandLine": "pytest -q"}}},
            ),
        )
        _, out_pass, _, _ = run_hook("stop.py", stop_normal)
        self.assertEqual(out_pass, {})

    def test_malformed_stdin_fails_open(self):
        scripts = ("session_start.py", "pre_tool_use.py", "post_tool_use.py", "pre_invocation.py", "stop.py")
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

        # Execute the installed SessionStart command from target_dir as agy does.
        cmd = installed["seimei-lifecycle"]["SessionStart"][0]["command"]
        rc, out, _, err = run_shell_cmd(cmd, self.base_payload("SessionStart"), cwd=target_dir)
        self.assertEqual(rc, 0, err)
        self.assertIn("injectSteps", out)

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
