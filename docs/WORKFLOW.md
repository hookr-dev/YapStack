# Workflow

How work moves from a plan to a merged PR in this repo.

Read [`AGENTS.md`](../AGENTS.md) first. It holds the build commands, permission boundaries and commit conventions. This doc covers the process around them and does not repeat them.

The **owner** is the repo owner, who reviews and approves every merge.

## Plans and ADRs are the record

- Plans live in [`docs/plans/`](plans/). A plan says what will be built, in which order, and which gates it must pass.
- Decisions live in [`docs/adr/`](adr/). An ADR is append-only. A later decision supersedes an earlier one with a new ADR, not an edit.
- Agent working state lives in `docs/goals/`, which is gitignored. Goal boards, research notes and scratch findings go there and are never committed.

If something a future reader needs is only in `docs/goals/`, move it into a plan, an ADR or the PR body.

## Stacked PRs

Each PR does one thing. A PR that builds on another PR uses that PR's branch as its base, not `main`.

To find a PR's base, and the open PRs stacked on it:

```bash
gh pr view <n> --json baseRefName,headRefName
gh pr list --state open --json number,headRefName,baseRefName
```

A PR's children are the open PRs whose `baseRefName` equals its `headRefName`.

### Every PR contains its base

A child branch must contain every commit of its base branch. To fix code in a stack:

1. Commit the fix on the PR that owns the code, and push it.
2. Run `git fetch origin`.
3. In a worktree on the child branch, run `git merge --no-ff origin/<parent>`, then `git push origin HEAD:refs/heads/<child>`.
4. Repeat step 3 up the stack, bottom-up, until every descendant has the fix.

Do not rebase, amend or force-push a shared branch. A merge keeps every pushed commit valid for reviewers and for the branches above it.

### Verify every edge

Before you push or ask for review, run `git fetch origin`, then check each base and child pair:

```bash
git merge-base --is-ancestor origin/<base> origin/<head> && echo ok
```

A missing ancestor means a fix did not propagate. Merge it up before you go on.

### Land bottom-up

This repo lands PRs with merge commits. Never squash a stacked base. A squash leaves its children holding copies of the base commits that `main` does not contain.

1. Merge the lowest PR first.
2. Retarget each of its children to `main` with `gh pr edit <child> --base main`. GitHub does this for you only when the base branch is deleted on merge.
3. If a retargeted child conflicts with `main`, merge `origin/main` into it with `--no-ff`.
4. Merge the next PR.

### CI runs only against main

CI runs on PRs whose base is `main` (see [Keeping CI green](../AGENTS.md#keeping-ci-green)). A stacked PR gets no CI, including the Windows leg, until it is retargeted to `main`. Do not call a stacked PR CI-verified. Its local checks are the only evidence until it is retargeted.

## Integration fold

Stacked PRs pass on their own and can still conflict with each other. Before you declare a batch ready:

1. Create a local integration branch in its own worktree. Never push it.
2. Merge every open PR in the batch into it.
3. Run `pnpm check` there (see [Build & test commands](../AGENTS.md#build--test-commands)).
4. Run the app from that worktree with the dev command in the same section, and exercise the changed surfaces.

A conflict or a broken interaction between two PRs gets a **Merge-order note** in both PR bodies. The note says which PR lands second and what that PR must change when it does.

## Review

### An independent reviewer for every change

Every new PR, and every set of fixes, gets an independent review. Give the reviewer the code and the PR body, not the author's conclusions. The reviewer checks fit with the architecture and with the direction in the plans and ADRs, alignment with the design system, and the posture in [`PRINCIPLES.md`](PRINCIPLES.md). Tests must fail when the behavior breaks. No tests written to pass.

### Fixes go on the owning PR

Commit each fix on the PR that owns the code, then merge it up the stack. Add a **Review fixes** section to that PR body with:

- what changed,
- what was skipped, and why,
- any decision taken.

## Owner rulings

- For a directional call, the agent takes the option it recommends, consistent with prior decisions, and states it in the PR body. The owner can overturn it in review.
- The owner's PR review is the gate. Nothing merges without owner approval.
- Ask first for everything under [Ask first](../AGENTS.md#ask-first), plus anything irreversible or that conflicts with a prior ruling.

## Public-repo hygiene

The repo is public. Everything in code, comments, docs, ADRs, commits and PR bodies is public, so the [pre-commit checklist](../AGENTS.md#pre-commit--pre-push-checklist) applies to all of it.

- Describe a design pattern in our own words. Do not port code from other products.
- Research notes and reference material stay in `docs/goals/` (gitignored), never in committed files.

## Design system

The design system is locked. A token add, change or removal needs a written justification in the PR body and in [`FRONTEND.md`](FRONTEND.md), and owner review.

## Agent hygiene on a shared machine

Several agents often share one machine. To keep them out of each other's way:

- Run one heavy check at a time: a cargo build or test, a full vitest run, or an `xcodebuild`.
- Use one simulator at a time. Shut it down after use and leave its settings as you found them.
- Stop only processes you started.
- Don't `rm` files you didn't create; move discards to a scratch folder. Removing your own worktree and its `target/` after merge is fine (see [Shared environment notes](../AGENTS.md#shared-environment-notes)).
- If an action is blocked by a permission prompt or a policy, stop and report it. Do not work around it.
- Create worktrees outside the main checkout. A nested worktree cannot build the sync crate (see the same notes).

## Commits and PR bodies

Follow [Commit and PR conventions](../AGENTS.md#commit-and-pr-conventions). An agent may draft the PR body. The owner owns the why and approves it.

Each PR body states what was verified and how: the commands that ran, what was exercised in the app, and what was not verified (for example, the Windows leg of a stacked PR). A PR body in this workflow can carry these sections when they apply:

- **Why** and **What changed**.
- **Verification**: commands and manual checks, with outcomes.
- **Review fixes**: from the review step above.
- **Merge-order note**: from the integration fold.
- **Decisions**: directional calls taken, for the owner to confirm or overturn.
