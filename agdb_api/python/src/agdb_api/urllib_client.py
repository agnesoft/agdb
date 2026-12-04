"""The transport of the generated `AgdbApi` over `urllib` of the standard
library."""

from __future__ import annotations

import json
import re
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

from ._runtime import json_value
from .api import AgdbApiError, HttpClient

__all__ = ["UrllibClient"]

_UNSAFE = re.compile(r"[^\x21-\x7e]+")


class UrllibClient(HttpClient):
    """Bodies are JSON and the token is a bearer one. A response that is not
    a success raises an `AgdbApiError` of its status and body, a failed
    request one of status 500."""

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

    def _send(
        self, method: str, uri: str, body: Any, token: str | None
    ) -> tuple[int, Any]:
        # The path segments are the raw values of the caller, `urllib` takes
        # neither the spaces nor the control bytes.
        url = _UNSAFE.sub(lambda m: urllib.parse.quote(m.group(0)), uri)
        headers = {"User-Agent": self.user_agent}
        data = None

        if token is not None:
            headers["Authorization"] = "Bearer " + token

        if body is not None:
            data = json.dumps(json_value(body)).encode()
            headers["Content-Type"] = "application/json"

        request = urllib.request.Request(url, data=data, headers=headers, method=method)

        try:
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                status: int = response.status
                text = response.read().decode()
        except urllib.error.HTTPError as e:
            raise AgdbApiError(e.code, e.read().decode()) from None
        except (urllib.error.URLError, OSError) as e:
            raise AgdbApiError(500, str(e)) from None

        if status < 200 or status >= 300:
            raise AgdbApiError(status, text)

        return (status, json.loads(text) if text else None)
