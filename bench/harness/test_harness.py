"""Tests for the benchmark harness: python3 -m unittest discover -s bench/harness -t bench -v"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

from harness import cache, history, procs, runner, scenarios, targets

MIB = 2**20


# Windows has no per-file page-cache residency query, so cache state is unverified there.
RESIDENCY = sys.platform != "win32"


def can_drop_caches() -> bool:
    if sys.platform == "win32":
        from harness import win

        return win.is_elevated()
    if sys.platform == "darwin":
        return subprocess.run(["sudo", "-n", "/usr/sbin/purge"], capture_output=True, check=False).returncode == 0
    return True  # Linux falls back to posix_fadvise(DONTNEED), which needs no privileges


class Measure(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)

    def run_cmd(self, code: str, **kw) -> procs.Measurement:
        return procs.run(
            [sys.executable, "-c", code], env=dict(os.environ), cwd=self.tmp,
            stdout=self.tmp / "out", stderr=self.tmp / "err", timeout_s=kw.pop("timeout_s", 60), **kw,
        )

    def test_peak_memory_counts_touched_anonymous_memory_not_the_harness(self):
        ballast = b"x" * (300 * MIB)  # the harness's own memory must not leak into the child's peak
        m = self.run_cmd("import time\nb = b'y' * (200 << 20)\ntime.sleep(0.3)\ndel b\ntime.sleep(0.1)")
        del ballast
        self.assertEqual(m.exit_code, 0)
        self.assertGreaterEqual(m.peak_rss_bytes, 200 * MIB)
        self.assertLess(m.peak_rss_bytes, 300 * MIB)

    def test_mapped_file_pages_are_excluded(self):
        data = self.tmp / "data.bin"
        data.write_bytes(os.urandom(MIB) * 128)
        code = textwrap.dedent(f"""
            import mmap, time
            with open({str(data)!r}, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as m:
                total = sum(m[i] for i in range(0, len(m), 4096))
                time.sleep(0.3)
        """)
        m = self.run_cmd(code)
        self.assertEqual(m.exit_code, 0)
        # 128 MiB of clean file pages were resident; the interpreter alone commits up to ~70 MiB
        # (free-threaded builds on Windows), so compare with an interpreter that maps nothing.
        idle = self.run_cmd("import mmap, time\ntime.sleep(0.3)")
        self.assertLess(m.peak_rss_bytes - idle.peak_rss_bytes, 64 * MIB)

    def test_descendant_memory_is_included(self):
        child = "import time; b = b'z' * (150 << 20); time.sleep(0.5)"
        m = self.run_cmd(f"import subprocess, sys; subprocess.run([sys.executable, '-c', {child!r}], check=True)")
        self.assertEqual(m.exit_code, 0)
        self.assertGreaterEqual(m.peak_rss_bytes, 150 * MIB)
        self.assertGreaterEqual(m.max_processes, 2)
        if sys.platform == "darwin":
            self.assertFalse(m.counters["complete"])  # macOS counts the root process only

    def test_counters_scale_with_work_when_available(self):
        small = self.run_cmd("x = 0\nfor i in range(200_000): x += i")
        large = self.run_cmd("x = 0\nfor i in range(4_000_000): x += i")
        if large.instructions is None:
            self.assertTrue(large.counters["reason"], "missing counters must say why")
            self.skipTest(f"no counters here: {large.counters['reason']}")
        self.assertTrue(large.counters["complete"])
        self.assertGreater(large.cycles, 0)
        self.assertGreater(large.instructions - small.instructions, 10 * 3_800_000)

    @unittest.skipUnless(sys.platform.startswith("linux"), "perf is Linux-only")
    def test_perf_that_cannot_count_falls_back_to_wall_time(self):
        fake = self.tmp / "bin"
        fake.mkdir()
        (fake / "perf").write_text("#!/bin/sh\necho 'The cycles event is not supported.' >&2\nexit 1\n", encoding="utf-8")
        (fake / "perf").chmod(0o755)
        saved = os.environ["PATH"]
        os.environ["PATH"] = f"{fake}:{saved}"
        procs.perf_plan.cache_clear()
        self.addCleanup(procs.perf_plan.cache_clear)
        try:
            m = self.run_cmd("import sys; sys.exit(4)")
        finally:
            os.environ["PATH"] = saved
        self.assertEqual(m.exit_code, 4)  # the command ran, unwrapped
        self.assertIsNone(m.cycles)
        reason = m.counters["reason"]  # the probe's message, or the paranoid level if that rules perf out first
        self.assertTrue("not supported" in reason or "perf_event_paranoid" in reason, reason)

    def test_timeout_kills_the_process_group(self):
        m = self.run_cmd("import subprocess, sys, time\nsubprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\ntime.sleep(60)",
                         timeout_s=1)
        self.assertTrue(m.timed_out)
        self.assertLess(m.wall_s, 10)

    def test_exit_code_and_cpu_time(self):
        m = self.run_cmd("import sys\nx = sum(range(3_000_000))\nsys.exit(3)")
        self.assertEqual(m.exit_code, 3)
        self.assertGreater(m.user_s, 0)

    def test_memory_limit_kills_the_tree_and_is_reported(self):
        m = self.run_cmd("import time\nb = b'm' * (400 << 20)\ntime.sleep(30)", memory_limit=100 * MIB)
        self.assertTrue(m.memory_limit_hit)
        self.assertFalse(m.timed_out)
        self.assertLess(m.wall_s, 10)  # killed when the sampler saw it, not after the 30 s sleep

    def test_parse_perf_csv(self):
        plain = "# started on x\n\n123456,,cycles,1000,100.00,,\n654321,,instructions,1000,100.00,5.3,insn per cycle\n"
        self.assertEqual(procs.parse_perf_csv(plain), ({"cycles": 123456, "instructions": 654321}, None))
        hybrid = "10,,cpu_core/cycles/,1,100,,\n5,,cpu_atom/cycles/,1,100,,\n7,,cpu_core/instructions/u,1,100,,\n"
        self.assertEqual(procs.parse_perf_csv(hybrid)[0], {"cycles": 15, "instructions": 7})
        unsupported = "<not supported>,,cycles,0,100.00,,\n<not counted>,,instructions,0,0.00,,\n"
        totals, reason = procs.parse_perf_csv(unsupported)
        self.assertEqual(totals, {"cycles": None, "instructions": None})
        self.assertIn("not supported", reason)


class Cache(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "d").mkdir()
        (self.tmp / "d" / "a.txt").write_bytes(os.urandom(8 * MIB))
        (self.tmp / "d" / ".DS_Store").write_bytes(b"x")
        (self.tmp / "empty").write_bytes(b"")

    def test_warm_makes_inputs_resident(self):
        cache.warm([self.tmp / "d"])
        if not RESIDENCY:
            self.assertIsNone(cache.resident_fraction([self.tmp / "d"]))
            self.skipTest("no residency query on Windows")
        self.assertGreaterEqual(cache.resident_fraction([self.tmp / "d"]), cache.WARM_MIN)
        self.assertIsNone(cache.resident_fraction([self.tmp / "empty"]))

    @unittest.skipUnless(can_drop_caches(), "cold runs need passwordless purge (bench/machines.md)")
    def test_drop_evicts_inputs(self):
        cache.warm([self.tmp / "d"])
        method = cache.drop([self.tmp / "d"])
        self.assertTrue(method)
        if not RESIDENCY:
            self.skipTest("no residency query on Windows; the purge itself ran")
        self.assertLessEqual(cache.resident_fraction([self.tmp / "d"]), cache.COLD_MAX)


class Scenarios(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.data = self.tmp / "data"
        (self.data / "set").mkdir(parents=True)
        payload = b"1\t2\n" * 250_000
        (self.data / "set" / "edges.txt").write_bytes(payload)
        saved = scenarios._lock
        scenarios._lock = {"set/edges.txt": {"size": len(payload), "sha256": "0" * 64}}
        self.addCleanup(setattr, scenarios, "_lock", saved)

    def scenario(self, body: str, name: str = "s.toml") -> Path:
        path = self.tmp / name
        path.write_text(textwrap.dedent(body), encoding="utf-8")
        return path

    BASE = '''
        description = "count"
        system = "python"
        suites = ["t"]
        cache = ["warm"]
        reps = 2
        warmups = 0
        command = ["{python}", "-c", "import json, os, sys; n = open(sys.argv[1], 'rb').read().count(10); print(n); json.dump({{'lines': n}}, open(os.environ['HOPGRAPH_BENCH_METRICS'], 'w'))", "{input.edges}"]
        [inputs]
        edges = "set/edges.txt"
        [work]
        bytes = ["edges"]
        edges = 250000
        [expect]
        stdout_regex = "^250000$"
    '''

    def base(self) -> str:
        return self.BASE.replace("{python}", sys.executable.replace("\\", "/"))

    def test_validation_errors_name_the_problem(self):
        for body, message in [
            ('description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["hot"]\n', "`cache`"),
            ('description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["warm"]\nbogus = 1\n', "unknown key"),
            ('description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["warm"]\n[inputs]\ne = "not/pinned"\n', "not pinned"),
            ('description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["warm"]\n[work]\nedges = "no-such-dataset"\n', "not a dataset"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(scenarios.ScenarioError, message):
                scenarios.load(self.scenario(body))

    def test_new_keys_are_validated(self):
        base = 'description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["warm"]\n'
        for extra, message in [
            ('[report.stdout]\nkernel_s = "Time: [0-9.]+"\n', "exactly one capture group"),
            ('[report.stdout]\nkernel_s = "Time: ([0-9.]+"\n', "report.stdout.kernel_s"),
            ('[expect]\noutcomes = ["memory_limit"]\n', "includes \"ok\""),
            ('[expect]\noutcomes = ["ok", "crash"]\n', "subset of"),
            ("memory_limit_gb = -1\n", "positive number"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(scenarios.ScenarioError, message):
                scenarios.load(self.scenario(base + extra))

    def tiny(self, body: str) -> scenarios.Scenario:
        return scenarios.load(self.scenario(textwrap.dedent(f'''
            description = "t"
            system = "python"
            suites = []
            cache = ["warm"]
            reps = 1
            warmups = 0
        ''') + textwrap.dedent(body)))

    def test_stdout_metrics_are_reported(self):
        py = sys.executable.replace("\\", "/")
        s = self.tiny(f'''
            command = ["{py}", "-c", "print('Read Time: 1.5'); print('Trial Time:  0.25')"]
            [report.stdout]
            kernel_s = '^Trial Time:\\s+([0-9.]+)'
            read_s = '^Read Time:\\s+([0-9.]+)'
        ''')
        _, reps = runner.run_mode(s, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")
        self.assertEqual(reps[0]["reported"], {"kernel_s": 0.25, "read_s": 1.5})
        missing = self.tiny(f'''
            command = ["{py}", "-c", "print('nothing')"]
            [report.stdout]
            kernel_s = '^Trial Time:\\s+([0-9.]+)'
        ''')
        with self.assertRaisesRegex(runner.RunFailed, "not found in stdout"):
            runner.run_mode(missing, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")

    def test_memory_limit_is_a_result_only_when_expected(self):
        py = sys.executable.replace("\\", "/")
        hog = f'command = ["{py}", "-c", "import time; b = b\'m\' * (400 << 20); time.sleep(30)"]\nmemory_limit_gb = 0.1\n'
        allowed = self.tiny(hog + '[expect]\noutcomes = ["ok", "memory_limit"]\n')
        _, reps = runner.run_mode(allowed, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")
        self.assertEqual(reps[0]["outcome"], "memory_limit")
        self.assertGreater(reps[0]["peak_rss_bytes"], 100 * MIB)
        with self.assertRaisesRegex(runner.RunFailed, "exceeded the 0.1 GiB memory limit"):
            runner.run_mode(self.tiny(hog), "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")

    def test_run_records_measurements_work_and_reported_metrics(self):
        s = scenarios.load(self.scenario(self.base()))
        fields, reps = runner.run_mode(s, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")
        self.assertEqual(len(reps), 2)
        self.assertEqual(fields["work"], {"bytes": 1_000_000, "edges": 250_000})
        self.assertEqual(fields["inputs"]["edges"]["path"], "set/edges.txt")
        for rep in reps:
            self.assertEqual(rep["reported"], {"lines": 250000})
            if RESIDENCY:
                self.assertGreaterEqual(rep["inputs_resident"], cache.WARM_MIN)
            self.assertAlmostEqual(rep["bytes_per_s"], 1_000_000 / rep["wall_s"])
        summary = history.summarize(reps)
        self.assertIn("reported.lines", summary)
        self.assertEqual(summary["reported.lines"]["mad"], 0)
        self.assertFalse((self.data / ".bench-scratch").exists())

    def test_wrong_output_fails_the_run(self):
        s = scenarios.load(self.scenario(self.base().replace("^250000$", "^999$")))
        with self.assertRaisesRegex(runner.RunFailed, "does not match"):
            runner.run_mode(s, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")

    def test_missing_or_resized_input_is_an_error(self):
        s = scenarios.load(self.scenario(self.base()))
        (self.data / "set" / "edges.txt").write_bytes(b"1\t2\n")
        with self.assertRaisesRegex(scenarios.ScenarioError, "datasets.lock says"):
            scenarios.resolve(s, self.data)

    def test_artifacts_are_pinned_by_identity_and_sources(self):
        built = self.data / "built" / "g"
        built.mkdir(parents=True)
        (built / "meta.json").write_text('{"nodes": 3}', encoding="utf-8")
        (built / "adj.bin").write_bytes(os.urandom(MIB))
        py = sys.executable.replace("\\", "/")
        s = self.tiny(f'''
            command = ["{py}", "-c", "import sys; print(len(open(sys.argv[1] + '/adj.bin', 'rb').read()))", "{{input.g}}"]
            [artifacts.g]
            path = "built/g"
            files = ["meta.json", "adj.bin"]
            from = ["set/edges.txt"]
            build = "make-graph set/edges.txt built/g"
            identity = "meta.json"
            [work]
            bytes = ["g"]
            [expect]
            stdout_regex = "^1048576$"
        ''')
        fields, reps = runner.run_mode(s, "warm", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")
        pin = fields["inputs"]["g"]
        self.assertEqual(pin["files"], {"meta.json": 12, "adj.bin": MIB})
        self.assertEqual(pin["identity"]["meta.json"], hashlib.sha256(b'{"nodes": 3}').hexdigest())
        self.assertEqual(pin["from"]["set/edges.txt"]["size"], 1_000_000)
        self.assertEqual(fields["work"], {"bytes": MIB + 12})
        if RESIDENCY:
            self.assertGreaterEqual(reps[0]["inputs_resident"], cache.WARM_MIN)
        (built / "adj.bin").unlink()
        with self.assertRaisesRegex(scenarios.ScenarioError, "lacks adj.bin .*build it with: make-graph"):
            scenarios.resolve(s, self.data)

    def test_artifact_keys_are_validated(self):
        base = 'description = "x"\nsystem = "y"\nsuites = []\ncommand = ["true"]\ncache = ["warm"]\n[artifacts.g]\npath = "b"\nbuild = "b"\n'
        for extra, message in [
            ('files = ["a"]\nfrom = ["set/edges.txt"]\n', "has exactly"),
            ('files = ["a"]\nfrom = ["set/edges.txt"]\nidentity = "meta.json"\n', "one of its `files`"),
            ('files = ["a"]\nfrom = ["not/pinned"]\nidentity = "a"\n', "source 'not/pinned' is not pinned"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(scenarios.ScenarioError, message):
                scenarios.load(self.scenario(base + extra))

    @unittest.skipUnless(can_drop_caches(), "cold runs need passwordless purge (bench/machines.md)")
    def test_cold_run_starts_each_rep_uncached(self):
        s = scenarios.load(self.scenario(self.base().replace('cache = ["warm"]', 'cache = ["cold"]')))
        _, reps = runner.run_mode(s, "cold", self.data, log=lambda _m: None, raw_root=self.tmp / "raw")
        self.assertEqual(len(reps), 2)
        if RESIDENCY:
            self.assertTrue(all(r["inputs_resident"] <= cache.COLD_MAX for r in reps))

    def test_every_committed_scenario_loads(self):
        scenarios._lock = None
        self.assertTrue(scenarios.load_all())


class History(unittest.TestCase):
    def test_derive_only_uses_complete_counters(self):
        rep = {"wall_s": 2.0, "cycles": 1000, "instructions": 3000, "counters": {"complete": True}}
        self.assertEqual(history.derive(rep, {"bytes": 100}),
                         {"bytes_per_s": 50.0, "cycles_per_byte": 10.0, "instructions_per_byte": 30.0})
        rep["counters"]["complete"] = False
        self.assertEqual(history.derive(rep, {"edges": 10}), {"edges_per_s": 5.0})

    def test_append_and_latest(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp)
        for rid in ("20260101T000000Z-a-warm", "20260102T000000Z-a-warm"):
            history.append({"run_id": rid, "machine": "m", "scenario": "a", "cache": "warm"}, "m", tmp)
        self.assertEqual(history.latest(history.load(tmp))[("m", "a", "warm")]["run_id"], "20260102T000000Z-a-warm")


class Targets(unittest.TestCase):
    def test_targets_toml_matches_plan(self):
        self.assertEqual(targets.sync_problems(targets.load(), targets.plan_rows()), [])

    def test_every_target_scenario_exists(self):
        known = set(scenarios.load_all())
        for t in targets.load():
            self.assertLessEqual(set(t.scenarios), known, t.scenario_text)

    def test_every_basis_run_is_recorded(self):
        recorded = {r["run_id"] for r in history.load()}
        for t in targets.load():
            self.assertLessEqual(set(t.basis), recorded, t.scenario_text)

    def test_evaluate_absolute_and_ratio_checks(self):
        t = targets.Target("s", "d", "t", "n", scenarios=["x"], checks=[
            {"metric": "wall_s", "max": 10}, {"metric": "wall_s", "max_ratio": 2, "baseline": "b"},
        ])

        def run(sid, wall):
            return {"run_id": f"r-{sid}", "summary": {"wall_s": {"median": wall}}}

        self.assertEqual(targets.evaluate(t, "m", {})[0][1], "no result")
        self.assertEqual(targets.evaluate(t, "m", {("m", "x", "warm"): run("x", 5)})[0][1], "no result")
        self.assertEqual(targets.evaluate(t, "m", {("m", "x", "warm"): run("x", 5), ("m", "b", "warm"): run("b", 3)})[0][1], "pass")
        self.assertEqual(targets.evaluate(t, "m", {("m", "x", "warm"): run("x", 7), ("m", "b", "warm"): run("b", 3)})[0][1], "FAIL")
        self.assertEqual(targets.evaluate(t, "m", {("m", "x", "warm"): run("x", 11), ("m", "b", "warm"): run("b", 10)})[0][1], "FAIL")

    def test_baseline_system_swaps_the_system_prefix(self):
        t = targets.Target("s", "d", "t", "n", scenarios=["hopgraph-pagerank-g"], checks=[
            {"metric": "kernel", "max_ratio": 1.5, "baseline_system": ["gapbs", "networkit"]},
        ])

        def run(sid, v):
            return {"run_id": f"r-{sid}", "summary": {"kernel": {"median": v}}}

        mine = {("m", "hopgraph-pagerank-g", "warm"): run("h", 3)}
        self.assertEqual(targets.evaluate(t, "m", mine)[0][1], "no result")
        nk_only = mine | {("m", "networkit-pagerank-g", "warm"): run("n", 1)}
        status, detail = targets.evaluate(t, "m", nk_only)[0][1:]
        self.assertEqual(status, "FAIL")  # 3x networkit, the only measured baseline
        self.assertIn("networkit-pagerank-g", detail)
        both = nk_only | {("m", "gapbs-pagerank-g", "warm"): run("g", 2.5)}
        self.assertEqual(targets.evaluate(t, "m", both)[0][1], "pass")  # gapbs is listed first


class Recording(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.reg = {"id": "box", "hardware_model": "H", "os": {"name": "X", "version": "1"},
                    "cpu": {"model": "C", "physical_cores": 8}, "memory_bytes": 16}
        (self.tmp / "box.json").write_text(json.dumps(self.reg), encoding="utf-8")

    def fp(self, **stable) -> dict:
        return {"stable": {k: v for k, v in self.reg.items() if k != "id"} | stable}

    def test_identify_matches_hardware_and_flags_os_changes(self):
        self.assertEqual(runner.identify(self.fp(), self.tmp), ("box", None))
        machine, stale = runner.identify(self.fp(os={"name": "X", "version": "2"}), self.tmp)
        self.assertEqual(machine, "box")
        self.assertIn("re-record", stale)
        self.assertEqual(runner.identify(self.fp(memory_bytes=32), self.tmp), (None, None))

    def test_blockers(self):
        clean = {"dirty": False}
        self.assertEqual(runner.recording_blockers({}, "box", None, [("PASS", "idle", "")], clean), [])
        blockers = runner.recording_blockers({}, None, None, [("FAIL", "load", "wait")], {"dirty": True})
        self.assertEqual(len(blockers), 3)


if __name__ == "__main__":
    unittest.main()
