# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project goal

`daml-lf-audit` shows how a security review of a Daml application can work from the compiled
`.dar` instead of, or beside, the source. Its tool, `lfaudit` (crate `daml-lf-audit`), decodes
DARs and `.dalf`s straight from the Daml-LF protos, re-implements `damlc inspect`, runs static
security checks on the compiled code, and generates a Quint model of the choices for a model
checker. `README.md` holds the findings; this file holds the rules for working here.

## How we work

These are György's rules, adopted from the alt-canton repository on 2026-12-15, without its
shift cadence.

**Backlog**
- GitHub issues in this repo are the only backlog. A new idea from György, or work that is
  agreed or deferred, becomes an issue. It never joins a PR that is already running.
- Record dependencies with GitHub's "blocked by" / "blocking" relationships:
  `gh api -X POST repos/<owner>/<repo>/issues/<n>/dependencies/blocked_by -F issue_id=<blocker's id>`,
  where the id is the blocking issue's numeric `id` from the API, not its number. GitHub shows
  the "blocking" side on the other issue by itself.
- A task too complex for an issue's description gets a design document,
  `docs/design/<issue number>-<short-name>.md`, as its own PR. The issue keeps a summary, the
  acceptance criteria and a link to the design. No implementation starts until György has merged
  the design.
- Grooming is always allowed: refine, split and prioritize issues, and add acceptance criteria.
  Claude may suggest a priority, but György sets it. A scope proposal follows his priorities,
  together with the dependencies.
- An agreed scope is closed. Nothing is added to it, and only György can break it. Urgency judged
  by Claude does not open it.

**Running the work**
- One thread per issue is the default, because György asks a thread about its work; small related
  issues may share a thread, which is then titled after its current issue. Start an issue only
  when no unfinished issue blocks it and it does not touch the same files, modules or branch as a
  running task. A thread decides for itself whether to use subagents; independent review is the
  only required delegation.
- A working thread is titled after its current work: `#<issue> <short name>`, such as
  `#12 Fixed-point Numeric in Quint`. A reused thread is renamed for its new work; where it cannot
  be renamed, start a new thread.
- A session that hits a permission prompt nobody approved does not wait on it. Mark the issue
  blocked, note why, and move on.
- A session that hits a problem with its environment or its task, such as a missing tool, a
  credential that fails, a host the network refuses, a quota that runs out, or a tool that fails
  without an error, appends one line to the problem log, `problem-log.md` in the project's memory,
  outside the repo. The log shows which parts of the setup keep failing.
- An issue that gets stuck or grows much bigger than expected goes back to the backlog with a note
  saying why. Scope can shrink, never grow.

**Pull requests**
- One PR per issue, linked to its issue. The body names the issue on a line of its own near the
  top. `Closes #N` when merging the PR completes the issue. `Part of #N` when the issue stays open
  after it: a design document, whose issue stays open for its build, or one stage of a staged
  build. Never write `Refs #N` or "closes nothing". Of the two, only `Closes` links the PR in the
  issue's Development sidebar and closes the issue on merge; `Part of` only cross-references it in
  the issue's timeline. A closing keyword in a commit message closes its issue too, because the
  squash carries it to `main`: write one only in a PR that completes the issue.
- **`main` takes squash merges only**, and György merges every PR, because he reviews each one.
  Claude does not merge. A squash merge builds its body from the branch's commit messages, not
  the PR body, each subject `*`-prefixed, so every commit message reaches `main`, closing keywords
  included. Write each one with care. A commit subject runs to about 70 characters, with no
  `fix:`/`docs:` prefix.
- A PR body is short: what changed and why, how it was tested, and what György should look at
  closely. No long change log, no restated code.
