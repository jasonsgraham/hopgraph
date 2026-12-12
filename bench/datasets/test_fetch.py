"""Tests for bench/datasets/fetch: python3 -m unittest discover -s bench/datasets -v"""

import hashlib
import http.server
import importlib.machinery
import importlib.util
import json
import os
import struct
import tempfile
import threading
import unittest
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
_loader = importlib.machinery.SourceFileLoader("fetch", str(HERE / "fetch"))
_spec = importlib.util.spec_from_loader("fetch", _loader)
assert _spec is not None
fetch = importlib.util.module_from_spec(_spec)
_loader.exec_module(fetch)
fetch.RETRIES = 3  # type: ignore[attr-defined]
fetch.time.sleep = lambda _s: None  # no backoff delays in tests
fetch.log = lambda _msg: None

PAYLOAD = os.urandom(3 * 2**20 + 12345)


class Server:
    """Serves PAYLOAD at /data with optional Range support and injected failures."""

    def __init__(self, ranges: bool = True):
        self.ranges, self.fail_after = ranges, None
        self.requests: list[str | None] = []
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(self):
                outer.requests.append(self.headers.get("Range"))
                if outer.fail_after is not None and len(outer.requests) > outer.fail_after:
                    self.send_error(503)
                    return
                header = self.headers.get("Range")
                if outer.ranges and header:
                    start, end = map(int, header.removeprefix("bytes=").split("-"))
                    body = PAYLOAD[start : end + 1]
                    self.send_response(206)
                    self.send_header("Content-Range", f"bytes {start}-{end}/{len(PAYLOAD)}")
                else:
                    body = PAYLOAD
                    self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                try:
                    self.wfile.write(body)
                except ConnectionError:  # the range probe closes without reading the body
                    pass

        class QuietServer(http.server.ThreadingHTTPServer):
            def handle_error(self, request, client_address):
                pass

        self.httpd = QuietServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.httpd.server_port}/data"
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


