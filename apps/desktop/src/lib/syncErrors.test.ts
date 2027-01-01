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
    ["2xx from https://example.com/sync/info but the body is not a YapStack relay info document (expected value at line 1 column 1): Hello.", "other", "Something else answered at that address."],
    ["error decoding response body: expected value at line 1 column 1", "other", "Your Relay's answer couldn't be read."],
    ["relay salt_enc: invalid base64", "other", "Your Relay's answer couldn't be read."],
    ["recovery code: not valid base32", "other", "That isn't a valid recovery code."],
    ["sqlite error: database is locked", "other", "Your library is busy. Try again in a moment."],
    ["Permission denied (os error 13)", "other", "This computer couldn't read or save a file."],
    ["CredWriteW failed (win32 error 1312)", "other", "This computer couldn't read or save its sign-in."],
    ["crypto error: AEAD open failed (bad tag or tampered ciphertext)", "other", "Encrypted data couldn't be opened."],
    ["VACUUM INTO staging: database or disk is full", "other", "This computer's disk is full."],
    ["sqlite error: no such table: notes", "other", "Your library couldn't be read or changed."],
  ])("%s", (raw, kind, reason) => {
    expect(describeSyncError(raw)).toEqual({ kind, reason, details: raw });
  });

  it.each([
    "Your sign-in expired. Sign in again.",
    "Your session expired. Sign in again to resume sync.",
  ])("a sign-in that can't be renewed: %s", (raw) => {
    expect(describeSyncError(raw)).toEqual({ kind: "expired", reason: raw, details: null });
  });

  it.each([
    "This device's account details couldn't be read. Sign in again.",
    "Sign in again first.",
    "Your Relay doesn't list this device, so it can't sync yet. Update YapStack and the Relay, then sign in again.",
    "Nothing was changed. If you restored the Relay from a backup, sign in again.",
    "Your account's encryption key was changed, but this computer couldn't confirm it. Sign in again to go on.",
  ])("a text that says to sign in again gets the button: %s", (raw) => {
    expect(describeSyncError(raw)).toEqual({ kind: "sign-in", reason: raw, details: null });
  });

  it.each([
    // Signing out comes first here, or there is another way.
    "This device was removed from the account on another device. Sign out, then sign in again to request approval.",
    "Your Relay refused this device's sign-in. Sign in again, or make a new code.",
    "roster upload kept losing to a concurrent approval — please try again",
    "roster signature verification FAILED — refusing hostile/forged roster",
    "corrupt vault key in keychain",
  ])("anything else is shown as it came: %s", (raw) => {
    expect(describeSyncError(raw)).toEqual({ kind: "other", reason: raw, details: null });
  });
});
