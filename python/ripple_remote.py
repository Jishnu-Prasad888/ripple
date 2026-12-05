"""Control Ripple from Python over its local SCPI-style socket.

Turn remote control on in Ripple (Tools > Remote control), or run
``ripple-cli serve --demo`` for the simulator without a window, then::

    from ripple_remote import Ripple

    with Ripple() as scope:
        print(scope.idn)
        scope.set("channels.0.voltsPerDiv", 0.5)
        scope.single(wait=True)
        print(scope.measure("freq", 1), "Hz")
        wave = scope.waveform(1)
        print(len(wave.volts), "samples, dt =", wave.dt)

Only the standard library is needed. ``Waveform.volts`` is an
``array.array('f')``; ``numpy.asarray(wave.volts)`` turns it into an array.
"""

from __future__ import annotations

import array
import json
import socket
import sys
import time
from dataclasses import dataclass
from typing import Any

__all__ = ["Ripple", "RippleError", "Waveform", "DEFAULT_PORT"]
__version__ = "0.1.0"

DEFAULT_PORT = 5025
_NAN = 9.9e37


class RippleError(RuntimeError):
    """An error reported by Ripple: ``code`` is the SCPI error number."""

    def __init__(self, code: int, message: str):
        super().__init__(f"{message} ({code})")
        self.code = code
        self.message = message


@dataclass
class Waveform:
    """One channel of the record on screen, in volts at the probe tip."""

    volts: array.array
    dt: float
    """Seconds between samples."""
    t0: float
    """Time of the first sample, in seconds from the trigger."""

    @property
    def times(self) -> list[float]:
        return [self.t0 + i * self.dt for i in range(len(self.volts))]


def _channel(ch: int) -> str:
    if ch not in (1, 2):
        raise ValueError("channel is 1 or 2")
    return f"CHAN{ch}"


def _parse_error(line: str) -> RippleError:
    code, _, msg = line.partition(",")
    return RippleError(int(code), msg.strip().strip('"'))


