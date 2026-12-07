"""The transport of the generated `AgdbApi` over `urllib` of the standard
library."""

from __future__ import annotations

import json
import socket
import urllib.error
import urllib.request
from typing import Any

from ._runtime import json_list, json_value
from .api import AgdbApiError, HttpClient
from .types import AgdbApiErrorKind, QueryResult, QueryType

__all__ = ["UrllibClient"]


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args: Any, **kwargs: Any) -> None:
        return None


_OPENER = urllib.request.build_opener(_NoRedirect)


class UrllibClient(HttpClient):
    """Bodies are JSON and the token is a bearer one. Redirects are not
    followed. A response that is not a success raises an `AgdbApiError` of its
    status and body, a failed request one without a status and a body that is
    not JSON a decode one."""

    def __init__(
        self, user_agent: str = "agdb_api", timeout: float | None = None
    ) -> None:
        self.user_agent = user_agent
        self.timeout = timeout

    def delete(self, uri: str, token: str | None) -> int:
        return self._send("DELETE", uri, None, token)[0]

    def get(self, uri: str, token: str | None) -> tuple[int, Any]:
        return self._send("GET", uri, None, token)

    def post(self, uri: str, json: Any, token: str | None) -> tuple[int, Any]:
        return self._send("POST", uri, json, token)

    def put(self, uri: str, json: Any, token: str | None) -> int:
        return self._send("PUT", uri, json, token)[0]

    def exec(
        self, uri: str, queries: list[QueryType], token: str | None
    ) -> tuple[int, list[QueryResult]]:
        status, body = self._send("POST", uri, queries, token)
        return (status, json_list(body, QueryResult.from_json))

    def _send(
        self, method: str, uri: str, body: Any, token: str | None
    ) -> tuple[int, Any]:
        headers = {"User-Agent": self.user_agent}
        data = None

        if token is not None:
            headers["Authorization"] = "Bearer " + token

        if body is not None:
            data = json.dumps(json_value(body)).encode()
            headers["Content-Type"] = "application/json"

        request = urllib.request.Request(uri, data=data, headers=headers, method=method)

        try:
            with _OPENER.open(request, timeout=self.timeout) as response:
                status: int = response.status
                content: bytes = response.read()
        except urllib.error.HTTPError as e:
            raise AgdbApiError.with_status(e.code, e.read().decode()) from None
        except urllib.error.URLError as e:
            raise AgdbApiError.new(_failure(e.reason), str(e)) from None
        except OSError as e:
            raise AgdbApiError.new(AgdbApiErrorKind.Transport, str(e)) from None

        if status < 200 or status >= 300:
            raise AgdbApiError.with_status(status, content.decode(errors="replace"))

        try:
            text = content.decode()
            value = json.loads(text) if text else None
        except ValueError as e:
            raise AgdbApiError.new(AgdbApiErrorKind.Decode, str(e)) from None

        return (status, value)


def _failure(reason: object) -> AgdbApiErrorKind:
    """The connection when it could not be established (refused, unresolved
    host), the transport otherwise."""
    if isinstance(reason, (ConnectionRefusedError, socket.gaierror)):
        return AgdbApiErrorKind.Connect
    return AgdbApiErrorKind.Transport
