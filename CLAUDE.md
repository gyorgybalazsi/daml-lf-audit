# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project goal

`daml-lf-audit` shows how a security review of a Daml application can work from the compiled
`.dar` instead of, or beside, the source. Its tool, `lfaudit` (crate `daml-lf-audit`), decodes
DARs and `.dalf`s straight from the Daml-LF protos, re-implements `damlc inspect`, runs static
security checks on the compiled code, and generates a Quint model of the choices for a model
checker. The documentation book under `docs/book/` holds the findings, `README.md` is a short
front page that links to it, and this file holds the rules for working here.

## How we work

These are György's rules, adopted from the alt-canton repository on 2026-12-15, without its
shift cadence. The Bun, Nushell, own-Daml and NOTICE rules, the merge rule, and the sections on
where things run and on Splice are this project's own.

**Backlog**
- GitHub issues in this repo are the only backlog. A new idea from György, or work that is
  agreed or deferred, becomes an issue. It never joins a PR that is already running.
- Record dependencies with GitHub's "blocked by" / "blocking" relationships:
  `gh api -X POST repos/<owner>/<repo>/issues/<n>/dependencies/blocked_by -F issue_id=<blocker's id>`,
  where the id is the blocking issue's numeric `id` from the API, not its number. GitHub shows
  the "blocking" side on the other issue by itself.
- A task too complex for an issue's description gets a design document,
  `docs/design/<issue number>-<short-name>.md`, as its own PR. The issue keeps a summary, the
  acceptance criteria and a link to the design. No implementation starts until the design is
  merged, by the merge rule under Pull requests. A design that leaves a choice to György waits
  for his pick before it merges.
- Grooming is always allowed: refine, split and prioritize issues, and add acceptance criteria.
  Claude may suggest a priority, but György sets it. A proposal of what to work on next follows
  his priorities, together with the dependencies. Where György leaves the order of some issues to
  Claude, Claude picks it and says which order it chose, and why, in the thread.
- An issue's acceptance criteria are its scope, and once work starts the scope is closed. Nothing
  is added to it, and only György can widen it. Urgency judged by Claude does not open it: a new
  finding becomes an issue of its own.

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
  outside the repo. The log shows which parts of the setup keep failing, and a thread's final
  reply names the lines it added.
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
- **`main` takes squash merges only.** Claude squash-merges a PR itself once its independent
  reviews are done, their findings are fixed and CI is green, then goes on to the next issue
  without waiting (György, standing since 2026-12-16, confirmed 2026-12-18). A squash merge
  builds its body from the branch's commit messages, not the PR body, each subject `*`-prefixed,
  so every commit message reaches `main`, closing keywords included. Write each one with care. A commit subject runs to about 70 characters, with no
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
- Watch each PR's CI until it passes, and fix failures. A claim that rests on a run CI does not
  make (the Splice measurement, a Mac build) pastes that run's result lines in the body.
- The book (`docs/book/src/`) describes the tool as it behaves, including expected results such
  as the number of `check` findings, the Quint property table and the Splice coverage numbers.
  Change the chapter in the PR that changes the behaviour, and `README.md`'s short status where a
  headline number moves. A new subject gets a chapter of its own, listed in `SUMMARY.md`.
  Link between chapters with plain relative Markdown links, and to source files with absolute
  GitHub URLs (`https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/...`), so a link works
  on GitHub Pages, on GitHub and in an editor.
- A public interface is not gated here: nothing outside this repo consumes the code. Change a
  signature and fix every in-repo caller. Ask György about scope, not about interfaces.
- `cargo fmt --all --check` is not a gate. Never reformat an existing line, and write a new line in
  the style of the file it joins.
- This repository keeps no `CHANGELOG.md`; the history of a piece of work lives in its PR body.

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
- A reviewer subagent starts without the author's setup. Tell it where `just` and `nu` are on
  PATH (in the cloud sandbox, often `/root/tools/bin`), where the author's Splice DARs are (a
  reviewer has none by default), and that the cloud sandbox has no Daml SDK, so it can rerun
  `just test` and the Splice measurement rather than trust the author's numbers.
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
  field. **Ask what a fixture's every value is, not only which types it names.** In the protobuf
  decoder, a dropped `repeated` field decodes to an empty list without error, so only a non-empty
  fixture catches it.
- **A dropped choice is never safe.** By default `lfaudit quint` leaves out a choice it cannot
  translate, which under-approximates: Quint then misses any violation that choice causes.
  `--any-value` over-approximates instead. A change that drops more, or approximates in the wrong
  direction, is a correctness change, whatever it does to the coverage count.
- **Never stand in for an unknown value with a known one.** An unknown text modelled as a name
  drawn from `PARTIES` makes a comparison such as `t == "10"` take one branch only (the #50
  review). Keep it opaque, so `--any-value` approximates it where it is used.
- **Sum test counts with a whole-line pattern**, `rg -o '^test result: ok\. [0-9]+ passed'`. A
  quietly low count looks exactly like tests that were lost.
