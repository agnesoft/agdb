<?php

namespace Agnesoft\AgdbApi;

/**
 * The transport of the generated `AgdbApi` over native cURL: bodies are JSON
 * and the token is a bearer one. Redirects are not followed. A response that is
 * not a success throws an `AgdbApiError` with its status, a failed request one
 * without a status and a body that is not JSON a decode one.
 */
class CurlClient implements HttpClient
{
    public function __construct(private string $userAgent = "agdb_api") {}

    public function delete(string $uri, ?string $token): int
    {
        return $this->send("DELETE", $uri, null, $token)[0];
    }

    /** @return array{0: int, 1: mixed} */
    public function get(string $uri, ?string $token): array
    {
        return $this->send("GET", $uri, null, $token);
    }

    /** @return array{0: int, 1: mixed} */
    public function post(string $uri, mixed $json, ?string $token): array
    {
        return $this->send("POST", $uri, $json, $token);
    }

    public function put(string $uri, mixed $json, ?string $token): int
    {
        return $this->send("PUT", $uri, $json, $token)[0];
    }

    /**
     * @param array<QueryType> $queries
     * @return array{int, array<QueryResult>}
     */
    public function exec(string $uri, array $queries, ?string $token): array
    {
        [$status, $body] = $this->send("POST", $uri, $queries, $token);

        return [$status, json_list($body, QueryResult::fromJson(...))];
    }

    /**
     * @param non-empty-string $method
     * @return array{0: int, 1: mixed}
     */
    private function send(
        string $method,
        string $uri,
        mixed $json,
        ?string $token
    ): array {
        $ch = curl_init($uri);

        if ($ch === false) {
            throw AgdbApiError::new(
                AgdbApiErrorKind::Request,
                "Failed to initialize cURL"
            );
        }

        $headers = ["User-Agent: " . $this->userAgent];

        if ($token !== null) {
            $headers[] = "Authorization: Bearer " . $token;
        }

        if ($json !== null) {
            $body = json_encode($json, JSON_THROW_ON_ERROR);
            $headers[] = "Content-Type: application/json";
            $headers[] = "Content-Length: " . strlen($body);
            curl_setopt($ch, CURLOPT_POSTFIELDS, $body);
        }

        curl_setopt($ch, CURLOPT_CUSTOMREQUEST, $method);
        curl_setopt($ch, CURLOPT_HTTPHEADER, $headers);
        curl_setopt($ch, CURLOPT_RETURNTRANSFER, true);

        $responseBody = curl_exec($ch);

        if ($responseBody === false) {
            $error = curl_error($ch);
            $kind = in_array(
                curl_errno($ch),
                [CURLE_COULDNT_RESOLVE_HOST, CURLE_COULDNT_CONNECT],
                true
            )
                ? AgdbApiErrorKind::Connect
                : AgdbApiErrorKind::Transport;
            curl_close($ch);
            throw AgdbApiError::new($kind, $error);
        }

        /** @var int $status */
        $status = curl_getinfo($ch, CURLINFO_HTTP_CODE);
        curl_close($ch);
        $body = is_string($responseBody) ? $responseBody : "";

        if ($status < 200 || $status >= 300) {
            throw AgdbApiError::with_status($status, $body);
        }

        try {
            $decoded =
                $body === ""
                    ? null
                    : json_decode($body, true, 512, JSON_THROW_ON_ERROR);
        } catch (\JsonException $e) {
            throw AgdbApiError::new(AgdbApiErrorKind::Decode, $e->getMessage());
        }

        return [$status, $decoded];
    }
}
