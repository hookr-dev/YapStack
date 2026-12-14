# Test: can Windows Hello be limited to a fingerprint or face?

CRYPTO_SPEC PD1 says the identity check before adding a device is a fingerprint or face, or
the account password. The computer's login password or PIN must not count, because someone
who watched it being typed would pass. Windows therefore asks for the account password today.
That can change only if this test shows Windows can ask for a fingerprint or face and nothing
else.

## Question

Can a desktop app on Windows 10 and 11 make the system ask for a fingerprint or face, so that:

1. a Windows Hello PIN or the account's login password can't be used instead, at any point,
   including after failed tries, a lockout, or "More choices";
2. the app learns whether the set of enrolled fingers or faces changed since it saved it, as
   the Mac's `evaluatedPolicyDomainState` tells us (CRYPTO_SPEC §15.2)?

Both must hold. If either fails, Windows keeps the account password.

## What to try

| # | API | What to check |
|---|---|---|
| 1 | `Windows.Security.Credentials.UI.UserConsentVerifier.RequestVerificationAsync` | It is the usual prompt. Check whether the PIN option can be removed. The documentation suggests it can't, so this is the baseline that should fail point 1 |
| 2 | `Windows.Security.Credentials.KeyCredentialManager` (Windows Hello keys) | A key created with `RequestCreateAsync` and used with `RequestSignAsync`. Check whether signing can be made to need biometrics only, and whether the key dies when fingers or faces are added |
| 3 | Windows Biometric Framework (`WinBioIdentify`, `WinBioVerify` in `winbio.h`) | Direct sensor access with no PIN path. Check whether an ordinary desktop app may use it while the sensor is in use by Windows Hello (the "secure biometrics" mode can lock it), and whether an enrolled-set change can be seen, for example through the list of enrolled sub-factors |
| 4 | Windows Hello Enhanced Sign-in Security (ESS) | On machines that have it, check whether 1 to 3 behave differently |

## Machines

- A laptop with a fingerprint reader, Windows 11, with a PIN set.
- A laptop or camera with Windows Hello face, Windows 11.
- One Windows 10 machine with a fingerprint reader.
- One machine with ESS turned on, if available.

## Steps for each API and machine

1. Build a small test app from the release workflow (CI-only builds, as for the rest of
   Windows). Nothing from the test goes into YapStack itself.
2. Ask for a check with a finger or face enrolled. Record what the prompt offers.
3. Try to pass it with the PIN: through "More choices", after five wrong fingers, after a
   lockout, and after cancelling the first prompt.
4. Try to pass it with the login password, the same ways.
5. Add a finger (or re-enrol the face) and check whether the app can tell.
6. Remove all fingers and faces and check what the app is told.

## Result

- **Passes** only if, on every machine, steps 3 and 4 never pass and step 5 is detected.
  Then write a CRYPTO_SPEC amendment for Windows and build it as its own pull request.
- **Fails** otherwise. Record which step failed on which machine, and Windows keeps the
  account password. The test doesn't need to run again unless Windows adds a
  biometrics-only option.
