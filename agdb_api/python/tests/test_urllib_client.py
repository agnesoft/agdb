from __future__ import annotations

import threading
from collections.abc import Iterator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

from agdb_api import AgdbApi, AgdbApiError, AgdbApiErrorKind, UrllibClient


@contextmanager
def answering(status: int, headers: dict[str, str], body: bytes) -> Iterator[str]:
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, format: str, *args: object) -> None:
            pass

    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever)
    thread.start()

    try:
        yield f"127.0.0.1:{server.server_address[1]}"
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def test_urllib_client_redirect_should_raise_its_status() -> None:
    location = {"Location": "http://localhost:3000/api/v1/status"}

    with answering(307, location, b"") as address, pytest.raises(AgdbApiError) as error:
        AgdbApi.new(UrllibClient(), address).status()

    assert error.value.kind == AgdbApiErrorKind.Status
    assert error.value.status == 307


def test_urllib_client_body_that_is_not_json_should_raise_a_decode_error() -> None:
    with (
        answering(200, {}, b"not json") as address,
        pytest.raises(AgdbApiError) as error,
    ):
        AgdbApi.new(UrllibClient(), address).status()

    assert error.value.kind == AgdbApiErrorKind.Decode
    assert error.value.status is None
