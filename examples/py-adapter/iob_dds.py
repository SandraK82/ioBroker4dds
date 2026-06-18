#!/usr/bin/env python3
"""Minimaler polyglotter ioBroker-Adapter-SDK-Seed (Python, nur stdlib).

Spricht das ioBroker-RESP-Wire-Protokoll direkt mit dem zeroDDS-Shim — ein
Nicht-Node-Modul auf demselben gemeinsamen Substrat. Beweist: Adapter in
beliebiger Sprache, keine Node-/npm-Abhaengigkeit.

CLI:  iob_dds.py set <id> <jsonOrScalar>   |   iob_dds.py get <id>
Env:  IOB_HOST (default 127.0.0.1), IOB_PORT (default 63841)
"""
import json
import os
import socket
import sys
import time


class IobDds:
    """Winziger ioBroker-Client ueber RESP (States im 'io.'-Namespace)."""

    def __init__(self, host="127.0.0.1", port=63841):
        self.sock = socket.create_connection((host, port))
        self.buf = b""

    def _line(self):
        while b"\r\n" not in self.buf:
            self.buf += self.sock.recv(4096)
        line, self.buf = self.buf.split(b"\r\n", 1)
        return line

    def _take(self, n):
        while len(self.buf) < n + 2:
            self.buf += self.sock.recv(4096)
        data, self.buf = self.buf[:n], self.buf[n + 2:]
        return data

    def _reply(self):
        line = self._line()
        t, rest = line[:1], line[1:]
        if t == b"+":
            return rest.decode()
        if t == b"-":
            raise RuntimeError(rest.decode())
        if t == b":":
            return int(rest)
        if t == b"$":
            n = int(rest)
            return None if n < 0 else self._take(n)
        if t == b"*":
            n = int(rest)
            return None if n < 0 else [self._reply() for _ in range(n)]
        raise RuntimeError(f"unbekannter RESP-Typ: {line!r}")

    def cmd(self, *args):
        out = b"*%d\r\n" % len(args)
        for a in args:
            a = a.encode() if isinstance(a, str) else a
            out += b"$%d\r\n%s\r\n" % (len(a), a)
        self.sock.sendall(out)
        return self._reply()

    def set_state(self, sid, val, ack=True):
        state = json.dumps(
            {"val": val, "ack": ack, "ts": int(time.time() * 1000),
             "from": "system.adapter.py-adapter.0"}
        )
        # setState = SET + PUBLISH (wie ioBroker), damit Subscriber benachrichtigt werden.
        self.cmd("SET", "io." + sid, state)
        self.cmd("PUBLISH", "io." + sid, state)
        return True

    def get_state(self, sid):
        r = self.cmd("GET", "io." + sid)
        return json.loads(r) if r else None

    def close(self):
        self.sock.close()


def _main(argv):
    host = os.environ.get("IOB_HOST", "127.0.0.1")
    port = int(os.environ.get("IOB_PORT", "63841"))
    c = IobDds(host, port)
    try:
        if len(argv) >= 3 and argv[0] == "set":
            raw = argv[2]
            try:
                val = json.loads(raw)
            except ValueError:
                val = raw
            c.set_state(argv[1], val)
            print("OK")
        elif len(argv) >= 2 and argv[0] == "get":
            print(json.dumps(c.get_state(argv[1])))
        else:
            print(__doc__)
            return 2
        return 0
    finally:
        c.close()


if __name__ == "__main__":
    sys.exit(_main(sys.argv[1:]))