- **A PR body answers the reviewer's questions before they are asked.** Before the findings table
  it has four short sections:
  - **Problem.** What can go wrong today, and for whom, in plain terms. Lead with the problem, not
    with the design or issue the work came from.
  - **Idea.** How the change works, in one sentence, not only what it adds.
  - **Risk and where to look.** Whether the change is high-impact and why; the one function to
    read closely; the ways it could go wrong, and which test or sabotage row guards each.
  - **Daml and limits.** What matches Daml-LF's semantics or `damlc`'s behaviour, naming the
    source file in `digital-asset/canton` or `digital-asset/daml`, and every departure. What the
    tests cannot catch, and why it holds today; file an issue where it does not.
  Say exactly what each key word means, in the code's sense ("a dropped choice (one `lfaudit
  quint` cannot model and leaves out of the model)"). Jargon is fine, but explain it in brackets
  at first use.
- Watch each PR's CI, where the repository has CI, until it passes, and fix failures. Where it has
  none, the body pastes the local test run's result line.

**Independent review**
- Every PR gets an independent review by a fresh reviewer that did not write the code, and its
  findings are addressed. No ultra review.
- **Brief the reviewer from the sources, not the author.** Give it the issue's acceptance
  criteria, the design document if one exists, and the diff. Leave out the author's summary of
  what was done, so the reviewer does not adopt the author's story.
- **The reviewer answers a fixed checklist**, besides its own findings: Does each acceptance
  criterion have a test? Does every bug fix have a test that fails without the fix? Is every
  departure from Daml-LF or `damlc` named in the PR? Are the error and edge paths covered? For
  each guard it suspects is untested, it deletes the guard and names the test that fails, or
  reports that none does. It checks every comment the diff adds or changes against the code.
  Proven gaps beat suspected ones.
- **Re-check a blocker only when its fix changes code the finding did not name.** A fix confined
  to the named code is confirmed by its test, where it has one, and CI. Any other fix gets a
  second quick look, reading only the fix.
- **A large high-risk PR gets a second independent reviewer, on Fable** (a subagent with model
  `fable`), briefed exactly as the first. High risk means a change to what `lfaudit` reports as
  safe or unsafe (a security check, or the meaning the Quint translation gives a Daml-LF
  construct), to the decoder of untrusted DARs, or to an output format something else reads.
  Large means it adds a new check, translation rule or format, or changes more than about 200
  lines outside tests. A second model misses different things than a second copy of the first.
  **A small high-risk fix keeps one reviewer, on the session's own model**, whose checklist adds:
  what did this change remove or weaken, and which remaining check now guards it? Name the test
  that pins that check. Every other PR keeps one reviewer, on the session's own model.
- **The PR body lists the findings and their status**, and each reviewer with its model and token
  count (the Agent tool's `subagent_tokens`, re-checks included), so review cost can be compared
  across PRs.
- **The PR body also records the thread's own token use for the build**, beside the reviewer
  table: the tokens the working session spent on the issue (code, tests, CI fixes), its model,
  and how the number was obtained. Where the session cannot measure it, the body says so in those
  words rather than guessing.

## The measurement discipline

- **A conceded gap needs a disposition**: a fix, a test proving it acceptable, or a named accept.
  A gap that changes the design goes to György.
- **A test that cannot fail proves nothing, so prove it fails.** A check that never fires, or a
  Quint property that holds because the model dropped the choice that would break it, passes
  with no error at all.
- **Write a sabotage row only where the edit that reddens a test is not obvious, and run every
  row you write.** A row on paper settles nothing. Three kinds need a row:
  - **A row the plan predicts green.** It claims that a gap is untested.
  - **A row that settles a claim.** Examples: a field that is load-bearing or redundant, an
    assertion that may be a control, or two guards on one condition.
  - **A row over a comparison boundary.** Flip `>` to `>=`.
- **For every other test, ask whether another check enforces the same condition.** If one does,
  deleting either check leaves every test green.
- **The PR body lists the rows and what each one reddened.**
- **A round-trip test proves nothing about a field whose fixture value equals what a
  dropped-field bug would produce.** A boolean fixed at one value, a `None`, an empty list, a
  zero, an enum arm no fixture reaches, and a message the fixture never builds all hide a dropped
  field. **Ask what a fixture's every value is, not only which types it names.**

## Commands

`just` lists the recipes. Each runs a Nushell script in `scripts/`; a new runnable demo or
workflow is a `justfile` recipe calling a `.nu` script, never a bash script or a list of commands
to paste. JavaScript tooling such as Quint runs on Bun first, npm only when Bun is missing.

- Build: `cargo build --release`, or `just build`
- Tests: `cargo test`, or `just test`
- Everything: `just demo`

## Licensing and reference

- **The repository is Apache-2.0, and `NOTICE` names Digital Asset.** Material copied from Digital
  Asset (the Daml-LF protos, the sample DARs and the captured `damlc` output) is listed there with
  its source and commit; a new copy joins that list in the same PR. Logic derived from Daml or
  Canton is reimplemented, never ported, and names the source file, the symbol and the date it
  was read.
- A benchmark or example is our own Daml, never code copied from a blog post or another project.
- For Daml-LF and Canton semantics, the authoritative sources are the Daml/Canton documentation
  and the code. **Read the documentation at https://docs.canton.network**, which the project's
  network settings allow; add `.md` to a page's URL for plain text. The older
  docs.digitalasset.com is blocked from cloud sessions, so read the same page on
  docs.canton.network. The Daml-LF protos live in `digital-asset/canton`, under
  `community/daml-lf/archive/src/main/protobuf/`; for Canton's code, use a blob-less sparse clone.
