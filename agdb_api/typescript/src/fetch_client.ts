import { AgdbApiError } from "./api.js";
import type { HttpClient } from "./api.js";
import type { AgdbApiErrorKind, QueryResult, QueryType } from "./types.js";

/**
 * The transport of the generated `AgdbApi` over the native `fetch`: bodies
 * are JSON and the token is a bearer one. Redirects are not followed. A
 * response that is not a success throws an `AgdbApiError` with its status, a
 * failed request one without a status.
 */
export class FetchClient implements HttpClient {
    constructor(public user_agent: string = "agdb_api") {}

    async delete(uri: string, token: string | undefined): Promise<number> {
        return (await this.send("DELETE", uri, undefined, token)).status;
    }

    async get<T>(uri: string, token: string | undefined): Promise<[number, T]> {
        const response = await this.send("GET", uri, undefined, token);
        return [response.status, await body<T>(response)];
    }

    async post<T, R>(
        uri: string,
        json: T | undefined,
        token: string | undefined,
    ): Promise<[number, R]> {
        const response = await this.send("POST", uri, json, token);
        return [response.status, await body<R>(response)];
    }

    async put<T>(
        uri: string,
        json: T | undefined,
        token: string | undefined,
    ): Promise<number> {
        return (await this.send("PUT", uri, json, token)).status;
    }

    async exec(
        uri: string,
        queries: QueryType[],
        token: string | undefined,
    ): Promise<[number, QueryResult[]]> {
        return this.post(uri, queries, token);
    }

    private async send(
        method: string,
        uri: string,
        json: unknown,
        token: string | undefined,
    ): Promise<Response> {
        const headers: Record<string, string> = {
            "User-Agent": this.user_agent,
        };

        if (token !== undefined) {
            headers["Authorization"] = `Bearer ${token}`;
        }

        if (json !== undefined) {
            headers["Content-Type"] = "application/json";
        }

        const response = await fetch(uri, {
            method,
            headers,
            body: json === undefined ? undefined : JSON.stringify(json),
            redirect: "manual",
        }).catch((e: unknown) => {
            throw AgdbApiError.new(failure(e), String(e));
        });

        if (!response.ok) {
            throw AgdbApiError.with_status(
                response.status,
                await response.text(),
            );
        }

        return response;
    }
}

/**
 * What failed in a rejected `fetch`: the connection when it could not be
 * established (refused, unresolved host), the transport otherwise.
 */
function failure(e: unknown): AgdbApiErrorKind {
    const cause: unknown = e instanceof Error ? e.cause : undefined;
    const code: unknown =
        typeof cause === "object" && cause !== null && "code" in cause
            ? cause.code
            : undefined;
    return code === "ECONNREFUSED" || code === "ENOTFOUND"
        ? "connect"
        : "transport";
}

/**
 * The JSON of the body, `undefined` when it is empty or `null`: the generated
 * client types a Rust `Option` as `T | undefined`. A body that is not JSON
 * throws a decode error.
 */
async function body<T>(response: Response): Promise<T> {
    const text = await response.text();
    const json: unknown = text === "" ? undefined : parse(text);
    return (json === null ? undefined : json) as T;
}

function parse(text: string): unknown {
    try {
        return JSON.parse(text);
    } catch (e: unknown) {
        throw AgdbApiError.new("decode", String(e));
    }
}