class Ripple:
    """A connection to Ripple's remote-control server."""

    def __init__(self, host: str = "127.0.0.1", port: int = DEFAULT_PORT, timeout: float = 10.0):
        self._sock = socket.create_connection((host, port), timeout=timeout)
        self._sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self._buf = b""

    # -- plumbing ---------------------------------------------------------

    def close(self) -> None:
        self._sock.close()

    def __enter__(self) -> "Ripple":
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()

    def _read(self, n: int) -> bytes:
        while len(self._buf) < n:
            chunk = self._sock.recv(max(65536, n - len(self._buf)))
            if not chunk:
                raise ConnectionError("Ripple closed the connection")
            self._buf += chunk
        out, self._buf = self._buf[:n], self._buf[n:]
        return out

    def _readline(self) -> str:
        while b"\n" not in self._buf:
            chunk = self._sock.recv(65536)
            if not chunk:
                raise ConnectionError("Ripple closed the connection")
            self._buf += chunk
        line, _, self._buf = self._buf.partition(b"\n")
        return line.decode("utf-8")

    def write(self, command: str) -> None:
        """Send a command that has no reply. Errors queue; see :meth:`check`."""
        if "\n" in command:
            raise ValueError("one command per call")
        self._sock.sendall(command.encode("utf-8") + b"\n")

    def query(self, command: str) -> str:
        """Send a query and return its reply line; raise on ``ERR``."""
        self.write(command)
        line = self._readline()
        if line.startswith("ERR "):
            raise _parse_error(line[4:])
        return line

    def query_block(self, command: str) -> bytes:
        """Send a query that answers with an IEEE 488.2 definite block."""
        self.write(command)
        head = self._read(1)
        if head != b"#":
            line = (head + self._readline().encode()).decode()
            if line.startswith("ERR "):
                raise _parse_error(line[4:])
            raise RippleError(-200, f"expected a block, got {line!r}")
        digits = int(self._read(1))
        length = int(self._read(digits))
        data = self._read(length)
        self._read(1)  # newline
        return data

    def check(self) -> None:
        """Raise the oldest queued error, if any (and clear the rest)."""
        first = None
        while True:
            line = self.query("SYST:ERR?")
            if line.startswith("0,"):
                break
            first = first or _parse_error(line)
        if first:
            raise first

    def command(self, command: str) -> None:
        """Send a command and raise if it failed."""
        self.write(command)
        self.check()

    # -- instrument -------------------------------------------------------

    @property
    def idn(self) -> str:
        return self.query("*IDN?")

    def run(self) -> None:
        self.command(":RUN")

    def stop(self) -> None:
        self.command(":STOP")

    def single(self, wait: bool = False, timeout: float = 10.0) -> None:
        """Arm one acquisition; with ``wait``, return once it is on screen."""
        before = self.record_count
        self.command(":SINGLE")
        if wait:
            self.wait_record(before, timeout)

    def autoset(self) -> None:
        self.command(":AUTOSET")

    @property
    def state(self) -> str:
        """``running``, ``waiting``, ``triggered``, ``auto``, ``single-armed``,
        ``paused`` (holding a single shot), ``stopped``, …"""
        return self.query(":TRIG:STAT?").lower()

    @property
    def record_count(self) -> int:
        """0 until the first record; changes whenever another record is on
        screen."""
        return int(self.query(":ACQ:COUN?"))

    def wait_record(self, after: int, timeout: float = 10.0, poll: float = 0.02) -> None:
        """Wait until the record on screen is newer than ``after``
        (a value of :attr:`record_count`)."""
        end = time.monotonic() + timeout
        while self.record_count == after:
            if time.monotonic() > end:
                raise TimeoutError("no new record (is the trigger set?)")
            time.sleep(poll)

    @property
    def sample_rate(self) -> float:
        return float(self.query(":ACQ:SRAT?"))

    @property
    def points(self) -> int:
        """Samples per channel in the record (the expected length until the
        first record arrives; see :attr:`record_count`)."""
        return int(self.query(":ACQ:POIN?"))

    # -- settings ---------------------------------------------------------

    def settings(self) -> dict[str, Any]:
        """Every setting, as in docs/IPC.md ("Settings")."""
        return json.loads(self.query(":SETT?"))

    def get(self, path: str) -> Any:
        """One setting by dotted path, e.g. ``"channels.0.voltsPerDiv"``."""
        return json.loads(self.query(f":SETT? {path}"))

    def set(self, path: str, value: Any) -> None:
        """Change one setting by dotted path; Ripple normalises it."""
        self.command(f":SETT {path} {json.dumps(value)}")

    def set_settings(self, settings: dict[str, Any]) -> None:
        """Replace every setting."""
        self.command(f":SETT {json.dumps(settings, separators=(',', ':'))}")

    # -- measurements and data ------------------------------------------

    def measure(self, kind: str, channel: int = 1) -> float | None:
        """A measurement over the whole record, e.g. ``measure("freq", 1)``.
        Kinds are those of docs/IPC.md (vpp, vrms, freq, duty, rise, …).
        ``None`` when it cannot be measured on this record."""
        v = float(self.query(f":MEAS? {kind},{_channel(channel)}"))
        return None if v >= _NAN else v

    def preamble(self) -> dict[str, Any]:
        return json.loads(self.query(":WAV:PRE?"))

    def waveform(self, channel: int = 1) -> Waveform:
        """The record on screen, one channel, in volts."""
        pre = self.preamble()
        data = self.query_block(f":WAV:DATA? {_channel(channel)}")
        volts = array.array("f")
        volts.frombytes(data)
        if sys.byteorder != "little":
            volts.byteswap()
        return Waveform(volts=volts, dt=float(pre["dt"]), t0=float(pre["t0"]))