class Download(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.dest = self.tmp / "out.bin"

    def serve(self, **kwargs) -> Server:
        server = Server(**kwargs)
        self.addCleanup(server.close)
        return server

    def test_parallel_ranges_reassemble_the_file(self):
        server = self.serve()
        fetch.download(server.url, self.dest, len(PAYLOAD), jobs=4, chunk=256 * 1024)
        self.assertEqual(self.dest.read_bytes(), PAYLOAD)
        self.assertEqual(len([r for r in server.requests if r != "bytes=0-0"]), 13)  # ceil(3.01 MiB / 256 KiB)
        self.assertFalse(self.dest.with_name("out.bin.part").exists())

    def test_interrupted_download_resumes_without_refetching_done_chunks(self):
        server = self.serve()
        server.fail_after = 6  # the range probe plus five chunks succeed, then the server fails
        with self.assertRaises(fetch.FetchError):
            fetch.download(server.url, self.dest, len(PAYLOAD), jobs=1, chunk=256 * 1024)
        self.assertFalse(self.dest.exists())
        server.fail_after, server.requests = None, []
        fetch.download(server.url, self.dest, len(PAYLOAD), jobs=1, chunk=256 * 1024)
        self.assertEqual(self.dest.read_bytes(), PAYLOAD)
        self.assertEqual(len(server.requests), 13 - 5)

    def test_server_without_range_support_uses_one_stream(self):
        server = self.serve(ranges=False)
        fetch.download(server.url, self.dest, len(PAYLOAD), jobs=4, chunk=256 * 1024)
        self.assertEqual(self.dest.read_bytes(), PAYLOAD)
        self.assertEqual(server.requests, ["bytes=0-0", None])

    def test_short_response_is_an_error(self):
        server = self.serve(ranges=False)
        with self.assertRaises(fetch.FetchError):
            fetch.download(server.url, self.dest, len(PAYLOAD) + 10, jobs=1, chunk=2**30)
        self.assertFalse(self.dest.exists())


class LockPins(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.file = self.tmp / "f.txt"
        self.file.write_text("1,2\n")

    def test_unpinned_path_fails_without_pin_and_is_recorded_with_it(self):
        with self.assertRaisesRegex(fetch.FetchError, "not pinned"):
            fetch.Lock(self.tmp / "l.json", pin=False).check("f.txt", self.file)
        fetch.Lock(self.tmp / "l.json", pin=True).check("f.txt", self.file)
        entry = json.loads((self.tmp / "l.json").read_text())["entries"]["f.txt"]
        self.assertEqual(entry, {"size": 4, "sha256": hashlib.sha256(b"1,2\n").hexdigest()})

    def test_mismatch_fails_even_with_pin(self):
        fetch.Lock(self.tmp / "l.json", pin=True).check("f.txt", self.file)
        self.file.write_text("1,3\n")
        with self.assertRaisesRegex(fetch.FetchError, "does not match"):
            fetch.Lock(self.tmp / "l.json", pin=True).check("f.txt", self.file)

    def test_directory_tree_hash_covers_names_and_contents(self):
        d = self.tmp / "d"
        (d / "sub").mkdir(parents=True)
        (d / "sub" / "a").write_text("x")
        before = fetch.digest(d)
        (d / "sub" / "a").rename(d / "sub" / "b")
        self.assertNotEqual(fetch.digest(d)["tree_sha256"], before["tree_sha256"])
        self.assertEqual(before["files"], 1)

    def test_tree_hash_ignores_macos_metadata_files(self):
        d = self.tmp / "m"
        d.mkdir()
        (d / "a").write_text("x")
        before = fetch.digest(d)
        (d / ".DS_Store").write_bytes(b"\0")
        (d / "._a").write_bytes(b"\0")
        self.assertEqual(fetch.digest(d), before)


def npy(values, shape, descr="<i8", fortran=False) -> bytes:
    header = repr({"descr": descr, "fortran_order": fortran, "shape": shape}).encode()
    header += b" " * (-(len(header) + 11) % 64) + b"\n"
    code = {"<i8": "q", "<i4": "i", "<u4": "I"}[descr]
    return b"\x93NUMPY\x01\x00" + struct.pack("<H", len(header)) + header + struct.pack(f"<{len(values)}{code}", *values)


class NpzEdges(unittest.TestCase):
    SRC = tuple(range(2500))
    DST = tuple((7 * i + 3) % 2500 for i in range(2500))
    EXPECTED = "".join(f"{s},{d}\n" for s, d in zip(SRC, DST))

    def convert(self, data: bytes, compression=zipfile.ZIP_STORED) -> str:
        tmp = Path(tempfile.mkdtemp())
        with zipfile.ZipFile(tmp / "g.npz", "w", compression) as z:
            z.writestr("node_feat.npy", npy([1, 2], (2,)))
            z.writestr("edge_index.npy", data)
        n = fetch.npz_edges(tmp / "g.npz", "edge_index", tmp / "edges.csv", batch=1000)
        self.assertEqual(n, 2500)
        return (tmp / "edges.csv").read_text()

    def test_2xE_c_order_stored_and_compressed(self):
        data = npy(self.SRC + self.DST, (2, 2500))
        self.assertEqual(self.convert(data), self.EXPECTED)
        self.assertEqual(self.convert(data, zipfile.ZIP_DEFLATED), self.EXPECTED)

    def test_Ex2_c_order_interleaved(self):
        pairs = [v for pair in zip(self.SRC, self.DST) for v in pair]
        self.assertEqual(self.convert(npy(pairs, (2500, 2), "<i4")), self.EXPECTED)

    def test_fortran_order_layouts(self):
        pairs = [v for pair in zip(self.SRC, self.DST) for v in pair]
        self.assertEqual(self.convert(npy(pairs, (2, 2500), fortran=True)), self.EXPECTED)
        self.assertEqual(self.convert(npy(self.SRC + self.DST, (2500, 2), "<u4", fortran=True)), self.EXPECTED)

    def test_rejects_non_edge_shapes_and_float_dtypes(self):
        with self.assertRaisesRegex(fetch.FetchError, "not 2xE"):
            self.convert(npy(list(range(9)), (3, 3)))
        bad = npy(self.SRC + self.DST, (2, 2500)).replace(b"'<i8'", b"'<f8'")
        with self.assertRaisesRegex(fetch.FetchError, "unsupported dtype"):
            self.convert(bad)


if __name__ == "__main__":
    unittest.main()