- **An unchanged output has two causes**: the build or run reproduced, or it never ran. Check that
  it ran (a `Compiling` line, a test's own output) before trusting a matching hash or golden file.

## Commands

Verified, not aspirational. `just` lists the recipes, and each runs a Nushell script in
`scripts/`. A new runnable demo or workflow is a `justfile` recipe calling a `.nu` script, never a
bash script or a list of commands to paste. JavaScript tooling such as Quint runs on Bun first,
npm only when Bun is missing. György prefers Rust to TypeScript: new tooling is Rust. Quint
should run on its Rust evaluator, with TypeScript only as a fallback (#20, open); today every
recipe and test passes `--backend=typescript`.

- Build: `cargo build --release`, or `just build`.
- Tests: **`just test` is the gate.** It sets `QUINT`, so the Quint tests run. A plain
  `cargo test` prints `QUINT not set; skipping` and passes those tests without running them.
- CI: `.github/workflows/ci.yml` runs `just test` on every pull request and every push to `main`,
  pinning just 1.59.0, Nushell 0.117.0 and Bun 1.4.4; Quint's version is `QUINT_VERSION` in
  `scripts/common.nu`, as for a local run. The `main` ruleset requires
  its check, `just test`, so renaming the job blocks every merge until the ruleset follows.
  A pull request whose every changed file is Markdown, under `docs/`, the docs workflow or
  `scripts/check-doc-links.nu` skips the job, and GitHub counts the skip as passed (issue #59,
  as in alt-canton). No test reads a Markdown file today; a test or build step that starts to
  (a `#![doc = include_str!("../README.md")]`, say) adds that file to the job's code arm, as
  alt-canton does for `docs/demo-surrealql.md`.
- Demo: `just demo` runs setup, build, `check` and `quint`. It runs neither the tests nor
  `just vault`.
- Docs: `just docs` builds the mdBook under `docs/book/` into `docs/book/book/` (gitignored), and
  `just docs serve` previews it at http://localhost:3000. Both need `mdbook` 0.4 on PATH.
  `just check-links` (`scripts/check-doc-links.nu`) fails on a relative Markdown link, or a link
  to this repository's `main`, that names no tracked file. `.github/workflows/docs.yml` runs the
  link check and builds the book on every pull request, and publishes it to
  GitHub Pages from `main`. Its check is not required by the ruleset.

## Where things run

- **Daml builds run only on György's Mac**, which has `dpm` (SDK 3.7.1). The cloud sandbox and the
  Mac's linked VM have no Daml SDK, and get.digitalasset.com is blocked from the cloud. A cloud
  thread writes the Daml source through folder access, then starts a Remote Control session for
  the build alone.
- **Fixture DARs are pushed under György's standing approval (2026-12-17)**: "For fixture DAR builds on Claude's work branch: commit only the built DAR and push without asking me. Use my gh login for the push only, fetch and merge if rejected, never force-push, never push to main."
- **In the cloud sandbox, Quint's Rust evaluator cannot be used**: the proxy refuses its download
  (QNT516), so #20 must keep the TypeScript fallback working there. `quint typecheck` on a merged
  Splice model (several MB) does not finish there either, so check a translation rule on a small
  fixture.
- **Canton sources**: in the cloud, `gh api repos/digital-asset/canton/...` is refused (the
  repository is not attached to the session); read single files from
  `https://raw.githubusercontent.com/digital-asset/canton/main/<path>`.
- If `just` or `nu` cannot be downloaded in the cloud, install them with `pip install rust-just`
  and `cargo install nu --locked` (a Nushell whose rustc requirement the sandbox meets).
- `cargo test --release` rebuilds `target/release/lfaudit`, so a measurement running in the
  background uses a copy of the binary.
- The repository's rulesets and GitHub Pages settings cannot be written through the cloud proxy;
  György changes them by hand.

## Splice, the real-world test set

- **Splice's DARs come from `canton-network/splice`** (`daml/dars`), never `hyperledger-labs/splice`.
- **Every merged PR that changes the translator reports Splice coverage**, in its body and in the
  thread's result: business choices translated out of the total, by default and with
  `--any-value`, and the number listed as "Bounded" where it moves. A business choice is an action
  other than `create X` and `*.Archive`; an interface choice copied into several templates
  (`T.I.C`) counts once, as `I.C`, translated if any copy is. Take the highest version of each
  package name in `daml/dars`, and run `lfaudit quint --report` on each with every other one as
  `--with`. Until #55 (leave the token-standard examples out) is settled, measure all 34 package
  names in `daml/dars`, test and token-standard example packages included, so the numbers compare
  with the book's (369 business choices; the counting script finds 370, a gap not yet explained).

## Licensing and reference

- **The repository is Apache-2.0, and `NOTICE` names Digital Asset.** Material copied from Digital
  Asset (the Daml-LF protos, the sample DARs and the captured `damlc` output) is listed there with
  its source and commit; a new copy joins that list in the same PR. Logic derived from Daml or
  Canton is reimplemented, never ported, and names the source file, the symbol and the date it
  was read. A decision whose reason is absent from Daml's or Canton's code is not adopted here.
- A benchmark or example is our own Daml, never code copied from a blog post or another project.
- For Daml-LF and Canton semantics, the authoritative sources are the Daml/Canton documentation
  and the code. **Read the documentation at https://docs.canton.network**, which the project's
  network settings allow; add `.md` to a page's URL for plain text. The older
  docs.digitalasset.com is blocked from cloud sessions, so read the same page on
  docs.canton.network. The Daml-LF protos live in `digital-asset/canton`, under
  `community/daml-lf/archive/src/main/protobuf/`; for Canton's code, use a blob-less sparse clone.
