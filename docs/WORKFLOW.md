# Workflow

How work moves from a plan to a merged PR in this repo. Agents and humans follow the same process, so any agent can pick up a batch of stacked PRs and carry it on.

Read [`AGENTS.md`](../AGENTS.md) first. It holds the build commands, permission boundaries and commit conventions. This doc covers the process around them and does not repeat them.

## Plans and ADRs are the record

- Plans live in [`docs/plans/`](plans/). A plan says what will be built, in which order, and which gates it must pass.
- Decisions live in [`docs/adr/`](adr/). An ADR is append-only. A later decision supersedes an earlier one with a new ADR, not an edit.
- Agent working state lives in `docs/goals/`, which is gitignored. Goal boards, research notes and scratch findings go there and are never committed.

If something a future reader needs is only in `docs/goals/`, move it into a plan, an ADR or the PR body.

## Stacked PRs

Each PR does one thing. A PR that builds on another PR uses that PR's branch as its base, not `main`.

### Every PR contains its base

A child branch must contain every commit of its base branch. To fix code in a stack:

1. Commit the fix on the PR that owns the code.
2. Merge that branch into its child with `git merge --no-ff`.
3. Repeat up the stack, bottom-up, until every descendant has the fix.

Do not rebase, amend or force-push a shared branch. A merge keeps every pushed commit valid for reviewers and for the branches above it.

### Verify every edge

Before you push or ask for review, check each base and child pair:

```bash
git merge-base --is-ancestor origin/<base> origin/<head> && echo ok
```

A missing ancestor means a fix did not propagate. Merge it up before you go on.

### Land bottom-up

- Merge the lowest PR first.
- When a base merges, retarget its children to `main` (`gh pr edit <n> --base main`).
- Then merge the next PR.

### CI runs only against main

CI runs on PRs whose base is `main` (see [Keeping CI green](../AGENTS.md#keeping-ci-green)). A stacked PR gets no CI, including the Windows leg, until it is retargeted to `main`. Do not call a stacked PR CI-verified. Its local checks are the only evidence until it is retargeted.

## Integration fold

Stacked PRs pass on their own and can still conflict with each other. Before you declare a batch ready:

1. Create a local integration branch in its own worktree. Never push it.
2. Merge every open PR in the batch into it.
3. Run `pnpm check` there. If that is too heavy, run `tsc`, `vitest` and `cargo check` or the tests of the crates you touched.
4. Run the app from that worktree and exercise the changed surfaces.

A conflict or a broken interaction between two PRs gets a **Merge-order note** in both PR bodies. The note says which PR lands second and what that PR must change when it does.

## Review

### An independent reviewer for every change

Every new PR, and every set of fixes, gets an independent review. Give the reviewer the code and the PR body, not the author's conclusions. The reviewer checks:

- Fit with the architecture and with the direction in the plans and ADRs.
- Alignment with the design system.
- Duplication. Reuse what exists before you add a helper.
- Tests that earn their keep. A test must fail when the behavior breaks. No tests written to pass, and no code without a job.

### Fixes go on the owning PR

Commit each fix on the PR that owns the code, then merge it up the stack. Add a **Review fixes** section to that PR body with:

- what changed,
- what was skipped, and why,
- any decision taken.

Skip speculative hardening. A guard for a state that real use cannot reach is not a fix (see [Coding](PRINCIPLES.md#coding) in the principles). Fix real-world paths and stop when review rounds start to chase theoretical cases.

## Owner rulings

- For a directional call, take the recommended option that fits prior decisions. Record it in the PR body so the owner can overturn it in review.
- The owner's PR review is the gate. Nothing merges without owner approval.
- Ask first only for an irreversible or destructive action, or for a change that conflicts with an explicit ruling. The [permission boundaries](../AGENTS.md#permission-boundaries) list the rest.

## Public-repo hygiene

The repo is public. Everything in code, comments, docs, ADRs, commits and PR bodies is public.

- Never name another product that served as a design reference or inspiration. Describe the pattern in our own words. Do not port its code.
- Competitor research stays in `docs/goals/`.
- No personal paths, hostnames, secrets or tokens.

## Design system

The design system is locked. A token add, change or removal needs a manifest entry with a written why, and the owner's review. [`FRONTEND.md`](FRONTEND.md) covers the tokens. The full change procedure lands in `docs/DESIGN.md` with #240.

## Agent hygiene on a shared machine

Several agents often share one machine. To keep them out of each other's way:

- Run one heavy check at a time: a cargo build or test, a full vitest run, or an `xcodebuild`.
- Use one iOS simulator at a time. Shut it down after use and leave its settings as you found them.
- Stop only processes you started.
- Never use `rm`. Move discards aside to a scratch or trash folder.
- If an action is blocked by a permission prompt or a policy, stop and report it. Do not work around it.
- Create worktrees outside the main checkout. A nested worktree cannot build the sync crate (see [Shared environment notes](../AGENTS.md#shared-environment-notes)).

## Commits and PR bodies

Follow [Commit and PR conventions](../AGENTS.md#commit-and-pr-conventions). In addition, each PR body states what was verified and how: the commands that ran, what was exercised in the app, and what was not verified (for example, the Windows leg of a stacked PR).

A PR body in this workflow can carry these sections when they apply:

- **Why** and **What changed**.
- **Verification**: commands and manual checks, with outcomes.
- **Review fixes**: from the review step above.
- **Merge-order note**: from the integration fold.
- **Decisions**: directional calls taken, for the owner to confirm or overturn.
