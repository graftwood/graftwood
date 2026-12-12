import "server-only";

import { connection } from "next/server";

/** Where graftwood-server is expected when `GRAFTWOOD_SERVER_URL` says nothing. */
export const DEFAULT_SERVER_URL = "http://127.0.0.1:7878";

const PROBE_DEADLINE_MS = 2000;

/** Body of `GET /v1/version`; the field names are the wire names. */
export interface VersionInfo {
  server_version: string;
  protocol_version: [number, number];
}

/** Outcome of asking the server for its version. */
export type VersionProbe =
  | { status: "connected"; url: string; version: VersionInfo }
  | { status: "unreachable"; url: string; reason: string };

/**
 * The configured base URL, normalised: blank means the default, outer
 * whitespace is trimmed, and trailing slashes are dropped. Read from the
 * environment on every call.
 */
export function serverUrl(): string {
  const configured = (process.env.GRAFTWOOD_SERVER_URL ?? "").trim();
  if (configured === "") return DEFAULT_SERVER_URL;
  return configured.replace(/\/+$/, "");
}

function isCount(n: unknown): n is number {
  return typeof n === "number" && Number.isInteger(n) && n >= 0;
}

/** Whether `value` has the shape of a `/v1/version` response body. */
export function isVersionInfo(value: unknown): value is VersionInfo {
  if (typeof value !== "object" || value === null) return false;
  const { server_version: name, protocol_version: proto } = value as Record<
    string,
    unknown
  >;
  return (
    typeof name === "string" &&
    name.length > 0 &&
    Array.isArray(proto) &&
    proto.length === 2 &&
    proto.every(isCount)
  );
}

function describeFailure(error: unknown): string {
  if (error instanceof Error) {
    if (error.name === "TimeoutError" || error.name === "AbortError") {
      return `no response within ${PROBE_DEADLINE_MS} ms`;
    }
    const cause = error.cause;
    if (cause instanceof Error && cause.message !== "") return cause.message;
    return error.message !== "" ? error.message : String(error);
  }
  return String(error);
}

/**
 * Asks the server for its version. Never throws: every failure comes back as
 * an `unreachable` result carrying a short reason.
 */
export async function probeVersion(): Promise<VersionProbe> {
  await connection();
  const url = serverUrl();
  const unreachable = (reason: string): VersionProbe => ({
    status: "unreachable",
    url,
    reason,
  });
  try {
    const response = await fetch(`${url}/v1/version`, {
      headers: { accept: "application/json" },
      cache: "no-store",
      signal: AbortSignal.timeout(PROBE_DEADLINE_MS),
    });
    if (!response.ok) return unreachable(`server answered HTTP ${response.status}`);
    const body: unknown = await response.json();
    if (!isVersionInfo(body)) {
      return unreachable("server returned an unexpected /v1/version response");
    }
    return { status: "connected", url, version: body };
  } catch (error) {
    if (error instanceof SyntaxError) {
      return unreachable("server returned an unexpected /v1/version response");
    }
    return unreachable(describeFailure(error));
  }
}
