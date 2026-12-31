"""The parts of the benchmark that a shell cannot do. Needs nothing but Python 3.

helper.py serve <folder>    serves it on a free port and prints the port
helper.py size <png>        prints width and height
helper.py probe <png>       says what the picture of probe.html shows
"""

import functools
import http.server
import struct
import sys
import time
import zlib


class Handler(http.server.SimpleHTTPRequestHandler):
    """Serves files, and /slow after 80 ms, like the API of a small web app."""

    def do_GET(self):
        if self.path != "/slow":
            return super().do_GET()
        time.sleep(0.08)
        self.send_response(204)
        self.end_headers()

    def log_message(self, *_):
        pass


def serve(folder):
    handler = functools.partial(Handler, directory=folder)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        print(server.server_port, flush=True)
        server.serve_forever()


def chunks(png):
    at = 8
    while at < len(png):
        (length,) = struct.unpack(">I", png[at : at + 4])
        yield png[at + 4 : at + 8], png[at + 8 : at + 8 + length]
        at += length + 12


def size(path):
    with open(path, "rb") as file:
        print(*struct.unpack(">II", file.read(24)[16:]))


def probe(path):
    with open(path, "rb") as file:
        data = b"".join(data for name, data in chunks(file.read()) if name == b"IDAT")
    # The first pixel is stored as it is, whatever the filter of the first line.
    red, green, blue = zlib.decompress(data)[1:4]
    state = "kept" if blue > 128 else "clean"
    print(state, "waits" if green > red else "too early")


if __name__ == "__main__":
    {"serve": serve, "size": size, "probe": probe}[sys.argv[1]](sys.argv[2])
