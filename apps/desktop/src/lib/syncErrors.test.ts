import { describe, expect, it } from "vitest";
import { describeSyncError } from "./syncErrors";

const url = "error sending request for url (https://relay.example.com/sync/info)";

// Left: text captured from Rust, the HTTP stack and the relay. Nothing here is made up.
describe("describeSyncError", () => {
  it.each([
    ['relay error 401: {"code":"unauthorized","message":"invalid credentials"}', "auth", "Your Relay didn't accept this device's sign-in."],
    ["relay rejected the access token (401 unauthorized)", "auth", "Your Relay didn't accept this device's sign-in."],
    ['relay error 403: {"code":"forbidden","message":"forbidden"}', "other", "Your Relay doesn't allow this device to do that."],
    ['relay error 409: {"code":"conflict","message":"email already registered"}', "other", "An account with this email already exists."],
    ['relay error 429: {"code":"rate_limited","message":"too many requests"}', "other", "Your Relay got too many requests. Wait a few minutes."],
    ['relay error 500: {"code":"internal","message":"internal error"}', "other", "Your Relay isn't working right now."],
    ["relay error 502: bad gateway", "other", "Your Relay isn't working right now."],
    ["http error: HTTP status server error (502 Bad Gateway)", "other", "Your Relay isn't working right now."],
    ["relay unreachable: error sending request", "unreachable", "Your Relay couldn't be reached."],
    ["error sending request for url (https://relay.example.com/devices)", "unreachable", "Your Relay couldn't be reached."],
    [`${url}: operation timed out`, "other", "Your Relay didn't answer in time."],
    [`${url}: client error (Connect): tcp connect error: Connection refused (os error 61)`, "other", "Nothing answered at your Relay's address."],
    [`${url}: client error (Connect): tcp connect error: No connection could be made because the target machine actively refused it. (os error 10061)`, "other", "Nothing answered at your Relay's address."],
    [`${url}: client error (Connect): dns error: failed to lookup address information: nodename nor servname provided, or not known`, "other", "Your Relay's address couldn't be found."],
    [`${url}: client error (Connect): dns error: No such host is known. (os error 11001)`, "other", "Your Relay's address couldn't be found."],
    ["HTTP 404 Not Found from https://example.com/sync/info: <html>", "other", "Something else answered at that address."],
    ["A queued change (#1182, ~31 MiB on the wire) is too large to sync and was held back.", "other", "One change (31 MB) is too large to sync and was held back."],
    ["roster signature verification FAILED — refusing hostile/forged roster", "other", "The device list your Relay sent doesn't match what this device last saw. It may have been tampered with."],
    ["VACUUM INTO staging: database or disk is full", "other", "This computer's disk is full."],
    ["sqlite error: malformed database schema", "other", "Something went wrong."],
  ])("%s", (raw, kind, reason) => {
    expect(describeSyncError(raw)).toEqual({ kind, reason, details: raw });
  });

  it.each([
    "Your sign-in expired. Sign in again.",
    "Your session expired. Sign in again to resume sync.",
  ])("a sign-in that can't be renewed: %s", (raw) => {
    expect(describeSyncError(raw)).toEqual({ kind: "expired", reason: "Your sign-in expired.", details: null });
  });

  it("passes on what was written for people, with no details to open", () => {
    const raw = "This device is still waiting for approval from one of your other devices.";
    expect(describeSyncError(raw)).toEqual({ kind: "other", reason: raw, details: null });
  });
});
