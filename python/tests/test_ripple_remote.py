"""ripple_remote against ``ripple-cli serve --demo`` (the simulator).

Run from the repository root after ``cargo build -p ripple-cli``:

    python3 -m unittest discover -s python/tests

``RIPPLE_CLI`` overrides the path of the binary.
"""

import os
import subprocess
import sys
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "python"))

from ripple_remote import Ripple, RippleError  # noqa: E402

CLI = Path(os.environ.get("RIPPLE_CLI", ROOT / "target" / "debug" / "ripple-cli"))


@unittest.skipUnless(CLI.exists(), f"build ripple-cli first ({CLI} is missing)")
class AgainstSimulator(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.proc = subprocess.Popen([str(CLI), "serve", "--demo", "--port", "0"], stdout=subprocess.PIPE, text=True)
        line = cls.proc.stdout.readline().strip()
        if not line.startswith("listening on "):
            cls.proc.kill()
            raise RuntimeError(f"ripple-cli said {line!r}")
        host, port = line.removeprefix("listening on ").rsplit(":", 1)
        cls.scope = Ripple(host, int(port))
        cls.scope.wait_record(0)

    @classmethod
    def tearDownClass(cls):
        cls.scope.close()
        cls.proc.kill()
        cls.proc.wait()

    def test_identity(self):
        self.assertTrue(self.scope.idn.startswith("Ripple,"))

    def test_measurements(self):
        self.assertAlmostEqual(self.scope.measure("freq", 1), 1000.0, delta=5.0)
        self.assertAlmostEqual(self.scope.measure("duty", 2), 50.0, delta=2.0)
        self.assertAlmostEqual(self.scope.measure("vpp", 1), 2.0, delta=0.2)

    def test_waveform(self):
        w = self.scope.waveform(1)
        self.assertEqual(len(w.volts), self.scope.preamble()["points"])
        self.assertAlmostEqual(max(w.volts), 1.0, delta=0.15)
        self.assertGreater(w.dt, 0)
        self.assertLess(w.t0, 0)
        self.assertEqual(len(w.times), len(w.volts))

    def test_settings_round_trip(self):
        self.scope.set("channels.1.voltsPerDiv", 0.5)
        self.assertEqual(self.scope.get("channels.1.voltsPerDiv"), 0.5)
        self.scope.write(":TIM:SCAL 2e-3")
        self.assertEqual(float(self.scope.query(":TIM:SCAL?")), 2e-3)
        s = self.scope.settings()
        self.assertEqual(s["timebase"]["secPerDiv"], 2e-3)

    def test_single_then_run(self):
        before = self.scope.record_count
        self.scope.single(wait=True)
        self.assertNotEqual(self.scope.record_count, before)
        time.sleep(0.3)
        self.assertEqual(self.scope.state, "paused")
        self.assertEqual(self.scope.get("trigger.mode"), "single")
        # A held single shot keeps its record.
        held = self.scope.record_count
        time.sleep(0.3)
        self.assertEqual(self.scope.record_count, held)
        self.scope.set("trigger.mode", "auto")
        self.scope.run()
        self.scope.wait_record(held)

    def test_errors(self):
        with self.assertRaises(RippleError) as e:
            self.scope.query(":NOPE?")
        self.assertEqual(e.exception.code, -113)
        with self.assertRaises(RippleError):
            self.scope.set("no.such.path", 1)
        with self.assertRaises(ValueError):
            self.scope.measure("freq", 3)
        self.scope.check()  # queue is empty again


if __name__ == "__main__":
    unittest.main()
